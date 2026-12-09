use async_trait::async_trait;
use document::query::{
    DocumentListCursor, DocumentListPage, DocumentListQuery, DocumentListRequest, QueryError,
};
use sqlx::PgPool;

use crate::query_mapper::{map_query_error, ListRow};

const MAX_PAGE_SIZE: u32 = 200;

pub struct PostgresDocumentListQuery {
    pool: PgPool,
}

impl PostgresDocumentListQuery {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl DocumentListQuery for PostgresDocumentListQuery {
    async fn execute(&self, request: DocumentListRequest) -> Result<DocumentListPage, QueryError> {
        self.execute_scoped(request, &[]).await
    }

    async fn execute_scoped(
        &self,
        request: DocumentListRequest,
        visible_managed: &[uuid::Uuid],
    ) -> Result<DocumentListPage, QueryError> {
        let limit = request.limit.clamp(1, MAX_PAGE_SIZE);
        let status = request
            .filter
            .status
            .map(document::query::DocumentStatusFilter::as_str);
        let filename = request
            .filter
            .filename_contains
            .as_deref()
            .map(document::query::escape_like_literal);
        let cursor_created_at = request.cursor.map(|cursor| cursor.created_at);
        let cursor_id = request.cursor.map(|cursor| cursor.id);
        let rows = sqlx::query_as::<_, ListRow>(
            r"SELECT id, original_filename, content_type, status, version, content_revision,
                     current_revision_id,
                     size_bytes, created_at, updated_at
              FROM documents
              WHERE tenant_id = $1
                AND ($2::text IS NULL OR status = $2)
                AND ($3::text IS NULL OR original_filename ILIKE '%' || $3 || '%' ESCAPE '\')
                AND ($4::timestamptz IS NULL OR created_at >= $4)
                AND ($5::timestamptz IS NULL OR created_at < $5)
                AND ($6::timestamptz IS NULL OR (created_at, id) < ($6, $7))
                AND (managed_contract_id IS NULL OR id = ANY($9::uuid[]))
              ORDER BY created_at DESC, id DESC
              LIMIT $8",
        )
        .bind(request.tenant_id)
        .bind(status)
        .bind(filename)
        .bind(request.filter.created_after)
        .bind(request.filter.created_before)
        .bind(cursor_created_at)
        .bind(cursor_id)
        .bind(i64::from(limit) + 1)
        .bind(visible_managed)
        .fetch_all(&self.pool)
        .await
        .map_err(map_query_error)?;

        let has_more = rows.len() > limit as usize;
        let mut items: Vec<document::query::DocumentListItem> = rows
            .into_iter()
            .take(limit as usize)
            .map(TryInto::try_into)
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = if has_more {
            items.last().map(|item| DocumentListCursor {
                created_at: item.created_at,
                id: item.id,
            })
        } else {
            None
        };
        items.shrink_to_fit();
        Ok(DocumentListPage { items, next_cursor })
    }

    async fn count(
        &self,
        tenant_id: uuid::Uuid,
        filter: document::query::DocumentListFilter,
    ) -> Result<u64, QueryError> {
        self.count_scoped(tenant_id, filter, &[]).await
    }

    async fn count_scoped(
        &self,
        tenant_id: uuid::Uuid,
        filter: document::query::DocumentListFilter,
        visible_managed: &[uuid::Uuid],
    ) -> Result<u64, QueryError> {
        let count = sqlx::query_scalar::<_, i64>(
            r"SELECT COUNT(*)
              FROM documents
              WHERE tenant_id = $1
                AND ($2::text IS NULL OR status = $2)
                AND ($3::text IS NULL OR original_filename ILIKE '%' || $3 || '%' ESCAPE '\')
                AND ($4::timestamptz IS NULL OR created_at >= $4)
                AND ($5::timestamptz IS NULL OR created_at < $5)
                AND (managed_contract_id IS NULL OR id = ANY($6::uuid[]))",
        )
        .bind(tenant_id)
        .bind(
            filter
                .status
                .map(document::query::DocumentStatusFilter::as_str),
        )
        .bind(
            filter
                .filename_contains
                .as_deref()
                .map(document::query::escape_like_literal),
        )
        .bind(filter.created_after)
        .bind(filter.created_before)
        .bind(visible_managed)
        .fetch_one(&self.pool)
        .await
        .map_err(map_query_error)?;
        u64::try_from(count).map_err(|_| QueryError::InvalidStoredData)
    }
}
