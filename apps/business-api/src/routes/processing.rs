use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use chrono::{DateTime, Utc};
use document::query::DocumentStatusView;
use document_processing::contract_profile::{ContractMediaType, CONTRACT_FIELDS_V1};
use document_processing::ports::{FinalizeReviewCommand, ProcessingJobDetail, ProcessingReadScope};
use document_processing::{
    ProcessingJob, ProcessingJobStatus, ProcessingRepositoryError, ReviewCandidateCommand,
    ReviewDecision,
};
use document_processing_contracts::safe_failure_code;
use serde::{Deserialize, Serialize};
use shared_kernel::TenantContext;
use uuid::Uuid;

use crate::api_error::ApiError;
use crate::api_response::ApiResponse;
use crate::routes::contracts::{managed_error, ContractRequest, ManagedAccess};
use crate::routes::public_dto;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateProcessingJobRequest {
    pub content_revision: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewRequest {
    pub decision: ReviewDecision,
    pub candidate_version: i64,
    #[serde(default)]
    pub patch: Option<serde_json::Value>,
    #[serde(default)]
    pub comment: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ProcessingJobResponse {
    pub job_id: Uuid,
    pub document_id: Uuid,
    pub content_revision: i64,
    pub revision_id: Option<Uuid>,
    pub status: ProcessingJobStatus,
    pub current_step: document_processing::ProcessingStepKind,
    pub attempt_count: i32,
    pub failure_code: Option<String>,
    pub cancel_requested: bool,
    pub candidate_available: bool,
    pub review_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contract_run: Option<ContractRunResponse>,
    pub created_at: chrono::DateTime<Utc>,
    pub updated_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct ContractRunResponse {
    pub run_no: i64,
    pub review_decision: Option<ReviewDecision>,
    pub apply_eligible: bool,
}

fn context(context: &TenantContext) -> Result<(Uuid, Uuid), ApiError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id)
        .map_err(|_| ApiError::validation("invalid tenant context"))?;
    let user_id = Uuid::parse_str(&context.user_id)
        .map_err(|_| ApiError::validation("invalid user context"))?;
    Ok((tenant_id, user_id))
}

fn trace(mut error: ApiError, headers: &HeaderMap) -> ApiError {
    if let Some(request_id) = headers
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
    {
        error = error.with_trace_id(request_id.to_string());
    }
    error
}

fn processing_services(state: &AppState) -> Result<&crate::state::ProcessingServices, ApiError> {
    state.processing.as_ref().ok_or_else(|| {
        ApiError::from(shared_kernel::error::AppError::ExternalService {
            service: "document processing".to_string(),
            message: "processing is unavailable".to_string(),
        })
    })
}

fn map_error(error: &ProcessingRepositoryError) -> ApiError {
    match error {
        ProcessingRepositoryError::NotFound | ProcessingRepositoryError::TenantMismatch => {
            ApiError::not_found("processing_job", "unknown")
        }
        ProcessingRepositoryError::Conflict | ProcessingRepositoryError::IdempotencyConflict => {
            ApiError::from(shared_kernel::error::AppError::Conflict(
                "processing request conflict".to_string(),
            ))
        }
        ProcessingRepositoryError::LeaseLost => ApiError::from(
            shared_kernel::error::AppError::Conflict("processing lease lost".to_string()),
        ),
        ProcessingRepositoryError::Unavailable => {
            ApiError::from(shared_kernel::error::AppError::Database(
                "processing persistence unavailable".to_string(),
            ))
        }
        ProcessingRepositoryError::Failed => ApiError::from(
            shared_kernel::error::AppError::Internal("processing operation failed".to_string()),
        ),
    }
}

fn response(detail: &ProcessingJobDetail) -> ProcessingJobResponse {
    ProcessingJobResponse {
        job_id: detail.job.id(),
        document_id: detail.job.document_id(),
        content_revision: detail.job.document_content_revision(),
        revision_id: detail.job.document_revision_id(),
        status: detail.job.status(),
        current_step: detail.job.current_step(),
        attempt_count: detail.job.attempt_count(),
        failure_code: detail
            .job
            .failure_code()
            .map(safe_failure_code)
            .map(ToOwned::to_owned),
        cancel_requested: detail.job.cancel_requested_at().is_some(),
        candidate_available: detail.candidate.is_some(),
        review_available: detail.review.is_some(),
        contract_run: contract_run_response(detail),
        created_at: detail.job.created_at(),
        updated_at: detail.job.updated_at(),
    }
}

fn contract_run_response(detail: &ProcessingJobDetail) -> Option<ContractRunResponse> {
    let job = &detail.job;
    let run_no = job.contract_run_no()?;
    let apply_eligible = job.status() == ProcessingJobStatus::Succeeded
        && detail
            .review
            .as_ref()
            .zip(detail.candidate.as_ref())
            .is_some_and(|(review, candidate)| {
                review.decision == ReviewDecision::Accepted
                    && review.patch.is_none()
                    && review.validate(candidate).is_ok()
                    && candidate.tenant_id() == job.tenant_id()
                    && candidate.job_id() == job.id()
                    && candidate.content_revision() == job.document_content_revision()
                    && candidate.document_revision_id() == job.document_revision_id()
                    && candidate.prompt_version == CONTRACT_FIELDS_V1
            });
    Some(ContractRunResponse {
        run_no,
        review_decision: detail.review.as_ref().map(|review| review.decision),
        apply_eligible,
    })
}

#[derive(Debug, Deserialize)]
pub struct ListProcessingParams {
    #[serde(default = "default_list_limit")]
    pub limit: u32,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ProcessingCursorToken {
    version: u8,
    created_at: DateTime<Utc>,
    id: Uuid,
}

fn default_list_limit() -> u32 {
    20
}

fn encode_processing_cursor(cursor: document_processing::ports::ProcessingJobCursor) -> String {
    let token = ProcessingCursorToken {
        version: 1,
        created_at: cursor.created_at,
        id: cursor.id,
    };
    let bytes = serde_json::to_vec(&token).unwrap_or_default();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn decode_processing_cursor(
    value: &str,
) -> Result<document_processing::ports::ProcessingJobCursor, ApiError> {
    if value.is_empty() || value.len() > 512 {
        return Err(ApiError::validation("invalid cursor"));
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| ApiError::validation("invalid cursor"))?;
    let token: ProcessingCursorToken =
        serde_json::from_slice(&bytes).map_err(|_| ApiError::validation("invalid cursor"))?;
    if token.version != 1 || token.id.is_nil() {
        return Err(ApiError::validation("invalid cursor"));
    }
    Ok(document_processing::ports::ProcessingJobCursor {
        created_at: token.created_at,
        id: token.id,
    })
}

#[derive(Debug, Serialize)]
struct ProcessingPageResponse {
    items: Vec<ProcessingJobResponse>,
    next_cursor: Option<String>,
}

pub(super) async fn list_jobs(
    axum::Extension(auth): axum::Extension<TenantContext>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<ListProcessingParams>,
    managed: Option<ContractRequest>,
) -> Result<Response, ApiError> {
    let (tenant_id, _) = context(&auth).map_err(|error| trace(error, &headers))?;
    let scope = match managed {
        Some(access) => access
            .managed_scope()
            .await
            .map_err(|error| trace(error, &headers))?,
        None => ProcessingReadScope::default(),
    };
    let cursor = params
        .cursor
        .as_deref()
        .map(decode_processing_cursor)
        .transpose()
        .map_err(|error| trace(error, &headers))?;
    let page = processing_services(&state)?
        .queries
        .list_scoped(
            document_processing::ports::ProcessingJobListRequest {
                tenant_id,
                document_id: None,
                cursor,
                limit: params.limit.clamp(1, 100),
            },
            &scope,
        )
        .await
        .map_err(|error| trace(map_error(&error), &headers))?;
    let response = ProcessingPageResponse {
        items: page.items.iter().map(response).collect(),
        next_cursor: page.next_cursor.map(encode_processing_cursor),
    };
    Ok((StatusCode::OK, Json(ApiResponse::ok(response))).into_response())
}

pub(super) async fn list_for_document(
    axum::Extension(auth): axum::Extension<TenantContext>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(document_id): Path<Uuid>,
    managed: Option<ContractRequest>,
) -> Result<Response, ApiError> {
    let (tenant_id, _) = context(&auth).map_err(|error| trace(error, &headers))?;
    if let Some(access) = managed.as_ref() {
        access
            .managed_target(tenant_id, document_id, ManagedAccess::Read)
            .await
            .map_err(|error| trace(error, &headers))?;
    }
    let jobs = processing_services(&state)?
        .queries
        .list_for_document(tenant_id, document_id)
        .await
        .map_err(|error| trace(map_error(&error), &headers))?;
    let response: Vec<ProcessingJobResponse> = jobs.iter().map(response).collect();
    Ok((StatusCode::OK, Json(ApiResponse::ok(response))).into_response())
}
pub(super) async fn create_for_document(
    axum::Extension(auth): axum::Extension<TenantContext>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(document_id): Path<Uuid>,
    managed: Option<ContractRequest>,
    Json(body): Json<CreateProcessingJobRequest>,
) -> Result<Response, ApiError> {
    let (tenant_id, user_id) = context(&auth).map_err(|error| trace(error, &headers))?;
    let managed_target = if let Some(access) = managed.as_ref() {
        access
            .managed_target(tenant_id, document_id, ManagedAccess::Write)
            .await
            .map_err(|error| trace(error, &headers))?
    } else {
        None
    };
    let key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            trace(
                ApiError::validation("Idempotency-Key is required"),
                &headers,
            )
        })?;
    if body.content_revision <= 0 {
        return Err(trace(
            ApiError::validation("content_revision must be positive"),
            &headers,
        ));
    }
    let document = state
        .documents
        .detail
        .execute(tenant_id, document_id)
        .await
        .map_err(|error| trace(ApiError::from(error), &headers))?
        .ok_or_else(|| trace(ApiError::not_found("document", document_id), &headers))?;
    if document.content_revision != body.content_revision {
        return Err(trace(
            ApiError::from(shared_kernel::error::AppError::Conflict(
                "document content revision changed".to_string(),
            )),
            &headers,
        ));
    }
    let services = processing_services(&state)?;
    let mut job = ProcessingJob::queue_for_revision(
        tenant_id,
        document_id,
        document.revision_id,
        body.content_revision,
        key.to_string(),
        user_id,
        3,
        Utc::now(),
    )
    .map_err(|_| {
        trace(
            ApiError::validation("invalid processing job request"),
            &headers,
        )
    })?
    // PLAN-0012 T4.5: bind the durable job (and everything it enqueues) to the
    // inbound request correlation id so audit rows and worker logs join one chain.
    .with_correlation_id(Some(
        headers
            .get("x-request-id")
            .and_then(|value| value.to_str().ok())
            .map_or_else(|| Uuid::now_v7().to_string(), str::to_string),
    ));
    if let Some((access, target)) = managed.as_ref().zip(managed_target) {
        bind_managed_profile(access, target, &mut job)
            .await
            .map_err(|error| trace(error, &headers))?;
    }
    let stored = services
        .execution
        .create_job(&job)
        .await
        .map_err(|error| trace(map_error(&error), &headers))?;
    let detail = services
        .queries
        .detail(tenant_id, stored.id())
        .await
        .map_err(|error| trace(map_error(&error), &headers))?
        .ok_or_else(|| trace(ApiError::not_found("processing_job", stored.id()), &headers))?;
    let status = if stored.id() == job.id() && stored.aggregate_version() == job.aggregate_version()
    {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(ApiResponse::ok(response(&detail)))).into_response())
}

