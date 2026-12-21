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
use document_processing_sqlite::{run_migrations, SqliteProcessingStore};
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::Executor;
use uuid::Uuid;

async fn setup() -> (sqlx::SqlitePool, Uuid, Uuid, Uuid) {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap_or_else(|_| unreachable!());
    pool.execute("PRAGMA foreign_keys = ON")
        .await
        .unwrap_or_else(|_| unreachable!());
    pool.execute("CREATE TABLE documents (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, original_filename TEXT NOT NULL, content_type TEXT NOT NULL, object_key TEXT NOT NULL, status TEXT NOT NULL, version INTEGER NOT NULL, content_revision INTEGER NOT NULL, created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)")
        .await
        .unwrap_or_else(|_| unreachable!());
    pool.execute("CREATE TABLE outbox_events (event_id TEXT PRIMARY KEY, event_type TEXT NOT NULL, tenant_id TEXT NOT NULL, aggregate_id TEXT NOT NULL, aggregate_type TEXT NOT NULL, payload TEXT NOT NULL, schema_version TEXT NOT NULL, occurred_at TEXT NOT NULL, published INTEGER NOT NULL DEFAULT 0)")
        .await
        .unwrap_or_else(|_| unreachable!());
    run_migrations(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    let tenant = Uuid::now_v7();
    let document = Uuid::now_v7();
    let user = Uuid::now_v7();
    let now = Utc::now().to_rfc3339();
    sqlx::query("INSERT INTO documents (id, tenant_id, original_filename, content_type, object_key, status, version, content_revision, created_by, created_at, updated_at) VALUES (?1, ?2, 'source.txt', 'text/plain', 'tenants/source', 'active', 1, 1, ?3, ?4, ?4)")
        .bind(document.to_string())
        .bind(tenant.to_string())
        .bind(user.to_string())
        .bind(now)
        .execute(&pool)
        .await
        .unwrap_or_else(|_| unreachable!());
    (pool, tenant, document, user)
}

#[tokio::test]
async fn revision_one_uow_commits_fixed_pipeline_and_review_atomically() {
    for (same, decision) in document_processing_contracts::review_cases() {
        check_review(same, decision).await;
    }
}

#[allow(clippy::too_many_lines)]
async fn check_review(same: bool, decision: ReviewDecision) {
    let (pool, tenant, document, user) = setup().await;
    let store = SqliteProcessingStore::new(pool.clone());
    let job = ProcessingJob::queue(
        tenant,
        document,
        1,
        format!("revision-{}", Uuid::now_v7()),
        user,
        3,
        Utc::now(),
    )
    .unwrap_or_else(|_| unreachable!())
    .with_correlation_id(Some("req-revision1-0001".to_string()));
    store.create(&job).await.unwrap_or_else(|_| unreachable!());
    // Replaying the original request must not duplicate its audit fact.
    let replay = store.create(&job).await.unwrap_or_else(|_| unreachable!());
    assert_eq!(replay.id(), job.id());
    let claimed = ProcessingJobClaimPort::claim_next(&store, "business-test", Utc::now(), 60)
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    assert_eq!(
        claimed.job.correlation_id(),
        Some("req-revision1-0001"),
        "correlation id must round-trip through the jobs table"
    );
    let fence = ExecutionFence::new(
        "business-test",
        claimed.lease_token.clone(),
        claimed.fence_version,
    );
    for step in [
        ProcessingStepKind::ValidateSource,
        ProcessingStepKind::DetectType,
    ] {
        store
            .start_step(tenant, job.id(), step, &fence, Utc::now())
            .await
            .unwrap_or_else(|_| unreachable!());
        store
            .complete_step(tenant, job.id(), step, None, &fence, Utc::now())
            .await
            .unwrap_or_else(|_| unreachable!());
    }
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
    let claimed_task = store
        .claim_next_ai_task("ai-test", Utc::now(), 60)
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    assert_eq!(
        claimed_task.correlation_id.as_deref(),
        Some("req-revision1-0001"),
        "AI task must inherit the job correlation id through the ai_tasks table"
    );
    assert!(
        claimed_task.created_at <= Utc::now(),
        "AI task created_at must be persisted for queue-wait measurement"
    );
    let audit_trace: Option<String> = sqlx::query_scalar(
        "SELECT trace_id FROM audit_events WHERE tenant_id = ?1 ORDER BY stream_sequence DESC LIMIT 1",
    )
    .bind(tenant.to_string())
    .fetch_one(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    assert_eq!(
        audit_trace.as_deref(),
        Some("req-revision1-0001"),
        "audit rows must carry the job correlation id as trace context"
    );
    let candidate = DeterministicLocalExtractor
        .extract(ExtractionRequest {
            tenant_id: tenant,
            job_id: job.id(),
            profile: document_processing::FieldExtractionProfile::DocumentGenericV1,
            content_revision: 1,
            content_type: "text/plain".to_string(),
            text: "Title\nbody".to_string(),
            line_count: 2,
            character_count: 10,
        })
        .await
        .unwrap_or_else(|_| unreachable!());
    store
        .complete_ai_and_resume(
            CompleteAiTaskCommand {
                tenant_id: tenant,
                job_id: job.id(),
                task_id: task.id,
                fence: ExecutionFence::new(
                    "ai-test",
                    claimed_task.lease_token.clone().unwrap_or_default(),
                    claimed_task.fence_version,
                ),
                candidate: candidate.clone(),
            },
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    let claimed_job = ProcessingJobClaimPort::claim_next(&store, "business-test-2", Utc::now(), 60)
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!());
    let validation_fence = ExecutionFence::new(
        "business-test-2",
        claimed_job.lease_token,
        claimed_job.fence_version,
    );
    store
        .start_step(
            tenant,
            job.id(),
            ProcessingStepKind::ValidateCandidate,
            &validation_fence,
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    store
        .save_candidate_and_wait_for_review(
            tenant,
            job.id(),
            &candidate,
            &validation_fence,
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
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
    pool.execute("DROP TRIGGER IF EXISTS test_processing_review_failure_trigger")
        .await
        .unwrap_or_else(|_| unreachable!());
    pool.execute("CREATE TRIGGER test_processing_review_failure_trigger AFTER INSERT ON document_extraction_reviews WHEN NEW.comment = 'inject-review-failure' BEGIN SELECT RAISE(ABORT, 'injected review failure'); END")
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
                idempotency_key: "review-sqlite-rollback".to_string(),
                request_fingerprint: "b".repeat(64),
                review: rollback_review,
            },
            Utc::now(),
        )
        .await;
    assert!(rollback.is_err());
    let review_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM document_extraction_reviews WHERE tenant_id = ?1 AND candidate_id = ?2",
    )
    .bind(tenant.to_string())
    .bind(candidate.id().to_string())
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
        document_processing::ProcessingJobStatus::WaitingForReview
    );
    pool.execute("DROP TRIGGER test_processing_review_failure_trigger")
        .await
        .unwrap_or_else(|_| unreachable!());
    let (first, second) = tokio::join!(
        store.finalize_review(
            FinalizeReviewCommand {
                tenant_id: tenant,
                job_id: job.id(),
                idempotency_key: "review-sqlite-1".to_string(),
                request_fingerprint: "a".repeat(64),
                review: review.clone(),
            },
            Utc::now(),
        ),
        store.finalize_review(
            FinalizeReviewCommand {
                tenant_id: tenant,
                job_id: job.id(),
                idempotency_key: "review-sqlite-1".to_string(),
                request_fingerprint: "a".repeat(64),
                review: review.clone(),
            },
            Utc::now(),
        )
    );
    let first = first.unwrap_or_else(|_| unreachable!());
    let second = second.unwrap_or_else(|_| unreachable!());
    assert_ne!(first.replayed, second.replayed);
    let created = if first.replayed { second } else { first };
    assert_eq!(
        created.job.status(),
        if decision == ReviewDecision::Rejected {
            ProcessingJobStatus::Rejected
        } else {
            ProcessingJobStatus::Succeeded
        }
    );
    let review_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM document_extraction_reviews WHERE tenant_id = ?1 AND candidate_id = ?2",
    )
    .bind(tenant.to_string())
    .bind(candidate.id().to_string())
    .fetch_one(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM document_processing_audit_events WHERE tenant_id = ?1 AND job_id = ?2 AND action = 'review_finalized'",
    )
    .bind(tenant.to_string())
    .bind(job.id().to_string())
    .fetch_one(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    let outbox_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM outbox_events WHERE tenant_id = ?1 AND aggregate_id = ?2 AND event_type IN ('document.processing.succeeded.v1', 'document.processing.failed.v1')",
    )
    .bind(tenant.to_string())
    .bind(job.id().to_string())
    .fetch_one(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    assert_eq!(review_count, 1);
    assert_eq!(audit_count, 1);
    assert_eq!(outbox_count, 1);
    let actors: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT action, actor_type, actor_id FROM audit_events
         WHERE tenant_id = ?1 AND resource_type = 'processing_job' AND resource_id = ?2
           AND action IN ('document_processing.requested', 'document_processing.candidate_waiting_for_review', 'document_processing.review_finalized')
         ORDER BY stream_sequence",
    )
    .bind(tenant.to_string())
    .bind(job.id().to_string())
    .fetch_all(&pool)
    .await
    .unwrap_or_else(|_| unreachable!());
    document_processing_contracts::assert_review_actors(
        &actors,
        user,
        audit::AuditActor::worker(tenant, &validation_fence.worker_id).actor_id,
        review.reviewer_id,
    );
    let conflict = store
        .finalize_review(
            FinalizeReviewCommand {
                tenant_id: tenant,
                job_id: job.id(),
                idempotency_key: "review-sqlite-1".to_string(),
                request_fingerprint: "c".repeat(64),
                review,
            },
            Utc::now(),
        )
        .await;
    assert!(matches!(
        conflict,
        Err(document_processing::ProcessingRepositoryError::IdempotencyConflict)
    ));

    let cancel_job = ProcessingJob::queue(
        tenant,
        document,
        1,
        format!("cancel-running-{}", Uuid::now_v7()),
        user,
        3,
        Utc::now(),
    )
    .unwrap_or_else(|_| unreachable!());
    store
        .create(&cancel_job)
        .await
        .unwrap_or_else(|_| unreachable!());
    let cancel_claim =
        ProcessingJobClaimPort::claim_next(&store, "cancel-business", Utc::now(), 60)
            .await
            .unwrap_or_else(|_| unreachable!())
            .unwrap_or_else(|| unreachable!());
    let cancel_requested = store
        .cancel_processing(tenant, cancel_job.id(), user, Utc::now())
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(
        cancel_requested.status(),
        document_processing::ProcessingJobStatus::Running
    );
    assert!(cancel_requested.cancel_requested_at().is_some());
    let cancelled = store
        .complete_step(
            tenant,
            cancel_job.id(),
            ProcessingStepKind::ValidateSource,
            None,
            &ExecutionFence::new(
                "cancel-business",
                cancel_claim.lease_token,
                cancel_claim.fence_version,
            ),
            Utc::now(),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(
        cancelled.status(),
        document_processing::ProcessingJobStatus::Cancelled
    );
    let cancel_replay = store
        .cancel_processing(tenant, cancel_job.id(), user, Utc::now())
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(
        cancel_replay.status(),
        document_processing::ProcessingJobStatus::Cancelled
    );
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
    store: &SqliteProcessingStore,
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
    pool: &sqlx::SqlitePool,
    job: &ProcessingJob,
) -> Result<(i64, i64, i64, i64), sqlx::Error> {
    let (requested, recorded): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE action = 'processing_cancel_requested'),
                COUNT(*) FILTER (WHERE action = 'processing_cancelled')
         FROM document_processing_audit_events WHERE tenant_id = $1 AND job_id = $2",
    )
    .bind(job.tenant_id().to_string())
    .bind(job.id().to_string())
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
    pool: &sqlx::SqlitePool,
    job: &ProcessingJob,
) -> Result<Vec<CancellationAudit>, sqlx::Error> {
    sqlx::query_as(
        "SELECT action, result, actor_type, actor_id FROM audit_events
         WHERE tenant_id = $1 AND resource_type = 'processing_job' AND resource_id = $2
           AND action IN ('document_processing.processing_cancel_requested',
                          'document_processing.processing_cancelled')
         ORDER BY stream_sequence",
    )
    .bind(job.tenant_id().to_string())
    .bind(job.id().to_string())
    .fetch_all(pool)
    .await
}

