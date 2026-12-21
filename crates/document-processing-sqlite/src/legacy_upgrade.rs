//! Historical `SQLite` rows must survive both the upgrade and a second startup.
use super::{ensure_audit_columns, ensure_revision1_finding_columns};
use sqlx::sqlite::SqlitePoolOptions;

#[tokio::test]
async fn legacy_governance_columns_are_added_once_and_preserve_history() -> Result<(), sqlx::Error>
{
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::raw_sql(
        "CREATE TABLE data_integrity_findings (id INTEGER PRIMARY KEY);
         INSERT INTO data_integrity_findings VALUES (1);
         CREATE TABLE audit_events (id INTEGER PRIMARY KEY, created_at TEXT NOT NULL);
         INSERT INTO audit_events VALUES (1, '2026-03-01T10:00:00Z');",
    )
    .execute(&pool)
    .await?;

    for pass in 0..2 {
        ensure_revision1_finding_columns(&pool).await?;
        let mut connection = pool.acquire().await?;
        ensure_audit_columns(&mut connection).await?;
        let (count, reopened, previous): (i64, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT reopen_count, reopened_at, previous_resolution FROM data_integrity_findings WHERE id = 1",
        )
        .fetch_one(&mut *connection)
        .await?;
        assert_eq!(count, pass);
        assert!(reopened.is_none() && previous.is_none());
        let (time, schema, changes): (String, String, String) = sqlx::query_as(
            "SELECT occurred_at, schema_version, changed_fields FROM audit_events WHERE id = 1",
        )
        .fetch_one(&mut *connection)
        .await?;
        assert_eq!(schema, "audit.v1");
        assert_eq!(changes, "[]");
        if pass == 0 {
            assert_eq!(time, "2026-03-01T10:00:00Z");
            sqlx::raw_sql(
                "UPDATE data_integrity_findings SET reopen_count = 1 WHERE id = 1;
                 UPDATE audit_events SET occurred_at = '2026-03-01T09:58:00Z' WHERE id = 1;",
            )
            .execute(&mut *connection)
            .await?;
        } else {
            assert_eq!(time, "2026-03-01T09:58:00Z");
        }
    }
    Ok(())
}