async fn bind_managed_profile(
    access: &ContractRequest,
    target: contract::application::Target,
    job: &mut ProcessingJob,
) -> Result<(), ApiError> {
    let document_id = job.document_id();
    let revision_id = job
        .document_revision_id()
        .ok_or_else(|| ApiError::validation("missing managed source revision"))?;
    let proof = access
        .services
        .authority
        .managed_revision(target, document_id, revision_id)
        .await
        .map_err(|error| managed_error(error, document_id))?;
    if !proof.is_current
        || proof.status != DocumentStatusView::Active
        || proof.revision_no != job.document_content_revision()
    {
        return Err(managed_error(
            contract::domain::ContractError::ContentRevisionMismatch.into(),
            document_id,
        ));
    }
    let media_type = ContractMediaType::try_from(proof.mime.as_str())
        .map_err(|_| ApiError::validation("unsupported managed source type"))?;
    job.bind_contract_profile(media_type)
        .map_err(|_| ApiError::validation("invalid managed source"))
}

pub(super) async fn get_job(
    axum::Extension(auth): axum::Extension<TenantContext>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(job_id): Path<Uuid>,
    managed: Option<ContractRequest>,
) -> Result<Response, ApiError> {
    let (tenant_id, _) = context(&auth).map_err(|error| trace(error, &headers))?;
    let services = processing_services(&state)?;
    let detail = services
        .queries
        .detail(tenant_id, job_id)
        .await
        .map_err(|error| trace(map_error(&error), &headers))?
        .ok_or_else(|| trace(ApiError::not_found("processing_job", job_id), &headers))?;
    require_document_scope(managed.as_ref(), &detail.job, ManagedAccess::Read, &headers).await?;
    Ok((StatusCode::OK, Json(ApiResponse::ok(response(&detail)))).into_response())
}

