#![allow(clippy::expect_used, clippy::too_many_lines)]

use chrono::Utc;
use data_integrity::{
    FindingStatus, IntegrityError, IntegrityQueryPort, IntegrityScanScope,
    ProcessingIntegrityQuery, PROCESSING_JOB_RESOURCE,
};
use data_repair::{
    CreateRepairExecution, RepairCommand, RepairError, RepairExecutionContext,
    RepairHandlerRegistry, RepairPersistencePort, RepairRun, RepairRunStatus, RepairStep,
    RepairStepStatus, RepairTarget,
};
use document_processing_sqlite::{
    run_migrations as run_processing_migrations, SqliteProcessingStore,
};
use governance_worker::{GovernanceWorker, RepairWorker};
use runtime_governance::processing_repairs::ProcessingRepairRegistry;
use runtime_governance_sqlite::SqliteGovernanceStore;
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::Row;
use std::sync::Arc;
use uuid::Uuid;

async fn processing_fixture() -> (sqlx::SqlitePool, Uuid, Uuid, Uuid, Uuid) {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("sqlite pool");
    document_sqlite::MIGRATOR
        .run(&pool)
        .await
        .expect("document migrations");
    run_processing_migrations(&pool)
        .await
        .expect("processing migrations");

    let tenant_id = Uuid::new_v4();
    let job_id = Uuid::new_v4();
    let document_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let now = Utc::now().to_rfc3339();
    sqlx::query("INSERT INTO documents (id,tenant_id,original_filename,content_type,object_key,status,version,size_bytes,created_by,created_at,updated_at,content_revision) VALUES (?1,?2,'fixture.txt','text/plain','fixture-key','active',1,12,?3,?4,?4,1)")
        .bind(document_id.to_string())
        .bind(tenant_id.to_string())
        .bind(actor_id.to_string())
        .bind(&now)
        .execute(&pool)
        .await
        .expect("document fixture");
    sqlx::query("INSERT INTO document_processing_jobs (id,tenant_id,document_id,content_revision,request_key,status,current_step,attempt_count,max_attempts,next_attempt_at,version,created_by,created_at,updated_at) VALUES (?1,?2,?3,1,'governance-fixture','waiting_for_ai','extract_fields',0,3,?4,1,?5,?4,?4)")
        .bind(job_id.to_string())
        .bind(tenant_id.to_string())
        .bind(document_id.to_string())
        .bind(&now)
        .bind(actor_id.to_string())
        .execute(&pool)
        .await
        .expect("job fixture");
    sqlx::query("INSERT INTO document_processing_steps (job_id,tenant_id,step_kind,status,attempt_number,finished_at,checkpoint_json,created_at,updated_at) VALUES (?1,?2,'extract_text','succeeded',0,?3,?4,?3,?3)")
        .bind(job_id.to_string())
        .bind(tenant_id.to_string())
        .bind(&now)
        .bind(serde_json::json!({
            "content_hash": "hash-fixture",
            "content_revision": 1,
            "byte_count": 12,
            "line_count": 1,
            "character_count": 12,
            "text_artifact_reference": "processing/fixture/text"
        }).to_string())
        .execute(&pool)
        .await
        .expect("text checkpoint fixture");
    (pool, tenant_id, job_id, document_id, actor_id)
}

