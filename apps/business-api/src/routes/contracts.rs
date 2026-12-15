use std::sync::Arc;

use axum::{
    extract::{
        rejection::{JsonRejection, PathRejection, QueryRejection},
        FromRequestParts, Multipart, OptionalFromRequestParts, Path, Query, State,
    },
    http::{
        header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS},
        request::Parts,
        HeaderMap, HeaderValue, StatusCode,
    },
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{Duration, NaiveDate, Utc};
use contract::{
    application::{
        Action, ActionKind, ApprovalInput, ConfirmInput, ContractService, ContractStore, Error,
        HistoryItem, LinkInput, ListFilter, Operation, Page, RequestIdentity,
        Response as ContractResponse, Target, UpdateInput,
    },
    domain::{CandidateRef, ContractError, ContractStatus, Currency, FieldName, Fields, Money},
};
use futures_util::StreamExt;
use policy::application::AuthorizationContext;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    api_error::{ApiError, ErrorBody},
    api_response::ApiResponse,
    auth::{AuthenticatedPrincipal, AuthenticationType},
    contract_authority::ContractAuthority,
    contract_policy::ContractServices,
    state::AppState,
};

pub(super) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/contracts", get(list).post(create))
        .route("/api/v1/contracts/{id}", get(detail))
        .route("/api/v1/contracts/{id}/versions", get(versions))
        .route("/api/v1/contracts/{id}/draft", patch(update))
        .route(
            "/api/v1/contracts/{id}/documents/upload",
            post(upload_managed),
        )
        .route("/api/v1/contracts/{id}/document-link", post(link))
        .route(
            "/api/v1/contracts/{id}/documents/{document_id}/revisions/{revision_id}/preview",
            get(preview_document),
        )
        .route(
            "/api/v1/contracts/{id}/documents/{document_id}/revisions/{revision_id}/latest-run",
            get(latest_contract_run),
        )
        .route(
            "/api/v1/contracts/{id}/candidate-applications",
            post(prepare_apply),
        )
        .route(
            "/api/v1/contracts/{id}/candidate-applications/{preparation_id}",
            get(preview_apply),
        )
        .route(
            "/api/v1/contracts/{id}/candidate-applications/{preparation_id}/confirm",
            post(confirm_apply),
        )
        .route("/api/v1/contracts/{id}/signatures", post(prepare_sign))
        .route(
            "/api/v1/contracts/{id}/signatures/{preparation_id}",
            get(preview_sign),
        )
        .route(
            "/api/v1/contracts/{id}/signatures/{preparation_id}/confirm",
            post(confirm_sign),
        )
}

impl<S: Send + Sync> OptionalFromRequestParts<S> for ContractRequest {
    type Rejection = RpcError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &S,
    ) -> Result<Option<Self>, Self::Rejection> {
        if parts.extensions.get::<ContractServices>().is_none() {
            return Ok(None);
        }
        <Self as FromRequestParts<S>>::from_request_parts(parts, state)
            .await
            .map(Some)
    }
}

#[derive(Clone, Copy)]
pub(super) enum ManagedAccess {
    Read,
    Write,
    Review,
}

pub(super) struct RpcError {
    status: StatusCode,
    code: &'static str,
    message: String,
    request_id: Uuid,
    trace_id: Option<Uuid>,
}

impl IntoResponse for RpcError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ErrorBody {
                code: self.code.to_owned(),
                message: self.message,
                request_id: self.request_id.to_string(),
                trace_id: self.trace_id.map(|trace| trace.to_string()),
                details: None,
            }),
        )
            .into_response()
    }
}

type App = ContractService<contract_persistence::SqlContractStore, ContractAuthority>;

pub(super) struct ContractRequest {
    pub identity: RequestIdentity,
    pub services: ContractServices,
    idempotency_key: Option<String>,
}

