use async_trait::async_trait;
use audit::{AuditAction, AuditActor, AuditActorType, AuditEvent, AuditResource, AuditResult};
use chrono::{DateTime, Utc};
use document::domain::{
    AggregateVersion, ContentRevision, DocumentMetadata, DocumentRevision, DocumentStatus,
    RehydrateDocumentMetadata,
};
use document::domain::{DocumentRepository, RepositoryError};
use document::ports::{
    ApplicationPortError, CreateDocumentResult, CreateDocumentUnitOfWork, ExpiredManagedUpload,
    ManagedUploadCleanupPort, PersistNewDocument,
};
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

pub struct SqliteCreateDocumentUnitOfWork {
    pool: SqlitePool,
    deterministic_event_time: Option<DateTime<Utc>>,
    unified_audit: bool,
}

impl SqliteCreateDocumentUnitOfWork {
    #[must_use]
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            deterministic_event_time: None,
            unified_audit: false,
        }
    }

    /// Use the installed platform audit catalog in the composed API.
    #[must_use]
    pub fn with_unified_audit(pool: SqlitePool) -> Self {
        Self {
            unified_audit: true,
            ..Self::new(pool)
        }
    }

    /// Build a create adapter whose audit/outbox timestamps and identities are
    /// derived from the caller's deterministic document identity.
    #[must_use]
    pub fn new_for_rehearsal(pool: SqlitePool, event_time: DateTime<Utc>) -> Self {
        Self {
            pool,
            deterministic_event_time: Some(event_time),
            unified_audit: false,
        }
    }

    /// Verify every deterministic audit/outbox value emitted by a rehearsal
    /// create. This is intentionally adapter-owned because those records are
    /// persistence facts, not Document domain state.
    #[allow(clippy::cmp_owned, clippy::too_many_lines)]
    pub async fn verify_rehearsal_events(
        &self,
        document: &DocumentMetadata,
    ) -> Result<(), ApplicationPortError> {
        let event_time = self
            .deterministic_event_time
            .ok_or(ApplicationPortError::Failed)?;
        let audit = sqlx::query_as::<
            _,
            (
                String,
                String,
                String,
                String,
                String,
                String,
                String,
                String,
                String,
                String,
                String,
                String,
                String,
                String,
                Option<String>,
                String,
            ),
        >(
            "SELECT tenant_id, user_id, action, resource_type, resource_id,
                    details, created_at, occurred_at, operation_id, actor_type,
                    actor_id, result, changed_fields, schema_version,
                    previous_hash, record_hash
             FROM audit_events WHERE id = ?1",
        )
        .bind(document.id().to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(map_error)?
        .ok_or(ApplicationPortError::Failed)?;
        let action =
            AuditAction::new("document.created").map_err(|_| ApplicationPortError::Failed)?;
        let resource = AuditResource::new("document", document.id().to_string())
            .map_err(|_| ApplicationPortError::Failed)?;
        let expected = AuditEvent::new(
            document.id(),
            document.tenant_id(),
            AuditActor {
                actor_type: AuditActorType::User,
                actor_id: document.created_by(),
            },
            action,
            resource,
            document.current_revision_id(),
            None,
            None,
            None,
            None,
            AuditResult::Succeeded,
            None,
            None,
            None,
            vec!["content_type".to_string(), "original_filename".to_string()],
            serde_json::json!({
                "original_filename": document.original_filename(),
                "content_type": document.content_type(),
                "content_revision": document.content_revision().value(),
            }),
            "audit.v1",
            event_time,
        )
        .map_err(|_| ApplicationPortError::Failed)?
        .with_chain(audit.14.clone())
        .map_err(|_| ApplicationPortError::Failed)?;
        if audit.0 != expected.tenant_id().to_string()
            || audit.1 != document.created_by().to_string()
            || audit.2 != expected.action().as_str()
            || audit.3 != expected.resource().resource_type
            || audit.4 != expected.resource().resource_id
            || audit.5 != expected.details().to_string()
            || audit.6 != expected.occurred_at().to_rfc3339()
            || audit.7 != expected.occurred_at().to_rfc3339()
            || audit.8 != expected.operation_id().to_string()
            || audit.9 != "user"
            || audit.10 != expected.actor().actor_id.to_string()
            || audit.11 != "succeeded"
            || audit.12
                != serde_json::to_string(expected.changed_fields())
                    .map_err(|_| ApplicationPortError::Failed)?
            || audit.13 != expected.schema_version()
            || audit.14 != expected.previous_hash().map(ToOwned::to_owned)
            || audit.15.as_str() != expected.record_hash().unwrap_or_default()
        {
            return Err(ApplicationPortError::Failed);
        }
        if let Some(previous_hash) = audit.14.as_deref() {
            let previous_exists = sqlx::query_scalar::<_, i64>(
                "SELECT 1 FROM audit_events WHERE tenant_id = ?1 AND record_hash = ?2 LIMIT 1",
            )
            .bind(document.tenant_id().to_string())
            .bind(previous_hash)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_error)?
            .is_some();
            if !previous_exists {
                return Err(ApplicationPortError::Failed);
            }
        }

        let outbox = sqlx::query_as::<_, (String, String, String, String, String, String, String)>(
            "SELECT event_type, tenant_id, aggregate_id, aggregate_type,
                    payload, schema_version, occurred_at
             FROM outbox_events WHERE event_id = ?1",
        )
        .bind(document.id().to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(map_error)?
        .ok_or(ApplicationPortError::Failed)?;
        let payload = serde_json::json!({
            "document_id": document.id(),
            "original_filename": document.original_filename(),
        })
        .to_string();
        if outbox.0 != "document.created"
            || outbox.1 != document.tenant_id().to_string()
            || outbox.2 != document.id().to_string()
            || outbox.3 != "document"
            || outbox.4 != payload
            || outbox.5 != "v1"
            || outbox.6 != event_time.to_rfc3339()
        {
            return Err(ApplicationPortError::Failed);
        }
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
struct ExistingCreateRow {
    request_fingerprint: String,
    fingerprint_version: i64,
    expired: bool,
    id: String,
    tenant_id: String,
    original_filename: String,
    content_type: String,
    object_key: String,
    status: String,
    version: i64,
    content_revision: i64,
    current_revision_id: Option<String>,
    deletion_state: String,
    pre_trash_lifecycle: String,
    size_bytes: Option<i64>,
    created_by: String,
    created_at: String,
    updated_at: String,
    managed_contract_id: Option<String>,
}

#[async_trait]
impl CreateDocumentUnitOfWork for SqliteCreateDocumentUnitOfWork {
    async fn execute(
        &self,
        command: PersistNewDocument,
    ) -> Result<CreateDocumentResult, ApplicationPortError> {
        // BEGIN IMMEDIATE obtains the database writer reservation before the
        // idempotency read. This protects retries across independent adapter
        // instances, not merely calls sharing one Rust object.
        let mut connection = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(map_error)?;
        let result = execute_in_transaction(
            &mut connection,
            command,
            self.deterministic_event_time,
            self.unified_audit,
        )
        .await?;
        connection.commit().await.map_err(map_error)?;
        Ok(result)
    }

    async fn reserve_managed(
        &self,
        command: PersistNewDocument,
    ) -> Result<(), ApplicationPortError> {
        let document = &command.document;
        let contract_id = document
            .managed_contract_id()
            .ok_or(ApplicationPortError::Failed)?;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(map_error)?;
        let written = sqlx::query(
            "INSERT INTO document_managed_upload_reservations
                (tenant_id, document_id, revision_id, contract_id, request_fingerprint, expires_at, cleanup_after)
             SELECT ?1, ?2, ?3, ?4, ?5, unixepoch() + 900, unixepoch() + 900
             WHERE NOT EXISTS (SELECT 1 FROM documents WHERE id = ?2)
             ON CONFLICT DO NOTHING",
        )
        .bind(document.tenant_id().to_string())
        .bind(document.id().to_string())
        .bind(document.current_revision_id().to_string())
        .bind(contract_id.to_string())
        .bind(command.request_fingerprint)
        .execute(&mut *tx)
        .await
        .map_err(map_error)?;
        if written.rows_affected() != 1 {
            return Err(ApplicationPortError::Failed);
        }
        tx.commit().await.map_err(map_error)
    }

    async fn replay_managed(
        &self,
        command: PersistNewDocument,
    ) -> Result<Option<CreateDocumentResult>, ApplicationPortError> {
        if command.document.managed_contract_id().is_none() {
            return Err(ApplicationPortError::Failed);
        }
        let mut connection = self.pool.acquire().await.map_err(map_error)?;
        read_receipt(&mut connection, &command, false).await
    }
}

#[async_trait]
impl ManagedUploadCleanupPort for SqliteCreateDocumentUnitOfWork {
    async fn claim_expired_upload(
        &self,
    ) -> Result<Option<ExpiredManagedUpload>, ApplicationPortError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(map_error)?;
        let row = sqlx::query_as::<_, (String, String, String)>(
            "UPDATE document_managed_upload_reservations SET cleanup_after = unixepoch() + 60
             WHERE document_id = (
                SELECT pending.document_id
                FROM document_managed_upload_reservations AS pending
                WHERE pending.expires_at <= unixepoch() AND pending.cleanup_after <= unixepoch()
                    AND NOT EXISTS (SELECT 1 FROM documents WHERE documents.id = pending.document_id)
                ORDER BY pending.cleanup_after, pending.document_id LIMIT 1
             ) RETURNING tenant_id, document_id, revision_id",
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        let parse_id =
            |value: &str| Uuid::parse_str(value).map_err(|_| ApplicationPortError::Failed);
        row.map(|(tenant_id, document_id, revision_id)| {
            Ok(ExpiredManagedUpload {
                tenant_id: parse_id(&tenant_id)?,
                document_id: parse_id(&document_id)?,
                revision_id: parse_id(&revision_id)?,
            })
        })
        .transpose()
    }

    async fn complete_expired_upload(
        &self,
        attempt: ExpiredManagedUpload,
    ) -> Result<(), ApplicationPortError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(map_error)?;
        sqlx::query(
            "DELETE FROM document_managed_upload_reservations
             WHERE tenant_id = ?1 AND document_id = ?2 AND revision_id = ?3
               AND expires_at <= unixepoch()
               AND NOT EXISTS (SELECT 1 FROM documents WHERE documents.id = document_managed_upload_reservations.document_id)",
        )
        .bind(attempt.tenant_id.to_string())
        .bind(attempt.document_id.to_string())
        .bind(attempt.revision_id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(map_error)?;
        tx.commit().await.map_err(map_error)
    }
}

async fn consume_upload_reservation(
    connection: &mut SqliteConnection,
    command: &PersistNewDocument,
) -> Result<(), ApplicationPortError> {
    let document = &command.document;
    let Some(contract_id) = document.managed_contract_id() else {
        return Ok(());
    };
    let consumed = sqlx::query(
        "DELETE FROM document_managed_upload_reservations
         WHERE tenant_id = ?1 AND document_id = ?2 AND revision_id = ?3
           AND contract_id = ?4 AND request_fingerprint = ?5 AND expires_at > unixepoch()",
    )
    .bind(document.tenant_id().to_string())
    .bind(document.id().to_string())
    .bind(document.current_revision_id().to_string())
    .bind(contract_id.to_string())
    .bind(&command.request_fingerprint)
    .execute(connection)
    .await
    .map_err(map_error)?;
    if consumed.rows_affected() != 1 {
        return Err(ApplicationPortError::Failed);
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct RepositoryDocumentRow {
    id: String,
    tenant_id: String,
    original_filename: String,
    content_type: String,
    object_key: String,
    status: String,
    version: i64,
    content_revision: i64,
    current_revision_id: Option<String>,
    deletion_state: String,
    pre_trash_lifecycle: String,
    size_bytes: Option<i64>,
    created_by: String,
    created_at: String,
    updated_at: String,
    managed_contract_id: Option<String>,
}

impl RepositoryDocumentRow {
    fn into_document(self) -> Result<DocumentMetadata, RepositoryError> {
        let status =
            DocumentStatus::try_from(self.status.as_str()).map_err(|_| RepositoryError::Failed)?;
        let lifecycle_state =
            document::domain::DocumentLifecycleState::try_from(self.pre_trash_lifecycle.as_str())
                .unwrap_or_else(|_| DocumentMetadata::legacy_states(status).0);
        let deletion_state =
            document::domain::DocumentDeletionState::try_from(self.deletion_state.as_str())
                .unwrap_or_else(|_| DocumentMetadata::legacy_states(status).1);
        let mut document = DocumentMetadata::rehydrate(RehydrateDocumentMetadata {
            id: Uuid::parse_str(&self.id).map_err(|_| RepositoryError::Failed)?,
            tenant_id: Uuid::parse_str(&self.tenant_id).map_err(|_| RepositoryError::Failed)?,
            original_filename: self.original_filename,
            content_type: self.content_type,
            object_key: self.object_key,
            status,
            aggregate_version: AggregateVersion::new(self.version)
                .map_err(|_| RepositoryError::Failed)?,
            content_revision: ContentRevision::new(self.content_revision)
                .map_err(|_| RepositoryError::Failed)?,
            current_revision_id: self
                .current_revision_id
                .as_deref()
                .map(Uuid::parse_str)
                .transpose()
                .map_err(|_| RepositoryError::Failed)?
                .ok_or(RepositoryError::Failed)?,
            lifecycle_state,
            deletion_state,
            pre_trash_lifecycle: lifecycle_state,
            size_bytes: self.size_bytes,
            created_by: Uuid::parse_str(&self.created_by).map_err(|_| RepositoryError::Failed)?,
            created_at: parse_timestamp(&self.created_at).map_err(|_| RepositoryError::Failed)?,
            updated_at: parse_timestamp(&self.updated_at).map_err(|_| RepositoryError::Failed)?,
        })
        .map_err(|_| RepositoryError::Failed)?;
        if let Some(contract_id) = self.managed_contract_id {
            let contract_id = Uuid::parse_str(&contract_id).map_err(|_| RepositoryError::Failed)?;
            document
                .bind_managed_contract(contract_id)
                .map_err(|_| RepositoryError::Failed)?;
        }
        Ok(document)
    }
}

#[async_trait]
impl DocumentRepository for SqliteCreateDocumentUnitOfWork {
    async fn load(
        &self,
        tenant_id: Uuid,
        document_id: Uuid,
    ) -> Result<Option<DocumentMetadata>, RepositoryError> {
        sqlx::query_as::<_, RepositoryDocumentRow>(
            "SELECT id, tenant_id, original_filename, content_type, object_key, status, version, content_revision, current_revision_id, deletion_state, pre_trash_lifecycle, size_bytes, created_by, created_at, updated_at, managed_contract_id FROM documents WHERE tenant_id = ?1 AND id = ?2",
        )
        .bind(tenant_id.to_string())
        .bind(document_id.to_string())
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
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|_| RepositoryError::Unavailable)?;
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut *connection)
            .await
            .map_err(|_| RepositoryError::Unavailable)?;
        let persisted_current_revision_id = if new_revision.is_some() {
            None
        } else {
            Some(document.current_revision_id().to_string())
        };
        let result = sqlx::query(
            "UPDATE documents SET original_filename = ?1, content_type = ?2, object_key = ?3, status = ?4, version = ?5, content_revision = ?6, current_revision_id = ?7, deletion_state = ?8, pre_trash_lifecycle = ?9, size_bytes = ?10, updated_at = ?11 WHERE tenant_id = ?12 AND id = ?13 AND version = ?14",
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
        .bind(document.updated_at().to_rfc3339())
        .bind(document.tenant_id().to_string())
        .bind(document.id().to_string())
        .bind(expected_version.value())
        .execute(&mut *connection)
        .await;
        let Ok(result) = result else {
            let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
            return Err(RepositoryError::Unavailable);
        };
        if result.rows_affected() != 1 {
            let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
            return Err(RepositoryError::Conflict);
        }
        if let Some(revision) = new_revision {
            if let Err(error) = insert_revision(&mut connection, revision).await {
                let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
                return Err(map_revision_repository_error(error));
            }
            if let Err(error) = set_current_revision(&mut connection, document).await {
                let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
                return Err(map_revision_repository_error(error));
            }
        }
        sqlx::query("COMMIT")
            .execute(&mut *connection)
            .await
            .map_err(|_| RepositoryError::Unavailable)?;
        Ok(())
    }
}

async fn execute_in_transaction(
    connection: &mut SqliteConnection,
    command: PersistNewDocument,
    deterministic_event_time: Option<DateTime<Utc>>,
    unified_audit: bool,
) -> Result<CreateDocumentResult, ApplicationPortError> {
    if let Some(replay) = read_receipt(connection, &command, true).await? {
        return Ok(replay);
    }
    consume_upload_reservation(connection, &command).await?;
    insert_document(connection, &command).await?;
    let initial_revision = command
        .document
        .initial_revision_with_sha256(command.initial_revision_sha256.as_deref())
        .map_err(|_| ApplicationPortError::Failed)?;
    insert_revision(connection, &initial_revision).await?;
    set_current_revision(connection, &command.document).await?;
    insert_audit(
        connection,
        &command,
        deterministic_event_time,
        unified_audit,
    )
    .await?;
    insert_outbox(connection, &command, deterministic_event_time).await?;
    sqlx::query("INSERT INTO document_idempotency (tenant_id, idempotency_key, request_fingerprint, fingerprint_version, document_id) VALUES (?1, ?2, ?3, ?4, ?5)")
            .bind(command.document.tenant_id().to_string()).bind(&command.idempotency_key)
            .bind(&command.request_fingerprint).bind(command.fingerprint_version)
            .bind(command.document.id().to_string()).execute(&mut *connection).await.map_err(map_error)?;
    Ok(CreateDocumentResult {
        document: command.document,
        replayed: false,
    })
}

async fn read_receipt(
    connection: &mut SqliteConnection,
    command: &PersistNewDocument,
    replace_expired: bool,
) -> Result<Option<CreateDocumentResult>, ApplicationPortError> {
    let existing = sqlx::query_as::<_, ExistingCreateRow>(
            "SELECT i.request_fingerprint, i.fingerprint_version, julianday(d.created_at) <= julianday('now','-1 day') AS expired, d.id, d.tenant_id, d.original_filename, d.content_type, d.object_key, d.status, d.version, d.content_revision, d.current_revision_id, d.deletion_state, d.pre_trash_lifecycle, d.size_bytes, d.created_by, d.created_at, d.updated_at, d.managed_contract_id FROM document_idempotency i JOIN documents d ON d.id = i.document_id AND d.tenant_id = i.tenant_id WHERE i.tenant_id = ?1 AND i.idempotency_key = ?2",
        )
        .bind(command.document.tenant_id().to_string())
        .bind(&command.idempotency_key)
        .fetch_optional(&mut *connection)
        .await
        .map_err(map_error)?;
    if let Some(existing) = existing {
        if existing.expired
            && existing.managed_contract_id.is_some()
            && command.document.managed_contract_id().is_some()
        {
            if replace_expired {
                sqlx::query(
                    "DELETE FROM document_idempotency WHERE tenant_id=?1 AND idempotency_key=?2",
                )
                .bind(command.document.tenant_id().to_string())
                .bind(&command.idempotency_key)
                .execute(connection)
                .await
                .map_err(map_error)?;
            }
            return Ok(None);
        }
        if existing.request_fingerprint != command.request_fingerprint
            || existing.fingerprint_version != i64::from(command.fingerprint_version)
        {
            return Err(ApplicationPortError::IdempotencyConflict);
        }
        let status = DocumentStatus::try_from(existing.status.as_str())
            .map_err(|_| ApplicationPortError::Failed)?;
        let lifecycle_state = document::domain::DocumentLifecycleState::try_from(
            existing.pre_trash_lifecycle.as_str(),
        )
        .unwrap_or_else(|_| DocumentMetadata::legacy_states(status).0);
        let deletion_state =
            document::domain::DocumentDeletionState::try_from(existing.deletion_state.as_str())
                .unwrap_or_else(|_| DocumentMetadata::legacy_states(status).1);
        let mut document = DocumentMetadata::rehydrate(RehydrateDocumentMetadata {
            id: Uuid::parse_str(&existing.id).map_err(|_| ApplicationPortError::Failed)?,
            tenant_id: Uuid::parse_str(&existing.tenant_id)
                .map_err(|_| ApplicationPortError::Failed)?,
            original_filename: existing.original_filename,
            content_type: existing.content_type,
            object_key: existing.object_key,
            status,
            aggregate_version: AggregateVersion::new(existing.version)
                .map_err(|_| ApplicationPortError::Failed)?,
            content_revision: ContentRevision::new(existing.content_revision)
                .map_err(|_| ApplicationPortError::Failed)?,
            current_revision_id: existing
                .current_revision_id
                .as_deref()
                .map(Uuid::parse_str)
                .transpose()
                .map_err(|_| ApplicationPortError::Failed)?
                .ok_or(ApplicationPortError::Failed)?,
            lifecycle_state,
            deletion_state,
            pre_trash_lifecycle: lifecycle_state,
            size_bytes: existing.size_bytes,
            created_by: Uuid::parse_str(&existing.created_by)
                .map_err(|_| ApplicationPortError::Failed)?,
            created_at: parse_timestamp(&existing.created_at)?,
            updated_at: parse_timestamp(&existing.updated_at)?,
        })
        .map_err(|_| ApplicationPortError::Failed)?;
        if let Some(contract_id) = existing.managed_contract_id {
            let contract_id =
                Uuid::parse_str(&contract_id).map_err(|_| ApplicationPortError::Failed)?;
            document
                .bind_managed_contract(contract_id)
                .map_err(|_| ApplicationPortError::Failed)?;
        }
        if document.tenant_id() != command.document.tenant_id()
            || document.managed_contract_id() != command.document.managed_contract_id()
        {
            return Err(ApplicationPortError::Failed);
        }
        return Ok(Some(CreateDocumentResult {
            document,
            replayed: true,
        }));
    }
    Ok(None)
}

async fn insert_document(
    tx: &mut SqliteConnection,
    command: &PersistNewDocument,
) -> Result<(), ApplicationPortError> {
    let document = &command.document;
    sqlx::query("INSERT INTO documents (id, tenant_id, original_filename, content_type, object_key, status, version, content_revision, current_revision_id, deletion_state, pre_trash_lifecycle, size_bytes, created_by, created_at, updated_at, managed_contract_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)")
        .bind(document.id().to_string()).bind(document.tenant_id().to_string())
        .bind(document.original_filename()).bind(document.content_type()).bind(document.object_key())
        .bind(document.status().as_str()).bind(document.version())
        .bind(document.content_revision().value()).bind(Option::<String>::None)
        .bind(document.deletion_state().as_str()).bind(document.lifecycle_state().as_str())
        .bind(document.size_bytes())
        .bind(document.created_by().to_string()).bind(document.created_at().to_rfc3339())
        .bind(document.updated_at().to_rfc3339())
        .bind(document.managed_contract_id().map(|id| id.to_string()))
        .execute(&mut *tx).await.map_err(map_error)?;
    Ok(())
}

async fn insert_revision(
    tx: &mut SqliteConnection,
    revision: &DocumentRevision,
) -> Result<(), ApplicationPortError> {
    sqlx::query("INSERT INTO document_revisions (id, tenant_id, document_id, revision_no, parent_revision_id, source_object_ref, sha256, content_type, size_bytes, original_filename, created_by, created_at, change_reason) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)")
        .bind(revision.id().to_string())
        .bind(revision.tenant_id().to_string())
        .bind(revision.document_id().to_string())
        .bind(revision.revision_no())
        .bind(revision.parent_revision_id().map(|id| id.to_string()))
        .bind(revision.source_object_ref())
        .bind(revision.sha256())
        .bind(revision.content_type())
        .bind(revision.size_bytes())
        .bind(revision.original_filename())
        .bind(revision.created_by().to_string())
        .bind(revision.created_at().to_rfc3339())
        .bind(revision.change_reason())
        .execute(&mut *tx)
        .await
        .map_err(map_error)?;
    Ok(())
}

async fn set_current_revision(
    tx: &mut SqliteConnection,
    document: &DocumentMetadata,
) -> Result<(), ApplicationPortError> {
    let result = sqlx::query(
        "UPDATE documents SET current_revision_id = ?1 WHERE tenant_id = ?2 AND id = ?3",
    )
    .bind(document.current_revision_id().to_string())
    .bind(document.tenant_id().to_string())
    .bind(document.id().to_string())
    .execute(&mut *tx)
    .await
    .map_err(map_error)?;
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
    tx: &mut SqliteConnection,
    command: &PersistNewDocument,
    deterministic_event_time: Option<DateTime<Utc>>,
    unified_audit: bool,
) -> Result<(), ApplicationPortError> {
    let document = &command.document;
    let (event_id, operation_id, occurred_at) = match deterministic_event_time {
        Some(event_time) => (document.id(), document.current_revision_id(), event_time),
        None => (Uuid::now_v7(), Uuid::now_v7(), Utc::now()),
    };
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
        event_id,
        document.tenant_id(),
        AuditActor {
            actor_type: AuditActorType::User,
            actor_id: document.created_by(),
        },
        action,
        resource,
        operation_id,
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
    if unified_audit {
        return audit_sqlite::append_sqlite_in_transaction(tx, &event)
            .await
            .map_err(|_| ApplicationPortError::Failed);
    }
    let previous = sqlx::query_scalar::<_, Option<String>>(
        "SELECT record_hash FROM audit_events WHERE tenant_id=?1 ORDER BY occurred_at DESC,id DESC LIMIT 1",
    )
    .bind(document.tenant_id().to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_error)?
    .flatten();
    let event = event
        .with_chain(previous)
        .map_err(|_| ApplicationPortError::Failed)?;
    sqlx::query("INSERT INTO audit_events (id,tenant_id,user_id,action,resource_type,resource_id,details,created_at,occurred_at,operation_id,actor_type,actor_id,result,changed_fields,schema_version,previous_hash,record_hash) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8,?9,?10,?11,?12,?13,?14,?15,?16)")
        .bind(event.id().to_string())
        .bind(event.tenant_id().to_string())
        .bind(document.created_by().to_string())
        .bind(event.action().as_str())
        .bind(&event.resource().resource_type)
        .bind(&event.resource().resource_id)
        .bind(event.details().to_string())
        .bind(event.occurred_at().to_rfc3339())
        .bind(event.operation_id().to_string())
        .bind("user")
        .bind(event.actor().actor_id.to_string())
        .bind("succeeded")
        .bind(serde_json::to_string(event.changed_fields()).map_err(|_| ApplicationPortError::Failed)?)
        .bind(event.schema_version())
        .bind(event.previous_hash())
        .bind(event.record_hash())
        .execute(&mut *tx)
        .await
        .map_err(map_error)?;
    Ok(())
}

async fn insert_outbox(
    tx: &mut SqliteConnection,
    command: &PersistNewDocument,
    deterministic_event_time: Option<DateTime<Utc>>,
) -> Result<(), ApplicationPortError> {
    let document = &command.document;
    let (event_type, payload) = if let Some(contract_id) = document.managed_contract_id() {
        (
            "document.contract-source.created.v1",
            serde_json::json!({"document_id": document.id(), "contract_id": contract_id, "revision_id": document.current_revision_id()}),
        )
    } else {
        (
            "document.created",
            serde_json::json!({"document_id": document.id(), "original_filename": document.original_filename()}),
        )
    };
    let (event_id, occurred_at) = match deterministic_event_time {
        Some(event_time) => (document.id(), event_time),
        None => (Uuid::now_v7(), Utc::now()),
    };
    sqlx::query("INSERT INTO outbox_events (event_id, event_type, tenant_id, aggregate_id, aggregate_type, payload, schema_version, occurred_at) VALUES (?1, ?2, ?3, ?4, 'document', ?5, 'v1', ?6)")
        .bind(event_id.to_string()).bind(event_type).bind(document.tenant_id().to_string())
        .bind(document.id().to_string()).bind(payload.to_string()).bind(occurred_at.to_rfc3339())
        .execute(&mut *tx).await.map_err(map_error)?;
    Ok(())
}

#[allow(clippy::needless_pass_by_value)]
fn map_error(error: sqlx::Error) -> ApplicationPortError {
    match error {
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_) => {
            ApplicationPortError::Unavailable
        }
        _ => ApplicationPortError::Failed,
    }
}

fn parse_timestamp(value: &str) -> Result<DateTime<Utc>, ApplicationPortError> {
    DateTime::parse_from_rfc3339(value)
        .map(|timestamp| timestamp.with_timezone(&Utc))
        .map_err(|_| ApplicationPortError::Failed)
}
