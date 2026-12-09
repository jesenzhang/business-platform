use audit::AuditEvent;
use contract::application::Error;
use sqlx::{PgPool, Postgres, Sqlite, SqlitePool, Transaction};

#[derive(Clone)]
pub(crate) enum Pool {
    Postgres(PgPool),
    Sqlite(SqlitePool),
}

pub(crate) enum WriteTransaction {
    Postgres(Transaction<'static, Postgres>),
    Sqlite(Transaction<'static, Sqlite>),
}

// All common statements are static and use the same bindings on both backends.
macro_rules! on_pool {
    ($pool:expr, $connection:ident => $call:expr) => {
        match $pool {
            crate::database::Pool::Postgres($connection) => $call,
            crate::database::Pool::Sqlite($connection) => $call,
        }
    };
}

macro_rules! on_transaction {
    ($transaction:expr, $connection:ident => $call:expr) => {
        match $transaction {
            crate::database::WriteTransaction::Postgres($connection) => $call,
            crate::database::WriteTransaction::Sqlite($connection) => $call,
        }
    };
}

pub(crate) use {on_pool, on_transaction};

impl Pool {
    pub(crate) async fn begin(&self) -> Result<WriteTransaction, Error> {
        match self {
            Self::Postgres(pool) => pool.begin().await.map(WriteTransaction::Postgres),
            Self::Sqlite(pool) => pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map(WriteTransaction::Sqlite),
        }
        .map_err(|_| Error::Unavailable)
    }
}

impl WriteTransaction {
    pub(crate) async fn clock_us(&mut self) -> Result<i64, Error> {
        match self {
            Self::Postgres(tx) => {
                sqlx::query_scalar(
                    "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000000)::bigint",
                )
                .fetch_one(&mut **tx)
                .await
            }
            Self::Sqlite(tx) => {
                sqlx::query_scalar(
                    "SELECT CAST(strftime('%s', 'now') AS INTEGER) * 1000000
                     + CAST(substr(strftime('%f', 'now'), 4, 3) AS INTEGER) * 1000 + 999",
                )
                .fetch_one(&mut **tx)
                .await
            }
        }
        .map_err(|_| Error::Unavailable)
    }

    pub(crate) async fn audit(&mut self, event: &AuditEvent) -> Result<(), Error> {
        match self {
            Self::Postgres(tx) => audit_postgres::append_postgres_in_transaction(tx, event).await,
            Self::Sqlite(tx) => audit_sqlite::append_sqlite_in_transaction(tx, event).await,
        }
        .map_err(|_| Error::Unavailable)
    }

    pub(crate) async fn commit(self) -> Result<(), Error> {
        on_transaction!(self, tx => tx.commit().await).map_err(|_| Error::Unavailable)
    }
}
