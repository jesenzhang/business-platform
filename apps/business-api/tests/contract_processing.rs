use std::sync::Arc;

use anyhow::Context;
use chrono::Utc;
use document::application::{CreateDocumentCommand, CreateDocumentError, CreateDocumentMetadata};
use document::domain::{DocumentDomainError, DocumentRepository};
use document::ports::{CreateDocumentUnitOfWork, ManagedUploadCleanupPort};
use document::query::{DocumentStatusView, ManagedDocumentQuery};
use document_processing::{
    contract_profile::ContractMediaType,
    ports::{ContractRunQuery, ProcessingExecutionUnitOfWork, ProcessingRepositoryError},
    FieldExtractionProfile, ProcessingJob, ProcessingJobStatus,
};
use uuid::Uuid;

struct Source {
    tenant_id: Uuid,
    contract_id: Uuid,
    document_id: Uuid,
    revision_id: Uuid,
    operator: Uuid,
}

impl Source {
    async fn create(
        store: Arc<impl CreateDocumentUnitOfWork + DocumentRepository + 'static>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let tenant_id = Uuid::now_v7();
        let user_id = Uuid::now_v7();
        let document_id = Uuid::now_v7();
        let revision_id = Uuid::now_v7();
        let contract_id = Uuid::now_v7();
        let command = CreateDocumentCommand {
            tenant_id,
            user_id,
            original_filename: "agreement.md".to_owned(),
            content_type: "text/markdown".to_owned(),
            object_key: "agreement.md".to_owned(),
            size_bytes: Some(32),
            sha256: Some(hex::encode([9; 32])),
            revision_id: Some(revision_id),
            idempotency_key: "create-document".to_owned(),
        };
        let create = CreateDocumentMetadata::new(store.clone());
        assert!(create
            .replay_managed(document_id, contract_id, command.clone())
            .await?
            .is_none());
        create
            .reserve_managed(document_id, contract_id, command.clone())
            .await?;
        let result = create
            .execute_managed(document_id, contract_id, command.clone())
            .await
            .context("create the managed source through Document Management")?;
        assert!(!result.replayed);
        let mut new_attempt = command.clone();
        "other-local-staging-name".clone_into(&mut new_attempt.object_key);
        new_attempt.revision_id = Some(Uuid::now_v7());
        let replay = create
            .replay_managed(Uuid::now_v7(), contract_id, new_attempt.clone())
            .await?
            .context("replay original managed source creation with different attempt IDs")?;
        assert!(replay.replayed);
        assert_eq!(replay.document.id(), document_id);
        assert_eq!(replay.document.current_revision_id(), revision_id);
        assert_eq!(replay.document.managed_contract_id(), Some(contract_id));
        let execution_replay = create
            .execute_managed(Uuid::now_v7(), contract_id, new_attempt)
            .await?;
        assert!(execution_replay.replayed);
        assert_eq!(execution_replay.document.id(), document_id);
        assert!(matches!(
            create
                .execute_managed(document_id, Uuid::now_v7(), command.clone())
                .await,
            Err(CreateDocumentError::IdempotencyConflict)
        ));
        assert!(matches!(
            create.execute(command).await,
            Err(CreateDocumentError::IdempotencyConflict)
        ));
        let mut reloaded = store
            .load(tenant_id, document_id)
            .await?
            .ok_or(ProcessingRepositoryError::NotFound)?;
        assert_eq!(reloaded.managed_contract_id(), Some(contract_id));
        assert!(matches!(
            reloaded.trash(),
            Err(DocumentDomainError::DeletionReferenced)
        ));
        assert!(matches!(
            reloaded.request_purge(true, false, false),
            Err(DocumentDomainError::PurgeReferenced)
        ));
        Ok(Self {
            tenant_id,
            contract_id,
            document_id,
            revision_id,
            operator: user_id,
        })
    }

    fn job(
        &self,
        key: &str,
        media_type: Option<ContractMediaType>,
    ) -> Result<ProcessingJob, document_processing::ProcessingDomainError> {
        self.job_at(key, media_type, Utc::now())
    }

    fn job_at(
        &self,
        key: &str,
        media_type: Option<ContractMediaType>,
        now: chrono::DateTime<Utc>,
    ) -> Result<ProcessingJob, document_processing::ProcessingDomainError> {
        let mut job = ProcessingJob::queue_for_revision(
            self.tenant_id,
            self.document_id,
            self.revision_id,
            1,
            key.to_owned(),
            self.operator,
            3,
            now,
        )?;
        if let Some(media_type) = media_type {
            job.bind_contract_profile(media_type)?;
        }
        Ok(job)
    }
}

