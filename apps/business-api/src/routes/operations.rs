use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{Duration, Utc};
use document::query::DocumentListFilter;
use document_processing::ports::{ProcessingJobListRequest, ProcessingReadScope};
use public_api_contracts::{OperationsOverview, ProcessingStatusCounts};
use shared_kernel::TenantContext;
use uuid::Uuid;

use crate::api_error::ApiError;
use crate::api_response::ApiResponse;
use crate::routes::contracts::ContractRequest;
use crate::routes::governance_visibility::GovernanceVisibility;
use crate::routes::public_dto;
use crate::state::AppState;

const RECENT_JOB_LIMIT: u32 = 20;

fn tenant(context: &TenantContext) -> Result<Uuid, ApiError> {
    Uuid::parse_str(&context.tenant_id).map_err(|_| ApiError::validation("invalid tenant context"))
}

#[allow(clippy::too_many_lines)]
pub(super) async fn overview(
    axum::Extension(context): axum::Extension<TenantContext>,
    State(state): State<Arc<AppState>>,
    managed: Option<ContractRequest>,
) -> Result<Response, ApiError> {
    let tenant_id = tenant(&context)?;
    let scope = match managed.as_ref() {
        Some(access) => access.managed_scope().await?,
        None => ProcessingReadScope::default(),
    };
    let document_total = state
        .documents
        .list
        .count_scoped(
            tenant_id,
            DocumentListFilter::default(),
            &scope.visible_managed_documents,
        )
        .await
        .map_err(ApiError::from)?;
    let start_of_day = Utc::now() - Duration::days(1);
    let document_created_today = state
        .documents
        .list
        .count_scoped(
            tenant_id,
            DocumentListFilter {
                created_after: Some(start_of_day),
                ..Default::default()
            },
            &scope.visible_managed_documents,
        )
        .await
        .map_err(ApiError::from)?;

    let processing = state.processing.as_ref().ok_or_else(|| {
        ApiError::from(shared_kernel::error::AppError::ExternalService {
            service: "document processing".to_string(),
            message: "processing is unavailable".to_string(),
        })
    })?;
    let jobs = processing
        .queries
        .list_scoped(
            ProcessingJobListRequest {
                tenant_id,
                document_id: None,
                cursor: None,
                limit: RECENT_JOB_LIMIT,
            },
            &scope,
        )
        .await
        .map_err(|_| {
            ApiError::from(shared_kernel::error::AppError::Database(
                "processing query failed".to_string(),
            ))
        })?;
    let processing_counts = processing
        .queries
        .status_counts_scoped(tenant_id, &scope)
        .await
        .map_err(|_| {
            ApiError::from(shared_kernel::error::AppError::Database(
                "processing query failed".to_string(),
            ))
        })?;
    let counts = ProcessingStatusCounts {
        queued: processing_counts.queued,
        running: processing_counts.running,
        waiting_for_ai: processing_counts.waiting_for_ai,
        waiting_for_review: processing_counts.waiting_for_review,
        succeeded: processing_counts.succeeded,
        failed: processing_counts.failed,
        cancelled: processing_counts.cancelled,
        rejected: processing_counts.rejected,
    };

    let (unresolved_findings, audit_events) = if let Some(governance) = &state.governance {
        let mut governance = GovernanceVisibility::new(managed.as_ref(), governance, tenant_id);
        let (_, unresolved) = governance.findings(None, None).await?;
        let audit = governance
            .audit_page(audit::AuditQueryRequest {
                tenant_id,
                limit: 10,
                ..Default::default()
            })
            .await?;
        (
            unresolved,
            audit.items.iter().map(public_dto::audit).collect(),
        )
    } else {
        (0, Vec::new())
    };

    let response = OperationsOverview {
        document_total,
        document_created_today,
        review_pending: counts.waiting_for_review,
        processing_by_status: counts,
        unresolved_findings,
        recent_jobs: jobs.items.iter().map(public_dto::processing_job).collect(),
        recent_audit_events: audit_events,
    };
    Ok((StatusCode::OK, Json(ApiResponse::ok(response))).into_response())
}