#[tokio::test]
async fn sqlite_scan_and_requeue_repair_are_durable() {
    let (pool, tenant_id, job_id, document_id, actor_id) = processing_fixture().await;
    let governance = Arc::new(SqliteGovernanceStore::new(pool.clone()));
    let scanner = GovernanceWorker::new(Arc::clone(&governance), Arc::clone(&governance))
        .expect("register integrity rules");
    let unsupported = IntegrityScanScope {
        tenant_id: Some(tenant_id),
        resource_type: Some("document".to_string()),
        resource_id: Some(document_id.to_string()),
    };
    assert!(matches!(
        scanner
            .run_explicit_scan(unsupported.clone(), actor_id)
            .await,
        Err(runtime_governance::GovernanceError::Integrity(
            IntegrityError::InvalidFinding
        ))
    ));
    assert!(matches!(
        governance.snapshots(&unsupported).await,
        Err(IntegrityError::InvalidFinding)
    ));
    assert!(governance
        .list_scan_runs(Some(tenant_id), 10)
        .await
        .expect("scan runs")
        .is_empty());
    assert_eq!(
        governance
            .count_unresolved(tenant_id)
            .await
            .expect("findings count"),
        0
    );

    let report = scanner
        .run_explicit_scan(
            IntegrityScanScope {
                tenant_id: Some(tenant_id),
                resource_type: None,
                resource_id: Some(job_id.to_string()),
            },
            actor_id,
        )
        .await
        .expect("integrity scan");
    assert_eq!(
        report.run.scope.resource_type.as_deref(),
        Some(PROCESSING_JOB_RESOURCE)
    );
    assert_eq!(
        report
            .run
            .scope
            .processing_job_id()
            .expect("processing scope"),
        Some(job_id)
    );
    assert!(report
        .findings
        .iter()
        .any(|finding| finding.rule_id() == "PROC-INT-001"));
    let finding = report
        .findings
        .iter()
        .find(|finding| finding.rule_id() == "PROC-INT-001")
        .unwrap_or_else(|| unreachable!());
    let finding_id = finding.id();

    let command = RepairCommand {
        idempotency_key: "sqlite-governance-requeue-1".to_string(),
        tenant_id,
        integrity_finding_id: finding_id,
        target: RepairTarget {
            resource_type: "processing_job".to_string(),
            resource_id: job_id.to_string(),
            expected_resource_version: Some(1),
        },
        repair_type: "requeue_missing_ai_task.v1".to_string(),
        repair_version: 1,
        requested_by: actor_id,
        reason: "restore the missing durable AI task".to_string(),
        batch_limit: 1,
    };
    let now = Utc::now();
    let run = RepairRun::new(
        Uuid::new_v4(),
        tenant_id,
        finding_id,
        command,
        RepairRunStatus::Queued,
        actor_id,
        now,
    )
    .expect("valid repair run");
    let step = RepairStep::new(
        Uuid::new_v4(),
        run.id(),
        finding_id,
        RepairStepStatus::Queued,
        now,
    )
    .expect("valid repair step");
    governance
        .create_repair_execution(CreateRepairExecution {
            run: run.clone(),
            step: step.clone(),
            expected_finding_version: finding.version(),
        })
        .await
        .expect("create repair run and step atomically");

    // Model a crashed worker: the first lease expires, a replacement claims a
    // higher fence, and the stale worker's completion is rejected.
    let crash_run = RepairRun::new(
        Uuid::new_v4(),
        tenant_id,
        finding_id,
        RepairCommand {
            idempotency_key: "sqlite-governance-crash-recovery".to_string(),
            tenant_id,
            integrity_finding_id: finding_id,
            target: RepairTarget {
                resource_type: "processing_job".to_string(),
                resource_id: job_id.to_string(),
                expected_resource_version: Some(1),
            },
            repair_type: "requeue_missing_ai_task.v1".to_string(),
            repair_version: 1,
            requested_by: actor_id,
            reason: "exercise lease recovery".to_string(),
            batch_limit: 1,
        },
        RepairRunStatus::Queued,
        actor_id,
        Utc::now(),
    )
    .expect("valid crash-recovery run");
    governance
        .insert_test_run(&crash_run)
        .await
        .expect("save crash-recovery run");
    let crash_step = RepairStep::new(
        Uuid::new_v4(),
        crash_run.id(),
        finding_id,
        RepairStepStatus::Queued,
        Utc::now() - chrono::Duration::seconds(1),
    )
    .expect("valid crash-recovery step");
    governance
        .insert_test_step(&crash_step)
        .await
        .expect("save crash-recovery step");
    let crashed_at = Utc::now();
    let stale = governance
        .claim_step("crashed-worker", crashed_at, 1)
        .await
        .expect("claim crashed step")
        .expect("crashed step claimed");
    let reclaimed = governance
        .claim_step(
            "replacement-worker",
            crashed_at + chrono::Duration::seconds(2),
            60,
        )
        .await
        .expect("reclaim crashed step")
        .expect("expired step reclaimed");
    assert!(reclaimed.fence_version() > stale.fence_version());
    let mut stale_completion = stale.clone();
    stale_completion.succeed().expect("valid stale completion");
    assert!(matches!(
        governance
            .update_test_step_fenced(&stale_completion, stale.fence_version())
            .await,
        Err(data_repair::RepairError::LeaseLost)
    ));
    let wrong_token = RepairStep::rehydrate(
        reclaimed.id(),
        reclaimed.run_id(),
        reclaimed.finding_id(),
        reclaimed.status(),
        reclaimed.attempt_count(),
        reclaimed.checkpoint().cloned(),
        reclaimed.lease_owner().map(ToString::to_string),
        Some("wrong-token".to_string()),
        reclaimed.fence_version(),
        reclaimed.lease_expires_at(),
        reclaimed.next_attempt_at(),
    )
    .expect("valid wrong-token fixture");
    assert!(matches!(
        governance
            .update_test_step_fenced(&wrong_token, reclaimed.fence_version())
            .await,
        Err(data_repair::RepairError::LeaseLost)
    ));
    // Remove the recovery fixture from the claim queue; the real repair run
    // below remains the only executable step.
    let mut recovered_cleanup = reclaimed;
    recovered_cleanup.fail().expect("valid recovery cleanup");
    governance
        .insert_test_step(&recovered_cleanup)
        .await
        .expect("cleanup recovery fixture");

    let processing = Arc::new(SqliteProcessingStore::new(pool.clone()));
    let worker = RepairWorker {
        persistence: Arc::clone(&governance),
        handlers: Arc::new(ProcessingRepairRegistry::new(processing)),
        rule_registry: None,
        worker_id: "sqlite-governance-worker".to_string(),
        lease_duration_secs: 60,
        heartbeat_seconds: 5,
        max_attempts: 3,
    };
    assert!(worker.execute_one().await.expect("execute repair"));

    let finding = governance
        .load_finding(finding_id)
        .await
        .expect("read repaired finding")
        .expect("repaired finding exists");
    assert_eq!(finding.status(), FindingStatus::Repaired);

    let task_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM document_ai_tasks WHERE tenant_id=?1 AND job_id=?2 AND status='queued'",
    )
    .bind(tenant_id.to_string())
    .bind(job_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("read restored task");
    assert_eq!(task_count, 1);
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events WHERE tenant_id=?1 AND action='document_processing.ai_task_requeued'",
    )
    .bind(tenant_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("read repair audit");
    assert_eq!(audit_count, 1);
    let outbox_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM outbox_events WHERE tenant_id=?1 AND event_type='document.processing.waiting-for-ai.v1'",
    )
    .bind(tenant_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("read repair outbox");
    assert_eq!(outbox_count, 1);
    let run_status: String = sqlx::query_scalar("SELECT status FROM data_repair_runs WHERE id=?1")
        .bind(run.id().to_string())
        .fetch_one(&pool)
        .await
        .expect("read repair run");
    assert_eq!(run_status, "succeeded");
    let ledger_count: i64 =
        sqlx::query("SELECT COUNT(*) AS count FROM data_repair_events WHERE repair_run_id=?1")
            .bind(run.id().to_string())
            .fetch_one(&pool)
            .await
            .expect("read ledger")
            .get("count");
    assert_eq!(ledger_count, 1);
}

