-- Policy decisions use the tenant and system authority versions.
CREATE TABLE policy_authority (
    scope TEXT PRIMARY KEY,
    version INTEGER NOT NULL CHECK (version > 0)
);

CREATE TRIGGER policy_authority_roles_insert
    AFTER INSERT ON roles
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES (COALESCE(NEW.tenant_id, 'system'), 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_roles_update
    AFTER UPDATE ON roles
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES (COALESCE(NEW.tenant_id, 'system'), 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_roles_delete
    AFTER DELETE ON roles
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES (COALESCE(OLD.tenant_id, 'system'), 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_role_bindings_insert
    AFTER INSERT ON role_bindings
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES (NEW.tenant_id, 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_role_bindings_update
    AFTER UPDATE ON role_bindings
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES (NEW.tenant_id, 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_role_bindings_delete
    AFTER DELETE ON role_bindings
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES (OLD.tenant_id, 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_role_permissions_insert
    AFTER INSERT ON role_permissions
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES (COALESCE((SELECT tenant_id FROM roles WHERE role_id = NEW.role_id), 'system'), 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_role_permissions_update
    AFTER UPDATE ON role_permissions
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES (COALESCE((SELECT tenant_id FROM roles WHERE role_id = NEW.role_id), 'system'), 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_role_permissions_delete
    AFTER DELETE ON role_permissions
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES (COALESCE((SELECT tenant_id FROM roles WHERE role_id = OLD.role_id), 'system'), 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_permission_definitions_insert
    AFTER INSERT ON permission_definitions
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES ('system', 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_permission_definitions_update
    AFTER UPDATE ON permission_definitions
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES ('system', 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER policy_authority_permission_definitions_delete
    AFTER DELETE ON permission_definitions
BEGIN
    INSERT INTO policy_authority (scope, version) VALUES ('system', 1)
    ON CONFLICT (scope) DO UPDATE SET version = version + 1;
END;
