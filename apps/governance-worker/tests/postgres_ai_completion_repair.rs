#![allow(clippy::expect_used)]

// Characterization of the current local repair, not an upstream-recovery contract.
use std::{str::FromStr, sync::Arc};

use chrono::{Duration, Utc};
use data_integrity::{IntegrityScanScope, PROCESSING_JOB_RESOURCE};
use data_repair::{
    RepairCommand, RepairError, RepairExecutionContext, RepairHandlerRegistry, RepairOutcome,
    RepairTarget,
};
use document_processing_postgres::PostgresProcessingStore;
use governance_worker::GovernanceWorker;
use runtime_governance::processing_repairs::ProcessingRepairRegistry;
use runtime_governance_postgres::PostgresGovernanceStore;
use serde_json::{json, Value};
use sqlx::{postgres::PgConnectOptions, PgPool};
use uuid::Uuid;

const REPAIR: &str = "reconcile_ai_completion.v1";

struct Job {
    tenant: Uuid,
    id: Uuid,
    actor: Uuid,
}

// Outside BP's data authority: a synthetic description of what a provider may
// already have accepted. It is not sent to or persisted in the owner store.
struct UpstreamObservation {
    job_id: Uuid,
    revision: i64,
    summary: &'static str,
}

#[derive(Debug, sqlx::FromRow, PartialEq, Eq)]
struct DurableState {
    status: String,
    current_step: String,
    version: i64,
    tasks: i64,
    active_tasks: i64,
    dispatch_events: i64,
    candidates: i64,
    reconciled_events: i64,
    reconciled_audits: i64,
}

impl Job {
    async fn seed(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let tenant = Uuid::now_v7();
        let document = Uuid::now_v7();
        let job = Uuid::now_v7();
        let actor = Uuid::now_v7();
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO documents (id,tenant_id,original_filename,content_type,object_key,status,version,size_bytes,created_by,created_at,updated_at,content_revision)
             VALUES ($1,$2,'fixture.txt','text/plain','synthetic-source','active',1,12,$3,$4,$4,1)",
        )
        .bind(document).bind(tenant).bind(actor).bind(now).execute(pool).await?;
        sqlx::query(
            "INSERT INTO document_processing_jobs (id,tenant_id,document_id,content_revision,request_key,status,current_step,attempt_count,max_attempts,next_attempt_at,version,created_by,created_at,updated_at)
             VALUES ($1,$2,$3,1,'reconciliation-synthetic-fixture','waiting_for_ai','extract_fields',0,3,$4,1,$5,$4,$4)",
        )
        .bind(job).bind(tenant).bind(document).bind(now).bind(actor).execute(pool).await?;
        sqlx::query(
            "INSERT INTO document_processing_steps (job_id,tenant_id,step_kind,status,attempt_number,finished_at,checkpoint_json,created_at,updated_at)
             VALUES ($1,$2,'extract_text','succeeded',0,$3,$4,$3,$3)",
        )
        .bind(job).bind(tenant).bind(now)
        .bind(json!({
            "content_hash": "synthetic-source-hash",
            "content_revision": 1,
            "byte_count": 12,
            "line_count": 1,
            "character_count": 12,
            "text_artifact_reference": "processing/fixture/text"
        }))
        .execute(pool).await?;
        Ok(Self {
            tenant,
            id: job,
            actor,
        })
    }

    async fn persist_completed_fixture(
        &self,
        pool: &PgPool,
        revision: i64,
        summary: &str,
    ) -> Result<(), sqlx::Error> {
        let mut tx = pool.begin().await?;
        let candidate_id = Uuid::now_v7();
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO document_extraction_candidates (id,tenant_id,job_id,schema_version,payload,evidence,provider,model,prompt_version,version,created_at)
             VALUES ($1,$2,$3,'document-extraction-v1',$4,'[]'::jsonb,'fixture','fixture','fixture',1,$5)",
        )
        .bind(candidate_id).bind(self.tenant).bind(self.id)
        .bind(json!({"content_revision": revision, "summary": summary, "fields": []}))
        .bind(now).execute(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO document_ai_tasks (id,tenant_id,job_id,step_kind,status,output_candidate_id,attempt_count,max_attempts,next_attempt_at,created_at,updated_at)
             VALUES ($1,$2,$3,'extract_fields','succeeded',$4,0,3,$5,$5,$5)",
        )
        .bind(Uuid::now_v7()).bind(self.tenant).bind(self.id).bind(candidate_id)
        .bind(now).execute(&mut *tx).await?;
        tx.commit().await
    }

    async fn state(&self, pool: &PgPool) -> Result<DurableState, sqlx::Error> {
        sqlx::query_as(
            "SELECT status, current_step, version,
                (SELECT COUNT(*) FROM document_ai_tasks WHERE tenant_id = $1 AND job_id = $2) AS tasks,
                (SELECT COUNT(*) FROM document_ai_tasks WHERE tenant_id = $1 AND job_id = $2 AND status IN ('queued','running','retry_scheduled')) AS active_tasks,
                (SELECT COUNT(*) FROM outbox_events WHERE tenant_id = $1::uuid::text AND aggregate_id = $2::uuid::text AND event_type = 'document.processing.waiting-for-ai.v1') AS dispatch_events,
                (SELECT COUNT(*) FROM document_extraction_candidates WHERE tenant_id = $1 AND job_id = $2) AS candidates,
                (SELECT COUNT(*) FROM outbox_events WHERE tenant_id = $1::uuid::text AND aggregate_id = $2::uuid::text AND event_type = 'document.processing.ai-completion-reconciled.v1') AS reconciled_events,
                (SELECT COUNT(*) FROM audit_events WHERE tenant_id = $1 AND resource_id = $2::uuid::text AND action = 'document_processing.ai_completion_reconciled') AS reconciled_audits
             FROM document_processing_jobs WHERE tenant_id = $1 AND id = $2",
        )
        .bind(self.tenant).bind(self.id).fetch_one(pool).await
    }

    fn command(&self) -> RepairCommand {
        RepairCommand {
            idempotency_key: format!("repair-{}", self.id),
            tenant_id: self.tenant,
            integrity_finding_id: Uuid::now_v7(),
            target: RepairTarget {
                resource_type: PROCESSING_JOB_RESOURCE.to_string(),
                resource_id: self.id.to_string(),
                expected_resource_version: Some(1),
            },
            repair_type: REPAIR.to_string(),
            repair_version: 1,
            requested_by: self.actor,
            reason: "exercise the existing owner repair against synthetic evidence".to_string(),
            batch_limit: 1,
        }
    }
}

