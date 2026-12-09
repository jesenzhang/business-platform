use audit::{
    AuditAction, AuditActor, AuditActorType, AuditAppendPort, AuditChainScope, AuditEvent,
    AuditQuery, AuditResource, AuditResult,
};
use audit_postgres::PostgresAuditStore;
use chrono::{DateTime, Utc};
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database in DATABASE_URL"]
async fn audit_hash_survives_postgres_timestamp_round_trip(
) -> Result<(), Box<dyn std::error::Error>> {
    let database_url = std::env::var("DATABASE_URL")?;
    let pool = PgPoolOptions::new()
        .connect(&database_url)
        .await
        .map_err(|_| "could not connect to the PostgreSQL fixture database")?;
    runtime_migration::MIGRATOR.run(&pool).await?;

    let tenant_id = Uuid::now_v7();
    let requested =
        DateTime::parse_from_rfc3339("2026-09-26T12:00:00.123456789Z")?.with_timezone(&Utc);
    let event = AuditEvent::new(
        Uuid::now_v7(),
        tenant_id,
        AuditActor {
            actor_type: AuditActorType::Service,
            actor_id: Uuid::now_v7(),
        },
        AuditAction::new("audit.precision-test")?,
        AuditResource::new("fixture", "timestamp")?,
        Uuid::now_v7(),
        None,
        None,
        None,
        None,
        AuditResult::Succeeded,
        None,
        None,
        None,
        Vec::new(),
        serde_json::json!({}),
        "audit.v1",
        requested,
    )?;
    assert_eq!(event.occurred_at(), requested);
    let store = PostgresAuditStore::new(pool);
    store.append(&event).await?;

    let stored = store
        .get(tenant_id, event.id())
        .await?
        .ok_or("missing audit event")?;
    assert_eq!(stored.occurred_at().timestamp_subsec_nanos(), 123_456_000);
    assert_eq!(stored.recorded_at().timestamp_subsec_nanos() % 1_000, 0);
    let scope = AuditChainScope {
        tenant_id,
        from: None,
        to: None,
    };
    let verification = store.verify_chain(scope).await?;
    assert!(
        verification.valid,
        "freshly appended audit hash failed verification"
    );
    assert_eq!(verification.verified_count, 1);
    assert_eq!(
        audit::hash_record(&stored)?,
        stored.record_hash().ok_or("missing audit hash")?
    );
    Ok(())
}
