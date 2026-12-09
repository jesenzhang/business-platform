//! `SQLx` adapters for the Contract owner store.
//!
//! `PostgreSQL` uses the runtime migration catalog. `SQLite` is limited to the
//! existing local, single-process deployment profile and starts writes with
//! BEGIN IMMEDIATE. Neither adapter joins another owner's business tables.

mod codec;
mod database;
mod reads;
mod writes;

use sqlx::{PgPool, SqlitePool};

use database::Pool;

/// Run after the existing platform `SQLite` Audit and Outbox tables are installed.
static SQLITE_CATALOG: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Install or verify the isolated Contract ledger for the local `SQLite` profile.
pub async fn run_sqlite_migrations(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS contract_migrations (version INTEGER PRIMARY KEY, checksum BLOB NOT NULL)")
        .execute(&mut *tx).await?;
    let applied: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM contract_migrations ORDER BY version")
            .fetch_all(&mut *tx)
            .await?;
    let migrations: Vec<_> = SQLITE_CATALOG.iter().collect();
    if applied.len() > migrations.len()
        || applied
            .iter()
            .zip(&migrations)
            .any(|((version, checksum), migration)| {
                *version != migration.version || checksum != migration.checksum.as_ref()
            })
    {
        return Err(sqlx::Error::Protocol(
            "Contract migration ledger differs from the compiled catalog".to_owned(),
        ));
    }
    for migration in migrations.into_iter().skip(applied.len()) {
        sqlx::raw_sql(migration.sql.clone())
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO contract_migrations (version, checksum) VALUES ($1, $2)")
            .bind(migration.version)
            .bind(migration.checksum.as_ref())
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

#[derive(Clone)]
pub struct SqlContractStore {
    pool: Pool,
}

impl SqlContractStore {
    pub const fn postgres(pool: PgPool) -> Self {
        Self {
            pool: Pool::Postgres(pool),
        }
    }

    pub const fn sqlite(pool: SqlitePool) -> Self {
        Self {
            pool: Pool::Sqlite(pool),
        }
    }
}