pub(super) async fn cancel_job(
    axum::Extension(auth): axum::Extension<TenantContext>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(job_id): Path<Uuid>,
    managed: Option<ContractRequest>,
) -> Result<Response, ApiError> {
    let (tenant_id, user_id) = context(&auth).map_err(|error| trace(error, &headers))?;
    let services = processing_services(&state)?;
    check_job_scope(
        managed.as_ref(),
        services,
        tenant_id,
        job_id,
        ManagedAccess::Write,
        &headers,
    )
    .await?;
    let job = services
        .execution
        .cancel_processing(tenant_id, job_id, user_id, Utc::now())
        .await
        .map_err(|error| trace(map_error(&error), &headers))?;
    let detail = services
        .queries
        .detail(tenant_id, job.id())
        .await
        .map_err(|error| trace(map_error(&error), &headers))?
        .ok_or_else(|| trace(ApiError::not_found("processing_job", job_id), &headers))?;
    Ok((StatusCode::OK, Json(ApiResponse::ok(response(&detail)))).into_response())
}

pub(super) async fn get_candidate(
    axum::Extension(auth): axum::Extension<TenantContext>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(job_id): Path<Uuid>,
    managed: Option<ContractRequest>,
) -> Result<Response, ApiError> {
    let (tenant_id, _) = context(&auth).map_err(|error| trace(error, &headers))?;
    let services = processing_services(&state)?;
    check_job_scope(
        managed.as_ref(),
        services,
        tenant_id,
        job_id,
        ManagedAccess::Read,
        &headers,
    )
    .await?;
    let candidate = services
        .candidate_queries
        .get_candidate(tenant_id, job_id)
        .await
        .map_err(|error| trace(map_error(&error), &headers))?
        .ok_or_else(|| trace(ApiError::not_found("candidate", job_id), &headers))?;
    Ok((
        StatusCode::OK,
        Json(ApiResponse::ok(public_dto::candidate(candidate))),
    )
        .into_response())
}