async fn dedicated_pool() -> anyhow::Result<PgPool> {
    let url = std::env::var("BP_PROCESSING_TEST_DATABASE_URL")?;
    let options = PgConnectOptions::from_str(&url)?;
    anyhow::ensure!(
        options.get_host() == "127.0.0.1" && options.get_database() == Some("bp_repair_disposable"),
        "expected an isolated disposable loopback PostgreSQL database"
    );
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_with(options)
        .await?;
    runtime_migration::MIGRATOR.run(&pool).await?;
    Ok(pool)
}

#[tokio::test]
#[ignore = "requires disposable loopback PostgreSQL via BP_PROCESSING_TEST_DATABASE_URL"]
async fn postgres_ai_completion_repair_distinguishes_only_local_evidence() -> anyhow::Result<()> {
    let pool = dedicated_pool().await?;
    let registry =
        ProcessingRepairRegistry::new(Arc::new(PostgresProcessingStore::new(pool.clone())));
    let handler = registry
        .get(REPAIR, 1)
        .await
        .expect("existing registered repair");
    let descriptor = handler.descriptor();
    assert!(descriptor.requires_approval && !descriptor.supports_automatic_execution);
    let scanner_store = Arc::new(PostgresGovernanceStore::new(pool.clone()));
    let scanner = GovernanceWorker::new(Arc::clone(&scanner_store), scanner_store)?;

    for (label, local_revision, upstream_summary, accepts_local) in [
        ("locally-completed", Some(1), None, true),
        (
            "upstream-accepted-no-local-completion",
            None,
            Some("upstream result"),
            false,
        ),
        (
            "local-revision-conflict",
            Some(2),
            Some("upstream result"),
            false,
        ),
        (
            "same-revision-divergent-upstream",
            Some(1),
            Some("different upstream result"),
            true,
        ),
    ] {
        let job = Job::seed(&pool).await?;
        let local_summary = "durable local result";
        let upstream = upstream_summary.map(|summary| UpstreamObservation {
            job_id: job.id,
            revision: 1,
            summary,
        });
        if let Some(revision) = local_revision {
            job.persist_completed_fixture(&pool, revision, local_summary)
                .await?;
        }
        let before = job.state(&pool).await?;
        assert_eq!((before.active_tasks, before.dispatch_events), (0, 0));
        assert_eq!(
            (before.tasks, before.candidates),
            if local_revision.is_some() {
                (1, 1)
            } else {
                (0, 0)
            }
        );
        if let Some(observation) = upstream.as_ref() {
            assert_eq!((observation.job_id, observation.revision), (job.id, 1));
            assert_ne!(observation.summary, local_summary);
        }

        check_scan(&scanner, &job, local_revision).await?;

        let command = job.command();
        // Owner handler directly, with an isolated valid-shaped fence. This is
        // not an HTTP authorization or durable repair-run admission test.
        let preview = handler.dry_run(&command).await?;
        assert_eq!(
            preview.executable, accepts_local,
            "preview mismatch: {label}"
        );
        assert_eq!(preview.affected_count, u32::from(accepts_local));
        assert_eq!(preview.expected_after_hash.is_some(), accepts_local);
        assert_eq!(preview.conflict_reason.is_none(), accepts_local);
        assert_eq!(job.state(&pool).await?, before, "dry-run mutated {label}");
        let context = fixture_context();
        let result = handler.execute(&command, &context).await;
        let after = job.state(&pool).await?;
        if accepts_local {
            let result = result?;
            assert_eq!(result.outcome, RepairOutcome::Succeeded);
            assert!(handler.verify_after_repair(&command, &result).await?.valid);
            assert_eq!(
                after,
                DurableState {
                    status: "queued".to_owned(),
                    current_step: "validate_candidate".to_owned(),
                    version: 2,
                    reconciled_events: 1,
                    reconciled_audits: 1,
                    ..before
                }
            );
            let payload: Value = sqlx::query_scalar(
                "SELECT payload FROM document_extraction_candidates WHERE tenant_id = $1 AND job_id = $2",
            ).bind(job.tenant).bind(job.id).fetch_one(&pool).await?;
            assert_eq!(payload["summary"], local_summary);
        } else {
            assert!(matches!(result, Err(RepairError::Conflict)), "{result:?}");
            assert_eq!(after, before, "refused case must not mutate {label}");
        }
    }

    verify_foreign_candidate_rejected(&pool, handler.as_ref()).await
}

