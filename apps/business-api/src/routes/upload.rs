use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Multipart, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use crate::api_error::ApiError;
use crate::api_response::ApiResponse;
use crate::routes::documents::DocumentResponse;
use crate::state::AppState;
use object_storage::{ObjectKey, StorageError};
use shared_kernel::TenantContext;

const MAX_UPLOAD_BYTES: u64 = 10 * 1024 * 1024;
const ALLOWED_CONTENT_TYPES: [&str; 4] = [
    "application/pdf",
    "text/plain",
    "application/msword",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
];

fn trace(mut error: ApiError, headers: &HeaderMap) -> ApiError {
    if let Some(request_id) = headers
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
    {
        error = error.with_trace_id(request_id.to_string());
    }
    error
}

fn multipart_error(
    error: &axum::extract::multipart::MultipartError,
    headers: &HeaderMap,
) -> ApiError {
    use std::error::Error as _;
    let limited_stream =
        std::iter::successors(error.source(), |cause| std::error::Error::source(*cause))
            .any(<dyn std::error::Error>::is::<http_body_util::LengthLimitError>);
    let mut response = ApiError::validation("malformed multipart upload");
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE || limited_stream {
        response.status_override = Some(StatusCode::PAYLOAD_TOO_LARGE);
    }
    trace(response, headers)
}