pub(super) async fn review_candidate(
    axum::Extension(auth): axum::Extension<TenantContext>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(job_id): Path<Uuid>,
    managed: Option<ContractRequest>,
    Json(body): Json<ReviewRequest>,
) -> Result<Response, ApiError> {
    let (tenant_id, reviewer_id) = context(&auth).map_err(|error| trace(error, &headers))?;
    let idempotency_key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            trace(
                ApiError::validation("Idempotency-Key is required"),
                &headers,
            )
        })?;
    if idempotency_key.len() > 255 {
        return Err(trace(
            ApiError::validation("Idempotency-Key is too long"),
            &headers,
        ));
    }
    let services = processing_services(&state)?;
    let detail = services
        .queries
        .detail(tenant_id, job_id)
        .await
        .map_err(|error| trace(map_error(&error), &headers))?
        .ok_or_else(|| trace(ApiError::not_found("processing_job", job_id), &headers))?;
    require_document_scope(
        managed.as_ref(),
        &detail.job,
        ManagedAccess::Review,
        &headers,
    )
    .await?;
    let candidate = detail
        .candidate
        .as_ref()
        .ok_or_else(|| trace(ApiError::not_found("candidate", job_id), &headers))?;
    if body.candidate_version != candidate.version() {
        return Err(trace(
            ApiError::from(shared_kernel::error::AppError::Conflict(
                "candidate version conflict".to_string(),
            )),
            &headers,
        ));
    }
    let review_command = ReviewCandidateCommand {
        tenant_id,
        job_id,
        reviewer_id,
        decision: body.decision,
        patch: body.patch,
        comment: body.comment,
        candidate_version: body.candidate_version,
    };
    let request_fingerprint = review_command
        .request_fingerprint(candidate.id())
        .map_err(|_| trace(ApiError::validation("invalid review request"), &headers))?;
    let review = review_command.build_review(candidate.id());
    review
        .validate(candidate)
        .map_err(|_| trace(ApiError::validation("invalid review"), &headers))?;
    let finalized = services
        .execution
        .finalize_review(
            FinalizeReviewCommand {
                tenant_id,
                job_id,
                idempotency_key: idempotency_key.to_string(),
                request_fingerprint,
                review,
            },
            Utc::now(),
        )
        .await
        .map_err(|error| trace(map_error(&error), &headers))?;
    Ok((
        StatusCode::OK,
        Json(ApiResponse::ok(public_api_contracts::ReviewResult {
            review: public_dto::review(finalized.review),
            replayed: finalized.replayed,
        })),
    )
        .into_response())
}

async fn require_document_scope(
    managed: Option<&ContractRequest>,
    job: &ProcessingJob,
    operation: ManagedAccess,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    if let Some(access) = managed {
        let target = access
            .managed_target(job.tenant_id(), job.document_id(), operation)
            .await
            .map_err(|error| trace(error, headers))?;
        if job.contract_run_no().is_some() && target.is_none() {
            return Err(trace(
                ApiError::not_found("processing_job", job.id()),
                headers,
            ));
        }
    }
    Ok(())
}

async fn check_job_scope(
    managed: Option<&ContractRequest>,
    services: &crate::state::ProcessingServices,
    tenant_id: Uuid,
    job_id: Uuid,
    operation: ManagedAccess,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    if managed.is_none() {
        return Ok(());
    }
    let detail = services
        .queries
        .detail(tenant_id, job_id)
        .await
        .map_err(|error| trace(map_error(&error), headers))?
        .ok_or_else(|| trace(ApiError::not_found("processing_job", job_id), headers))?;
    require_document_scope(managed, &detail.job, operation, headers).await
}
