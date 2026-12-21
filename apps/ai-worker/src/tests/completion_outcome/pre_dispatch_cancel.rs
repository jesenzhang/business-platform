//! Regression: a locally observed stop before first extraction must not begin work.
use super::{metrics_lock, FakeDocumentRepository, FakeStorage};
use crate::{process_task, AiWorkerConfig, AiWorkerServices, StorageSource};
use async_trait::async_trait;
use bytes::Bytes;
use chrono::Utc;
use document_processing::ports::{
    ExecutionFence, ProcessingExecutionUnitOfWork, TextArtifactReference,
};
use document_processing::{
    DeterministicLocalExtractor, DocumentFieldExtractor, ExtractionCandidate, ExtractionError,
    ExtractionRequest, ProcessingJob, ProcessingJobStatus, ProcessingStepKind,
};
use document_processing_postgres::PostgresProcessingStore;
use object_storage::{
    ObjectKey, ObjectMetadata, ObjectStorageClient, ObjectStream, StorageError, StoredObject,
};
use serde_json::{json, Value};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::PgPool;
use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};
use uuid::Uuid;

const TEXT: &str = "Synthetic contract title";
const WAIT: Duration = Duration::from_secs(15);

struct GatedRead {
    source: FakeStorage,
    entered: Notify,
    release: Notify,
}

#[async_trait]
impl ObjectStorageClient for GatedRead {
    async fn put_stream(
        &self,
        _: &ObjectKey,
        _: ObjectStream,
        _: u64,
        _: &str,
        _: &BTreeMap<String, String>,
    ) -> Result<(), StorageError> {
        Err(StorageError::Config(
            "cancel fixture cannot write objects".to_string(),
        ))
    }

    async fn open_stream(&self, key: &ObjectKey) -> Result<StoredObject, StorageError> {
        self.entered.notify_one();
        self.release.notified().await;
        self.source.open_stream(key).await
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, StorageError> {
        self.source.head(key).await
    }

    async fn delete(&self, _: &ObjectKey) -> Result<(), StorageError> {
        Err(StorageError::Config(
            "cancel fixture cannot delete objects".to_string(),
        ))
    }

    async fn exists(&self, key: &ObjectKey) -> Result<bool, StorageError> {
        self.source.exists(key).await
    }

    async fn presign(&self, _: &ObjectKey, _: u64) -> Result<String, StorageError> {
        Err(StorageError::Config(
            "cancel fixture cannot presign".to_string(),
        ))
    }
}

#[derive(Default)]
struct NoNetworkExtract {
    calls: AtomicUsize,
}

#[async_trait]
impl DocumentFieldExtractor for NoNetworkExtract {
    async fn extract(
        &self,
        request: ExtractionRequest,
    ) -> Result<ExtractionCandidate, ExtractionError> {
        assert_eq!(request.text, TEXT);
        self.calls.fetch_add(1, Ordering::SeqCst);
        DeterministicLocalExtractor.extract(request).await
    }
}

#[derive(Default)]
struct Witness {
    heartbeat_lost: Notify,
    loss_seen: AtomicBool,
    completion_fenced: AtomicBool,
    state_skipped: AtomicBool,
}

#[derive(Default)]
struct EventFields {
    message: String,
    task_id: String,
}

impl Visit for EventFields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "message" => self.message = format!("{value:?}"),
            "task_id" => self.task_id = format!("{value:?}"),
            _ => {}
        }
    }
}

struct SubscriberForTask {
    task_id: String,
    witness: Arc<Witness>,
}

impl Subscriber for SubscriberForTask {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut fields = EventFields::default();
        event.record(&mut fields);
        if fields.task_id.trim_matches('"') != self.task_id {
            return;
        }
        if fields
            .message
            .contains("AI lease heartbeat failed; stopping work")
        {
            self.witness.loss_seen.store(true, Ordering::Release);
            self.witness.heartbeat_lost.notify_one();
        }
        if fields
            .message
            .contains("AI task completion was fenced; attempt did not complete durably")
        {
            self.witness
                .completion_fenced
                .store(true, Ordering::Release);
        }
        if fields
            .message
            .contains("AI task failed without a provable lease; state transition skipped")
        {
            self.witness.state_skipped.store(true, Ordering::Release);
        }
    }
}