async fn check_document_proof(
    query: &dyn ManagedDocumentQuery,
    source: &Source,
) -> Result<(), Box<dyn std::error::Error>> {
    let proof = query
        .revision(
            source.tenant_id,
            source.contract_id,
            source.document_id,
            source.revision_id,
        )
        .await?
        .ok_or(ProcessingRepositoryError::NotFound)?;
    assert!(proof.is_current);
    assert_eq!(proof.status, DocumentStatusView::Active);
    assert_eq!(proof.revision_no, 1);
    assert_eq!(proof.document_version, 1);
    assert_eq!(proof.sha256, [9; 32]);
    assert_eq!(proof.binding.contract_id, source.contract_id);
    assert!(query
        .revision(
            source.tenant_id,
            Uuid::now_v7(),
            source.document_id,
            source.revision_id
        )
        .await?
        .is_none());
    assert!(query
        .binding(Uuid::now_v7(), source.document_id)
        .await?
        .is_none());
    Ok(())
}

async fn run_contract(
    store: &(impl ProcessingExecutionUnitOfWork + ContractRunQuery),
    source: &Source,
) -> Result<(), Box<dyn std::error::Error>> {
    let generic = store
        .create_job(&source.job("generic", None)?)
        .await
        .context("create generic DI job")?;
    assert_eq!(
        generic.extraction_profile(),
        FieldExtractionProfile::DocumentGenericV1
    );
    assert!(store
        .latest_contract_run(source.tenant_id, source.document_id, source.revision_id)
        .await?
        .is_none());

    let first = source.job("same-key", Some(ContractMediaType::Markdown))?;
    let competing = source.job("same-key", Some(ContractMediaType::Markdown))?;
    let (first, competing) = tokio::join!(store.create_job(&first), store.create_job(&competing));
    let first = first.context("create first managed DI job")?;
    assert_eq!(
        first.id(),
        competing.context("replay competing managed DI job")?.id()
    );
    assert_eq!(first.contract_run_no(), Some(1));
    let conflicting = source.job("same-key", Some(ContractMediaType::PlainText))?;
    assert_eq!(
        store.create_job(&conflicting).await,
        Err(ProcessingRepositoryError::IdempotencyConflict)
    );

    let next = store
        .create_job(&source.job_at(
            "next",
            Some(ContractMediaType::Markdown),
            first.created_at() - chrono::TimeDelta::seconds(1),
        )?)
        .await
        .context("create second managed DI run")?;
    let latest = store
        .latest_contract_run(source.tenant_id, source.document_id, source.revision_id)
        .await
        .context("read the newest managed DI run")?
        .ok_or(ProcessingRepositoryError::NotFound)?;
    assert_eq!(latest.job.id(), next.id());
    assert!(latest.job.created_at() < first.created_at());
    assert_ne!(latest.job.id(), first.id());
    assert_eq!(latest.job.contract_run_no(), Some(2));
    assert_eq!(
        latest.job.extraction_profile(),
        FieldExtractionProfile::ContractFieldsV1
    );
    assert_eq!(
        latest.job.contract_media_type(),
        Some(ContractMediaType::Markdown)
    );
    assert_eq!(latest.job.status(), ProcessingJobStatus::Queued);
    assert!(store
        .latest_contract_run(Uuid::now_v7(), source.document_id, source.revision_id)
        .await?
        .is_none());
    assert!(store
        .latest_contract_run(source.tenant_id, source.document_id, Uuid::now_v7())
        .await?
        .is_none());
    for job_id in [generic.id(), first.id(), next.id()] {
        let cancelled = store
            .cancel_processing(source.tenant_id, job_id, source.operator, Utc::now())
            .await?;
        assert_eq!(cancelled.status(), ProcessingJobStatus::Cancelled);
    }
    Ok(())
}

#[tokio::test]
async fn sqlite_contract_processing_sequences_are_durable() -> Result<(), Box<dyn std::error::Error>>
{
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    document_sqlite::MIGRATOR.run(&pool).await?;
    document_processing_sqlite::run_migrations(&pool).await?;
    document_processing_sqlite::run_migrations(&pool).await?;
    let source = Source::create(Arc::new(
        document_sqlite::SqliteCreateDocumentUnitOfWork::new(pool.clone()),
    ))
    .await?;
    check_document_proof(
        &document_sqlite::SqliteDocumentDetailQuery::new(pool.clone()),
        &source,
    )
    .await?;
    let store = document_processing_sqlite::SqliteProcessingStore::new(pool);
    run_contract(&store, &source).await
}

