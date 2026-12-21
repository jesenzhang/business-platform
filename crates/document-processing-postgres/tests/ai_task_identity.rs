#![allow(clippy::expect_used)]

// This contract intentionally uses no provider or business data.
use std::str::FromStr;

use chrono::{DateTime, Duration, Utc};
use document_processing::{
    ports::{
        AiTask, ClassifiedProcessingFailure, ExecutionFence, ProcessingExecutionUnitOfWork,
        ProcessingFailureDisposition, TextArtifactReference,
    },
    ProcessingJob, ProcessingStepKind,
};
use document_processing_postgres::PostgresProcessingStore;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Source {
    tenant: Uuid,
    document: Uuid,
    operator: Uuid,
    correlation: String,
}

impl Source {
    async fn seed(pool: &sqlx::PgPool, now: DateTime<Utc>) -> TestResult<Self> {
        let source = Self {
            tenant: Uuid::now_v7(),
            document: Uuid::now_v7(),
            operator: Uuid::now_v7(),
            correlation: Uuid::now_v7().to_string(),
        };
        sqlx::query(
            "INSERT INTO documents (id,tenant_id,original_filename,content_type,object_key,status,version,content_revision,created_by,created_at,updated_at)
             VALUES ($1,$2,'synthetic.txt','text/plain','synthetic-fixture','active',1,1,$3,$4,$4)",
        )
        .bind(source.document)
        .bind(source.tenant)
        .bind(source.operator)
        .bind(now)
        .execute(pool)
        .await?;
        Ok(source)
    }

    async fn enqueue(
        &self,
        store: &PostgresProcessingStore,
        key: &str,
        now: DateTime<Utc>,
    ) -> TestResult<AiTask> {
        let job = ProcessingJob::queue(
            self.tenant,
            self.document,
            1,
            key.to_owned(),
            self.operator,
            3,
            now,
        )?
        .with_correlation_id(Some(self.correlation.clone()));
        store.create_job(&job).await?;
        for step in [
            ProcessingStepKind::ValidateSource,
            ProcessingStepKind::DetectType,
        ] {
            let fence = business_fence(store, &job, now).await?;
            store
                .start_step(self.tenant, job.id(), step, &fence, now)
                .await?;
            store
                .complete_step(self.tenant, job.id(), step, None, &fence, now)
                .await?;
            store
                .release_job(self.tenant, job.id(), &fence, now)
                .await?;
        }
        let fence = business_fence(store, &job, now).await?;
        store
            .start_step(
                self.tenant,
                job.id(),
                ProcessingStepKind::ExtractText,
                &fence,
                now,
            )
            .await?;
        Ok(store
            .enqueue_ai_and_wait(
                self.tenant,
                job.id(),
                TextArtifactReference {
                    key: format!(
                        "tenants/{}/processing-jobs/{}/artifacts/text/fixture.txt",
                        self.tenant,
                        job.id()
                    ),
                    content_hash: "same-synthetic-content".to_owned(),
                    content_revision: 1,
                    byte_count: 10,
                    line_count: 1,
                    character_count: 10,
                },
                &fence,
                now,
            )
            .await?)
    }
}

async fn business_fence(
    store: &PostgresProcessingStore,
    job: &ProcessingJob,
    now: DateTime<Utc>,
) -> TestResult<ExecutionFence> {
    let worker = "fixture-business-worker";
    let claim = store
        .claim_next_job(worker, now, 30)
        .await?
        .expect("fixture job available");
    assert_eq!(claim.job.id(), job.id());
    Ok(ExecutionFence::new(
        worker,
        claim.lease_token,
        claim.fence_version,
    ))
}