#[tokio::test]
async fn sqlite_ai_completion_preview_requires_current_local_evidence() -> anyhow::Result<()> {
    let (pool, tenant_id, job_id, _, actor_id) = processing_fixture().await;
    let registry =
        ProcessingRepairRegistry::new(Arc::new(SqliteProcessingStore::new(pool.clone())));
    let handler = registry
        .get("reconcile_ai_completion.v1", 1)
        .await
        .expect("existing repair");
    let command = RepairCommand {
        idempotency_key: "sqlite-local-preview".to_owned(),
        tenant_id,
        integrity_finding_id: Uuid::now_v7(),
        target: RepairTarget {
            resource_type: PROCESSING_JOB_RESOURCE.to_owned(),
            resource_id: job_id.to_string(),
            expected_resource_version: Some(1),
        },
        repair_type: "reconcile_ai_completion.v1".to_owned(),
        repair_version: 1,
        requested_by: actor_id,
        reason: "fixture with local completion evidence".to_owned(),
        batch_limit: 1,
    };
    let absent = handler.dry_run(&command).await?;
    assert!(!absent.executable);
    assert_eq!(absent.affected_count, 0);
    assert!(absent.expected_after_hash.is_none() && absent.conflict_reason.is_some());

    let candidate_id = Uuid::now_v7();
    let now = Utc::now();
    sqlx::query(
        "INSERT INTO document_extraction_candidates (id,tenant_id,job_id,schema_version,payload,evidence,provider,model,prompt_version,version,created_at)
         VALUES (?1,?2,?3,'document-extraction-v1',?4,'[]','fixture','fixture','fixture',1,?5)",
    )
    .bind(candidate_id.to_string()).bind(tenant_id.to_string()).bind(job_id.to_string())
    .bind(serde_json::json!({"content_revision": 1, "fields": []}).to_string())
    .bind(now.to_rfc3339()).execute(&pool).await?;
    sqlx::query(
        "INSERT INTO document_ai_tasks (id,tenant_id,job_id,step_kind,status,output_candidate_id,attempt_count,max_attempts,next_attempt_at,created_at,updated_at)
         VALUES (?1,?2,?3,'extract_fields','succeeded',?4,0,3,?5,?5,?5)",
    )
    .bind(Uuid::now_v7().to_string()).bind(tenant_id.to_string()).bind(job_id.to_string())
    .bind(candidate_id.to_string()).bind(now.to_rfc3339()).execute(&pool).await?;
    let ready = handler.dry_run(&command).await?;
    assert!(ready.executable && ready.expected_after_hash.is_some());
    assert_eq!(ready.affected_count, 1);
    assert!(ready.conflict_reason.is_none());

    // A completed task may not borrow a candidate from a different run.
    let other = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO document_processing_jobs (id,tenant_id,document_id,content_revision,request_key,status,current_step,attempt_count,max_attempts,next_attempt_at,version,created_by,created_at,updated_at)
         SELECT ?1,tenant_id,document_id,content_revision,'other-run',status,current_step,attempt_count,max_attempts,next_attempt_at,version,created_by,created_at,updated_at
         FROM document_processing_jobs WHERE id=?2 AND tenant_id=?3",
    ).bind(other.to_string()).bind(job_id.to_string()).bind(tenant_id.to_string()).execute(&pool).await?;
    sqlx::query("UPDATE document_extraction_candidates SET job_id=?1 WHERE id=?2")
        .bind(other.to_string())
        .bind(candidate_id.to_string())
        .execute(&pool)
        .await?;
    assert!(!handler.dry_run(&command).await?.executable);
    sqlx::query("UPDATE document_extraction_candidates SET job_id=?1 WHERE id=?2")
        .bind(job_id.to_string())
        .bind(candidate_id.to_string())
        .execute(&pool)
        .await?;
    assert!(handler.dry_run(&command).await?.executable);

    // Inject a revision mismatch after the successful preview: execution must re-read.
    sqlx::query("UPDATE document_extraction_candidates SET payload = ?1 WHERE id = ?2")
        .bind(serde_json::json!({"content_revision": 2, "fields": []}).to_string())
        .bind(candidate_id.to_string())
        .execute(&pool)
        .await?;
    let execution = handler
        .execute(
            &command,
            &RepairExecutionContext {
                run_id: Uuid::now_v7(),
                step_id: Uuid::now_v7(),
                worker_id: "sqlite-fixture-repair".to_owned(),
                fence_version: 1,
                lease_token: Uuid::now_v7().to_string(),
                now,
                lease_expires_at: now + chrono::Duration::minutes(1),
            },
        )
        .await;
    assert!(matches!(execution, Err(RepairError::Conflict)));
    let changed = handler.dry_run(&command).await?;
    assert!(!changed.executable && changed.expected_after_hash.is_none());
    assert_eq!(changed.affected_count, 0);
    let state: (String, String, i64) = sqlx::query_as(
        "SELECT status,current_step,version FROM document_processing_jobs WHERE id=?1",
    )
    .bind(job_id.to_string())
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        state,
        ("waiting_for_ai".to_owned(), "extract_fields".to_owned(), 1)
    );
    let effects: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT
            (SELECT COUNT(*) FROM outbox_events),
            (SELECT COUNT(*) FROM audit_events),
            (SELECT COUNT(*) FROM document_ai_tasks),
            (SELECT COUNT(*) FROM document_ai_tasks WHERE status IN ('queued','running','retry_scheduled'))",
    ).fetch_one(&pool).await?;
    assert_eq!(effects, (0, 0, 1, 0));
    Ok(())
}
