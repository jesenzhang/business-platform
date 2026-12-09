#![allow(clippy::expect_used)]

use std::sync::Arc;

use document::ports::{ApplicationPortError, CreateDocumentUnitOfWork, PersistNewDocument};

#[tokio::test]
#[ignore = "requires PostgreSQL"]
async fn postgres_satisfies_shared_document_persistence_contract() {
    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL must be set when running the PostgreSQL query contract");
    let pool = sqlx::PgPool::connect(&database_url).await;
    let Ok(pool) = pool else { unreachable!() };
    assert!(runtime_migration::MIGRATOR.run(&pool).await.is_ok());

    // The harness runs each fixture under a fresh random tenant, so it cannot
    // clean its own rows from inside the adapter-agnostic contract. This test
    // is the composition root that knows both the harness and the database, so
    // it snapshots the outbox before the run and deletes exactly the rows the
    // harness added afterwards. The contract suite runs targets sequentially
    // against a dedicated database (the CI contract-test job), so the harness
    // is the only writer inside this window. Documents themselves are retained
    // per the PLAN-0008 immutability precedent in business-api
    // documents_postgres tests.
    let before: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT event_id FROM outbox_events")
        .fetch_all(&pool)
        .await
        .expect("snapshot outbox");
    let result = document_persistence_contracts::verify_document_persistence_contract(
        Arc::new(document_postgres::PostgresCreateDocumentUnitOfWork::new(
            pool.clone(),
        )),
        Arc::new(document_postgres::PostgresDocumentDetailQuery::new(
            pool.clone(),
        )),
        Arc::new(document_postgres::PostgresDocumentListQuery::new(
            pool.clone(),
        )),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");

    let cleanup = sqlx::query("DELETE FROM outbox_events WHERE NOT (event_id = ANY($1))")
        .bind(&before)
        .execute(&pool)
        .await;
    assert!(
        cleanup
            .as_ref()
            .is_ok_and(|report| report.rows_affected() >= 1),
        "harness outbox cleanup: {cleanup:?}"
    );

    let connection = pool.acquire().await;
    let Ok(mut connection) = connection else {
        unreachable!()
    };
    // Earlier targets insert and delete documents on this shared table, which
    // can leave the planner statistics stale enough to flip this index
    // assertion. Refresh them so the assertion measures the schema, not the
    // accumulated history of whichever targets ran before it.
    assert!(sqlx::query("ANALYZE documents")
        .execute(&mut *connection)
        .await
        .is_ok());
    assert!(sqlx::query("SET enable_seqscan = off")
        .execute(&mut *connection)
        .await
        .is_ok());
    let plan = sqlx::query_scalar::<_, String>(
        "EXPLAIN SELECT id FROM documents WHERE tenant_id = $1 AND (created_at, id) < ($2, $3) ORDER BY created_at DESC, id DESC LIMIT 51",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(chrono::Utc::now())
    .bind(uuid::Uuid::now_v7())
    .fetch_all(&mut *connection)
    .await;
    let Ok(plan) = plan else { unreachable!() };
    assert!(plan.join(" ").contains("idx_documents_tenant_created_id"));
}

#[tokio::test]
#[ignore = "requires PostgreSQL"]
async fn postgres_rejects_replay_with_a_misbound_tenant() {
    let database_url =
        std::env::var("DATABASE_URL").expect("DATABASE_URL must point to a test database");
    let pool = sqlx::PgPool::connect(&database_url)
        .await
        .expect("connect to the test database");
    runtime_migration::MIGRATOR
        .run(&pool)
        .await
        .expect("apply PostgreSQL Document fixture migrations");
    let store = document_postgres::PostgresCreateDocumentUnitOfWork::new(pool.clone());
    let user = uuid::Uuid::now_v7();
    let command_for = |tenant| PersistNewDocument {
        document: document::domain::DocumentMetadata::create(
            tenant,
            "tenant-binding.pdf".to_owned(),
            "application/pdf".to_owned(),
            "uploads/tenant-binding.pdf".to_owned(),
            user,
            Some(1),
        )
        .expect("build a Document fixture"),
        idempotency_key: "tenant-binding".to_owned(),
        request_fingerprint: "a".repeat(64),
        fingerprint_version: 1,
        initial_revision_sha256: None,
    };
    let foreign_tenant = uuid::Uuid::now_v7();
    let foreign = command_for(foreign_tenant);
    let tenant = uuid::Uuid::now_v7();
    let local = command_for(tenant);
    assert!(store.execute(foreign.clone()).await.is_ok());
    assert!(store.execute(local.clone()).await.is_ok());

    // The legacy FK checks the document ID but cannot enforce its tenant.
    let update =
        sqlx::query("UPDATE document_idempotency SET document_id = $1 WHERE tenant_id = $2")
            .bind(foreign.document.id())
            .bind(tenant)
            .execute(&pool)
            .await
            .expect("write malformed fixture association");
    assert_eq!(update.rows_affected(), 1);
    let replay = store.execute(command_for(tenant)).await;

    let counts = sqlx::query_as::<_, (i64, i64, i64, i64, i64)>(
        "SELECT (SELECT COUNT(*) FROM documents WHERE tenant_id = $1), \
         (SELECT COUNT(*) FROM document_revisions WHERE tenant_id = $1), \
         (SELECT COUNT(*) FROM audit_events WHERE tenant_id = $1), \
         (SELECT COUNT(*) FROM outbox_events WHERE tenant_id = $1::uuid::text), \
         (SELECT COUNT(*) FROM document_idempotency WHERE tenant_id = $1)",
    )
    .bind(tenant)
    .fetch_one(&pool)
    .await
    .expect("read side effects for the test tenant");
    sqlx::query("UPDATE document_idempotency SET document_id = $1 WHERE tenant_id = $2")
        .bind(local.document.id())
        .bind(tenant)
        .execute(&pool)
        .await
        .expect("restore the fixture association");
    // Later CI suites expect no undispatched events from earlier tenants.
    sqlx::query("DELETE FROM outbox_events WHERE tenant_id = ANY($1)")
        .bind([tenant.to_string(), foreign_tenant.to_string()].as_slice())
        .execute(&pool)
        .await
        .expect("remove test outbox events");
    assert_eq!(replay, Err(ApplicationPortError::Failed));
    assert_eq!(counts, (1, 1, 1, 1, 1));
}
