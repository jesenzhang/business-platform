use chrono::{Duration, Utc};
use document_processing::ports::{
    ProcessingJobClaimPort, ProcessingJobCommandPort, ProcessingJobQuery,
};
use document_processing::{ProcessingJob, ProcessingJobStatus};
use document_processing_sqlite::{SqliteProcessingStore, MIGRATOR};
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::Executor;
use uuid::Uuid;

async fn setup() -> (sqlx::SqlitePool, Uuid, Uuid) {
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect("sqlite::memory:")
        .await;
    let Ok(pool) = pool else {
        unreachable!("SQLite pool must connect")
    };
    pool.execute("PRAGMA foreign_keys = ON").await.ok();
    pool.execute("CREATE TABLE documents (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, original_filename TEXT NOT NULL, content_type TEXT NOT NULL, object_key TEXT NOT NULL, status TEXT NOT NULL, version INTEGER NOT NULL, content_revision INTEGER NOT NULL, size_bytes INTEGER, created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)")
        .await
        .ok();
    pool.execute("CREATE TABLE outbox_events (event_id TEXT PRIMARY KEY, event_type TEXT NOT NULL, tenant_id TEXT NOT NULL, aggregate_id TEXT NOT NULL, aggregate_type TEXT NOT NULL, payload TEXT NOT NULL, schema_version TEXT NOT NULL, occurred_at TEXT NOT NULL, published INTEGER NOT NULL DEFAULT 0)")
        .await
        .ok();
    assert!(MIGRATOR.run(&pool).await.is_ok());
    let tenant = Uuid::now_v7();
    let document = Uuid::now_v7();
    sqlx::query("INSERT INTO documents (id, tenant_id, original_filename, content_type, object_key, status, version, content_revision, created_by, created_at, updated_at) VALUES (?1, ?2, 'source.txt', 'text/plain', 'tenants/source', 'active', 1, 1, ?3, ?4, ?4)")
        .bind(document.to_string())
        .bind(tenant.to_string())
        .bind(Uuid::now_v7().to_string())
        .bind(Utc::now().to_rfc3339())
        .execute(&pool)
        .await
        .ok();
    (pool, tenant, document)
}

#[tokio::test]
async fn create_replay_claim_and_tenant_scoped_query_are_durable() {
    let (pool, tenant, document) = setup().await;
    let store = SqliteProcessingStore::new(pool.clone());
    let now = Utc::now();
    let job = ProcessingJob::queue(
        tenant,
        document,
        1,
        "request-1".to_string(),
        Uuid::now_v7(),
        3,
        now - Duration::seconds(1),
    )
    .unwrap_or_else(|_| unreachable!());
    let first = store.create(&job).await;
    assert!(first.is_ok());
    let replay = store.create(&job).await;
    assert!(replay.is_ok());
    let claimed = store.claim_next("worker-a", Utc::now(), 30).await;
    assert!(claimed.is_ok());
    let claimed = claimed.ok().flatten().unwrap_or_else(|| unreachable!());
    assert_eq!(claimed.job.status(), ProcessingJobStatus::Running);
    assert!(store
        .heartbeat(
            claimed.job.id(),
            "worker-a",
            &claimed.lease_token,
            claimed.fence_version,
            Utc::now(),
            30,
        )
        .await
        .is_ok());
    assert!(store
        .release(
            claimed.job.id(),
            "worker-a",
            &claimed.lease_token,
            claimed.fence_version,
            Utc::now(),
        )
        .await
        .is_ok());
    let detail = store.detail(tenant, job.id()).await;
    assert!(detail.ok().flatten().is_some());
    let outbox_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM outbox_events WHERE aggregate_id = ?1")
            .bind(job.id().to_string())
            .fetch_one(&pool)
            .await
            .unwrap_or_else(|_| unreachable!());
    assert_eq!(outbox_count, 1);
}

mod contract_requests {
    use super::setup;
    use chrono::Utc;
    use document_processing::contract_profile::ContractMediaType;
    use document_processing::ports::{
        ContractRunQuery, ProcessingExecutionUnitOfWork, ProcessingRepositoryError,
    };
    use document_processing::{ProcessingJob, ProcessingJobStatus};
    use document_processing_sqlite::SqliteProcessingStore;
    use uuid::Uuid;