impl<S: Send + Sync> FromRequestParts<S> for ContractRequest {
    type Rejection = RpcError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let request_id = parts
            .headers
            .get("x-request-id")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| Uuid::parse_str(value).ok())
            .filter(|value| !value.is_nil())
            .unwrap_or_else(Uuid::now_v7);
        let unavailable = || RpcError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "CONTRACT_DEPENDENCY_UNAVAILABLE",
            message: "contract services unavailable".to_owned(),
            request_id,
            trace_id: None,
        };
        let unauthorized = || RpcError {
            status: StatusCode::UNAUTHORIZED,
            code: "UNAUTHORIZED",
            message: "authentication required".to_owned(),
            request_id,
            trace_id: None,
        };
        let principal = parts
            .extensions
            .get::<AuthenticatedPrincipal>()
            .ok_or_else(unauthorized)?;
        let context = parts
            .extensions
            .get::<AuthorizationContext>()
            .ok_or_else(unauthorized)?;
        let expires_at = match principal.authentication_type() {
            AuthenticationType::DevelopmentStaticToken => Utc::now() + Duration::minutes(5),
            AuthenticationType::Oidc => {
                principal.credential_expires_at().ok_or_else(unauthorized)?
            }
        };
        let identity = RequestIdentity::new(
            context.tenant_id,
            context.user_id,
            request_id,
            request_id,
            expires_at,
        )
        .map_err(|_| unauthorized())?;
        let services = parts
            .extensions
            .get::<ContractServices>()
            .cloned()
            .ok_or_else(unavailable)?;
        let idempotency_key = parts
            .headers
            .get("idempotency-key")
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);
        Ok(Self {
            identity,
            services,
            idempotency_key,
        })
    }
}

impl ContractRequest {
    pub fn app(&self) -> App {
        ContractService::new(self.services.store.clone(), self.services.authority.clone())
    }

    pub fn key(&self) -> Result<&str, RpcError> {
        self.idempotency_key
            .as_deref()
            .filter(|key| {
                !key.is_empty()
                    && key.len() <= 128
                    && key.bytes().all(|byte| byte.is_ascii_graphic())
            })
            .ok_or_else(|| self.error(Error::InvalidRequest))
    }

    pub fn error(&self, error: Error) -> RpcError {
        let status = match error {
            Error::NotFound => StatusCode::NOT_FOUND,
            Error::Forbidden => StatusCode::FORBIDDEN,
            Error::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Error::Domain(
                ContractError::VersionConflict
                | ContractError::SignedVersionImmutable
                | ContractError::ContentRevisionMismatch,
            )
            | Error::IdempotencyConflict
            | Error::CandidateStale
            | Error::AlreadyApplied
            | Error::ConfirmationExpired
            | Error::ConfirmationConsumed
            | Error::ConfirmationMismatch
            | Error::AuthorityChanged => StatusCode::CONFLICT,
            Error::InvalidRequest | Error::Domain(_) => StatusCode::UNPROCESSABLE_ENTITY,
        };
        RpcError {
            status,
            code: error.code(),
            message: error.to_string(),
            request_id: self.identity.request_id,
            trace_id: Some(self.identity.trace_id),
        }
    }

    pub(super) async fn managed_target(
        &self,
        tenant_id: Uuid,
        document_id: Uuid,
        access: ManagedAccess,
    ) -> Result<Option<Target>, ApiError> {
        if tenant_id != self.identity.tenant_id {
            return Err(managed_error(Error::NotFound, document_id));
        }
        let binding = self
            .services
            .authority
            .documents
            .binding(tenant_id, document_id)
            .await
            .map_err(|_| managed_error(Error::Unavailable, document_id))?;
        let Some(binding) = binding else {
            return Ok(None);
        };
        self.check_binding(binding, access)
            .await
            .map(Some)
            .map_err(|error| managed_error(error, document_id))
    }

    async fn check_binding(
        &self,
        binding: document::query::ManagedDocumentRef,
        access: ManagedAccess,
    ) -> Result<Target, Error> {
        let contract = self
            .services
            .store
            .get(self.identity.tenant_id, binding.contract_id)
            .await?
            .ok_or(Error::NotFound)?;
        let target = Target::from(&contract);
        let policy = &self.services.authority.policy;
        if matches!(access, ManagedAccess::Review) {
            policy
                .check_managed_review(&self.identity, target, binding.document_id)
                .await?;
        } else {
            let operation = if matches!(access, ManagedAccess::Read) {
                Operation::Read
            } else {
                Operation::Update
            };
            policy
                .check_managed_document(&self.identity, operation, target, binding.document_id)
                .await?;
        }
        Ok(target)
    }

