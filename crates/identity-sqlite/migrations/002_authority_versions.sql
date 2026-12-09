-- Identity authorization changes advance these durable owner versions.
CREATE TABLE identity_user_authority (
    user_id TEXT PRIMARY KEY,
    version INTEGER NOT NULL CHECK (version > 0)
);
CREATE TABLE identity_membership_authority (
    tenant_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version > 0),
    PRIMARY KEY (tenant_id, user_id)
);

CREATE TRIGGER identity_user_authority_insert
    AFTER INSERT ON platform_users
BEGIN
    INSERT INTO identity_user_authority (user_id, version) VALUES (NEW.user_id, 1)
    ON CONFLICT (user_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER identity_membership_authority_insert
    AFTER INSERT ON tenant_memberships
BEGIN
    INSERT INTO identity_membership_authority (tenant_id, user_id, version)
    VALUES (NEW.tenant_id, NEW.user_id, 1)
    ON CONFLICT (tenant_id, user_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER identity_user_authority_update
    AFTER UPDATE OF status ON platform_users WHEN OLD.status IS NOT NEW.status
BEGIN
    INSERT INTO identity_user_authority (user_id, version) VALUES (NEW.user_id, 1)
    ON CONFLICT (user_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER identity_membership_authority_update
    AFTER UPDATE OF status ON tenant_memberships WHEN OLD.status IS NOT NEW.status
BEGIN
    INSERT INTO identity_membership_authority (tenant_id, user_id, version)
    VALUES (NEW.tenant_id, NEW.user_id, 1)
    ON CONFLICT (tenant_id, user_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER identity_user_authority_delete
    AFTER DELETE ON platform_users
BEGIN
    INSERT INTO identity_user_authority (user_id, version) VALUES (OLD.user_id, 1)
    ON CONFLICT (user_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER identity_membership_authority_delete
    AFTER DELETE ON tenant_memberships
BEGIN
    INSERT INTO identity_membership_authority (tenant_id, user_id, version)
    VALUES (OLD.tenant_id, OLD.user_id, 1)
    ON CONFLICT (tenant_id, user_id) DO UPDATE SET version = version + 1;
END;
