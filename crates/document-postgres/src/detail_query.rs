use async_trait::async_trait;
use document::query::{
    DocumentDetailQuery, DocumentDetailView, DocumentStatusView, ManagedDocumentQuery,
    ManagedDocumentRef, ManagedDocumentRevision, QueryError, StoredManagedRevision,
};
use sqlx::PgPool;
use uuid::Uuid;

use crate::query_mapper::{map_query_error, DetailRow};

pub struct PostgresDocumentDetailQuery {
    pool: PgPool,
}

impl PostgresDocumentDetailQuery {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl DocumentDetailQuery for PostgresDocumentDetailQuery {
    async fn execute(
        &self,
        tenant_id: Uuid,
        document_id: Uuid,
    ) -> Result<Option<DocumentDetailView>, QueryError> {
        sqlx::query_as::<_, DetailRow>(
            r"SELECT id, tenant_id, original_filename, content_type, status,
                     version, content_revision, current_revision_id, size_bytes, created_by, created_at, updated_at
              FROM documents WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id)
        .bind(document_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_query_error)?
        .map(TryInto::try_into)
        .transpose()
    }
}

#[derive(sqlx::FromRow)]
struct ManagedRevisionRow {
    version: i64,
    current_revision_id: Uuid,
    content_revision: i64,
    status: String,
    revision_no: i64,
    content_type: String,
    size_bytes: Option<i64>,
    sha256: Option<String>,
    source_object_ref: String,
}

#[async_trait]
impl ManagedDocumentQuery for PostgresDocumentDetailQuery {
    async fn initial_revision(
        &self,
        tenant_id: Uuid,
        contract_id: Uuid,
        document_id: Uuid,
    ) -> Result<Option<ManagedDocumentRevision>, QueryError> {
        let id: Option<Uuid> = sqlx::query_scalar(
            "SELECT r.id FROM document_revisions r JOIN documents d ON d.tenant_id=r.tenant_id AND d.id=r.document_id
             WHERE r.tenant_id=$1 AND d.managed_contract_id=$2 AND r.document_id=$3 AND r.revision_no=1",
        ).bind(tenant_id).bind(contract_id).bind(document_id)
            .fetch_optional(&self.pool).await.map_err(map_query_error)?;
        match id {
            Some(id) => self.revision(tenant_id, contract_id, document_id, id).await,
            None => Ok(None),
        }
    }

    async fn binding(
        &self,
        tenant_id: Uuid,
        document_id: Uuid,
    ) -> Result<Option<ManagedDocumentRef>, QueryError> {
        let contract_id = sqlx::query_scalar(
            "SELECT managed_contract_id FROM documents WHERE tenant_id=$1 AND id=$2
                 AND managed_contract_id IS NOT NULL",
        )
        .bind(tenant_id)
        .bind(document_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_query_error)?;
        Ok(contract_id.map(|contract_id| ManagedDocumentRef {
            document_id,
            contract_id,
        }))
    }

    async fn managed_documents(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<ManagedDocumentRef>, QueryError> {
        let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT id, managed_contract_id FROM documents WHERE tenant_id=$1 AND managed_contract_id IS NOT NULL",
        )
        .bind(tenant_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_query_error)?;
        Ok(rows
            .into_iter()
            .map(|(document_id, contract_id)| ManagedDocumentRef {
                document_id,
                contract_id,
            })
            .collect())
    }

    async fn revision(
        &self,
        tenant_id: Uuid,
        contract_id: Uuid,
        document_id: Uuid,
        revision_id: Uuid,
    ) -> Result<Option<ManagedDocumentRevision>, QueryError> {
        let row: Option<ManagedRevisionRow> = sqlx::query_as(
            "SELECT d.version, d.current_revision_id, d.content_revision, d.status,
                    r.revision_no, r.content_type, r.size_bytes, r.sha256, r.source_object_ref
             FROM documents d JOIN document_revisions r ON r.tenant_id=d.tenant_id AND r.document_id=d.id
             WHERE d.tenant_id=$1 AND d.managed_contract_id=$2 AND d.id=$3 AND r.id=$4
                 AND d.deletion_state='present'",
        )
        .bind(tenant_id)
        .bind(contract_id)
        .bind(document_id)
        .bind(revision_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_query_error)?;
        row.map(|row| {
            ManagedDocumentRevision::try_from(StoredManagedRevision {
                binding: ManagedDocumentRef {
                    document_id,
                    contract_id,
                },
                tenant_id,
                revision_id,
                revision_no: row.revision_no,
                document_version: row.version,
                current_revision_id: row.current_revision_id,
                current_revision_no: row.content_revision,
                status: DocumentStatusView::parse(&row.status)?,
                mime: row.content_type,
                size_bytes: row.size_bytes,
                sha256: row.sha256.ok_or(QueryError::InvalidStoredData)?,
                storage_key: row.source_object_ref,
            })
        })
        .transpose()
    }
}
