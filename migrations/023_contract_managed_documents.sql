-- Document Management owns the immutable Contract resource reference.
ALTER TABLE documents ADD COLUMN managed_contract_id UUID;
ALTER TABLE documents ADD CONSTRAINT documents_managed_contract_present CHECK (
    managed_contract_id IS NULL
    OR (managed_contract_id <> '00000000-0000-0000-0000-000000000000'::UUID AND deletion_state = 'present')
);
CREATE INDEX documents_managed_contract_lookup
    ON documents (tenant_id, managed_contract_id, id) WHERE managed_contract_id IS NOT NULL;

CREATE FUNCTION document_protect_managed_contract_reference() RETURNS TRIGGER
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF OLD.managed_contract_id IS NOT NULL THEN
            RAISE EXCEPTION 'document retention blocks deletion' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    END IF;
    IF NEW.managed_contract_id IS DISTINCT FROM OLD.managed_contract_id THEN
        RAISE EXCEPTION 'document management reference is immutable' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER documents_protect_managed_contract_reference
    BEFORE UPDATE OF managed_contract_id OR DELETE ON documents
    FOR EACH ROW EXECUTE FUNCTION document_protect_managed_contract_reference();