#[tokio::test]
#[ignore = "requires a dedicated PostgreSQL database via DATABASE_URL; real infrastructure CI runs it"]
async fn postgres_contract_processing_sequences_are_durable(
) -> Result<(), Box<dyn std::error::Error>> {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
    runtime_migration::MIGRATOR.run(&pool).await?;
    let source = Source::create(Arc::new(
        document_postgres::PostgresCreateDocumentUnitOfWork::new(pool.clone()),
    ))
    .await?;
    check_document_proof(
        &document_postgres::PostgresDocumentDetailQuery::new(pool.clone()),
        &source,
    )
    .await?;
    let store = document_processing_postgres::PostgresProcessingStore::new(pool.clone());
    run_contract(&store, &source).await?;
    let document_store = Arc::new(document_postgres::PostgresCreateDocumentUnitOfWork::new(
        pool.clone(),
    ));
    let create = CreateDocumentMetadata::new(document_store.clone());
    let abandoned = Uuid::now_v7();
    let revision = Uuid::now_v7();
    let command = CreateDocumentCommand {
        tenant_id: source.tenant_id,
        user_id: source.operator,
        original_filename: "abandoned.txt".to_owned(),
        content_type: "text/plain".to_owned(),
        object_key: "source".to_owned(),
        size_bytes: Some(3),
        sha256: Some(hex::encode([8; 32])),
        revision_id: Some(revision),
        idempotency_key: "abandoned-pg-reservation".to_owned(),
    };
    create
        .reserve_managed(abandoned, source.contract_id, command.clone())
        .await?;
    sqlx::query("UPDATE document_managed_upload_reservations SET expires_at=statement_timestamp()-interval '1 second', cleanup_after=statement_timestamp()-interval '1 second' WHERE tenant_id=$1 AND document_id=$2")
        .bind(source.tenant_id).bind(abandoned).execute(&pool).await?;
    assert!(create
        .execute_managed(abandoned, source.contract_id, command)
        .await
        .is_err());
    let attempt = document_store
        .claim_expired_upload()
        .await?
        .context("recover the uncommitted attempt")?;
    assert_eq!(attempt.tenant_id, source.tenant_id);
    assert_eq!(attempt.document_id, abandoned);
    assert_eq!(attempt.revision_id, revision);
    assert!(document_store.claim_expired_upload().await?.is_none());
    document_store.complete_expired_upload(attempt).await?;
    document_store.complete_expired_upload(attempt).await?;
    let types = sqlx::query_scalar::<_, String>(
        "SELECT event_type FROM outbox_events WHERE tenant_id=$1 AND aggregate_id=$2",
    )
    .bind(source.tenant_id.to_string())
    .bind(source.document_id.to_string())
    .fetch_all(&pool)
    .await?;
    assert_eq!(types, ["document.contract-source.created.v1"]);
    assert!(document_store
        .load(source.tenant_id, source.document_id)
        .await?
        .is_some());
    Ok(())
}

async fn wait_for_lock_state(
    lock: &mut sqlx::PgConnection,
    worker_pids: &[i32],
    expected: bool,
) -> anyhow::Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let all_waiting: bool = sqlx::query_scalar(
                "SELECT bool_and((pg_backend_pid() = ANY(pg_blocking_pids(pid))) = $2)
                 FROM unnest($1::integer[]) AS worker(pid)",
            )
            .bind(worker_pids)
            .bind(expected)
            .fetch_one(&mut *lock)
            .await?;
            if all_waiting {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .context("PostgreSQL sessions never reached the expected lock state")??;
    Ok(())
}

async fn check_requested_effects(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    runs: i64,
) -> Result<(), sqlx::Error> {
    let counts: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT
            (SELECT COUNT(*) FROM document_processing_jobs WHERE tenant_id = $1),
            (SELECT COUNT(*) FROM document_processing_steps WHERE tenant_id = $1),
            (SELECT COALESCE(SUM(last_run_no), 0)::bigint FROM document_processing_contract_sequences WHERE tenant_id = $1),
            (SELECT COUNT(*) FROM outbox_events WHERE tenant_id = $1::uuid::text AND event_type = 'document.processing.requested.v1'),
            (SELECT COUNT(*) FROM document_processing_audit_events WHERE tenant_id = $1 AND action = 'requested'),
            (SELECT COUNT(*) FROM audit_events WHERE tenant_id = $1 AND action = 'document_processing.requested')",
    )
    .bind(tenant_id)
    .fetch_one(pool)
    .await?;
    assert_eq!(counts, (runs, 6 * runs, runs, runs, runs, runs));
    Ok(())
}

