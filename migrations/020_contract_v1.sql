-- PLAN-0017 S3. Contract owns these rows and every version they reference.
-- Canonical UUID text and UTC microseconds have the same ordering in both catalogs.
CREATE TABLE contract_aggregates (
    tenant_id TEXT NOT NULL,
    contract_id TEXT NOT NULL,
    organization_unit_id TEXT NOT NULL,
    aggregate_version BIGINT NOT NULL CHECK (aggregate_version > 0),
    current_version BIGINT NOT NULL CHECK (current_version > 0 AND current_version <= aggregate_version),
    created_at_us BIGINT NOT NULL,
    linked_source TEXT,
    signature TEXT,
    PRIMARY KEY (tenant_id, contract_id)
);

CREATE INDEX contract_listing_idx
    ON contract_aggregates (tenant_id, created_at_us DESC, contract_id DESC);
CREATE INDEX contract_org_listing_idx
    ON contract_aggregates (tenant_id, organization_unit_id, created_at_us DESC, contract_id DESC);

CREATE TABLE contract_versions (
    tenant_id TEXT NOT NULL,
    contract_id TEXT NOT NULL,
    version_no BIGINT NOT NULL CHECK (version_no > 0),
    snapshot TEXT NOT NULL,
    PRIMARY KEY (tenant_id, contract_id, version_no),
    FOREIGN KEY (tenant_id, contract_id)
        REFERENCES contract_aggregates (tenant_id, contract_id)
);

CREATE TABLE contract_preparations (
    tenant_id TEXT NOT NULL,
    contract_id TEXT NOT NULL,
    principal_id TEXT NOT NULL,
    preparation_id TEXT NOT NULL,
    expires_at_us BIGINT NOT NULL,
    consumed BIGINT NOT NULL DEFAULT 0 CHECK (consumed IN (0, 1)),
    preparation TEXT NOT NULL,
    PRIMARY KEY (tenant_id, contract_id, principal_id, preparation_id),
    FOREIGN KEY (tenant_id, contract_id)
        REFERENCES contract_aggregates (tenant_id, contract_id)
);

CREATE TABLE contract_idempotency (
    tenant_id TEXT NOT NULL,
    principal_id TEXT NOT NULL,
    operation TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    fingerprint TEXT NOT NULL CHECK (length(fingerprint) = 64),
    expires_at_us BIGINT NOT NULL,
    access TEXT NOT NULL,
    response TEXT NOT NULL,
    PRIMARY KEY (tenant_id, principal_id, operation, idempotency_key)
);
CREATE INDEX contract_idempotency_expiry_idx ON contract_idempotency (expires_at_us);

CREATE TABLE contract_candidate_applications (
    tenant_id TEXT NOT NULL,
    contract_id TEXT NOT NULL,
    candidate_id TEXT NOT NULL,
    candidate_version BIGINT NOT NULL CHECK (candidate_version > 0),
    PRIMARY KEY (tenant_id, contract_id, candidate_id, candidate_version),
    FOREIGN KEY (tenant_id, contract_id)
        REFERENCES contract_aggregates (tenant_id, contract_id)
);
