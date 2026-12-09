use async_trait::async_trait;
use uuid::Uuid;

use super::{DocumentListCursor, DocumentListFilter, DocumentListPage, QueryError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentListRequest {
    pub tenant_id: Uuid,
    pub filter: DocumentListFilter,
    pub cursor: Option<DocumentListCursor>,
    pub limit: u32,
}

#[async_trait]
pub trait DocumentListQuery: Send + Sync {
    async fn execute(&self, request: DocumentListRequest) -> Result<DocumentListPage, QueryError>;

    async fn execute_scoped(
        &self,
        request: DocumentListRequest,
        visible_managed: &[Uuid],
    ) -> Result<DocumentListPage, QueryError> {
        if !visible_managed.is_empty() {
            return Err(QueryError::Unavailable);
        }
        self.execute(request).await
    }

    async fn count(&self, tenant_id: Uuid, filter: DocumentListFilter) -> Result<u64, QueryError>;

    async fn count_scoped(
        &self,
        tenant_id: Uuid,
        filter: DocumentListFilter,
        visible_managed: &[Uuid],
    ) -> Result<u64, QueryError> {
        if !visible_managed.is_empty() {
            return Err(QueryError::Unavailable);
        }
        self.count(tenant_id, filter).await
    }
}