fn deterministic_document_id(tenant_id: Uuid, idempotency_key: &str) -> Uuid {
    let mut digest = Sha256::new();
    digest.update(b"business-platform-upload:v1\0");
    digest.update(tenant_id.as_bytes());
    digest.update(idempotency_key.as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest.finalize()[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn deterministic_revision_id(
    tenant_id: Uuid,
    idempotency_key: &str,
    content_sha256: &[u8],
) -> Uuid {
    let mut digest = Sha256::new();
    digest.update(b"business-platform-upload-revision:v1\0");
    digest.update(tenant_id.as_bytes());
    digest.update(idempotency_key.as_bytes());
    digest.update(content_sha256);
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest.finalize()[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn storage_error(_: StorageError) -> ApiError {
    ApiError::from(shared_kernel::error::AppError::ExternalService {
        service: "object storage".to_string(),
        message: "object storage is unavailable".to_string(),
    })
}

pub(super) struct StagedUpload {
    file: tokio::fs::File,
    pub filename: String,
    pub content_type: String,
    pub sha256: [u8; 32],
    pub size: u64,
}

impl StagedUpload {
    pub async fn stream(&self) -> Result<object_storage::ObjectStream, ApiError> {
        let input = self.file.try_clone().await.map_err(|_| {
            ApiError::from(shared_kernel::error::AppError::Internal(
                "upload staging failed".to_string(),
            ))
        })?;
        Ok(Box::pin(ReaderStream::new(input).map(|chunk| {
            chunk.map_err(|error| StorageError::Io(error.to_string()))
        })))
    }
}

pub(super) async fn stage_upload(
    mut multipart: Multipart,
    allowed_content_types: &[&str],
    headers: &HeaderMap,
) -> Result<StagedUpload, ApiError> {
    let mut filename = None;
    let mut content_type = None;
    let staging_error = |_| {
        trace(
            ApiError::from(shared_kernel::error::AppError::Internal(
                "upload staging failed".to_string(),
            )),
            headers,
        )
    };
    // The operating system releases this anonymous file with the last handle,
    // including when the upload process stops before initialization completes.
    let staging_file = tempfile::tempfile().map_err(staging_error)?;
    let mut file = tokio::fs::File::from_std(staging_file);
    let mut size = 0_u64;
    let mut content_hasher = Sha256::new();
    let mut found_file = false;
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|error| multipart_error(&error, headers))?
    {
        if field.name() != Some("file") {
            while field
                .chunk()
                .await
                .map_err(|error| multipart_error(&error, headers))?
                .is_some()
            {}
            continue;
        }
        if found_file {
            return Err(trace(
                ApiError::validation("only one file is allowed"),
                headers,
            ));
        }
        found_file = true;
        filename = field.file_name().map(ToOwned::to_owned);
        content_type = field.content_type().map(ToOwned::to_owned);
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|error| multipart_error(&error, headers))?
        {
            size = size.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
            if size > MAX_UPLOAD_BYTES {
                let mut error = ApiError::validation("upload exceeds the 10 MiB limit");
                error.status_override = Some(StatusCode::PAYLOAD_TOO_LARGE);
                return Err(trace(error, headers));
            }
            content_hasher.update(&chunk);
            file.write_all(&chunk).await.map_err(|_| {
                trace(
                    ApiError::from(shared_kernel::error::AppError::Internal(
                        "upload staging failed".to_string(),
                    )),
                    headers,
                )
            })?;
        }
    }
    file.flush().await.map_err(|_| {
        trace(
            ApiError::from(shared_kernel::error::AppError::Internal(
                "upload staging failed".to_string(),
            )),
            headers,
        )
    })?;
    file.rewind().await.map_err(staging_error)?;

    let filename = filename
        .filter(|value| !value.trim().is_empty() && value.len() <= 500)
        .ok_or_else(|| trace(ApiError::validation("file name is required"), headers))?;
    let content_type = content_type
        .filter(|value| allowed_content_types.contains(&value.as_str()))
        .ok_or_else(|| trace(ApiError::validation("unsupported content type"), headers))?;
    if !found_file {
        return Err(trace(ApiError::validation("file is required"), headers));
    }

    Ok(StagedUpload {
        file,
        filename,
        content_type,
        size,
        sha256: content_hasher.finalize().into(),
    })
}

#[allow(clippy::too_many_lines)]
pub async fn upload_document(
    axum::Extension(context): axum::Extension<TenantContext>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Result<Response, ApiError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id)
        .map_err(|_| trace(ApiError::validation("invalid tenant context"), &headers))?;
    let user_id = Uuid::parse_str(&context.user_id)
        .map_err(|_| trace(ApiError::validation("invalid user context"), &headers))?;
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
    let storage = state.storage.as_ref().ok_or_else(|| {
        trace(
            ApiError::from(shared_kernel::error::AppError::ExternalService {
                service: "object storage".to_string(),
                message: "object storage is unavailable".to_string(),
            }),
            &headers,
        )
    })?;

    let staged = stage_upload(multipart, &ALLOWED_CONTENT_TYPES, &headers)
        .await
        .map_err(|mut error| {
            error.status_override = None;
            error
        })?;
    let size = staged.size;
    let filename = staged.filename.clone();
    let content_type = staged.content_type.clone();

    let document_id = deterministic_document_id(tenant_id, idempotency_key);
    let content_sha256 = staged.sha256;
    let content_sha256_hex = hex::encode(content_sha256);
    let revision_id = deterministic_revision_id(tenant_id, idempotency_key, &content_sha256);
    let mut name_digest = Sha256::new();
    name_digest.update(tenant_id.as_bytes());
    name_digest.update(idempotency_key.as_bytes());
    let logical_path = format!("uploads/{}.bin", hex::encode(name_digest.finalize()));
    let command = document::application::CreateDocumentCommand {
        tenant_id,
        user_id,
        original_filename: filename,
        content_type: content_type.clone(),
        object_key: logical_path,
        size_bytes: Some(i64::try_from(size).unwrap_or(i64::MAX)),
        sha256: Some(content_sha256_hex.clone()),
        revision_id: Some(revision_id),
        idempotency_key: idempotency_key.to_string(),
    };
    let document = document::domain::DocumentMetadata::create_with_revision_id(
        document_id,
        tenant_id,
        command.original_filename.clone(),
        command.content_type.clone(),
        command.object_key.clone(),
        user_id,
        command.size_bytes,
        revision_id,
    )
    .map_err(|_| trace(ApiError::validation("invalid upload metadata"), &headers))?;
    let object_key = ObjectKey::new(document.object_key())
        .map_err(|_| trace(ApiError::validation("invalid upload key"), &headers))?;
    let body = staged
        .stream()
        .await
        .map_err(|error| trace(error, &headers))?;
    let mut storage_metadata = BTreeMap::new();
    storage_metadata.insert("sha256".to_string(), content_sha256_hex);
    if let Err(error) = storage
        .objects
        .put_stream(&object_key, body, size, &content_type, &storage_metadata)
        .await
    {
        return Err(trace(storage_error(error), &headers));
    }

    let result = state
        .documents
        .create
        .execute_with_id(Some(document_id), command)
        .await;

    match result {
        Ok(result) => {
            let status = if result.replayed {
                StatusCode::OK
            } else {
                StatusCode::CREATED
            };
            Ok((
                status,
                Json(ApiResponse::ok(DocumentResponse::from(result.document))),
            )
                .into_response())
        }
        Err(error) => {
            let _ = storage.objects.delete(&object_key).await;
            Err(trace(ApiError::from(error), &headers))
        }
    }
}