    // The fixture contains exactly one synthetic source. Count durable effects, not just
    // returned job IDs: a duplicate request must not advance the run counter or emit again.
    async fn check_request_effects(pool: &sqlx::SqlitePool, runs: i64) -> Result<(), sqlx::Error> {
        let counts: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
            "SELECT
                (SELECT COUNT(*) FROM document_processing_jobs),
                (SELECT COUNT(*) FROM document_processing_steps),
                (SELECT COALESCE(SUM(last_run_no), 0) FROM document_processing_contract_sequences),
                (SELECT COUNT(*) FROM outbox_events WHERE event_type = 'document.processing.requested.v1'),
                (SELECT COUNT(*) FROM document_processing_audit_events WHERE action = 'requested'),
                (SELECT COUNT(*) FROM audit_events WHERE action = 'document_processing.requested')",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(counts, (runs, 6 * runs, runs, runs, runs, runs));
        Ok(())
    }

    #[tokio::test]
    async fn replay_preserves_cancelled_run_and_reprocessing_requires_new_key(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (pool, tenant, document) = setup().await;
        let store = SqliteProcessingStore::new(pool.clone());
        let revision = Uuid::now_v7();
        let user = Uuid::now_v7();
        let request = |key: &str, rev, content, media: Option<ContractMediaType>| {
            let mut job = ProcessingJob::queue_for_revision(
                tenant,
                document,
                rev,
                content,
                key.to_owned(),
                user,
                3,
                Utc::now(),
            )?
            .with_correlation_id(Some(Uuid::now_v7().to_string()));
            if let Some(media) = media {
                job.bind_contract_profile(media)?;
            }
            Ok::<_, document_processing::ProcessingDomainError>(job)
        };
        let plain = Some(ContractMediaType::PlainText);
        let original = request("original", revision, 1, plain)?;
        let concurrent = request("original", revision, 1, plain)?;
        assert_ne!(original.id(), concurrent.id());
        assert_ne!(original.correlation_id(), concurrent.correlation_id());
        let (a, b) = tokio::join!(store.create_job(&original), store.create_job(&concurrent));
        let first = a?;
        assert_eq!(first, b?);
        assert_eq!(first.contract_run_no(), Some(1));
        check_request_effects(&pool, 1).await?;

        for changed in [
            request("original", Uuid::now_v7(), 1, plain)?,
            request("original", revision, 2, plain)?,
            request("original", revision, 1, None)?,
            request("original", revision, 1, Some(ContractMediaType::Markdown))?,
        ] {
            assert_eq!(
                store.create_job(&changed).await,
                Err(ProcessingRepositoryError::IdempotencyConflict)
            );
        }
        check_request_effects(&pool, 1).await?;
        let cancelled = store
            .cancel_processing(tenant, first.id(), user, Utc::now())
            .await?;
        assert_eq!(cancelled.status(), ProcessingJobStatus::Cancelled);
        let second = store
            .create_job(&request("reprocess", revision, 1, plain)?)
            .await?;
        assert_ne!(first.id(), second.id());
        assert_eq!(second.contract_run_no(), Some(2));
        assert_eq!(second.status(), ProcessingJobStatus::Queued);
        let replay = store
            .create_job(&request("original", revision, 1, plain)?)
            .await?;
        assert_eq!(replay, cancelled);
        let latest = store
            .latest_contract_run(tenant, document, revision)
            .await?
            .ok_or(ProcessingRepositoryError::NotFound)?;
        assert_eq!(latest.job, second);
        check_request_effects(&pool, 2).await?;
        Ok(())
    }

    #[tokio::test]
    async fn failed_request_audit_rolls_back_run_ordinal_and_all_request_effects(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (pool, tenant, document) = setup().await;
        let store = SqliteProcessingStore::new(pool.clone());
        let mut job = ProcessingJob::queue_for_revision(
            tenant,
            document,
            Uuid::now_v7(),
            1,
            "retry".to_owned(),
            Uuid::now_v7(),
            3,
            Utc::now(),
        )?;
        job.bind_contract_profile(ContractMediaType::PlainText)?;
        // Fail the final write in this in-memory fixture only, after outbox insertion.
        sqlx::query(
            "CREATE TRIGGER fail_request BEFORE INSERT ON audit_events
            WHEN NEW.action = 'document_processing.requested'
            BEGIN SELECT RAISE(ABORT, 'test request audit failure'); END",
        )
        .execute(&pool)
        .await?;
        assert!(store.create_job(&job).await.is_err());
        check_request_effects(&pool, 0).await?;
        sqlx::query("DROP TRIGGER fail_request")
            .execute(&pool)
            .await?;
        let accepted = store.create_job(&job).await?;
        assert_eq!(accepted.contract_run_no(), Some(1));
        assert_eq!(store.create_job(&job).await?, accepted);
        check_request_effects(&pool, 1).await?;
        Ok(())
    }
}