async fn start_cancellable_job(
    store: &SqliteProcessingStore,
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
    pool: &sqlx::SqlitePool,
    store: &SqliteProcessingStore,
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
async fn cancellation_records_one_fact_at_each_running_boundary(
) -> Result<(), Box<dyn std::error::Error>> {
    let (pool, tenant, document, user) = setup().await;
    let store = SqliteProcessingStore::new(pool.clone());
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

    Ok(())
}

async fn start_cancellable_ai_task(
    store: &SqliteProcessingStore,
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
async fn cancellation_records_one_fact_at_each_ai_boundary(
) -> Result<(), Box<dyn std::error::Error>> {
    let (pool, tenant, document, user) = setup().await;
    let store = SqliteProcessingStore::new(pool.clone());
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
    Ok(())
}

#[tokio::test]
async fn cancellation_fact_failure_rolls_back_and_allows_same_fence_retry(
) -> Result<(), Box<dyn std::error::Error>> {
    let (pool, tenant, document, user) = setup().await;
    let store = SqliteProcessingStore::new(pool.clone());
    let (job, fence) = start_cancellable_job(&store, tenant, document, user).await?;
    let pending = store
        .cancel_processing(tenant, job.id(), user, Utc::now())
        .await?;
    pool.execute(
        "CREATE TRIGGER reject_cancel_fact BEFORE INSERT ON audit_events
         WHEN NEW.action = 'document_processing.processing_cancelled'
         BEGIN SELECT RAISE(ABORT, 'fixture cancellation audit failure'); END",
    )
    .await?;
    assert!(
        finish_cancellation(&store, &job, &fence, CancelBoundary::Release)
            .await
            .is_err()
    );
    let unchanged = store
        .load(tenant, job.id())
        .await?
        .ok_or_else(|| std::io::Error::other("pending cancellation must survive rollback"))?;
    assert_eq!(unchanged.status(), ProcessingJobStatus::Running);
    assert_eq!(unchanged.aggregate_version(), pending.aggregate_version());
    assert_eq!(
        unchanged.cancel_requested_at(),
        pending.cancel_requested_at()
    );
    assert_eq!(cancellation_evidence(&pool, &job).await?, (1, 0, 0, 0));
    assert_eq!(
        audit_cancellation_result(&pool, &job).await?,
        [CancellationAudit::requested_by(user)],
    );
    pool.execute("DROP TRIGGER reject_cancel_fact").await?;
    finish_cancellation(&store, &job, &fence, CancelBoundary::Release).await?;
    assert_eq!(cancellation_evidence(&pool, &job).await?, (1, 1, 1, 0));
    Ok(())
}
