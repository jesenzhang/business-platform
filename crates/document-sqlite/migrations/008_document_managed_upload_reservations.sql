-- Document Management reserves the exact object identity before upload.
CREATE TABLE document_managed_upload_reservations (
    document_id TEXT PRIMARY KEY NOT NULL,
    tenant_id TEXT NOT NULL,
    revision_id TEXT NOT NULL UNIQUE,
    contract_id TEXT NOT NULL,
    request_fingerprint TEXT NOT NULL CHECK (length(request_fingerprint) = 64),
    expires_at INTEGER NOT NULL,
    cleanup_after INTEGER NOT NULL CHECK (cleanup_after >= expires_at)
);

CREATE INDEX document_managed_upload_cleanup_due
    ON document_managed_upload_reservations (cleanup_after, document_id);
