-- Organization scope changes advance the tenant's durable authority version.
CREATE TABLE organization_authority (
    tenant_id TEXT PRIMARY KEY,
    version INTEGER NOT NULL CHECK (version > 0)
);

CREATE TRIGGER organization_authority_insert
    AFTER INSERT ON organization_units
BEGIN
    INSERT INTO organization_authority (tenant_id, version) VALUES (NEW.tenant_id, 1)
    ON CONFLICT (tenant_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER organization_authority_update
    AFTER UPDATE ON organization_units
BEGIN
    INSERT INTO organization_authority (tenant_id, version) VALUES (NEW.tenant_id, 1)
    ON CONFLICT (tenant_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER organization_authority_delete
    AFTER DELETE ON organization_units
BEGIN
    INSERT INTO organization_authority (tenant_id, version) VALUES (OLD.tenant_id, 1)
    ON CONFLICT (tenant_id) DO UPDATE SET version = version + 1;
END;
