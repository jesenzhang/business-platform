use async_trait::async_trait;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::domain::{ContentRevision, DocumentContentReference};

use super::{DocumentStatusView, QueryError};

#[derive(Clone, Copy)]
pub struct ManagedDocumentRef {
    pub document_id: Uuid,
    pub contract_id: Uuid,
}

/// The Document owner's authoritative proof for an exact, retained revision.
/// The canonical object reference is available only to composition adapters.
#[derive(Clone)]
pub struct ManagedDocumentRevision {
    pub binding: ManagedDocumentRef,
    pub revision_id: Uuid,
    pub revision_no: i64,
    pub document_version: i64,
    pub is_current: bool,
    pub status: DocumentStatusView,
    pub mime: String,
    pub size_bytes: Option<i64>,
    pub sha256: [u8; 32],
    storage: DocumentContentReference,
}

pub struct StoredManagedRevision {
    pub binding: ManagedDocumentRef,
    pub tenant_id: Uuid,
    pub revision_id: Uuid,
    pub revision_no: i64,
    pub document_version: i64,
    pub current_revision_id: Uuid,
    pub current_revision_no: i64,
    pub status: DocumentStatusView,
    pub mime: String,
    pub size_bytes: Option<i64>,
    pub sha256: String,
    pub storage_key: String,
}

impl TryFrom<StoredManagedRevision> for ManagedDocumentRevision {
    type Error = QueryError;

    fn try_from(row: StoredManagedRevision) -> Result<Self, Self::Error> {
        let invalid = QueryError::InvalidStoredData;
        let revision_no = ContentRevision::new(row.revision_no).map_err(|_| invalid)?;
        let storage = DocumentContentReference::new_revision(
            row.tenant_id,
            row.binding.document_id,
            row.revision_id,
            revision_no,
        )
        .map_err(|_| invalid)?;
        let is_current = row.current_revision_id == row.revision_id;
        if row.binding.contract_id.is_nil()
            || row.current_revision_id.is_nil()
            || row.document_version < row.current_revision_no
            || row.current_revision_no < row.revision_no
            || is_current != (row.current_revision_no == row.revision_no)
            || row.size_bytes.is_some_and(|size| size < 0)
            || row.status == DocumentStatusView::Deleted
            || row.mime.trim().is_empty()
            || storage.to_string() != row.storage_key
        {
            return Err(invalid);
        }
        let mut sha256 = [0; 32];
        hex::decode_to_slice(row.sha256, &mut sha256).map_err(|_| invalid)?;
        Ok(Self {
            binding: row.binding,
            revision_id: row.revision_id,
            revision_no: row.revision_no,
            document_version: row.document_version,
            is_current,
            status: row.status,
            mime: row.mime,
            size_bytes: row.size_bytes,
            sha256,
            storage,
        })
    }
}

impl ManagedDocumentRevision {
    pub fn storage_key(&self) -> String {
        self.storage.to_string()
    }

    #[must_use]
    pub fn matches_bytes(&self, bytes: &[u8]) -> bool {
        let actual: [u8; 32] = Sha256::digest(bytes).into();
        self.size_bytes
            .is_none_or(|size| usize::try_from(size).ok() == Some(bytes.len()))
            && actual == self.sha256
    }
}

#[async_trait]
pub trait ManagedDocumentQuery: Send + Sync {
    async fn binding(
        &self,
        tenant_id: Uuid,
        document_id: Uuid,
    ) -> Result<Option<ManagedDocumentRef>, QueryError>;

    async fn managed_documents(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<ManagedDocumentRef>, QueryError>;

    async fn revision(
        &self,
        tenant_id: Uuid,
        contract_id: Uuid,
        document_id: Uuid,
        revision_id: Uuid,
    ) -> Result<Option<ManagedDocumentRevision>, QueryError>;

    async fn initial_revision(
        &self,
        tenant_id: Uuid,
        contract_id: Uuid,
        document_id: Uuid,
    ) -> Result<Option<ManagedDocumentRevision>, QueryError>;
}
