use super::{metrics_lock, FakeDocumentRepository, FakeStorage};
use crate::{process_task, AiWorkerConfig, AiWorkerServices, ModelBackedExtractor, StorageSource};
use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use document_processing::ports::{
    AiTask, ExecutionFence, ProcessingExecutionUnitOfWork, ProcessingJobQuery,
    TextArtifactReference,
};
use document_processing::{ProcessingJob, ProcessingJobStatus, ProcessingStepKind};
use document_processing_sqlite::{run_migrations, SqliteProcessingStore};
use jarvis_model_provider::{
    Api, AssistantMessage, Completion, CompletionMetadata, CompletionRequest, FailurePhase,
    ModelProvider, ProviderCapabilities, ProviderError, ProviderErrorKind, ProviderId,
    ProviderStream, RequestOptions, StopReason,
};
use sqlx::{sqlite::SqlitePoolOptions, SqlitePool};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::Notify;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FirstReceipt {
    Queryable,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
struct ProviderCall {
    request: CompletionRequest,
    headers: Vec<(String, String)>,
    abort_sent: bool,
}

struct AcceptedProvider {
    id: ProviderId,
    receipt: FirstReceipt,
    calls: Mutex<Vec<ProviderCall>>,
    accepted: Notify,
    released: Notify,
}

impl AcceptedProvider {
    fn reply(title: &str) -> Completion {
        Completion {
            message: AssistantMessage::text(serde_json::json!({ "title": title }).to_string()),
            usage: None,
            continuation: None,
            stop_reason: StopReason::Stop,
            metadata: CompletionMetadata::default(),
        }
    }

    fn accepted_calls(&self) -> Vec<ProviderCall> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    // Fixture-side observation of whether the first accepted operation has a
    // usable result. This is not a lookup operation exposed to the worker.
    fn first_result_available(&self) -> bool {
        !self.accepted_calls().is_empty() && self.receipt == FirstReceipt::Queryable
    }
}

#[async_trait]
impl ModelProvider for AcceptedProvider {
    fn provider_id(&self) -> &ProviderId {
        &self.id
    }
    fn api(&self) -> &Api {
        &Api::OpenAiCompletions
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn stream_with(
        &self,
        _request: CompletionRequest,
        _options: RequestOptions,
    ) -> Result<ProviderStream, ProviderError> {
        Err(ProviderError::new(
            ProviderErrorKind::Unsupported,
            FailurePhase::BeforeDispatch,
            "fixture has no streaming endpoint",
        ))
    }

    async fn complete_with(
        &self,
        request: CompletionRequest,
        options: RequestOptions,
    ) -> Result<Completion, ProviderError> {
        let first = {
            let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
            calls.push(ProviderCall {
                request,
                headers: options.headers,
                abort_sent: options.abort.is_some(),
            });
            calls.len() == 1
        };
        if first {
            self.accepted.notify_one();
            self.released.notified().await;
            match self.receipt {
                FirstReceipt::Queryable => Ok(Self::reply("first accepted result")),
                FirstReceipt::Unknown => Err(ProviderError::new(
                    ProviderErrorKind::Timeout,
                    FailurePhase::AfterDispatch,
                    "fixture accepted but outcome unknown",
                )),
            }
        } else {
            Ok(Self::reply("second accepted result"))
        }
    }
}

async fn queue_synthetic_task(
    now: DateTime<Utc>,
) -> anyhow::Result<(SqlitePool, SqliteProcessingStore, ProcessingJob, AiTask)> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::query("CREATE TABLE documents (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, original_filename TEXT NOT NULL, content_type TEXT NOT NULL, object_key TEXT NOT NULL, status TEXT NOT NULL, version INTEGER NOT NULL, content_revision INTEGER NOT NULL, created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)")
        .execute(&pool).await?;
    sqlx::query("CREATE TABLE outbox_events (event_id TEXT PRIMARY KEY, event_type TEXT NOT NULL, tenant_id TEXT NOT NULL, aggregate_id TEXT NOT NULL, aggregate_type TEXT NOT NULL, payload TEXT NOT NULL, schema_version TEXT NOT NULL, occurred_at TEXT NOT NULL, published INTEGER NOT NULL DEFAULT 0)")
        .execute(&pool).await?;
    run_migrations(&pool).await?;
    let tenant = Uuid::now_v7();
    let document = Uuid::now_v7();
    let user = Uuid::now_v7();
    sqlx::query("INSERT INTO documents VALUES (?1, ?2, 'synthetic.txt', 'text/plain', 'fixture/source', 'active', 1, 1, ?3, ?4, ?4)")
        .bind(document.to_string()).bind(tenant.to_string()).bind(user.to_string()).bind(now.to_rfc3339())
        .execute(&pool).await?;
    let store = SqliteProcessingStore::new(pool.clone());
    let job = ProcessingJob::queue(
        tenant,
        document,
        1,
        "synthetic-request".to_owned(),
        user,
        3,
        now,
    )?;
    store.create_job(&job).await?;
    let claim = store
        .claim_next_job("prepare", now, 30)
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing job claim"))?;
    let fence = ExecutionFence::new("prepare", claim.lease_token, claim.fence_version);
    for step in [
        ProcessingStepKind::ValidateSource,
        ProcessingStepKind::DetectType,
    ] {
        store
            .start_step(tenant, job.id(), step, &fence, now)
            .await?;
        store
            .complete_step(tenant, job.id(), step, None, &fence, now)
            .await?;
    }
    store
        .start_step(
            tenant,
            job.id(),
            ProcessingStepKind::ExtractText,
            &fence,
            now,
        )
        .await?;
    let task = store
        .enqueue_ai_and_wait(
            tenant,
            job.id(),
            TextArtifactReference {
                key: "fixture/text.txt".to_owned(),
                content_hash: "synthetic".to_owned(),
                content_revision: 1,
                byte_count: 10,
                line_count: 1,
                character_count: 10,
            },
            &fence,
            now,
        )
        .await?;
    Ok((pool, store, job, task))
}

fn worker_config(worker_id: &str) -> anyhow::Result<AiWorkerConfig> {
    let mut config: AiWorkerConfig = serde_json::from_str("{}")?;
    config.worker_id = worker_id.to_owned();
    config.lease_duration_secs = 300;
    config.heartbeat_interval_secs = 60;
    Ok(config)
}

async fn task_state(
    pool: &SqlitePool,
    original: &AiTask,
) -> anyhow::Result<(String, i32, Option<String>, i64)> {
    Ok(sqlx::query_as("SELECT status, attempt_count, output_candidate_id, fence_version FROM document_ai_tasks WHERE tenant_id = ?1 AND id = ?2")
        .bind(original.tenant_id.to_string()).bind(original.id.to_string()).fetch_one(pool).await?)
}

async fn completed_audit(
    pool: &SqlitePool,
    original: &AiTask,
) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT details FROM document_processing_audit_events WHERE tenant_id = ?1 AND job_id = ?2 AND action = 'ai_task_completed'",
    )
    .bind(original.tenant_id.to_string())
    .bind(original.job_id.to_string())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|row| serde_json::from_str(row))
        .collect::<Result<_, _>>()?)
}