async fn assert_cancelled_before_audit_commit(
    setup_pool: &sqlx::PgPool,
    store: &document_processing_postgres::PostgresProcessingStore,
    job: &ProcessingJob,
    pid_a: i32,
) -> anyhow::Result<()> {
    // Hold only this synthetic tenant's audit lock; cancel our own backend after the
    // new transaction has inserted its work, but before it can record unified audit.
    let mut gate = setup_pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(job.tenant_id().to_string())
        .execute(&mut *gate)
        .await?;
    let (aborted, cancelled) = tokio::join!(store.create_job(job), async {
        let seen_waiting = wait_for_lock_state(&mut gate, &[pid_a], true).await;
        let cancellation = match seen_waiting {
            Ok(()) => sqlx::query_scalar::<_, bool>("SELECT pg_cancel_backend($1)")
                .bind(pid_a)
                .fetch_one(&mut *gate)
                .await
                .context("cancel the isolated request backend"),
            Err(error) => Err(error),
        };
        // Keep the lock until that specific backend leaves the lock wait.
        let released = if matches!(cancellation, Ok(true)) {
            wait_for_lock_state(&mut gate, &[pid_a], false).await
        } else {
            Ok(())
        };
        gate.rollback().await?;
        released?;
        cancellation
    });
    assert!(cancelled?);
    assert_eq!(aborted, Err(ProcessingRepositoryError::Failed));
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated PostgreSQL database via DATABASE_URL; never use a business database"]
async fn postgres_contract_request_concurrency_and_rollback_are_durable(
) -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL")?;
    let setup_pool = sqlx::PgPool::connect(&url).await?;
    runtime_migration::MIGRATOR.run(&setup_pool).await?;
    let source = Source::create(Arc::new(
        document_postgres::PostgresCreateDocumentUnitOfWork::new(setup_pool.clone()),
    ))
    .await?;
    let make_pool = || {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
    };
    let pool_a = make_pool().await?;
    let pool_b = make_pool().await?;
    let pid_a: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool_a)
        .await?;
    let pid_b: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool_b)
        .await?;
    assert_ne!(pid_a, pid_b);
    let a = document_processing_postgres::PostgresProcessingStore::new(pool_a);
    let b = document_processing_postgres::PostgresProcessingStore::new(pool_b);
    let media = Some(ContractMediaType::Markdown);
    let original = source.job("original", media)?;
    let replay = source.job("original", media)?;
    assert_ne!(original.id(), replay.id());

    // Observe contention at the adapter's lock rather than just queuing two futures.
    let mut gate = setup_pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!(
            "contract-processing:{}:{}:original",
            source.tenant_id, source.document_id
        ))
        .execute(&mut *gate)
        .await?;
    let (first, repeated, contention) =
        tokio::join!(a.create_job(&original), b.create_job(&replay), async {
            let result = wait_for_lock_state(&mut gate, &[pid_a, pid_b], true).await;
            gate.rollback().await?;
            result
        });
    contention?;
    let first = first?;
    let repeated = repeated?;
    assert_eq!(first.id(), repeated.id());
    assert_eq!(first.contract_run_no(), Some(1));
    assert_eq!(repeated.contract_run_no(), Some(1));
    let alternate_source = |revision, content_revision| {
        let mut changed = ProcessingJob::queue_for_revision(
            source.tenant_id,
            source.document_id,
            revision,
            content_revision,
            "original".to_owned(),
            source.operator,
            3,
            Utc::now(),
        )?;
        changed.bind_contract_profile(ContractMediaType::Markdown)?;
        Ok::<_, document_processing::ProcessingDomainError>(changed)
    };
    let mismatches = [
        source.job("original", None)?,
        source.job("original", Some(ContractMediaType::PlainText))?,
        alternate_source(Uuid::now_v7(), 1)?,
        alternate_source(source.revision_id, 2)?,
    ];
    for mismatch in mismatches {
        assert_eq!(
            b.create_job(&mismatch).await,
            Err(ProcessingRepositoryError::IdempotencyConflict)
        );
    }
    check_requested_effects(&setup_pool, source.tenant_id, 1).await?;

    let rerun = source.job("reprocess", media)?;
    assert_cancelled_before_audit_commit(&setup_pool, &a, &rerun, pid_a).await?;
    check_requested_effects(&setup_pool, source.tenant_id, 1).await?;
    let second = b.create_job(&rerun).await?;
    assert_ne!(first.id(), second.id());
    assert_eq!(second.contract_run_no(), Some(2));
    let latest = b
        .latest_contract_run(source.tenant_id, source.document_id, source.revision_id)
        .await?
        .context("latest run after retry")?;
    assert_eq!(latest.job.id(), second.id());
    check_requested_effects(&setup_pool, source.tenant_id, 2).await?;
    Ok(())
}
