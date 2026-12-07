use async_trait::async_trait;
use audit::{
    audit_chain_genesis, AuditAction, AuditActor, AuditActorType, AuditEvent, AuditResource,
    AuditResult,
};
use document::domain::{
    AggregateVersion, ContentRevision, DocumentMetadata, DocumentRevision,
    RehydrateDocumentMetadata,
};
use document::domain::{DocumentRepository, RepositoryError};
use document::ports::{
    ApplicationPortError, CreateDocumentResult, CreateDocumentUnitOfWork, ExpiredManagedUpload,
    ManagedUploadCleanupPort, PersistNewDocument,
};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

pub struct PostgresCreateDocumentUnitOfWork {
    pool: PgPool,
}

impl PostgresCreateDocumentUnitOfWork {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl CreateDocumentUnitOfWork for PostgresCreateDocumentUnitOfWork {
    async fn execute(
        &self,
        command: PersistNewDocument,
    ) -> Result<CreateDocumentResult, ApplicationPortError> {
        let mut transaction = self.pool.begin().await.map_err(map_sqlx_error)?;
        if let Some(existing) = read_receipt(&mut transaction, &command, true).await? {
            transaction.commit().await.map_err(map_sqlx_error)?;
            return Ok(existing);
        }
        consume_upload_reservation(&mut transaction, &command).await?;

        insert_document(&mut transaction, &command.document).await?;
        let initial_revision = command
            .document
            .initial_revision_with_sha256(command.initial_revision_sha256.as_deref())
            .map_err(|_| ApplicationPortError::Failed)?;
        insert_revision(&mut transaction, &initial_revision).await?;
        set_current_revision(&mut transaction, &command.document).await?;
        insert_audit(&mut transaction, &command.document).await?;
        insert_outbox(&mut transaction, &command.document).await?;
        insert_idempotency(&mut transaction, &command).await?;
        transaction.commit().await.map_err(map_sqlx_error)?;

        Ok(CreateDocumentResult {
            document: command.document,
            replayed: false,
        })
    }

    async fn reserve_managed(
        &self,
        command: PersistNewDocument,
    ) -> Result<(), ApplicationPortError> {
        let document = &command.document;
        let contract_id = document
            .managed_contract_id()
            .ok_or(ApplicationPortError::Failed)?;
        let written = sqlx::query(
            "INSERT INTO document_managed_upload_reservations
                (tenant_id, document_id, revision_id, contract_id, request_fingerprint, expires_at, cleanup_after)
             SELECT $1, $2, $3, $4, $5, deadline, deadline
             FROM (SELECT statement_timestamp() + interval '15 minutes' AS deadline) AS expiry
             WHERE NOT EXISTS (SELECT 1 FROM documents WHERE id = $2)
             ON CONFLICT DO NOTHING",
        )
        .bind(document.tenant_id())
        .bind(document.id())
        .bind(document.current_revision_id())
        .bind(contract_id)
        .bind(command.request_fingerprint)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        if written.rows_affected() != 1 {
            return Err(ApplicationPortError::Failed);
        }
        Ok(())
    }