async fn connect(options: &PgConnectOptions) -> anyhow::Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options.clone())
        .await?;
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(&pool)
        .await?;
    anyhow::ensure!(
        db == "bp_cancel_disposable",
        "disposable cancellation database required"
    );
    Ok(pool)
}

async fn prepare(pool: &PgPool, store: &PostgresProcessingStore) -> anyhow::Result<ProcessingJob> {
    let tenant = Uuid::now_v7();
    let document = Uuid::now_v7();
    let user = Uuid::now_v7();
    let now = Utc::now();
    sqlx::query("INSERT INTO documents (id, tenant_id, original_filename, content_type, object_key, status, version, content_revision, created_by, created_at, updated_at) VALUES ($1,$2,'synthetic.txt','text/plain',$4,'active',1,1,$3,$5,$5)")
        .bind(document).bind(tenant).bind(user)
        .bind(format!("tenants/{tenant}/documents/{document}/v1/source.txt"))
        .bind(now).execute(pool).await?;
    let job = ProcessingJob::queue(
        tenant,
        document,
        1,
        "fixture-pre-dispatch".into(),
        user,
        3,
        now,
    )?;
    store.create_job(&job).await?;
    let claim = store
        .claim_next_job("prepare-fixture", now, 60)
        .await?
        .ok_or_else(|| anyhow::anyhow!("expected isolated job claim"))?;
    assert_eq!(claim.job.id(), job.id());
    let fence = ExecutionFence::new("prepare-fixture", claim.lease_token, claim.fence_version);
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
    store
        .enqueue_ai_and_wait(
            tenant,
            job.id(),
            TextArtifactReference {
                key: "fixture/text.txt".into(),
                content_hash: "synthetic".into(),
                content_revision: 1,
                byte_count: u64::try_from(TEXT.len())?,
                line_count: 1,
                character_count: u64::try_from(TEXT.len())?,
            },
            &fence,
            now,
        )
        .await?;
    Ok(job)
}

// Compact independent read of the same exact job, task, local candidate, audit and outbox.
async fn observe(pool: &PgPool, job: &ProcessingJob, task: Uuid) -> anyhow::Result<Value> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *tx)
        .await?;
    let value = sqlx::query_scalar(
        "SELECT jsonb_build_object(
           'job',j.status, 'step',j.current_step, 'task',a.status, 'attempt',a.attempt_count,
           'task_output_matches',CASE WHEN a.output_candidate_id IS NULL THEN false ELSE EXISTS (
             SELECT id FROM document_extraction_candidates c WHERE c.tenant_id=j.tenant_id AND c.job_id=j.id AND c.id=a.output_candidate_id) END,
           'lease_cleared',a.lease_owner IS NULL AND a.lease_token IS NULL AND a.lease_expires_at IS NULL,
           'candidates',(SELECT COUNT(*) FROM document_extraction_candidates c WHERE c.tenant_id=j.tenant_id AND c.job_id=j.id),
           'completion_audits',(SELECT COUNT(*) FROM document_processing_audit_events d WHERE d.tenant_id=j.tenant_id AND d.job_id=j.id AND d.action='ai_task_completed'),
           'completion_events',(SELECT COUNT(*) FROM outbox_events o WHERE o.tenant_id=$4 AND o.aggregate_id=$5 AND o.event_type='document.processing.step-completed.v1' AND o.payload->>'step'='extract_fields'),
           'cancel_audits',(SELECT COUNT(*) FROM document_processing_audit_events d WHERE d.tenant_id=j.tenant_id AND d.job_id=j.id AND d.action='processing_cancelled'),
           'cancel_events',(SELECT COUNT(*) FROM outbox_events o WHERE o.tenant_id=$4 AND o.aggregate_id=$5 AND o.event_type='document.processing.cancelled.v1'))
         FROM document_processing_jobs j JOIN document_ai_tasks a ON a.tenant_id=j.tenant_id AND a.job_id=j.id
         WHERE j.tenant_id=$1 AND j.id=$2 AND a.id=$3",
    )
    .bind(job.tenant_id()).bind(job.id()).bind(task)
    .bind(job.tenant_id().to_string()).bind(job.id().to_string())
    .fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Healthy,
    CommittedNotObserved,
    CommittedAndObserved,
}