    pub(super) async fn managed_scope(
        &self,
    ) -> Result<document_processing::ports::ProcessingReadScope, ApiError> {
        let all = self
            .services
            .authority
            .documents
            .managed_documents(self.identity.tenant_id)
            .await
            .map_err(|_| ApiError::service_unavailable("document authority"))?;
        let mut visible = Vec::new();
        let mut protected = Vec::with_capacity(all.len());
        for binding in all {
            protected.push(binding.document_id);
            match self.check_binding(binding, ManagedAccess::Read).await {
                Ok(_) => visible.push(binding.document_id),
                Err(Error::NotFound | Error::Forbidden) => (),
                Err(_) => return Err(ApiError::service_unavailable("contract authority")),
            }
        }
        Ok(document_processing::ports::ProcessingReadScope {
            protected_documents: protected,
            visible_managed_documents: visible,
        })
    }

    fn body<T>(&self, input: Result<Json<T>, JsonRejection>) -> Result<T, RpcError> {
        input
            .map(|Json(body)| body)
            .map_err(|_| self.error(Error::InvalidRequest))
    }
}

pub(super) fn managed_error(error: Error, document_id: Uuid) -> ApiError {
    use shared_kernel::error::AppError;
    match error {
        Error::NotFound => ApiError::not_found("document", document_id),
        Error::Forbidden => ApiError::from(AppError::Forbidden(
            "document permission required".to_owned(),
        )),
        Error::Domain(ContractError::ContentRevisionMismatch) => ApiError::from(
            AppError::Conflict("document content revision changed".to_owned()),
        ),
        _ => ApiError::service_unavailable("contract authority"),
    }
}

const CONTRACT_UPLOAD_TYPES: &[&str] = &[
    "text/plain",
    "text/markdown",
    "application/json",
    "application/pdf",
    "application/msword",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
];

async fn upload_managed(
    ctx: ContractRequest,
    State(state): State<Arc<AppState>>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> Result<Response, RpcError> {
    use document::application::CreateDocumentCommand;
    use document::domain::{ContentRevision, DocumentContentReference};

    let id = route_path(&ctx, path)?;
    let mut key = Sha256::new();
    key.update(b"contract-managed-upload:v1\0");
    key.update(ctx.identity.tenant_id.as_bytes());
    key.update(ctx.identity.principal_id.as_bytes());
    key.update(ctx.key()?.as_bytes());
    let app = ctx.app();
    app.document_upload_target(&ctx.identity, id)
        .await
        .map_err(|error| ctx.error(error))?;
    let multipart = multipart.map_err(|error| {
        let mut response = ctx.error(Error::InvalidRequest);
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            response.status = StatusCode::PAYLOAD_TOO_LARGE;
        }
        response
    })?;
    let staged = super::upload::stage_upload(multipart, CONTRACT_UPLOAD_TYPES, &headers)
        .await
        .map_err(|error| {
            let mut response = match error.error {
                shared_kernel::error::AppError::Validation(_) => ctx.error(Error::InvalidRequest),
                _ => ctx.error(Error::Unavailable),
            };
            if error.status_override == Some(StatusCode::PAYLOAD_TOO_LARGE) {
                response.status = StatusCode::PAYLOAD_TOO_LARGE;
            }
            response
        })?;
    let document_id = Uuid::now_v7();
    let revision_id = Uuid::now_v7();
    let content_hash = hex::encode(staged.sha256);
    let command = CreateDocumentCommand {
        tenant_id: ctx.identity.tenant_id,
        user_id: ctx.identity.principal_id,
        original_filename: staged.filename.clone(),
        content_type: staged.content_type.clone(),
        object_key: "source".to_owned(),
        size_bytes: i64::try_from(staged.size).ok(),
        sha256: Some(content_hash.clone()),
        revision_id: Some(revision_id),
        idempotency_key: format!("contract-upload:{}", hex::encode(key.finalize())),
    };
    let create = &state.documents.create;
    let receipt = create
        .replay_managed(document_id, id, command.clone())
        .await
        .map_err(|error| managed_create_error(&ctx, &error))?;
    if let Some(receipt) = receipt {
        return managed_upload_response(&ctx, id, receipt.document.id(), true).await;
    }
    require_upload_draft(&ctx, &app, id).await?;
    let initial = ContentRevision::new(1).map_err(|_| ctx.error(Error::Unavailable))?;
    let reference = DocumentContentReference::new_revision(
        command.tenant_id,
        document_id,
        revision_id,
        initial,
    )
    .map_err(|_| ctx.error(Error::InvalidRequest))?;
    let key = object_storage::ObjectKey::new(reference.as_storage_key())
        .map_err(|_| ctx.error(Error::InvalidRequest))?;
    let storage = &ctx.services.authority.storage;
    let body = staged
        .stream()
        .await
        .map_err(|_| ctx.error(Error::Unavailable))?;
    create
        .reserve_managed(document_id, id, command.clone())
        .await
        .map_err(|error| managed_create_error(&ctx, &error))?;
    let metadata = [("sha256".to_owned(), content_hash)].into();
    // The storage request expires well before the Document-owned reservation.
    // Recovery retains ambiguous attempts once the request has lost ownership.
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        storage.put_stream(&key, body, staged.size, &staged.content_type, &metadata),
    )
    .await
    .map_err(|_| ctx.error(Error::Unavailable))?
    .map_err(|_| ctx.error(Error::Unavailable))?;
    require_upload_draft(&ctx, &app, id).await?;
    let receipt = create
        .execute_managed(document_id, id, command)
        .await
        .map_err(|error| managed_create_error(&ctx, &error))?;
    managed_upload_response(&ctx, id, receipt.document.id(), receipt.replayed).await
}

