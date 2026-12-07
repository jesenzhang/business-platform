-- Document Intelligence owns the profile and sequence of runs for a managed revision.
ALTER TABLE document_processing_jobs ADD COLUMN contract_profile TEXT;
ALTER TABLE document_processing_jobs ADD COLUMN contract_media_type TEXT;
ALTER TABLE document_processing_jobs ADD COLUMN contract_run_no INTEGER CHECK (
    (contract_profile IS NULL AND contract_media_type IS NULL AND contract_run_no IS NULL)
    OR (document_revision_id IS NOT NULL AND contract_profile IS NOT NULL
        AND contract_profile = 'contract.fields.v1' AND contract_media_type IS NOT NULL
        AND contract_media_type IN ('text/plain', 'text/markdown', 'application/json')
        AND contract_run_no IS NOT NULL AND contract_run_no > 0)
);

CREATE UNIQUE INDEX processing_contract_revision_runs
    ON document_processing_jobs (tenant_id, document_id, document_revision_id, contract_run_no DESC)
    WHERE contract_run_no IS NOT NULL;

CREATE TABLE document_processing_contract_sequences (
    tenant_id TEXT NOT NULL,
    document_id TEXT NOT NULL,
    document_revision_id TEXT NOT NULL,
    last_run_no INTEGER NOT NULL CHECK (last_run_no > 0),
    PRIMARY KEY (tenant_id, document_id, document_revision_id)
);