async fn verify_terminal(
    authority_pool: &PgPool,
    worker: &PostgresProcessingStore,
    job: &ProcessingJob,
    task_id: Uuid,
    scenario: Scenario,
    before_release: &Value,
) -> anyhow::Result<Value> {
    let hot = observe(authority_pool, job, task_id).await?;
    if scenario == Scenario::Healthy {
        assert_eq!(
            hot,
            json!({
                "job":"queued", "task":"succeeded", "step":"validate_candidate", "attempt":1,
                "task_output_matches":true,"lease_cleared":true,
                "candidates":1,"completion_audits":1,"completion_events":1,"cancel_audits":0,"cancel_events":0
            })
        );
    } else {
        assert_eq!(
            &hot, before_release,
            "late extraction must not change cancellation facts"
        );
        assert_eq!(
            hot,
            json!({
                "job":"cancelled", "task":"cancelled", "step":"extract_fields", "attempt":1,
                "task_output_matches":false,"lease_cleared":true,
                "candidates":0,"completion_audits":0,"completion_events":0,"cancel_audits":1,"cancel_events":1
            })
        );
        assert!(worker
            .claim_next_ai_task("unused-claim-fixture", Utc::now(), 90)
            .await?
            .is_none());
    }
    Ok(hot)
}

fn proof_record(
    scenario: Scenario,
    calls: usize,
    seen_before: bool,
    witness: &Witness,
    before_release: &Value,
    cold: &Value,
) -> Value {
    json!({
        "case": match scenario {
            Scenario::Healthy => "healthy",
            Scenario::CommittedNotObserved => "committed-before-read-release-heartbeat-not-observed",
            Scenario::CommittedAndObserved => "committed-and-heartbeat-observed-before-read-release",
        },
        "extraction_entries_before_release": 0,
        "extraction_entries_after_release": calls,
        "worker_lease_loss_seen_before_release": seen_before,
        "completion_fence_rejection": witness.completion_fenced.load(Ordering::Acquire),
        "state_transition_skipped": witness.state_skipped.load(Ordering::Acquire),
        "before_release": before_release,
        "cold": cold,
    })
}

async fn observe_before_source_release(
    authority: &PostgresProcessingStore,
    authority_pool: &PgPool,
    job: &ProcessingJob,
    task_id: Uuid,
    scenario: Scenario,
    witness: &Witness,
    extractor: &NoNetworkExtract,
) -> anyhow::Result<(Value, bool)> {
    let before_cancel = observe(authority_pool, job, task_id).await?;
    assert_eq!(before_cancel["job"], "waiting_for_ai");
    assert_eq!(before_cancel["task"], "running");
    assert_eq!(extractor.calls.load(Ordering::SeqCst), 0);
    if scenario != Scenario::Healthy {
        let cancelled = authority
            .cancel_processing(job.tenant_id(), job.id(), job.created_by(), Utc::now())
            .await?;
        assert_eq!(cancelled.status(), ProcessingJobStatus::Cancelled);
    }
    if scenario == Scenario::CommittedAndObserved {
        // Production logs only after storing its lost flag. The source still cannot return.
        tokio::time::timeout(WAIT, witness.heartbeat_lost.notified()).await?;
    }
    let before_release = observe(authority_pool, job, task_id).await?;
    let seen_before = witness.loss_seen.load(Ordering::Acquire);
    assert_eq!(seen_before, scenario == Scenario::CommittedAndObserved);
    assert_eq!(extractor.calls.load(Ordering::SeqCst), 0);
    if scenario != Scenario::Healthy {
        assert_eq!(before_release["task"], "cancelled");
        assert_eq!(before_release["cancel_events"], 1);
    }
    Ok((before_release, seen_before))
}

fn fixture_config(scenario: Scenario) -> anyhow::Result<AiWorkerConfig> {
    Ok(AiWorkerConfig {
        worker_id: "ai-fixture".into(),
        lease_duration_secs: 90,
        heartbeat_interval_secs: if scenario == Scenario::CommittedAndObserved {
            1
        } else {
            60
        },
        ..serde_json::from_str("{}")?
    })
}