    async fn replay_managed(
        &self,
        command: PersistNewDocument,
    ) -> Result<Option<CreateDocumentResult>, ApplicationPortError> {
        if command.document.managed_contract_id().is_none() {
            return Err(ApplicationPortError::Failed);
        }
        let mut transaction = self.pool.begin().await.map_err(map_sqlx_error)?;
        let outcome = read_receipt(&mut transaction, &command, false).await?;
        transaction.commit().await.map_err(map_sqlx_error)?;
        Ok(outcome)
    }
}

#[async_trait]
impl ManagedUploadCleanupPort for PostgresCreateDocumentUnitOfWork {
    async fn claim_expired_upload(
        &self,
    ) -> Result<Option<ExpiredManagedUpload>, ApplicationPortError> {
        let row = sqlx::query_as::<_, (Uuid, Uuid, Uuid)>(
            "WITH due AS (
                SELECT pending.document_id
                FROM document_managed_upload_reservations AS pending
                WHERE pending.expires_at <= statement_timestamp()
                    AND pending.cleanup_after <= statement_timestamp()
                    AND NOT EXISTS (SELECT 1 FROM documents WHERE documents.id = pending.document_id)
                ORDER BY pending.cleanup_after, pending.document_id
                LIMIT 1 FOR UPDATE SKIP LOCKED
             ) UPDATE document_managed_upload_reservations AS pending
             SET cleanup_after = statement_timestamp() + interval '1 minute'
             FROM due WHERE pending.document_id = due.document_id
             RETURNING pending.tenant_id, pending.document_id, pending.revision_id",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(row.map(
            |(tenant_id, document_id, revision_id)| ExpiredManagedUpload {
                tenant_id,
                document_id,
                revision_id,
            },
        ))
    }

    async fn complete_expired_upload(
        &self,
        attempt: ExpiredManagedUpload,
    ) -> Result<(), ApplicationPortError> {
        sqlx::query(
            "DELETE FROM document_managed_upload_reservations AS pending
             WHERE pending.tenant_id = $1 AND pending.document_id = $2 AND pending.revision_id = $3
               AND pending.expires_at <= clock_timestamp()
               AND NOT EXISTS (SELECT 1 FROM documents WHERE documents.id = pending.document_id)",
        )
        .bind(attempt.tenant_id)
        .bind(attempt.document_id)
        .bind(attempt.revision_id)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }
}

async fn consume_upload_reservation(
    connection: &mut PgConnection,
    command: &PersistNewDocument,
) -> Result<(), ApplicationPortError> {
    let document = &command.document;
    let Some(contract_id) = document.managed_contract_id() else {
        return Ok(());
    };
    let consumed = sqlx::query(
        "DELETE FROM document_managed_upload_reservations
         WHERE tenant_id = $1 AND document_id = $2 AND revision_id = $3
           AND contract_id = $4 AND request_fingerprint = $5 AND expires_at > clock_timestamp()",
    )
    .bind(document.tenant_id())
    .bind(document.id())
    .bind(document.current_revision_id())
    .bind(contract_id)
    .bind(&command.request_fingerprint)
    .execute(connection)
    .await
    .map_err(map_sqlx_error)?;
    if consumed.rows_affected() != 1 {
        return Err(ApplicationPortError::Failed);
    }
    Ok(())
}

