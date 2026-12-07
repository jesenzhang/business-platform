-- Document Management reserves the exact object identity before upload.
CREATE TABLE document_managed_upload_reservations (
    document_id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    revision_id UUID NOT NULL UNIQUE,
    contract_id UUID NOT NULL,
    request_fingerprint CHAR(64) NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    cleanup_after TIMESTAMPTZ NOT NULL CHECK (cleanup_after >= expires_at)
);

CREATE INDEX document_managed_upload_cleanup_due
    ON document_managed_upload_reservations (cleanup_after, document_id);
