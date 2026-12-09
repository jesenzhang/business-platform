use std::sync::Arc;

use document::ports::{ApplicationPortError, CreateDocumentUnitOfWork, PersistNewDocument};

#[tokio::test]
async fn sqlite_satisfies_shared_document_persistence_contract() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await;
    let Ok(pool) = pool else { unreachable!() };
    assert!(document_sqlite::MIGRATOR.run(&pool).await.is_ok());

    let result = document_persistence_contracts::verify_document_persistence_contract(
        Arc::new(document_sqlite::SqliteCreateDocumentUnitOfWork::new(
            pool.clone(),
        )),
        Arc::new(document_sqlite::SqliteDocumentDetailQuery::new(
            pool.clone(),
        )),
        Arc::new(document_sqlite::SqliteDocumentListQuery::new(pool)),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
}

#[tokio::test]
async fn sqlite_rolls_back_the_document_when_atomic_side_effect_fails() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await;
    let Ok(pool) = pool else { unreachable!() };
    assert!(document_sqlite::MIGRATOR.run(&pool).await.is_ok());
    assert!(sqlx::query("DROP TABLE outbox_events")
        .execute(&pool)
        .await
        .is_ok());
    let tenant = uuid::Uuid::now_v7();
    let document = document::domain::DocumentMetadata::create(
        tenant,
        "rollback.pdf".to_string(),
        "application/pdf".to_string(),
        "uploads/rollback.pdf".to_string(),
        uuid::Uuid::now_v7(),
        Some(1),
    );
    let Ok(document) = document else {
        unreachable!()
    };
    let command = document::ports::PersistNewDocument {
        document: document.clone(),
        idempotency_key: "rollback".to_string(),
        request_fingerprint: "rollback".to_string(),
        fingerprint_version: 1,
        initial_revision_sha256: None,
    };
    let adapter = document_sqlite::SqliteCreateDocumentUnitOfWork::new(pool.clone());
    let result = document::ports::CreateDocumentUnitOfWork::execute(&adapter, command).await;
    assert!(result.is_err());
    let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM documents WHERE id = ?1")
        .bind(document.id().to_string())
        .fetch_one(&pool)
        .await;
    assert_eq!(count.ok(), Some(0));
}

#[tokio::test]
async fn sqlite_rejects_replay_with_a_misbound_tenant() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await;
    let Ok(pool) = pool else { unreachable!() };
    assert!(document_sqlite::MIGRATOR.run(&pool).await.is_ok());
    let store = document_sqlite::SqliteCreateDocumentUnitOfWork::new(pool.clone());
    let user = uuid::Uuid::now_v7();
    let command_for = |tenant| {
        let document = document::domain::DocumentMetadata::create(
            tenant,
            "tenant-binding.pdf".to_owned(),
            "application/pdf".to_owned(),
            "uploads/tenant-binding.pdf".to_owned(),
            user,
            Some(1),
        );
        let Ok(document) = document else {
            unreachable!()
        };
        PersistNewDocument {
            document,
            idempotency_key: "tenant-binding".to_owned(),
            request_fingerprint: "a".repeat(64),
            fingerprint_version: 1,
            initial_revision_sha256: None,
        }
    };
    let foreign = command_for(uuid::Uuid::now_v7());
    let tenant = uuid::Uuid::now_v7();
    let local = command_for(tenant);
    assert!(store.execute(foreign.clone()).await.is_ok());
    assert!(store.execute(local.clone()).await.is_ok());

    // The legacy FK checks the document ID but cannot enforce its tenant.
    let update =
        sqlx::query("UPDATE document_idempotency SET document_id = ?1 WHERE tenant_id = ?2")
            .bind(foreign.document.id().to_string())
            .bind(tenant.to_string())
            .execute(&pool)
            .await;
    assert!(update.is_ok_and(|result| result.rows_affected() == 1));

    let new_id = command_for(tenant);
    let counts_query = "SELECT (SELECT COUNT(*) FROM documents), \
        (SELECT COUNT(*) FROM document_revisions), (SELECT COUNT(*) FROM audit_events), \
        (SELECT COUNT(*) FROM outbox_events), (SELECT COUNT(*) FROM document_idempotency)";
    let before = sqlx::query_as::<_, (i64, i64, i64, i64, i64)>(counts_query)
        .fetch_one(&pool)
        .await;
    assert_eq!(
        store.execute(new_id).await,
        Err(ApplicationPortError::Failed)
    );
    let after = sqlx::query_as::<_, (i64, i64, i64, i64, i64)>(counts_query)
        .fetch_one(&pool)
        .await;
    assert_eq!(before.ok(), Some((2, 2, 2, 2, 2)));
    assert_eq!(after.ok(), Some((2, 2, 2, 2, 2)));
}
