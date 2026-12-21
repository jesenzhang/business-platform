use audit::{AuditChainScope, AuditQuery};
use audit_postgres::PostgresAuditStore;
use chrono::{Duration, Utc};
use document_processing::ports::{
    ClassifiedProcessingFailure, CompleteAiTaskCommand, ExecutionFence, FinalizeReviewCommand,
    ProcessingExecutionUnitOfWork, ProcessingFailureDisposition, ProcessingJobClaimPort,
    ProcessingJobCommandPort, ProcessingJobQuery, ProcessingRepositoryError, TextArtifactReference,
};
use document_processing::{
    CandidateReview, DeterministicLocalExtractor, DocumentFieldExtractor, ExtractionRequest,
    ProcessingJob, ProcessingJobStatus, ProcessingStepKind, ReviewDecision,
};
use document_processing_postgres::PostgresProcessingStore;
use sqlx::PgPool;
use uuid::Uuid;

async fn setup(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
    let tenant = Uuid::now_v7();
    let document = Uuid::now_v7();
    let user = Uuid::now_v7();
    let object_key = format!("tenants/{tenant}/documents/{document}/v1/processing.txt");
    sqlx::query(
        "INSERT INTO documents (id, tenant_id, original_filename, content_type, object_key, status, version, content_revision, created_by, created_at, updated_at) VALUES ($1, $2, 'processing.txt', 'text/plain', $4, 'active', 1, 1, $3, NOW(), NOW())",
    )
    .bind(document)
    .bind(tenant)
    .bind(user)
    .bind(object_key)
    .execute(pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    (tenant, document, user)
}

#[tokio::test]
#[ignore = "requires PostgreSQL and migrations"]
#[allow(clippy::too_many_lines)]
async fn postgres_processing_contract_claims_and_restarts() {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://postgres:postgres@localhost:5432/business_platform".to_string()
    });
    let pool = PgPool::connect(&url)
        .await
        .unwrap_or_else(|_| unreachable!());
    let (tenant, document, user) = setup(&pool).await;
    let store = PostgresProcessingStore::new(pool.clone());
    let now = Utc::now();
    let job = ProcessingJob::queue(
        tenant,
        document,
        1,
        format!("contract-{}", Uuid::now_v7()),
        user,
        3,
        now - Duration::seconds(1),
    )
    .unwrap_or_else(|_| unreachable!());
    assert!(store.create(&job).await.is_ok());
    assert!(store.create(&job).await.is_ok());
    let claimed = store
        .claim_next("worker-a", now, 30)
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    assert!(store
        .heartbeat(
            claimed.job.id(),
            "worker-a",
            &claimed.lease_token,
            claimed.fence_version,
            now,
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
            now,
        )
        .await
        .is_ok());
    assert!(store.request_cancel(tenant, claimed.job.id()).await.is_ok());
    let detail = store
        .detail(tenant, job.id())
        .await
        .unwrap_or_else(|_| unreachable!("processing job detail failed"));
    assert!(detail.is_some());

    let claim_job = ProcessingJob::queue(
        tenant,
        document,
        1,
        format!("claim-{}", Uuid::now_v7()),
        user,
        3,
        now - Duration::seconds(1),
    )
    .unwrap_or_else(|_| unreachable!());
    store
        .create(&claim_job)
        .await
        .unwrap_or_else(|_| unreachable!());
    let mut workers = Vec::new();
    for index in 0..10 {
        let store = store.clone();
        workers.push(tokio::spawn(async move {
            store
                .claim_next(&format!("claim-worker-{index}"), now, 30)
                .await
                .unwrap_or_else(|_| unreachable!())
        }));
    }
    let mut successful_claims = 0;
    for worker in workers {
        if worker.await.unwrap_or_else(|_| unreachable!()).is_some() {
            successful_claims += 1;
        }
    }
    assert_eq!(successful_claims, 1);

    let recovery_job = ProcessingJob::queue(
        tenant,
        document,
        1,
        format!("recovery-{}", Uuid::now_v7()),
        user,
        3,
        now - Duration::seconds(1),
    )
    .unwrap_or_else(|_| unreachable!());
    store
        .create(&recovery_job)
        .await
        .unwrap_or_else(|_| unreachable!());
    // Fenced job writes are additionally checked against the database wall
    // clock (`lease_expires_at > CURRENT_TIMESTAMP`), so the crashed worker's
    // virtual lease must stay ahead of real time until the start/complete
    // steps below finish: 10s sits well above any realistic execution time of
    // this test while reclaim below (now + 11s) still observes the lease as
    // expired and stays under the concurrent-claim job's 30s lease, which
    // `reclaim_expired` must leave untouched.
    let first = store
        .claim_next("crashed-worker", now, 10)
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    let fence = ExecutionFence::new(
        "crashed-worker",
        first.lease_token.clone(),
        first.fence_version,
    );
    store
        .start_step(
            tenant,
            first.job.id(),
            ProcessingStepKind::ValidateSource,
            &fence,
            now,
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    store
        .complete_step(
            tenant,
            first.job.id(),
            ProcessingStepKind::ValidateSource,
            None,
            &fence,
            now,
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    let reclaimed_at = now + Duration::seconds(11);
    assert_eq!(store.reclaim_expired(reclaimed_at).await.unwrap_or(0), 1);
    let second = store
        .claim_next("recovery-worker", reclaimed_at, 30)
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    assert_eq!(second.job.current_step(), ProcessingStepKind::DetectType);
    assert!(store
        .heartbeat(
            first.job.id(),
            "crashed-worker",
            &first.lease_token,
            first.fence_version,
            reclaimed_at,
            30,
        )
        .await
        .is_err());
    assert!(store
        .release(
            second.job.id(),
            "recovery-worker",
            &second.lease_token,
            second.fence_version,
            reclaimed_at,
        )
        .await
        .is_ok());

    sqlx::query("DELETE FROM document_processing_jobs WHERE tenant_id = $1 AND document_id = $2")
        .bind(tenant)
        .bind(document)
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    sqlx::query("DELETE FROM documents WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(document)
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    // The shared test database also backs the outbox reliability contracts,
    // whose claim/recovery statements scan `outbox_events` table-wide. Delete
    // this test's events so a later target's worker cannot claim them.
    sqlx::query("DELETE FROM outbox_events WHERE tenant_id = $1")
        .bind(tenant.to_string())
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
}

#[tokio::test]
#[ignore = "requires PostgreSQL and migrations"]
async fn postgres_processing_contract_reclaims_expired_ai_task() {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://postgres:postgres@localhost:5432/business_platform".to_string()
    });
    let pool = PgPool::connect(&url)
        .await
        .unwrap_or_else(|_| unreachable!());
    let (tenant, document, user) = setup(&pool).await;
    let store = PostgresProcessingStore::new(pool.clone());
    let created_at = Utc::now() - Duration::seconds(1);
    let now = Utc::now();
    let job = ProcessingJob::queue(
        tenant,
        document,
        1,
        format!("ai-reclaim-{}", Uuid::now_v7()),
        user,
        3,
        created_at,
    )
    .unwrap_or_else(|_| unreachable!());
    store.create(&job).await.unwrap_or_else(|_| unreachable!());

    sqlx::query(
        "UPDATE document_processing_jobs SET status = 'waiting_for_ai', current_step = 'extract_fields', updated_at = $1 WHERE tenant_id = $2 AND id = $3",
    )
    .bind(now)
    .bind(tenant)
    .bind(job.id())
    .execute(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());

    let task_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO document_ai_tasks (id, tenant_id, job_id, step_kind, status, input_artifact_id, attempt_count, max_attempts, next_attempt_at, lease_owner, lease_token, lease_expires_at, fence_version, created_at, updated_at) VALUES ($1, $2, $3, 'extract_fields', 'running', 'artifact-key', 0, 3, $4, 'crashed-ai-worker', 'stale-token', $5, 1, $6, $6)",
    )
    .bind(task_id)
    .bind(tenant)
    .bind(job.id())
    .bind(now)
    .bind(now - Duration::seconds(1))
    .bind(now)
    .execute(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());

    // A concurrent cancellation holds the job row before touching the AI task.
    // A reaper must skip it, leaving both rows intact until the next pass.
    let mut pending = pool.begin().await.unwrap_or_else(|_| unreachable!());
    sqlx::query(
        "SELECT id FROM document_processing_jobs WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(tenant)
    .bind(job.id())
    .fetch_one(&mut *pending)
    .await
    .unwrap_or_else(|_| unreachable!());
    let skipped = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        store.reclaim_expired_ai_tasks(now),
    )
    .await;
    assert!(matches!(skipped, Ok(Ok(0))));
    pending.rollback().await.unwrap_or_else(|_| unreachable!());

    assert_eq!(
        ProcessingExecutionUnitOfWork::reclaim_expired_ai_tasks(&store, now)
            .await
            .unwrap_or_else(|_| unreachable!()),
        1
    );
    let (status, lease_owner, lease_token, lease_expires_at): (
        String,
        Option<String>,
        Option<String>,
        Option<chrono::DateTime<Utc>>,
    ) = sqlx::query_as(
        "SELECT status, lease_owner, lease_token, lease_expires_at FROM document_ai_tasks WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    assert_eq!(status, "queued");
    assert!(lease_owner.is_none());
    assert!(lease_token.is_none());
    assert!(lease_expires_at.is_none());

    sqlx::query("DELETE FROM document_processing_jobs WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(job.id())
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    sqlx::query("DELETE FROM documents WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(document)
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    sqlx::query("DELETE FROM outbox_events WHERE tenant_id = $1")
        .bind(tenant.to_string())
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
}

#[tokio::test]
#[ignore = "requires PostgreSQL and migrations"]
async fn postgres_processing_revision_one_uow_is_atomic_and_replayable() {
    for (same, decision) in document_processing_contracts::review_cases() {
        check_review(same, decision).await;
    }
}

#[allow(clippy::too_many_lines)]
async fn check_review(same: bool, decision: ReviewDecision) {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://postgres:postgres@localhost:5432/business_platform".to_string()
    });
    let pool = PgPool::connect(&url)
        .await
        .unwrap_or_else(|_| unreachable!());
    let (tenant, document, user) = setup(&pool).await;
    let store = PostgresProcessingStore::new(pool.clone());
    let now = Utc::now() - Duration::seconds(1);
    let job = ProcessingJob::queue(
        tenant,
        document,
        1,
        format!("uow-{}", Uuid::now_v7()),
        user,
        3,
        now,
    )
    .unwrap_or_else(|_| unreachable!());
    store.create(&job).await.unwrap_or_else(|_| unreachable!());
    // Replaying the original request must not duplicate its audit fact.
    let replay = store.create(&job).await.unwrap_or_else(|_| unreachable!());
    assert_eq!(replay.id(), job.id());
    let claimed = store
        .claim_next("uow-business", Utc::now(), 30)
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    let mut claimed = claimed;
    for step in [
        ProcessingStepKind::ValidateSource,
        ProcessingStepKind::DetectType,
    ] {
        let fence = ExecutionFence::new(
            "uow-business",
            claimed.lease_token.clone(),
            claimed.fence_version,
        );
        store
            .start_step(tenant, job.id(), step, &fence, Utc::now())
            .await
            .unwrap_or_else(|_| unreachable!());
        store
            .complete_step(tenant, job.id(), step, None, &fence, Utc::now())
            .await
            .unwrap_or_else(|_| unreachable!());
        store
            .release(
                job.id(),
                "uow-business",
                &claimed.lease_token,
                claimed.fence_version,
                Utc::now(),
            )
            .await
            .unwrap_or_else(|_| unreachable!());
        claimed = store
            .claim_next("uow-business", Utc::now(), 30)
            .await
            .unwrap_or_else(|_| unreachable!())
            .unwrap_or_else(|| unreachable!());
        assert_eq!(claimed.job.current_step(), step.next().unwrap_or(step));
    }

    let fence = ExecutionFence::new(
        "uow-business",
        claimed.lease_token.clone(),
        claimed.fence_version,
    );
    store
        .start_step(
            tenant,
            job.id(),
            ProcessingStepKind::ExtractText,
            &fence,
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    let task = store
        .enqueue_ai_and_wait(
            tenant,
            job.id(),
            TextArtifactReference {
                key: format!(
                    "tenants/{tenant}/processing-jobs/{}/artifacts/text/hash.txt",
                    job.id()
                ),
                content_hash: "hash".to_string(),
                content_revision: 1,
                byte_count: 10,
                line_count: 1,
                character_count: 10,
            },
            &fence,
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    let waiting = store
        .detail(tenant, job.id())
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    assert_eq!(waiting.job.status(), ProcessingJobStatus::WaitingForAi);

    let ai_claim = store
        .claim_next_ai_task("uow-ai", Utc::now(), 30)
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    let ai_fence = ExecutionFence::new(
        "uow-ai",
        ai_claim.lease_token.clone().unwrap_or_default(),
        ai_claim.fence_version,
    );
    let candidate = DeterministicLocalExtractor
        .extract(ExtractionRequest {
            tenant_id: tenant,
            job_id: job.id(),
            profile: document_processing::FieldExtractionProfile::DocumentGenericV1,
            content_revision: 1,
            content_type: "text/plain".to_string(),
            text: "UoW title\nbody".to_string(),
            line_count: 2,
            character_count: 14,
        })
        .await
        .unwrap_or_else(|_| unreachable!());
    let resumed = store
        .complete_ai_and_resume(
            CompleteAiTaskCommand {
                tenant_id: tenant,
                job_id: job.id(),
                task_id: task.id,
                fence: ai_fence,
                candidate: candidate.clone(),
            },
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(
        resumed.current_step(),
        ProcessingStepKind::ValidateCandidate
    );
    assert_eq!(resumed.status(), ProcessingJobStatus::Queued);

    let candidate_claim = store
        .claim_next("uow-business", Utc::now(), 30)
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    let candidate_fence = ExecutionFence::new(
        "uow-business",
        candidate_claim.lease_token.clone(),
        candidate_claim.fence_version,
    );
    store
        .start_step(
            tenant,
            job.id(),
            ProcessingStepKind::ValidateCandidate,
            &candidate_fence,
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    let review_job = store
        .save_candidate_and_wait_for_review(
            tenant,
            job.id(),
            &candidate,
            &candidate_fence,
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(review_job.status(), ProcessingJobStatus::WaitingForReview);
    let review = CandidateReview {
        id: Uuid::now_v7(),
        tenant_id: tenant,
        candidate_id: candidate.id(),
        reviewer_id: if same { user } else { Uuid::now_v7() },
        decision,
        patch: (decision == ReviewDecision::Edited)
            .then(|| serde_json::json!({"title": "Edited title"})),
        comment: None,
        candidate_version: candidate.version(),
        created_at: Utc::now(),
    };
    sqlx::query("DROP TRIGGER IF EXISTS test_processing_review_failure_trigger ON document_extraction_reviews")
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    sqlx::query("CREATE OR REPLACE FUNCTION test_processing_review_failure() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.comment = 'inject-review-failure' THEN RAISE EXCEPTION 'injected review failure'; END IF; RETURN NEW; END; $$")
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    sqlx::query("CREATE TRIGGER test_processing_review_failure_trigger AFTER INSERT ON document_extraction_reviews FOR EACH ROW EXECUTE FUNCTION test_processing_review_failure()")
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    let mut rollback_review = review.clone();
    rollback_review.id = Uuid::now_v7();
    rollback_review.comment = Some("inject-review-failure".to_string());
    let rollback = store
        .finalize_review(
            FinalizeReviewCommand {
                tenant_id: tenant,
                job_id: job.id(),
                idempotency_key: "review-contract-rollback".to_string(),
                request_fingerprint: "b".repeat(64),
                review: rollback_review,
            },
            Utc::now(),
        )
        .await;
    assert!(rollback.is_err());
    let review_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM document_extraction_reviews WHERE tenant_id = $1 AND candidate_id = $2",
    )
    .bind(tenant)
    .bind(candidate.id())
    .fetch_one(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    assert_eq!(review_count, 0);
    let after_rollback = store
        .detail(tenant, job.id())
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    assert_eq!(
        after_rollback.job.status(),
        ProcessingJobStatus::WaitingForReview
    );
    sqlx::query(
        "DROP TRIGGER test_processing_review_failure_trigger ON document_extraction_reviews",
    )
    .execute(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    sqlx::query("DROP FUNCTION test_processing_review_failure()")
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    let finalized = store
        .finalize_review(
            FinalizeReviewCommand {
                tenant_id: tenant,
                job_id: job.id(),
                idempotency_key: "review-contract-1".to_string(),
                request_fingerprint: "a".repeat(64),
                review: review.clone(),
            },
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    assert!(!finalized.replayed);
    assert_eq!(
        finalized.job.status(),
        if decision == ReviewDecision::Rejected {
            ProcessingJobStatus::Rejected
        } else {
            ProcessingJobStatus::Succeeded
        }
    );
    let replayed = store
        .finalize_review(
            FinalizeReviewCommand {
                tenant_id: tenant,
                job_id: job.id(),
                idempotency_key: "review-contract-1".to_string(),
                request_fingerprint: "a".repeat(64),
                review: review.clone(),
            },
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    assert!(replayed.replayed);
    let actors: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT action, actor_type, actor_id::text FROM audit_events
         WHERE tenant_id = $1 AND resource_type = 'processing_job' AND resource_id = $2
           AND action IN ('document_processing.requested', 'document_processing.candidate_waiting_for_review', 'document_processing.review_finalized')
         ORDER BY stream_sequence",
    )
    .bind(tenant)
    .bind(job.id().to_string())
    .fetch_all(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    document_processing_contracts::assert_review_actors(
        &actors,
        user,
        audit::AuditActor::worker(tenant, &candidate_fence.worker_id).actor_id,
        review.reviewer_id,
    );
    verify_processing_chain(&pool, tenant)
        .await
        .unwrap_or_else(|_| unreachable!());
    let conflict = store
        .finalize_review(
            FinalizeReviewCommand {
                tenant_id: tenant,
                job_id: job.id(),
                idempotency_key: "review-contract-1".to_string(),
                request_fingerprint: "c".repeat(64),
                review,
            },
            Utc::now(),
        )
        .await;
    assert!(matches!(
        conflict,
        Err(ProcessingRepositoryError::IdempotencyConflict)
    ));

    let stale = store
        .complete_step(
            tenant,
            job.id(),
            ProcessingStepKind::ValidateCandidate,
            None,
            &fence,
            Utc::now(),
        )
        .await;
    assert!(matches!(
        stale,
        Err(document_processing::ProcessingRepositoryError::LeaseLost)
    ));

    let cancelled_job = ProcessingJob::queue(
        tenant,
        document,
        1,
        format!("cancel-{}", Uuid::now_v7()),
        user,
        3,
        Utc::now(),
    )
    .unwrap_or_else(|_| unreachable!());
    store
        .create(&cancelled_job)
        .await
        .unwrap_or_else(|_| unreachable!());
    let cancelled = store
        .cancel_processing(tenant, cancelled_job.id(), user, Utc::now())
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(cancelled.status(), ProcessingJobStatus::Cancelled);
    let replay_cancel = store
        .cancel_processing(tenant, cancelled_job.id(), user, Utc::now())
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(replay_cancel.status(), ProcessingJobStatus::Cancelled);

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM document_processing_audit_events WHERE tenant_id = $1 AND job_id = $2",
    )
    .bind(tenant)
    .bind(job.id())
    .fetch_one(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    assert!(audit_count >= 8);
    let outbox_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM outbox_events WHERE tenant_id = $1 AND aggregate_id = $2",
    )
    .bind(tenant.to_string())
    .bind(job.id().to_string())
    .fetch_one(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    assert!(outbox_count >= 8);

    sqlx::query("DELETE FROM document_processing_jobs WHERE tenant_id = $1 AND document_id = $2")
        .bind(tenant)
        .bind(document)
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    sqlx::query("DELETE FROM documents WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(document)
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    sqlx::query("DELETE FROM outbox_events WHERE tenant_id = $1")
        .bind(tenant.to_string())
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
}

#[derive(Clone, Copy)]
enum CancelBoundary {
    CompleteStep,
    RetryStep,
    CancelledDisposition,
    Release,
    LegacyRelease,
    Reclaim,
    LegacyReclaim,
}

async fn finish_cancellation(
    store: &PostgresProcessingStore,
    job: &ProcessingJob,
    fence: &ExecutionFence,
    boundary: CancelBoundary,
) -> Result<(), ProcessingRepositoryError> {
    let tenant = job.tenant_id();
    let job_id = job.id();
    let now = Utc::now();
    match boundary {
        CancelBoundary::CompleteStep => {
            store
                .complete_step(
                    tenant,
                    job_id,
                    ProcessingStepKind::ValidateSource,
                    None,
                    fence,
                    now,
                )
                .await?;
        }
        CancelBoundary::RetryStep | CancelBoundary::CancelledDisposition => {
            let disposition = match boundary {
                CancelBoundary::RetryStep => ProcessingFailureDisposition::Retry {
                    backoff: Duration::seconds(1),
                },
                _ => ProcessingFailureDisposition::Cancelled,
            };
            store
                .retry_or_fail_step(
                    tenant,
                    job_id,
                    ProcessingStepKind::ValidateSource,
                    ClassifiedProcessingFailure {
                        disposition,
                        code: "test_cancel".to_owned(),
                        message: None,
                    },
                    fence,
                    now,
                )
                .await?;
        }
        CancelBoundary::Release => store.release_job(tenant, job_id, fence, now).await?,
        CancelBoundary::LegacyRelease => {
            ProcessingJobClaimPort::release(
                store,
                job_id,
                &fence.worker_id,
                &fence.lease_token,
                fence.fence_version,
                now,
            )
            .await?;
        }
        CancelBoundary::LegacyReclaim => {
            ProcessingJobClaimPort::reclaim_expired(store, now + Duration::seconds(120)).await?;
        }
        CancelBoundary::Reclaim => {
            store
                .reclaim_expired_jobs(now + Duration::seconds(120))
                .await?;
        }
    }
    Ok(())
}

async fn cancellation_evidence(
    pool: &PgPool,
    job: &ProcessingJob,
) -> Result<(i64, i64, i64, i64), sqlx::Error> {
    let (requested, recorded): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE action = 'processing_cancel_requested'),
                COUNT(*) FILTER (WHERE action = 'processing_cancelled')
         FROM document_processing_audit_events WHERE tenant_id = $1 AND job_id = $2",
    )
    .bind(job.tenant_id())
    .bind(job.id())
    .fetch_one(pool)
    .await?;
    let (cancelled, retried): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE event_type = 'document.processing.cancelled.v1'),
                COUNT(*) FILTER (WHERE event_type = 'document.processing.retry-scheduled.v1')
         FROM outbox_events WHERE tenant_id = $1 AND aggregate_id = $2",
    )
    .bind(job.tenant_id().to_string())
    .bind(job.id().to_string())
    .fetch_one(pool)
    .await?;
    Ok((requested, recorded, cancelled, retried))
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
struct CancellationAudit {
    action: String,
    result: String,
    actor_type: String,
    actor_id: String,
}

impl CancellationAudit {
    fn requested_by(requester: Uuid) -> Self {
        Self {
            action: "document_processing.processing_cancel_requested".to_owned(),
            result: "succeeded".to_owned(),
            actor_type: "user".to_owned(),
            actor_id: requester.to_string(),
        }
    }

    fn cancelled_by_user(requester: Uuid) -> Self {
        Self {
            action: "document_processing.processing_cancelled".to_owned(),
            result: "cancelled".to_owned(),
            actor_type: "user".to_owned(),
            actor_id: requester.to_string(),
        }
    }

    fn cancelled_by_system() -> Self {
        Self {
            action: "document_processing.processing_cancelled".to_owned(),
            result: "cancelled".to_owned(),
            actor_type: "system".to_owned(),
            actor_id: "875b8ca9-1aea-488f-81fa-af7364f7e86f".to_owned(),
        }
    }
}

async fn audit_cancellation_result(
    pool: &PgPool,
    job: &ProcessingJob,
) -> Result<Vec<CancellationAudit>, sqlx::Error> {
    sqlx::query_as(
        "SELECT action, result, actor_type, actor_id::text AS actor_id FROM audit_events
         WHERE tenant_id = $1 AND resource_type = 'processing_job' AND resource_id = $2
           AND action IN ('document_processing.processing_cancel_requested',
                          'document_processing.processing_cancelled')
         ORDER BY stream_sequence",
    )
    .bind(job.tenant_id())
    .bind(job.id().to_string())
    .fetch_all(pool)
    .await
}

async fn start_cancellable_job(
    store: &PostgresProcessingStore,
    tenant: Uuid,
    document: Uuid,
    user: Uuid,
) -> Result<(ProcessingJob, ExecutionFence), Box<dyn std::error::Error>> {
    let now = Utc::now();
    let job = ProcessingJob::queue(
        tenant,
        document,
        1,
        format!("cancel-fact-{}", Uuid::now_v7()),
        user,
        3,
        now - Duration::days(1),
    )?;
    store.create(&job).await?;
    let claimed = store
        .claim_next("cancel-fact-worker", now, 60)
        .await?
        .ok_or_else(|| std::io::Error::other("fixture must be claimable"))?;
    assert_eq!(claimed.job.id(), job.id());
    let fence = ExecutionFence::new(
        "cancel-fact-worker",
        claimed.lease_token,
        claimed.fence_version,
    );
    store
        .start_step(
            tenant,
            job.id(),
            ProcessingStepKind::ValidateSource,
            &fence,
            now,
        )
        .await?;
    Ok((job, fence))
}

async fn request_cancellation(
    pool: &PgPool,
    store: &PostgresProcessingStore,
    job: &ProcessingJob,
    fence: &ExecutionFence,
    user: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    for _ in 0..2 {
        let pending = store
            .cancel_processing(job.tenant_id(), job.id(), user, Utc::now())
            .await?;
        assert_eq!(pending.status(), ProcessingJobStatus::Running);
        assert!(pending.cancel_requested_at().is_some());
    }
    assert_eq!(cancellation_evidence(pool, job).await?, (1, 0, 0, 0));
    assert_eq!(
        audit_cancellation_result(pool, job).await?,
        [CancellationAudit::requested_by(user)],
    );
    let stale = ExecutionFence::new(&fence.worker_id, "stale-token", fence.fence_version);
    assert!(matches!(
        finish_cancellation(store, job, &stale, CancelBoundary::CompleteStep).await,
        Err(ProcessingRepositoryError::LeaseLost)
    ));
    assert_eq!(cancellation_evidence(pool, job).await?, (1, 0, 0, 0));
    Ok(())
}

#[tokio::test]
#[ignore = "requires a migrated PostgreSQL integration database"]
async fn cancellation_records_one_fact_at_each_running_boundary(
) -> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
    let (tenant, document, user) = setup(&pool).await;
    let store = PostgresProcessingStore::new(pool.clone());
    let requester = Uuid::now_v7();
    for boundary in [
        CancelBoundary::CompleteStep,
        CancelBoundary::RetryStep,
        CancelBoundary::CancelledDisposition,
        CancelBoundary::Release,
        CancelBoundary::LegacyRelease,
        CancelBoundary::Reclaim,
        CancelBoundary::LegacyReclaim,
    ] {
        let (job, fence) = start_cancellable_job(&store, tenant, document, user).await?;
        request_cancellation(&pool, &store, &job, &fence, requester).await?;
        finish_cancellation(&store, &job, &fence, boundary).await?;
        let terminal = store
            .cancel_processing(tenant, job.id(), user, Utc::now())
            .await?;
        assert_eq!(terminal.status(), ProcessingJobStatus::Cancelled);
        assert!(matches!(
            finish_cancellation(&store, &job, &fence, CancelBoundary::CompleteStep).await,
            Err(ProcessingRepositoryError::LeaseLost)
        ));
        assert_eq!(cancellation_evidence(&pool, &job).await?, (1, 1, 1, 0));
        assert_eq!(
            audit_cancellation_result(&pool, &job).await?,
            [
                CancellationAudit::requested_by(requester),
                CancellationAudit::cancelled_by_system(),
            ],
        );
    }
    verify_processing_chain(&pool, tenant).await?;
    clean_cancellation_fixture(&pool, tenant, document).await?;
    Ok(())
}

async fn verify_processing_chain(pool: &PgPool, tenant_id: Uuid) -> Result<(), audit::AuditError> {
    let chain = PostgresAuditStore::new(pool.clone())
        .verify_chain(AuditChainScope {
            tenant_id,
            from: None,
            to: None,
        })
        .await?;
    assert!(
        chain.valid,
        "processing audit hash chain failed verification"
    );
    assert_eq!(chain.legacy_count, 0);
    assert!(chain.verified_count > 0);
    assert_eq!(chain.checked, chain.verified_count);
    Ok(())
}

async fn clean_cancellation_fixture(
    pool: &PgPool,
    tenant: Uuid,
    document: Uuid,
) -> Result<(), sqlx::Error> {
    // Clean only this fixture tenant's job, document and outbox rows.
    sqlx::query("DELETE FROM document_processing_jobs WHERE tenant_id = $1")
        .bind(tenant)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM documents WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(document)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM outbox_events WHERE tenant_id = $1")
        .bind(tenant.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

async fn start_cancellable_ai_task(
    store: &PostgresProcessingStore,
    tenant: Uuid,
    document: Uuid,
    user: Uuid,
) -> Result<(ProcessingJob, Uuid, ExecutionFence), Box<dyn std::error::Error>> {
    let (job, business_fence) = start_cancellable_job(store, tenant, document, user).await?;
    store
        .complete_step(
            tenant,
            job.id(),
            ProcessingStepKind::ValidateSource,
            None,
            &business_fence,
            Utc::now(),
        )
        .await?;
    store
        .start_step(
            tenant,
            job.id(),
            ProcessingStepKind::DetectType,
            &business_fence,
            Utc::now(),
        )
        .await?;
    store
        .complete_step(
            tenant,
            job.id(),
            ProcessingStepKind::DetectType,
            None,
            &business_fence,
            Utc::now(),
        )
        .await?;
    store
        .start_step(
            tenant,
            job.id(),
            ProcessingStepKind::ExtractText,
            &business_fence,
            Utc::now(),
        )
        .await?;
    let task = store
        .enqueue_ai_and_wait(
            tenant,
            job.id(),
            TextArtifactReference {
                key: format!(
                    "tenants/{tenant}/processing-jobs/{}/artifacts/text/hash.txt",
                    job.id()
                ),
                content_hash: "hash".to_owned(),
                content_revision: 1,
                byte_count: 10,
                line_count: 1,
                character_count: 10,
            },
            &business_fence,
            Utc::now(),
        )
        .await?;
    let claimed = store
        .claim_next_ai_task("cancel-fact-ai-worker", Utc::now(), 60)
        .await?
        .ok_or_else(|| std::io::Error::other("AI task fixture must be claimable"))?;
    assert_eq!(claimed.id, task.id);
    let fence = ExecutionFence::new(
        "cancel-fact-ai-worker",
        claimed
            .lease_token
            .ok_or_else(|| std::io::Error::other("AI lease must have a token"))?,
        claimed.fence_version,
    );
    Ok((job, task.id, fence))
}

#[tokio::test]
#[ignore = "requires a dedicated migrated PostgreSQL database for transactional fault injection"]
async fn cancellation_rolls_back_audit_task_and_outbox_together(
) -> Result<(), Box<dyn std::error::Error>> {
    // This case installs a fault trigger. Never use the application database.
    let options: sqlx::postgres::PgConnectOptions =
        std::env::var("BP_PROCESSING_TEST_DATABASE_URL")?.parse()?;
    if options.get_host() != "127.0.0.1" || options.get_database() != Some("bp_fault_disposable") {
        return Err("expected a disposable loopback fault-injection database".into());
    }
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_with(options)
        .await?;
    let (database, empty): (String, bool) = sqlx::query_as(
        "SELECT current_database()::text, NOT EXISTS (SELECT 1 FROM document_processing_jobs)",
    )
    .fetch_one(&pool)
    .await?;
    if database != "bp_fault_disposable" || !empty {
        return Err("fault-injection database must be empty and isolated".into());
    }
    let (tenant, document, user) = setup(&pool).await;
    let store = PostgresProcessingStore::new(pool.clone());
    let (job, task_id, fence) = start_cancellable_ai_task(&store, tenant, document, user).await?;
    // Reject only the synthetic requester. This trigger fires at the final audit append.
    let requester = Uuid::from_u128(0xa8b69e3f_ae1f_434b_84a8_4ef8162ae2da);
    sqlx::query(
        "CREATE FUNCTION test_cancel_audit_failure() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN RAISE EXCEPTION 'injected cancellation audit failure'; END; $$",
    )
    .execute(&pool)
    .await?;
    sqlx::query("CREATE TRIGGER test_cancel_audit_failure_trigger BEFORE INSERT ON audit_events
        FOR EACH ROW WHEN (NEW.action = 'document_processing.processing_cancelled' AND NEW.actor_id = 'a8b69e3f-ae1f-434b-84a8-4ef8162ae2da')
        EXECUTE FUNCTION test_cancel_audit_failure()").execute(&pool).await?;
    let result = store
        .cancel_processing(tenant, job.id(), requester, Utc::now())
        .await;
    sqlx::query("DROP TRIGGER test_cancel_audit_failure_trigger ON audit_events")
        .execute(&pool)
        .await?;
    sqlx::query("DROP FUNCTION test_cancel_audit_failure()")
        .execute(&pool)
        .await?;
    assert!(result.is_err());
    assert_eq!(cancellation_evidence(&pool, &job).await?, (0, 0, 0, 0));
    assert!(audit_cancellation_result(&pool, &job).await?.is_empty());
    // The original lease is still usable, including the parent job check.
    store
        .heartbeat_ai_task(tenant, task_id, &fence, Utc::now(), 60)
        .await?;
    let cancelled = store
        .cancel_processing(tenant, job.id(), requester, Utc::now())
        .await?;
    assert_eq!(cancelled.status(), ProcessingJobStatus::Cancelled);
    assert_eq!(cancellation_evidence(&pool, &job).await?, (1, 1, 1, 0));
    verify_processing_chain(&pool, tenant).await?;
    clean_cancellation_fixture(&pool, tenant, document).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated migrated PostgreSQL database and independent worker connections"]
async fn concurrent_cancellation_and_ai_settlement_are_serializable(
) -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL")?;
    let pool = PgPool::connect(&url).await?;
    let (tenant, document, user) = setup(&pool).await;
    let api = PostgresProcessingStore::new(pool.clone());
    let worker = PostgresProcessingStore::new(PgPool::connect(&url).await?);
    for _ in 0..4 {
        let (job, task_id, fence) = start_cancellable_ai_task(&api, tenant, document, user).await?;
        let candidate = DeterministicLocalExtractor
            .extract(ExtractionRequest {
                tenant_id: tenant,
                job_id: job.id(),
                profile: document_processing::FieldExtractionProfile::DocumentGenericV1,
                content_revision: 1,
                content_type: "text/plain".to_string(),
                text: "UoW title\nbody".to_string(),
                line_count: 2,
                character_count: 14,
            })
            .await
            .map_err(|_| std::io::Error::other("candidate fixture"))?;
        let command = CompleteAiTaskCommand {
            tenant_id: tenant,
            job_id: job.id(),
            task_id,
            fence,
            candidate,
        };
        let (cancel, complete) = tokio::join!(
            api.cancel_processing(tenant, job.id(), user, Utc::now()),
            worker.complete_ai_and_resume(command, Utc::now()),
        );
        assert_eq!(cancel?.status(), ProcessingJobStatus::Cancelled);
        let candidates: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM document_extraction_candidates WHERE tenant_id = $1 AND job_id = $2")
            .bind(tenant).bind(job.id()).fetch_one(&pool).await?;
        match complete {
            Ok(resumed) => {
                assert_eq!(
                    resumed.current_step(),
                    ProcessingStepKind::ValidateCandidate
                );
                assert_eq!(candidates, 1);
            }
            Err(ProcessingRepositoryError::LeaseLost) => assert_eq!(candidates, 0),
            Err(error) => return Err(error.into()),
        }
        assert_eq!(cancellation_evidence(&pool, &job).await?, (1, 1, 1, 0));
    }
    verify_processing_chain(&pool, tenant).await?;
    clean_cancellation_fixture(&pool, tenant, document).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a migrated PostgreSQL integration database"]
async fn cancellation_records_one_fact_at_each_ai_boundary(
) -> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
    let (tenant, document, user) = setup(&pool).await;
    let store = PostgresProcessingStore::new(pool.clone());
    let requester = Uuid::now_v7();
    for requested in [true, false] {
        let (job, task_id, fence) =
            start_cancellable_ai_task(&store, tenant, document, user).await?;
        let failure = ClassifiedProcessingFailure {
            disposition: ProcessingFailureDisposition::Cancelled,
            code: "test_cancel".to_owned(),
            message: None,
        };
        if requested {
            let cancelled = store
                .cancel_processing(tenant, job.id(), requester, Utc::now())
                .await?;
            assert_eq!(cancelled.status(), ProcessingJobStatus::Cancelled);
        } else {
            let task = store
                .fail_ai_task(
                    tenant,
                    job.id(),
                    task_id,
                    failure.clone(),
                    &fence,
                    Utc::now(),
                )
                .await?;
            assert_eq!(task.status, "cancelled");
            assert!(
                task.lease_owner.is_none()
                    && task.lease_token.is_none()
                    && task.lease_expires_at.is_none()
            );
        }
        assert!(matches!(
            store
                .fail_ai_task(tenant, job.id(), task_id, failure, &fence, Utc::now())
                .await,
            Err(ProcessingRepositoryError::LeaseLost)
        ));
        let replay = store
            .cancel_processing(tenant, job.id(), user, Utc::now())
            .await?;
        assert_eq!(replay.status(), ProcessingJobStatus::Cancelled);
        assert_eq!(
            cancellation_evidence(&pool, &job).await?,
            (i64::from(requested), 1, 1, 0)
        );
        let audit = audit_cancellation_result(&pool, &job).await?;
        if requested {
            assert_eq!(
                audit,
                [
                    CancellationAudit::requested_by(requester),
                    CancellationAudit::cancelled_by_user(requester),
                ],
            );
        } else {
            assert_eq!(audit, [CancellationAudit::cancelled_by_system()]);
        }
    }
    verify_processing_chain(&pool, tenant).await?;
    clean_cancellation_fixture(&pool, tenant, document).await?;
    Ok(())
}
