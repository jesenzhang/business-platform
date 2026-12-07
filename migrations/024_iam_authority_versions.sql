-- Each authority publishes a version advanced in its own state transition.
CREATE TABLE identity_user_authority (
    user_id UUID PRIMARY KEY,
    version BIGINT NOT NULL CHECK (version > 0)
);
CREATE TABLE identity_membership_authority (
    tenant_id UUID NOT NULL,
    user_id UUID NOT NULL,
    version BIGINT NOT NULL CHECK (version > 0),
    PRIMARY KEY (tenant_id, user_id)
);
CREATE FUNCTION mark_identity_user_authority() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' AND OLD.status IS NOT DISTINCT FROM NEW.status THEN
        RETURN NULL;
    END IF;
    INSERT INTO identity_user_authority (user_id, version)
    VALUES (COALESCE(NEW.user_id, OLD.user_id), 1)
    ON CONFLICT (user_id) DO UPDATE SET version = identity_user_authority.version + 1;
    RETURN NULL;
END;
$$;
CREATE TRIGGER identity_user_authority_changed
    AFTER INSERT OR UPDATE OF status OR DELETE ON platform_users
    FOR EACH ROW EXECUTE FUNCTION mark_identity_user_authority();

CREATE FUNCTION mark_identity_membership_authority() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' AND OLD.status IS NOT DISTINCT FROM NEW.status THEN
        RETURN NULL;
    END IF;
    INSERT INTO identity_membership_authority (tenant_id, user_id, version)
    VALUES (COALESCE(NEW.tenant_id, OLD.tenant_id), COALESCE(NEW.user_id, OLD.user_id), 1)
    ON CONFLICT (tenant_id, user_id) DO UPDATE SET version = identity_membership_authority.version + 1;
    RETURN NULL;
END;
$$;
CREATE TRIGGER identity_membership_authority_changed
    AFTER INSERT OR UPDATE OF status OR DELETE ON tenant_memberships
    FOR EACH ROW EXECUTE FUNCTION mark_identity_membership_authority();

CREATE TABLE organization_authority (
    tenant_id UUID PRIMARY KEY,
    version BIGINT NOT NULL CHECK (version > 0)
);
CREATE FUNCTION mark_organization_authority() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO organization_authority (tenant_id, version)
    VALUES (COALESCE(NEW.tenant_id, OLD.tenant_id), 1)
    ON CONFLICT (tenant_id) DO UPDATE SET version = organization_authority.version + 1;
    RETURN NULL;
END;
$$;
CREATE TRIGGER organization_authority_changed
    AFTER INSERT OR UPDATE OR DELETE ON organization_units
    FOR EACH ROW EXECUTE FUNCTION mark_organization_authority();

CREATE TABLE policy_authority (
    scope TEXT PRIMARY KEY,
    version BIGINT NOT NULL CHECK (version > 0)
);
CREATE FUNCTION mark_policy_authority() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    affected_tenant UUID;
BEGIN
    IF TG_TABLE_NAME IN ('roles', 'role_bindings') THEN
        affected_tenant := COALESCE(NEW.tenant_id, OLD.tenant_id);
    ELSIF TG_TABLE_NAME = 'role_permissions' THEN
        SELECT tenant_id INTO affected_tenant FROM roles
        WHERE role_id = COALESCE(NEW.role_id, OLD.role_id);
    END IF;
    INSERT INTO policy_authority (scope, version)
    VALUES (COALESCE(affected_tenant::text, 'system'), 1)
    ON CONFLICT (scope) DO UPDATE SET version = policy_authority.version + 1;
    RETURN NULL;
END;
$$;
CREATE TRIGGER policy_role_authority_changed
    AFTER INSERT OR UPDATE OR DELETE ON roles
    FOR EACH ROW EXECUTE FUNCTION mark_policy_authority();
CREATE TRIGGER policy_binding_authority_changed
    AFTER INSERT OR UPDATE OR DELETE ON role_bindings
    FOR EACH ROW EXECUTE FUNCTION mark_policy_authority();
CREATE TRIGGER policy_grant_authority_changed
    AFTER INSERT OR UPDATE OR DELETE ON role_permissions
    FOR EACH ROW EXECUTE FUNCTION mark_policy_authority();
CREATE TRIGGER policy_catalog_authority_changed
    AFTER INSERT OR UPDATE OR DELETE ON permission_definitions
    FOR EACH ROW EXECUTE FUNCTION mark_policy_authority();