#[tokio::test]
#[ignore = "requires an empty disposable loopback PostgreSQL database with BP migrations"]
async fn postgres_ai_task_identity_survives_reclaim_but_not_reprocessing() -> TestResult {
    // Never fall back to a deployment or business connection string.
    let opt = PgConnectOptions::from_str(&std::env::var("BP_PROCESSING_TEST_DATABASE_URL")?)?;
    if opt.get_host() != "127.0.0.1" || opt.get_database() != Some("bp_request_disposable") {
        return Err("expected isolated empty loopback PostgreSQL test database".into());
    }
    let first_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(opt.clone())
        .await?;
    let job_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM document_processing_jobs")
        .fetch_one(&first_pool)
        .await?;
    assert_eq!(job_count, 0, "requires an empty test database");
    let now = Utc::now();
    let source = Source::seed(&first_pool, now).await?;
    let store = PostgresProcessingStore::new(first_pool.clone());
    let original = source.enqueue(&store, "fixture-first-run", now).await?;
    let first = store
        .claim_next_ai_task("ai-a", now, 1)
        .await?
        .expect("first lease");
    let first_session: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&first_pool)
        .await?;
    assert_eq!((first.id, first.job_id), (original.id, original.job_id));
    assert_eq!((first.attempt_count, first.fence_version), (1, 1));
    assert_eq!(
        first.correlation_id.as_deref(),
        Some(source.correlation.as_str())
    );
    first_pool.close().await;

    // A fresh connection and a controllable lease clock; no AI worker is run.
    let fresh_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(opt)
        .await?;
    let fresh_session: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&fresh_pool)
        .await?;
    assert_ne!(first_session, fresh_session);
    let fresh = PostgresProcessingStore::new(fresh_pool);
    let later = now + Duration::seconds(2);
    assert_eq!(fresh.reclaim_expired_ai_tasks(later).await?, 1);
    let second = fresh
        .claim_next_ai_task("ai-b", later, 60)
        .await?
        .expect("reclaimed lease");
    assert_eq!(
        (second.id, second.job_id, second.tenant_id, second.step_kind),
        (first.id, first.job_id, first.tenant_id, first.step_kind)
    );
    assert_eq!((second.attempt_count, second.fence_version), (2, 2));
    assert_ne!(second.lease_token, first.lease_token);
    assert_eq!(second.lease_owner.as_deref(), Some("ai-b"));
    assert_eq!(second.created_at, first.created_at);
    assert_eq!(second.input_artifact_id, first.input_artifact_id);
    assert_eq!(second.correlation_id, first.correlation_id);

    assert_scheduled_retry_keeps_identity(&fresh, &second, later).await?;

    let reprocess = source
        .enqueue(&fresh, "fixture-explicit-new-run", later)
        .await?;
    let distinct = fresh
        .claim_next_ai_task("ai-c", later, 60)
        .await?
        .expect("new operation lease");
    assert_eq!(
        (distinct.id, distinct.job_id),
        (reprocess.id, reprocess.job_id)
    );
    assert_ne!(distinct.id, first.id);
    assert_ne!(distinct.job_id, first.job_id);
    assert_eq!((distinct.attempt_count, distinct.fence_version), (1, 1));
    assert_eq!(
        distinct.correlation_id, first.correlation_id,
        "correlation is not a work identity"
    );
    assert_eq!(
        (distinct.tenant_id, distinct.step_kind),
        (first.tenant_id, first.step_kind)
    );
    println!("same task/operation: claim 1 -> reclaim -> claim 2, durable IDs and artifact unchanged; lease token changed");
    println!("explicit new run for same document/revision and correlation: distinct job/task, first attempt and fence");
    Ok(())
}

async fn assert_scheduled_retry_keeps_identity(
    store: &PostgresProcessingStore,
    task: &AiTask,
    now: DateTime<Utc>,
) -> TestResult {
    let fence = ExecutionFence::new(
        task.lease_owner.as_deref().expect("claim owner"),
        task.lease_token.as_deref().expect("claim token"),
        task.fence_version,
    );
    let queued = store
        .fail_ai_task(
            task.tenant_id,
            task.job_id,
            task.id,
            ClassifiedProcessingFailure {
                code: "synthetic_retryable_failure".to_owned(),
                message: None,
                disposition: ProcessingFailureDisposition::Retry {
                    backoff: Duration::seconds(1),
                },
            },
            &fence,
            now,
        )
        .await?;
    assert_eq!(queued.status, "queued");
    assert_eq!(
        (queued.id, queued.attempt_count, queued.fence_version),
        (task.id, 2, 2)
    );
    assert!(queued.lease_token.is_none());
    assert!(store
        .claim_next_ai_task("before-due", now, 60)
        .await?
        .is_none());
    let retry = store
        .claim_next_ai_task("ai-retry", now + Duration::seconds(1), 60)
        .await?
        .expect("scheduled retry");
    assert_eq!((retry.id, retry.job_id), (task.id, task.job_id));
    assert_eq!((retry.attempt_count, retry.fence_version), (3, 3));
    assert_ne!(retry.lease_token, task.lease_token);
    assert_eq!(retry.input_artifact_id, task.input_artifact_id);
    println!("scheduled retry reclaims the same task at attempt 3/fence 3 after its due time");
    Ok(())
}
