-- Document Management owns the immutable Contract resource reference.
ALTER TABLE documents ADD COLUMN managed_contract_id TEXT CHECK (
    managed_contract_id IS NULL
    OR (length(managed_contract_id) = 36
        AND managed_contract_id <> '00000000-0000-0000-0000-000000000000'
        AND deletion_state = 'present')
);
CREATE INDEX documents_managed_contract_lookup
    ON documents (tenant_id, managed_contract_id, id) WHERE managed_contract_id IS NOT NULL;

CREATE TRIGGER documents_protect_managed_contract_reference_update
    BEFORE UPDATE OF managed_contract_id ON documents
    WHEN NEW.managed_contract_id IS NOT OLD.managed_contract_id
    BEGIN SELECT RAISE(ABORT, 'document management reference is immutable'); END;

CREATE TRIGGER documents_protect_managed_contract_reference_delete
    BEFORE DELETE ON documents
    WHEN OLD.managed_contract_id IS NOT NULL
    BEGIN SELECT RAISE(ABORT, 'document retention blocks deletion'); END;