// Characterization, not a release acceptance criterion. Recovery currently
// fences local writes, but has no way to reconcile accepted provider operations.
#[tokio::test]
#[allow(clippy::await_holding_lock, clippy::too_many_lines)]
async fn accepted_external_work_reclaim_characterization() -> anyhow::Result<()> {
    let _guard = metrics_lock();
    for (receipt, cancel) in [
        (FirstReceipt::Queryable, false),
        (FirstReceipt::Unknown, false),
        (FirstReceipt::Queryable, true),
    ] {
        let now = Utc::now();
        let (pool, store, job, original) = queue_synthetic_task(now).await?;
        let first = store
            .claim_next_ai_task("first", now, 300)
            .await?
            .ok_or_else(|| anyhow::anyhow!("missing initial AI claim"))?;
        assert_eq!(first.id, original.id);
        let services = AiWorkerServices {
            execution: Arc::new(store.clone()),
            queries: Arc::new(store.clone()),
        };
        let source = StorageSource {
            documents: Arc::new(FakeDocumentRepository),
            storage: Arc::new(FakeStorage {
                body: Bytes::from_static(b"Test title"),
            }),
        };
        let provider = Arc::new(AcceptedProvider {
            id: ProviderId::new("synthetic-receipts").map_err(anyhow::Error::msg)?,
            receipt,
            calls: Mutex::new(Vec::new()),
            accepted: Notify::new(),
            released: Notify::new(),
        });
        let extractor = ModelBackedExtractor::new(provider.clone(), "synthetic-model".to_owned());
        let first_config = worker_config("first")?;
        let first_action =
            process_task(&services, &source, first.clone(), &first_config, &extractor);
        tokio::pin!(first_action);
        tokio::select! {
            () = provider.accepted.notified() => {},
            () = &mut first_action => anyhow::bail!("first worker finished before reaching provider"),
            () = tokio::time::sleep(std::time::Duration::from_secs(5)) => anyhow::bail!("provider dispatch not observed"),
        }
        assert_eq!(provider.accepted_calls().len(), 1);
        assert_eq!(
            provider.first_result_available(),
            receipt == FirstReceipt::Queryable
        );
        let initial = task_state(&pool, &original).await?;
        assert_eq!(initial, ("running".into(), 1, None, first.fence_version));
        assert_eq!(
            store
                .detail(job.tenant_id(), job.id())
                .await?
                .ok_or_else(|| anyhow::anyhow!("missing job"))?
                .job
                .status(),
            ProcessingJobStatus::WaitingForAi
        );
        // Move only the store's recovery clock; no timing-dependent sleep.
        let after_expiry = now + Duration::seconds(301);
        if cancel {
            let cancelled = store
                .cancel_processing(job.tenant_id(), job.id(), job.created_by(), now)
                .await?;
            assert_eq!(cancelled.status(), ProcessingJobStatus::Cancelled);
            assert_eq!(store.reclaim_expired_ai_tasks(after_expiry).await?, 0);
            assert!(store
                .claim_next_ai_task("second", after_expiry, 300)
                .await?
                .is_none());
            provider.released.notify_one();
            first_action.await;
            assert_eq!(provider.accepted_calls().len(), 1);
            assert_eq!(
                task_state(&pool, &original).await?,
                ("cancelled".into(), 1, None, first.fence_version)
            );
            let detail = store
                .detail(job.tenant_id(), job.id())
                .await?
                .ok_or_else(|| anyhow::anyhow!("missing cancelled job"))?;
            assert_eq!(detail.job.status(), ProcessingJobStatus::Cancelled);
            assert!(detail.candidate.is_none());
            assert!(completed_audit(&pool, &original).await?.is_empty());
            assert!(provider.first_result_available());
        } else {
            assert_eq!(store.reclaim_expired_ai_tasks(after_expiry).await?, 1);
            let second = store
                .claim_next_ai_task("second", after_expiry, 300)
                .await?
                .ok_or_else(|| anyhow::anyhow!("missing recovery claim"))?;
            assert_eq!(second.id, first.id);
            assert_ne!(second.lease_token, first.lease_token);
            assert!(second.fence_version > first.fence_version);
            assert_eq!(second.attempt_count, 2);
            let second_config = worker_config("second")?;
            // Release the old outcome before the successor completes. A stale
            // success or timeout must not settle the successor's running task.
            let before = task_state(&pool, &original).await?;
            provider.released.notify_one();
            first_action.await;
            assert_eq!(task_state(&pool, &original).await?, before);
            assert!(store
                .detail(job.tenant_id(), job.id())
                .await?
                .ok_or_else(|| anyhow::anyhow!("missing running job"))?
                .candidate
                .is_none());

            process_task(
                &services,
                &source,
                second.clone(),
                &second_config,
                &extractor,
            )
            .await;
            let calls = provider.accepted_calls();
            assert_eq!(calls.len(), 2);
            // Identical payload is not a provider idempotency contract.
            assert_eq!(calls[0], calls[1]);
            assert!(calls[0].headers.is_empty());
            assert!(!calls[0].abort_sent);
            assert!(calls[0].request.continuation.is_none());
            let (status, attempts, output, fence) = task_state(&pool, &original).await?;
            assert_eq!(
                (status.as_str(), attempts, fence),
                ("succeeded", 2, second.fence_version)
            );
            let output = output.ok_or_else(|| anyhow::anyhow!("missing durable candidate id"))?;
            assert_eq!(
                completed_audit(&pool, &original).await?,
                [serde_json::json!({ "task_id": original.id, "candidate_id": output })]
            );
            let detail = store
                .detail(job.tenant_id(), job.id())
                .await?
                .ok_or_else(|| anyhow::anyhow!("missing resumed job"))?;
            let title = detail
                .candidate
                .and_then(|candidate| candidate.payload.title);
            assert_eq!(title.as_deref(), Some("second accepted result"));
            assert_eq!(detail.job.status(), ProcessingJobStatus::Queued);
            assert_eq!(
                detail.job.current_step(),
                ProcessingStepKind::ValidateCandidate
            );
            assert_eq!(
                store
                    .reclaim_expired_ai_tasks(after_expiry + Duration::seconds(301))
                    .await?,
                0
            );
        }
    }
    Ok(())
}