async fn require_upload_draft(ctx: &ContractRequest, app: &App, id: Uuid) -> Result<(), RpcError> {
    let (_, status) = app
        .document_upload_target(&ctx.identity, id)
        .await
        .map_err(|error| ctx.error(error))?;
    if status != ContractStatus::Draft {
        return Err(ctx.error(Error::Domain(ContractError::SignedVersionImmutable)));
    }
    Ok(())
}

async fn managed_upload_response(
    ctx: &ContractRequest,
    contract_id: Uuid,
    document_id: Uuid,
    replayed: bool,
) -> Result<Response, RpcError> {
    ctx.app()
        .document_upload_target(&ctx.identity, contract_id)
        .await
        .map_err(|error| ctx.error(error))?;
    if replayed {
        ctx.check_binding(
            document::query::ManagedDocumentRef {
                document_id,
                contract_id,
            },
            ManagedAccess::Read,
        )
        .await
        .map_err(|error| ctx.error(error))?;
    }
    let source = ctx
        .services
        .authority
        .documents
        .initial_revision(ctx.identity.tenant_id, contract_id, document_id)
        .await
        .map_err(|_| ctx.error(Error::Unavailable))?
        .ok_or_else(|| ctx.error(Error::NotFound))?;
    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::ok(json!({
            "document_id": document_id,
            "revision_id": source.revision_id,
            "content_revision": source.revision_no,
        }))),
    )
        .into_response())
}

fn managed_create_error(
    ctx: &ContractRequest,
    error: &document::application::CreateDocumentError,
) -> RpcError {
    use document::application::CreateDocumentError;
    ctx.error(match error {
        CreateDocumentError::Validation(_) => Error::InvalidRequest,
        CreateDocumentError::IdempotencyConflict => Error::IdempotencyConflict,
        CreateDocumentError::Unavailable | CreateDocumentError::Failed => Error::Unavailable,
    })
}