async fn verify_foreign_candidate_rejected(
    pool: &PgPool,
    handler: &dyn data_repair::RepairHandler,
) -> anyhow::Result<()> {
    // A task pointer alone cannot authorize borrowing another job's candidate,
    // even for the same tenant, document and revision.
    let job = Job::seed(pool).await?;
    job.persist_completed_fixture(pool, 1, "other job").await?;
    let other = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO document_processing_jobs (id,tenant_id,document_id,content_revision,request_key,status,current_step,attempt_count,max_attempts,next_attempt_at,version,created_by,created_at,updated_at)
         SELECT $1,tenant_id,document_id,content_revision,'other-run',status,current_step,attempt_count,max_attempts,next_attempt_at,version,created_by,created_at,updated_at
         FROM document_processing_jobs WHERE id=$2 AND tenant_id=$3",
    ).bind(other).bind(job.id).bind(job.tenant).execute(pool).await?;
    sqlx::query(
        "UPDATE document_extraction_candidates SET job_id=$1 WHERE job_id=$2 AND tenant_id=$3",
    )
    .bind(other)
    .bind(job.id)
    .bind(job.tenant)
    .execute(pool)
    .await?;
    let before = job.state(pool).await?;
    assert_eq!((before.tasks, before.candidates), (1, 0));
    let command = job.command();
    assert!(!handler.dry_run(&command).await?.executable);
    assert!(matches!(
        handler.execute(&command, &fixture_context()).await,
        Err(RepairError::Conflict)
    ));
    assert_eq!(job.state(pool).await?, before);
    Ok(())
}

async fn check_scan(
    scanner: &GovernanceWorker<PostgresGovernanceStore, PostgresGovernanceStore>,
    job: &Job,
    local_revision: Option<i64>,
) -> anyhow::Result<()> {
    let scan = scanner
        .run_explicit_scan(
            IntegrityScanScope {
                tenant_id: Some(job.tenant),
                resource_type: Some(PROCESSING_JOB_RESOURCE.to_owned()),
                resource_id: Some(job.id.to_string()),
            },
            job.actor,
        )
        .await?;
    assert!(scan
        .findings
        .iter()
        .all(|finding| finding.repairability() != REPAIR));
    if local_revision.is_none() {
        // Characterize what the shipped scanner suggests; don't execute the requeue.
        assert!(scan
            .findings
            .iter()
            .any(|finding| finding.rule_id() == "PROC-INT-001"
                && finding.repairability() == "requeue_missing_ai_task.v1"));
    }
    if local_revision == Some(2) {
        assert!(scan
            .findings
            .iter()
            .any(|finding| finding.rule_id() == "PROC-INT-007"
                && finding.repairability() == "needs_manual_review"));
    }

    Ok(())
}

fn fixture_context() -> RepairExecutionContext {
    let now = Utc::now();
    RepairExecutionContext {
        run_id: Uuid::now_v7(),
        step_id: Uuid::now_v7(),
        worker_id: "test-reconciliation".to_owned(),
        fence_version: 1,
        lease_token: Uuid::now_v7().to_string(),
        now,
        lease_expires_at: now + Duration::minutes(1),
    }
}