async fn drive(options: &PgConnectOptions, scenario: Scenario) -> anyhow::Result<(usize, Value)> {
    let authority_pool = connect(options).await?;
    let worker_pool = connect(options).await?;
    let authority = PostgresProcessingStore::new(authority_pool.clone());
    let worker = Arc::new(PostgresProcessingStore::new(worker_pool.clone()));
    let job = prepare(&authority_pool, &authority).await?;
    let claimed = worker
        .claim_next_ai_task("ai-fixture", Utc::now(), 90)
        .await?
        .ok_or_else(|| anyhow::anyhow!("expected isolated AI task claim"))?;
    assert_eq!((claimed.job_id, claimed.attempt_count), (job.id(), 1));
    let task_id = claimed.id;
    let witness = Arc::new(Witness::default());
    let _subscriber = tracing::subscriber::set_default(SubscriberForTask {
        task_id: task_id.to_string(),
        witness: Arc::clone(&witness),
    });
    let storage = Arc::new(GatedRead {
        source: FakeStorage {
            body: Bytes::from_static(TEXT.as_bytes()),
        },
        entered: Notify::new(),
        release: Notify::new(),
    });
    let extractor = Arc::new(NoNetworkExtract::default());
    let worker_extractor = Arc::clone(&extractor);
    let worker_source = StorageSource {
        documents: Arc::new(FakeDocumentRepository),
        storage: storage.clone(),
    };
    let services = AiWorkerServices {
        execution: worker.clone(),
        queries: worker.clone(),
    };
    let config = fixture_config(scenario)?;
    let pending = tokio::spawn(async move {
        process_task(
            &services,
            &worker_source,
            claimed,
            &config,
            worker_extractor.as_ref(),
        )
        .await;
    });
    tokio::time::timeout(WAIT, storage.entered.notified()).await?;
    let (before_release, seen_before) = observe_before_source_release(
        &authority,
        &authority_pool,
        &job,
        task_id,
        scenario,
        &witness,
        &extractor,
    )
    .await?;
    storage.release.notify_one();
    tokio::time::timeout(WAIT, pending).await??;
    let calls = extractor.calls.load(Ordering::SeqCst);
    let local_fenced = witness.completion_fenced.load(Ordering::Acquire);
    assert_eq!(local_fenced, scenario == Scenario::CommittedNotObserved);
    let state_skipped = witness.state_skipped.load(Ordering::Acquire);
    assert_eq!(state_skipped, scenario == Scenario::CommittedAndObserved);
    let hot = verify_terminal(
        &authority_pool,
        &worker,
        &job,
        task_id,
        scenario,
        &before_release,
    )
    .await?;
    drop((authority, worker));
    authority_pool.close().await;
    worker_pool.close().await;
    let reopened = connect(options).await?;
    let cold = observe(&reopened, &job, task_id).await?;
    assert_eq!(cold, hot);
    reopened.close().await;
    Ok((
        calls,
        proof_record(
            scenario,
            calls,
            seen_before,
            &witness,
            &before_release,
            &cold,
        ),
    ))
}

#[test]
#[ignore = "requires a migrated disposable loopback PostgreSQL via BP_PROCESSING_TEST_DATABASE_URL"]
fn observed_cancellation_during_read_prevents_first_extraction() -> anyhow::Result<()> {
    let _guard = metrics_lock();
    let options = PgConnectOptions::from_str(&std::env::var("BP_PROCESSING_TEST_DATABASE_URL")?)?;
    anyhow::ensure!(
        options.get_host() == "127.0.0.1" && options.get_database() == Some("bp_cancel_disposable"),
        "disposable loopback cancellation database required"
    );
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut entries = [0; 3];
            for (count, case) in entries.iter_mut().zip([
                Scenario::CommittedNotObserved,
                Scenario::CommittedAndObserved,
                Scenario::Healthy,
            ]) {
                let (calls, facts) = drive(&options, case).await?;
                *count = calls;
                println!("BP_CANCEL_PROOF {facts}");
            }
            // Both controls and all cold reads must complete before asserting the red/green boundary.
            assert_eq!(
                entries[0], 1,
                "not-yet-observed cancellation still relies on final fencing"
            );
            assert_eq!(
                entries[2], 1,
                "healthy extraction should still run exactly once"
            );
            assert_eq!(entries[1], 0, "OBSERVED_STOP_FIRST_EXTRACTION");
            Ok(())
        })
}