async fn latest_contract_run(
    ctx: ContractRequest,
    path: Result<Path<(Uuid, Uuid, Uuid)>, PathRejection>,
) -> Result<Response, RpcError> {
    let (id, document_id, revision_id) = route_path(&ctx, path)?;
    let target = ctx
        .app()
        .preview_document(&ctx.identity, id, document_id, revision_id)
        .await
        .map_err(|error| ctx.error(error))?;
    let detail = ctx
        .services
        .authority
        .latest_for_revision(target, document_id, revision_id)
        .await
        .map_err(|error| ctx.error(error))?;
    Ok((
        [(CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        ApiResponse::ok(detail.as_ref().map(super::processing::response)),
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AmountBody {
    value: String,
    currency: Currency,
}

fn fields(
    title: &str,
    amount: Option<AmountBody>,
    effective_on: Option<String>,
    expires_on: Option<String>,
) -> Result<Fields, Error> {
    let amount = amount
        .map(|amount| Money::parse(&amount.value, amount.currency))
        .transpose()?;
    // Chrono alone accepts unpadded components. Reject aliases before the
    // command fingerprint is built, including on an idempotent replay.
    let civil_date = |value: String| {
        if value.len() != 10 {
            return Err(Error::InvalidRequest);
        }
        value
            .parse::<NaiveDate>()
            .ok()
            .filter(|date| date.to_string() == value)
            .ok_or(Error::InvalidRequest)
    };
    Ok(Fields::new(
        title,
        amount,
        effective_on.map(civil_date).transpose()?,
        expires_on.map(civil_date).transpose()?,
    )?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    organization_unit_id: Uuid,
    title: String,
    amount: Option<AmountBody>,
    effective_on: Option<String>,
    expires_on: Option<String>,
}

async fn create(
    ctx: ContractRequest,
    body: Result<Json<CreateBody>, JsonRejection>,
) -> Result<Response, RpcError> {
    let input = ctx.body(body)?;
    let fields = fields(
        &input.title,
        input.amount,
        input.effective_on,
        input.expires_on,
    )
    .map_err(|error| ctx.error(error))?;
    let result = ctx
        .app()
        .create(
            &ctx.identity,
            ctx.key()?,
            input.organization_unit_id,
            fields,
            Utc::now(),
        )
        .await
        .map_err(|error| ctx.error(error))?;
    Ok(write_response(StatusCode::CREATED, result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateBody {
    expected_version: i64,
    title: String,
    amount: Option<AmountBody>,
    effective_on: Option<String>,
    expires_on: Option<String>,
}

fn route_path<T>(
    ctx: &ContractRequest,
    path: Result<Path<T>, PathRejection>,
) -> Result<T, RpcError> {
    path.map(|Path(value)| value)
        .map_err(|_| ctx.error(Error::InvalidRequest))
}

async fn update(
    ctx: ContractRequest,
    path: Result<Path<Uuid>, PathRejection>,
    body: Result<Json<UpdateBody>, JsonRejection>,
) -> Result<Response, RpcError> {
    let id = route_path(&ctx, path)?;
    let input = ctx.body(body)?;
    let fields = fields(
        &input.title,
        input.amount,
        input.effective_on,
        input.expires_on,
    )
    .map_err(|error| ctx.error(error))?;
    let command = UpdateInput {
        contract_id: id,
        expected_version: input.expected_version,
        fields,
    };
    let result = ctx
        .app()
        .update_draft(&ctx.identity, ctx.key()?, command, Utc::now())
        .await
        .map_err(|error| ctx.error(error))?;
    Ok(write_response(StatusCode::OK, result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkBody {
    expected_version: i64,
    document_id: Uuid,
    revision_id: Uuid,
    content_revision: i64,
}

async fn link(
    ctx: ContractRequest,
    path: Result<Path<Uuid>, PathRejection>,
    body: Result<Json<LinkBody>, JsonRejection>,
) -> Result<Response, RpcError> {
    let id = route_path(&ctx, path)?;
    let input = ctx.body(body)?;
    let command = LinkInput {
        contract_id: id,
        expected_version: input.expected_version,
        document_id: input.document_id,
        revision_id: input.revision_id,
        content_revision: input.content_revision,
    };
    let result = ctx
        .app()
        .link(&ctx.identity, ctx.key()?, command, Utc::now())
        .await
        .map_err(|error| ctx.error(error))?;
    Ok(write_response(StatusCode::OK, result))
}

async fn preview_document(
    ctx: ContractRequest,
    path: Result<Path<(Uuid, Uuid, Uuid)>, PathRejection>,
) -> Result<Response, RpcError> {
    const MAX_PREVIEW_BYTES: usize = 256 * 1024;
    let (id, document_id, revision_id) = route_path(&ctx, path)?;
    let target = ctx
        .app()
        .preview_document(&ctx.identity, id, document_id, revision_id)
        .await
        .map_err(|error| ctx.error(error))?;
    let source = ctx
        .services
        .authority
        .managed_revision(target, document_id, revision_id)
        .await
        .map_err(|error| ctx.error(error))?;
    let too_large = || RpcError {
        status: StatusCode::PAYLOAD_TOO_LARGE,
        code: "PREVIEW_TOO_LARGE",
        message: "document exceeds the preview size limit".to_owned(),
        request_id: ctx.identity.request_id,
        trace_id: Some(ctx.identity.trace_id),
    };
    if source
        .size_bytes
        .is_some_and(|size| usize::try_from(size).map_or(true, |size| size > MAX_PREVIEW_BYTES))
    {
        return Err(too_large());
    }
    let key = object_storage::ObjectKey::new(source.storage_key())
        .map_err(|_| ctx.error(Error::Unavailable))?;
    let mut object = ctx
        .services
        .authority
        .storage
        .open_stream(&key)
        .await
        .map_err(|_| ctx.error(Error::Unavailable))?;
    if object.metadata.content_length > MAX_PREVIEW_BYTES as u64 {
        return Err(too_large());
    }
    let mut text = Vec::new();
    while let Some(chunk) = object.body.next().await {
        let chunk = chunk.map_err(|_| ctx.error(Error::Unavailable))?;
        if text.len().saturating_add(chunk.len()) > MAX_PREVIEW_BYTES {
            return Err(too_large());
        }
        text.extend_from_slice(&chunk);
    }
    if !source.matches_bytes(&text) {
        return Err(ctx.error(ContractError::ContentRevisionMismatch.into()));
    }
    let text = String::from_utf8(text).map_err(|_| ctx.error(Error::InvalidRequest))?;
    Ok((
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        text,
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    status: Option<ContractStatus>,
    organization_unit_id: Option<Uuid>,
    page_size: Option<u16>,
    cursor: Option<String>,
}

async fn list(
    ctx: ContractRequest,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Response, RpcError> {
    let Query(query) = query.map_err(|_| ctx.error(Error::InvalidRequest))?;
    let page =
        Page::new(query.page_size.unwrap_or(25), query.cursor).map_err(|error| ctx.error(error))?;
    let filter = ListFilter {
        organization_unit_id: query.organization_unit_id,
        status: query.status,
    };
    let result = ctx
        .app()
        .list(&ctx.identity, filter, page)
        .await
        .map_err(|error| ctx.error(error))?;
    let items: Vec<_> = result.items.into_iter().map(|item| json!({
        "contract_id": item.target.contract_id, "organization_unit_id": item.target.organization_unit_id,
        "title": item.title, "status": item.status, "aggregate_version": item.aggregate_version,
        "version_no": item.version_no, "created_at": item.created_at,
    })).collect();
    Ok(ApiResponse::ok(json!({"items": items, "next_cursor": result.next_cursor})).into_response())
}

async fn detail(
    ctx: ContractRequest,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Response, RpcError> {
    let id = route_path(&ctx, path)?;
    let result = ctx
        .app()
        .detail(&ctx.identity, id)
        .await
        .map_err(|error| ctx.error(error))?;
    let mut view = history_item(result.current);
    if let Some(source) = result.linked_source {
        view.insert("linked_source".to_owned(), source_view(source));
    }
    Ok(ApiResponse::ok(view).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionsQuery {
    page_size: Option<u16>,
    cursor: Option<String>,
}

async fn versions(
    ctx: ContractRequest,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<VersionsQuery>, QueryRejection>,
) -> Result<Response, RpcError> {
    let id = route_path(&ctx, path)?;
    let Query(query) = query.map_err(|_| ctx.error(Error::InvalidRequest))?;
    let page =
        Page::new(query.page_size.unwrap_or(25), query.cursor).map_err(|error| ctx.error(error))?;
    let result = ctx
        .app()
        .history(&ctx.identity, id, page)
        .await
        .map_err(|error| ctx.error(error))?;
    let items: Vec<_> = result.items.into_iter().map(history_item).collect();
    Ok(ApiResponse::ok(json!({"items": items, "next_cursor": result.next_cursor})).into_response())
}

fn source_view(source: contract::domain::DocumentRevisionRef) -> Value {
    json!({
        "document_id": source.document_id(), "revision_id": source.revision_id(),
        "content_revision": source.content_revision(),
    })
}

fn history_item(item: HistoryItem) -> Map<String, Value> {
    let amount = item
        .fields
        .amount()
        .map(|money| json!({"value": money.decimal(), "currency": money.currency()}));
    let mut body = Map::from_iter([
        ("contract_id".to_owned(), json!(item.target.contract_id)),
        (
            "organization_unit_id".to_owned(),
            json!(item.target.organization_unit_id),
        ),
        (
            "aggregate_version".to_owned(),
            json!(item.aggregate_version),
        ),
        ("version_no".to_owned(), json!(item.version_no)),
        ("status".to_owned(), json!(item.status)),
        ("recorded_at".to_owned(), json!(item.recorded_at)),
        (
            "fields".to_owned(),
            json!({
                "title": item.fields.title(), "amount": amount,
                "effective_on": item.fields.effective_on(), "expires_on": item.fields.expires_on(),
            }),
        ),
    ]);
    if let Some(source) = item.source {
        body.insert("source".to_owned(), source_view(source));
    }
    if let Some(candidate) = item.candidate {
        let review = candidate.review();
        body.insert("candidate".to_owned(), json!({
            "job_id": review.candidate().job_id(), "candidate_id": review.candidate().candidate_id(),
            "candidate_version": review.candidate().version(), "review_id": review.review_id(),
            "reviewer_id": review.reviewer_id(), "evidence": candidate.evidence(),
        }));
    }
    if let Some(signature) = item.signature {
        body.insert("signature".to_owned(), json!(signature));
    }
    body
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyBody {
    job_id: Uuid,
    candidate_id: Uuid,
    candidate_version: i64,
    selected_fields: Vec<FieldName>,
    expected_version: i64,
}

async fn prepare_apply(
    ctx: ContractRequest,
    path: Result<Path<Uuid>, PathRejection>,
    body: Result<Json<ApplyBody>, JsonRejection>,
) -> Result<Response, RpcError> {
    let id = route_path(&ctx, path)?;
    let input = ctx.body(body)?;
    let action = (|| {
        let candidate = CandidateRef::new(
            input.job_id.try_into()?,
            input.candidate_id.try_into()?,
            input.candidate_version,
        )?;
        Action::apply(candidate, input.selected_fields)
    })()
    .map_err(|error| ctx.error(error))?;
    prepare(&ctx, id, input.expected_version, action).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignBody {
    version_no: i64,
    expected_version: i64,
}

async fn prepare_sign(
    ctx: ContractRequest,
    path: Result<Path<Uuid>, PathRejection>,
    body: Result<Json<SignBody>, JsonRejection>,
) -> Result<Response, RpcError> {
    let id = route_path(&ctx, path)?;
    let input = ctx.body(body)?;
    prepare(
        &ctx,
        id,
        input.expected_version,
        Action::Sign {
            version_no: input.version_no,
        },
    )
    .await
}

async fn prepare(
    ctx: &ContractRequest,
    id: Uuid,
    expected_version: i64,
    action: Action,
) -> Result<Response, RpcError> {
    let command = ApprovalInput {
        contract_id: id,
        expected_version,
        action,
    };
    let result = ctx
        .app()
        .prepare(&ctx.identity, ctx.key()?, command, Utc::now())
        .await
        .map_err(|error| ctx.error(error))?;
    Ok(write_response(StatusCode::CREATED, result))
}

async fn preview_apply(
    ctx: ContractRequest,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
) -> Result<Response, RpcError> {
    let (id, preparation) = route_path(&ctx, path)?;
    preview(&ctx, id, preparation, ActionKind::Apply).await
}

async fn preview_sign(
    ctx: ContractRequest,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
) -> Result<Response, RpcError> {
    let (id, preparation) = route_path(&ctx, path)?;
    preview(&ctx, id, preparation, ActionKind::Sign).await
}

async fn preview(
    ctx: &ContractRequest,
    id: Uuid,
    preparation: Uuid,
    action: ActionKind,
) -> Result<Response, RpcError> {
    let result = ctx
        .app()
        .preview(&ctx.identity, id, preparation, action, Utc::now())
        .await
        .map_err(|error| ctx.error(error))?;
    let mut response = ApiResponse::ok(json!({
        "preparation_id": result.outcome.preparation_id, "action": result.action,
        "contract_id": result.contract_id, "version_no": result.version_no,
        "expected_version": result.expected_version, "risk": "high", "impact": result.impact,
        "expires_at": result.outcome.expires_at, "preview_digest": hex::encode(result.preview_digest),
        "confirmation_nonce": URL_SAFE_NO_PAD.encode(result.confirmation_nonce),
    })).into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmBody {
    expected_version: i64,
    preview_digest: String,
    confirmation_nonce: String,
}

async fn confirm_apply(
    ctx: ContractRequest,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    body: Result<Json<ConfirmBody>, JsonRejection>,
) -> Result<Response, RpcError> {
    let (id, preparation) = route_path(&ctx, path)?;
    let input = ctx.body(body)?;
    confirm(&ctx, id, preparation, ActionKind::Apply, input).await
}

async fn confirm_sign(
    ctx: ContractRequest,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    body: Result<Json<ConfirmBody>, JsonRejection>,
) -> Result<Response, RpcError> {
    let (id, preparation) = route_path(&ctx, path)?;
    let input = ctx.body(body)?;
    confirm(&ctx, id, preparation, ActionKind::Sign, input).await
}

async fn confirm(
    ctx: &ContractRequest,
    id: Uuid,
    preparation_id: Uuid,
    action: ActionKind,
    input: ConfirmBody,
) -> Result<Response, RpcError> {
    let mut digest = [0; 32];
    if input
        .preview_digest
        .bytes()
        .any(|byte| byte.is_ascii_uppercase())
        || hex::decode_to_slice(&input.preview_digest, &mut digest).is_err()
    {
        return Err(ctx.error(Error::ConfirmationMismatch));
    }
    if input.confirmation_nonce.len() != 43 {
        return Err(ctx.error(Error::ConfirmationMismatch));
    }
    let nonce = URL_SAFE_NO_PAD
        .decode(input.confirmation_nonce)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| ctx.error(Error::ConfirmationMismatch))?;
    let command = ConfirmInput {
        contract_id: id,
        preparation_id,
        action,
        expected_version: input.expected_version,
        preview_digest: digest,
        confirmation_nonce: nonce,
    };
    let result = ctx
        .app()
        .confirm(&ctx.identity, ctx.key()?, command, Utc::now())
        .await
        .map_err(|error| ctx.error(error))?;
    Ok(write_response(StatusCode::OK, result))
}

fn write_response(status: StatusCode, result: ContractResponse) -> Response {
    let data = match result {
        ContractResponse::Contract {
            target,
            aggregate_version,
            version_no,
            status,
        } => json!({
            "contract_id": target.contract_id, "organization_unit_id": target.organization_unit_id,
            "aggregate_version": aggregate_version, "version_no": version_no, "status": status,
        }),
        ContractResponse::Prepared {
            preparation_id,
            expires_at,
        } => json!({
            "preparation_id": preparation_id, "expires_at": expires_at,
        }),
        ContractResponse::Applied {
            target,
            aggregate_version,
            version_no,
            applied_fields,
        } => json!({
            "contract_id": target.contract_id, "aggregate_version": aggregate_version, "version_no": version_no, "applied_fields": applied_fields,
        }),
        ContractResponse::Signed {
            target,
            aggregate_version,
            signature,
        } => json!({
            "contract_id": target.contract_id, "aggregate_version": aggregate_version,
            "version_no": signature.version_no, "signed_at": signature.signed_at, "signed_by": signature.signed_by,
        }),
    };
    (status, Json(ApiResponse::ok(data))).into_response()
}
