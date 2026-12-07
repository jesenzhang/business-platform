//! Runs the shared policy behavior contract against the `SQLite` adapter.
//!
//! The adapter writes unified audit rows, so the test database needs the
//! runtime-audit `audit_events` table. In production that table is created
//! by the chained document-processing `SQLite` catalog (see `apps/migration`
//! chain order); test suites stay context-pure by creating the table inline
//! with raw SQL — the same self-contained pattern the `document-processing-
//! sqlite` suites use for their prerequisites. The DDL mirrors that catalog
//! (`003_runtime_audit_integrity_repair.sql` plus the three chain columns
//! added by `004_runtime_governance_revision1.sql`). Policy's own catalog
//! (schema plus the permission-catalog and immutable system-role seeds) is
//! then applied on top into the same shared in-memory database.

use identity_authorization_contracts::{verify_policy_contract, PolicyContractPorts};
use policy::{domain::PermissionKey, ports::PolicyQueryPort};
use policy_sqlite::{run_migrations, SqlitePolicyStore};
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::Executor;
use std::sync::Arc;
use uuid::Uuid;

const AUDIT_EVENTS_DDL: &str = r"
CREATE TABLE audit_events (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    user_id TEXT,
    action TEXT NOT NULL,
    resource_type TEXT NOT NULL,
    resource_id TEXT,
    details TEXT,
    trace_id TEXT,
    created_at TEXT NOT NULL,
    operation_id TEXT,
    actor_type TEXT NOT NULL DEFAULT 'user',
    actor_id TEXT,
    correlation_id TEXT,
    causation_id TEXT,
    reason TEXT,
    result TEXT NOT NULL DEFAULT 'succeeded',
    failure_code TEXT,
    before_hash TEXT,
    after_hash TEXT,
    changed_fields TEXT NOT NULL DEFAULT '[]',
    schema_version TEXT NOT NULL DEFAULT 'audit.v1',
    previous_hash TEXT,
    record_hash TEXT,
    occurred_at TEXT,
    stream_sequence INTEGER,
    recorded_at TEXT,
    chain_version INTEGER
);
";

async fn setup() -> sqlx::SqlitePool {
    // `max_connections(1)` keeps one connection, hence one shared
    // `sqlite::memory:` database across the pool.
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap_or_else(|_| unreachable!("SQLite pool must connect"));
    pool.execute("PRAGMA foreign_keys = ON")
        .await
        .unwrap_or_else(|_| unreachable!("pragma must apply"));
    pool.execute(AUDIT_EVENTS_DDL)
        .await
        .unwrap_or_else(|_| unreachable!("audit_events table must be created"));
    run_migrations(&pool)
        .await
        .unwrap_or_else(|_| unreachable!("policy catalog must apply"));
    pool
}

#[tokio::test]
async fn sqlite_policy_contract_suite_passes() {
    let pool = setup().await;
    let store = Arc::new(SqlitePolicyStore::new(pool));
    let ports = PolicyContractPorts {
        command: store.command_port(),
        query: store.query_port(),
    };
    let result = verify_policy_contract(&ports).await;
    assert!(
        result.is_ok(),
        "policy `SQLite` contract failed: {:?}",
        result.as_ref().err()
    );
}

const LEGACY_POLICY_FIXTURE: &str = r"
CREATE TABLE policy_migrations (version INTEGER PRIMARY KEY, checksum BLOB NOT NULL, applied_at TEXT NOT NULL);

INSERT INTO roles (role_id, tenant_id, stable_key, display_name, status, system, created_at, updated_at)
VALUES ('00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000001',
    'contract-viewer', 'Existing viewer', 'active', 0, '2026-06-30T00:00:00Z', '2026-06-30T00:00:00Z');

INSERT INTO role_permissions (role_id, permission_key)
VALUES ('00000000-0000-0000-0000-000000000002', 'contract.read');

INSERT INTO role_bindings (binding_id, tenant_id, user_id, role_id, scope_kind,
    status, effective_at, created_at, updated_at)
VALUES ('00000000-0000-0000-0000-000000000004', '00000000-0000-0000-0000-000000000001',
    '00000000-0000-0000-0000-000000000003', '00000000-0000-0000-0000-000000000002', 'tenant',
    'active', '2026-06-30T00:00:00Z', '2026-06-30T00:00:00Z', '2026-06-30T00:00:00Z');
";

#[tokio::test]
async fn sqlite_policy_upgrades_both_historical_checkout_formats(
) -> Result<(), Box<dyn std::error::Error>> {
    const LEGACY_POLICY_SQL: &str = include_str!("../migrations/001_policy_foundation.sql");
    let legacy_sql = LEGACY_POLICY_SQL.replace("\r\n", "\n");
    let windows_sql = legacy_sql.replace('\n', "\r\n");
    for previously_applied in [legacy_sql, windows_sql] {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        sqlx::raw_sql(LEGACY_POLICY_SQL).execute(&pool).await?;
        sqlx::raw_sql(LEGACY_POLICY_FIXTURE).execute(&pool).await?;
        sqlx::query("INSERT INTO policy_migrations (version, checksum, applied_at) VALUES (1, ?1, '2026-06-30T00:00:00Z')")
            .bind(previously_applied.as_bytes())
            .execute(&pool)
            .await?;

        let store = SqlitePolicyStore::new(pool.clone());
        let tenant_id = Uuid::from_u128(1);
        let role_id = Uuid::from_u128(2);
        let user_id = Uuid::from_u128(3);
        let read = PermissionKey::parse("contract.read")?;
        let sign = PermissionKey::parse("contract.sign")?;
        let role = store.get_role(tenant_id, role_id).await?;
        let bindings = store.list_bindings_for_user(tenant_id, user_id).await?;
        assert!(role.is_some());
        assert_eq!(bindings.len(), 1);
        assert!(store
            .get_permission(&read)
            .await?
            .is_some_and(|entry| entry.is_reserved()));
        assert!(store.get_permission(&sign).await?.is_none());

        run_migrations(&pool).await?;
        run_migrations(&pool).await?;

        assert_eq!(store.get_role(tenant_id, role_id).await?, role);
        assert_eq!(
            store.list_bindings_for_user(tenant_id, user_id).await?,
            bindings
        );
        assert_eq!(
            store.get_role_permissions(tenant_id, role_id).await?,
            ["contract.read"]
        );
        for key in [read, sign] {
            assert!(store
                .get_permission(&key)
                .await?
                .is_some_and(|entry| entry.is_active() && !entry.is_reserved()));
        }
        assert!(store
            .get_permission(&PermissionKey::parse("contract.archive")?)
            .await?
            .is_some_and(|entry| entry.is_reserved()));

        let ledger: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT version, checksum FROM policy_migrations ORDER BY version")
                .fetch_all(&pool)
                .await?;
        assert_eq!(
            ledger,
            vec![
                (1, previously_applied.into_bytes()),
                (
                    2,
                    include_bytes!("../migrations/002_contract_permissions.sql").to_vec()
                ),
                (
                    3,
                    include_bytes!("../migrations/003_authority_versions.sql").to_vec()
                )
            ]
        );
    }
    Ok(())
}