async fn read_receipt(
    connection: &mut PgConnection,
    command: &PersistNewDocument,
    replace_expired: bool,
) -> Result<Option<CreateDocumentResult>, ApplicationPortError> {
    let tenant = command.document.tenant_id();
    let key = &command.idempotency_key;
    let lock = format!("{tenant}:{key}");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(lock)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    let existing = sqlx::query_as::<_, ExistingCreateRow>(
        "SELECT i.request_fingerprint, i.fingerprint_version,
                i.created_at <= clock_timestamp() - interval '24 hours' AS expired,
                d.id, d.tenant_id, d.original_filename, d.content_type,
                d.object_key, d.status, d.version, d.content_revision,
                d.current_revision_id, d.deletion_state, d.pre_trash_lifecycle,
                d.size_bytes, d.created_by, d.created_at, d.updated_at, d.managed_contract_id
         FROM document_idempotency i
         JOIN documents d ON d.id = i.document_id AND d.tenant_id = i.tenant_id
         WHERE i.tenant_id = $1 AND i.idempotency_key = $2",
    )
    .bind(tenant)
    .bind(key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    let Some(existing) = existing else {
        return Ok(None);
    };
    if existing.expired
        && existing.managed_contract_id.is_some()
        && command.document.managed_contract_id().is_some()
    {
        if replace_expired {
            sqlx::query(
                "DELETE FROM document_idempotency WHERE tenant_id=$1 AND idempotency_key=$2",
            )
            .bind(tenant)
            .bind(key)
            .execute(connection)
            .await
            .map_err(map_sqlx_error)?;
        }
        return Ok(None);
    }
    if existing.request_fingerprint != command.request_fingerprint
        || existing.fingerprint_version != command.fingerprint_version
    {
        return Err(ApplicationPortError::IdempotencyConflict);
    }
    let document = existing.into_document()?;
    if document.tenant_id() != tenant
        || document.managed_contract_id() != command.document.managed_contract_id()
    {
        return Err(ApplicationPortError::Failed);
    }
    Ok(Some(CreateDocumentResult {
        document,
        replayed: true,
    }))
}

#[derive(Debug, sqlx::FromRow)]
struct RepositoryDocumentRow {
    id: uuid::Uuid,
    tenant_id: uuid::Uuid,
    original_filename: String,
    content_type: String,
    object_key: String,
    status: String,
    version: i64,
    content_revision: i64,
    current_revision_id: Option<Uuid>,
    deletion_state: String,
    pre_trash_lifecycle: String,
    size_bytes: Option<i64>,
    created_by: uuid::Uuid,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
    managed_contract_id: Option<Uuid>,
}

impl RepositoryDocumentRow {
    fn into_document(self) -> Result<DocumentMetadata, RepositoryError> {
        let status = document::domain::DocumentStatus::try_from(self.status.as_str())
            .map_err(|_| RepositoryError::Failed)?;
        let lifecycle_state =
            document::domain::DocumentLifecycleState::try_from(self.pre_trash_lifecycle.as_str())
                .unwrap_or_else(|_| DocumentMetadata::legacy_states(status).0);
        let deletion_state =
            document::domain::DocumentDeletionState::try_from(self.deletion_state.as_str())
                .unwrap_or_else(|_| DocumentMetadata::legacy_states(status).1);
        let mut document = DocumentMetadata::rehydrate(RehydrateDocumentMetadata {
            id: self.id,
            tenant_id: self.tenant_id,
            original_filename: self.original_filename,
            content_type: self.content_type,
            object_key: self.object_key,
            status,
            aggregate_version: AggregateVersion::new(self.version)
                .map_err(|_| RepositoryError::Failed)?,
            content_revision: ContentRevision::new(self.content_revision)
                .map_err(|_| RepositoryError::Failed)?,
            current_revision_id: self.current_revision_id.ok_or(RepositoryError::Failed)?,
            lifecycle_state,
            deletion_state,
            pre_trash_lifecycle: lifecycle_state,
            size_bytes: self.size_bytes,
            created_by: self.created_by,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
        .map_err(|_| RepositoryError::Failed)?;
        if let Some(contract_id) = self.managed_contract_id {
            document
                .bind_managed_contract(contract_id)
                .map_err(|_| RepositoryError::Failed)?;
        }
        Ok(document)
    }
}

#[async_trait]
impl DocumentRepository for PostgresCreateDocumentUnitOfWork {
    async fn load(
        &self,
        tenant_id: uuid::Uuid,
        document_id: uuid::Uuid,
    ) -> Result<Option<DocumentMetadata>, RepositoryError> {
        sqlx::query_as::<_, RepositoryDocumentRow>(
            "SELECT id, tenant_id, original_filename, content_type, object_key, status, version, content_revision, current_revision_id, deletion_state, pre_trash_lifecycle, size_bytes, created_by, created_at, updated_at, managed_contract_id FROM documents WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id)
        .bind(document_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| RepositoryError::Unavailable)?
        .map(RepositoryDocumentRow::into_document)
        .transpose()
    }

    async fn save(
        &self,
        document: &DocumentMetadata,
        new_revision: Option<&DocumentRevision>,
        expected_version: AggregateVersion,
    ) -> Result<(), RepositoryError> {
        if let Some(revision) = new_revision {
            validate_new_revision(document, revision)?;
        }
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| RepositoryError::Unavailable)?;
        let persisted_current_revision_id = if new_revision.is_some() {
            None
        } else {
            Some(document.current_revision_id())
        };
        let result = sqlx::query(
            "UPDATE documents SET original_filename = $1, content_type = $2, object_key = $3, status = $4, version = $5, content_revision = $6, current_revision_id = $7, deletion_state = $8, pre_trash_lifecycle = $9, size_bytes = $10, updated_at = $11 WHERE tenant_id = $12 AND id = $13 AND version = $14",
        )
        .bind(document.original_filename())
        .bind(document.content_type())
        .bind(document.object_key())
        .bind(document.status().as_str())
        .bind(document.aggregate_version().value())
        .bind(document.content_revision().value())
        .bind(persisted_current_revision_id)
        .bind(document.deletion_state().as_str())
        .bind(document.lifecycle_state().as_str())
        .bind(document.size_bytes())
        .bind(document.updated_at())
        .bind(document.tenant_id())
        .bind(document.id())
        .bind(expected_version.value())
        .execute(&mut *transaction)
        .await
        .map_err(|_| RepositoryError::Unavailable)?;
        if result.rows_affected() != 1 {
            return Err(RepositoryError::Conflict);
        }
        if let Some(revision) = new_revision {
            insert_revision(&mut transaction, revision)
                .await
                .map_err(map_revision_repository_error)?;
            set_current_revision(&mut transaction, document)
                .await
                .map_err(|_| RepositoryError::Unavailable)?;
        }
        transaction
            .commit()
            .await
            .map_err(|_| RepositoryError::Unavailable)?;
        Ok(())
    }
}

#[derive(Debug, sqlx::FromRow)]
struct ExistingCreateRow {
    request_fingerprint: String,
    fingerprint_version: i16,
    expired: bool,
    id: uuid::Uuid,
    tenant_id: uuid::Uuid,
    original_filename: String,
    content_type: String,
    object_key: String,
    status: String,
    version: i64,
    content_revision: i64,
    current_revision_id: Option<Uuid>,
    deletion_state: String,
    pre_trash_lifecycle: String,
    size_bytes: Option<i64>,
    created_by: uuid::Uuid,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
    managed_contract_id: Option<Uuid>,
}

impl ExistingCreateRow {
    fn into_document(self) -> Result<DocumentMetadata, ApplicationPortError> {
        let status = document::domain::DocumentStatus::try_from(self.status.as_str())
            .map_err(|_| ApplicationPortError::Failed)?;
        let lifecycle_state =
            document::domain::DocumentLifecycleState::try_from(self.pre_trash_lifecycle.as_str())
                .unwrap_or_else(|_| DocumentMetadata::legacy_states(status).0);
        let deletion_state =
            document::domain::DocumentDeletionState::try_from(self.deletion_state.as_str())
                .unwrap_or_else(|_| DocumentMetadata::legacy_states(status).1);
        let mut document = DocumentMetadata::rehydrate(RehydrateDocumentMetadata {
            id: self.id,
            tenant_id: self.tenant_id,
            original_filename: self.original_filename,
            content_type: self.content_type,
            object_key: self.object_key,
            status,
            aggregate_version: AggregateVersion::new(self.version)
                .map_err(|_| ApplicationPortError::Failed)?,
            content_revision: ContentRevision::new(self.content_revision)
                .map_err(|_| ApplicationPortError::Failed)?,
            current_revision_id: self
                .current_revision_id
                .ok_or(ApplicationPortError::Failed)?,
            lifecycle_state,
            deletion_state,
            pre_trash_lifecycle: lifecycle_state,
            size_bytes: self.size_bytes,
            created_by: self.created_by,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
        .map_err(|_| ApplicationPortError::Failed)?;
        if let Some(contract_id) = self.managed_contract_id {
            document
                .bind_managed_contract(contract_id)
                .map_err(|_| ApplicationPortError::Failed)?;
        }
        Ok(document)
    }
}

async fn insert_document(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    document: &DocumentMetadata,
) -> Result<(), ApplicationPortError> {
    sqlx::query(
        r"
        INSERT INTO documents
            (id, tenant_id, original_filename, content_type, object_key,
             status, version, content_revision, current_revision_id,
             deletion_state, pre_trash_lifecycle, size_bytes, created_by,
             created_at, updated_at, managed_contract_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
        ",
    )
    .bind(document.id())
    .bind(document.tenant_id())
    .bind(document.original_filename())
    .bind(document.content_type())
    .bind(document.object_key())
    .bind(document.status().as_str())
    .bind(document.version())
    .bind(document.content_revision().value())
    // The document and its first immutable revision have circular foreign
    // keys. Insert the document with a temporary NULL, then bind the
    // revision after its row exists within this same transaction.
    .bind(None::<Uuid>)
    .bind(document.deletion_state().as_str())
    .bind(document.lifecycle_state().as_str())
    .bind(document.size_bytes())
    .bind(document.created_by())
    .bind(document.created_at())
    .bind(document.updated_at())
    .bind(document.managed_contract_id())
    .execute(&mut **transaction)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn insert_revision(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    revision: &DocumentRevision,
) -> Result<(), ApplicationPortError> {
    sqlx::query(
        r"INSERT INTO document_revisions
          (id, tenant_id, document_id, revision_no, parent_revision_id,
           source_object_ref, sha256, content_type, size_bytes, original_filename,
           created_by, created_at, change_reason)
          VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
    )
    .bind(revision.id())
    .bind(revision.tenant_id())
    .bind(revision.document_id())
    .bind(revision.revision_no())
    .bind(revision.parent_revision_id())
    .bind(revision.source_object_ref())
    .bind(revision.sha256())
    .bind(revision.content_type())
    .bind(revision.size_bytes())
    .bind(revision.original_filename())
    .bind(revision.created_by())
    .bind(revision.created_at())
    .bind(revision.change_reason())
    .execute(&mut **transaction)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn set_current_revision(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    document: &DocumentMetadata,
) -> Result<(), ApplicationPortError> {
    let result = sqlx::query(
        "UPDATE documents SET current_revision_id = $1 WHERE tenant_id = $2 AND id = $3",
    )
    .bind(document.current_revision_id())
    .bind(document.tenant_id())
    .bind(document.id())
    .execute(&mut **transaction)
    .await
    .map_err(map_sqlx_error)?;
    if result.rows_affected() != 1 {
        return Err(ApplicationPortError::Failed);
    }
    Ok(())
}

fn validate_new_revision(
    document: &DocumentMetadata,
    revision: &DocumentRevision,
) -> Result<(), RepositoryError> {
    if revision.tenant_id() != document.tenant_id()
        || revision.document_id() != document.id()
        || revision.id() != document.current_revision_id()
        || revision.revision_no() != document.content_revision().value()
        || revision.revision_no() <= 1
    {
        return Err(RepositoryError::Failed);
    }
    Ok(())
}

fn map_revision_repository_error(error: ApplicationPortError) -> RepositoryError {
    match error {
        ApplicationPortError::Unavailable => RepositoryError::Unavailable,
        ApplicationPortError::IdempotencyConflict | ApplicationPortError::Failed => {
            RepositoryError::Failed
        }
    }
}

async fn insert_audit(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    document: &DocumentMetadata,
) -> Result<(), ApplicationPortError> {
    let occurred_at = chrono::Utc::now();
    let action = AuditAction::new("document.created").map_err(|_| ApplicationPortError::Failed)?;
    let resource = AuditResource::new("document", document.id().to_string())
        .map_err(|_| ApplicationPortError::Failed)?;
    let details = if let Some(contract_id) = document.managed_contract_id() {
        serde_json::json!({"contract_id": contract_id, "content_revision": 1})
    } else {
        serde_json::json!({
            "original_filename": document.original_filename(),
            "content_type": document.content_type(),
            "content_revision": document.content_revision().value(),
        })
    };
    let event = AuditEvent::new(
        uuid::Uuid::now_v7(),
        document.tenant_id(),
        AuditActor {
            actor_type: AuditActorType::User,
            actor_id: document.created_by(),
        },
        action,
        resource,
        uuid::Uuid::now_v7(),
        None,
        None,
        None,
        None,
        AuditResult::Succeeded,
        None,
        None,
        None,
        vec!["content_type".to_string(), "original_filename".to_string()],
        details,
        "audit.v1",
        occurred_at,
    )
    .map_err(|_| ApplicationPortError::Failed)?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(document.tenant_id().to_string())
        .execute(&mut **transaction)
        .await
        .map_err(map_sqlx_error)?;
    let previous = sqlx::query_scalar::<_, Option<String>>(
        "SELECT record_hash FROM audit_events WHERE tenant_id=$1 AND chain_version=1 ORDER BY stream_sequence DESC LIMIT 1",
    )
    .bind(document.tenant_id())
    .fetch_optional(&mut **transaction)
    .await
    .map_err(map_sqlx_error)?
    .flatten()
    .unwrap_or_else(|| audit_chain_genesis(document.tenant_id()));
    let sequence = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(MAX(stream_sequence),0)+1 FROM audit_events WHERE tenant_id=$1",
    )
    .bind(document.tenant_id())
    .fetch_one(&mut **transaction)
    .await
    .map_err(map_sqlx_error)?;
    let event = event
        .with_microsecond_chain_metadata(sequence, chrono::Utc::now(), 1, Some(previous))
        .map_err(|_| ApplicationPortError::Failed)?;
    sqlx::query("INSERT INTO audit_events (id,tenant_id,user_id,action,resource_type,resource_id,details,created_at,occurred_at,recorded_at,stream_sequence,chain_version,operation_id,actor_type,actor_id,result,changed_fields,schema_version,previous_hash,record_hash) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19)")
        .bind(event.id())
        .bind(event.tenant_id())
        .bind(document.created_by())
        .bind(event.action().as_str())
        .bind(&event.resource().resource_type)
        .bind(&event.resource().resource_id)
        .bind(event.details())
        .bind(event.occurred_at())
        .bind(event.recorded_at())
        .bind(event.stream_sequence())
        .bind(event.chain_version())
        .bind(event.operation_id())
        .bind("user")
        .bind(event.actor().actor_id)
        .bind("succeeded")
        .bind(serde_json::to_value(event.changed_fields()).map_err(|_| ApplicationPortError::Failed)?)
        .bind(event.schema_version())
        .bind(event.previous_hash())
        .bind(event.record_hash())
        .execute(&mut **transaction)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

async fn insert_outbox(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    document: &DocumentMetadata,
) -> Result<(), ApplicationPortError> {
    let (event_type, payload) = if let Some(contract_id) = document.managed_contract_id() {
        (
            "document.contract-source.created.v1",
            serde_json::json!({"document_id": document.id(), "contract_id": contract_id, "revision_id": document.current_revision_id()}),
        )
    } else {
        (
            "document.created",
            serde_json::json!({
                "document_id": document.id(),
                "original_filename": document.original_filename(),
                "content_type": document.content_type(),
                "object_key": document.object_key(),
                "created_by": document.created_by(),
            }),
        )
    };
    sqlx::query(
        r"INSERT INTO outbox_events
           (event_id, event_type, tenant_id, aggregate_id, aggregate_type,
            payload, schema_version, occurred_at, published)
           VALUES ($1, $2, $3, $4, 'document', $5, 'v1', $6, FALSE)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(event_type)
    .bind(document.tenant_id().to_string())
    .bind(document.id().to_string())
    .bind(payload)
    .bind(chrono::Utc::now())
    .execute(&mut **transaction)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn insert_idempotency(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    command: &PersistNewDocument,
) -> Result<(), ApplicationPortError> {
    sqlx::query(
        r"
        INSERT INTO document_idempotency
            (tenant_id, idempotency_key, request_fingerprint, fingerprint_version, document_id)
        VALUES ($1, $2, $3, $4, $5)
        ",
    )
    .bind(command.document.tenant_id())
    .bind(&command.idempotency_key)
    .bind(&command.request_fingerprint)
    .bind(command.fingerprint_version)
    .bind(command.document.id())
    .execute(&mut **transaction)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

#[allow(clippy::needless_pass_by_value)]
fn map_sqlx_error(error: sqlx::Error) -> ApplicationPortError {
    match error {
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_) => {
            ApplicationPortError::Unavailable
        }
        _ => ApplicationPortError::Failed,
    }
}
