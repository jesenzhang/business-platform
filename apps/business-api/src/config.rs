use runtime_config::{
    load_process_config, ConfigLoadError, ConfigValidationError, RuntimeEnvironment, Secret,
    SecretUrl,
};
use serde::Deserialize;
use std::collections::BTreeSet;

/// Process-local configuration for the HTTP business API composition root.
#[derive(Debug, Clone, Deserialize)]
pub struct BusinessApiConfig {
    #[serde(default)]
    pub env: RuntimeEnvironment,
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    pub auth: AuthConfig,
    #[serde(default)]
    pub observability: ObservabilityConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_request_timeout_secs")]
    pub request_timeout_secs: u64,
    #[serde(default)]
    pub cors_origins: Vec<String>,
    #[serde(default = "default_body_limit_bytes")]
    pub body_limit_bytes: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DatabaseConfig {
    #[serde(default)]
    pub backend: DatabaseBackend,
    pub url: SecretUrl,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
    #[serde(default = "default_min_connections")]
    pub min_connections: u32,
    #[serde(default = "default_acquire_timeout_secs")]
    pub acquire_timeout_secs: u64,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseBackend {
    #[default]
    Postgres,
    Sqlite,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StorageBackend {
    #[default]
    S3,
    Local,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StorageConfig {
    #[serde(default)]
    pub backend: StorageBackend,
    #[serde(default = "default_storage_endpoint")]
    pub endpoint: String,
    #[serde(default = "default_storage_access_key")]
    pub access_key: String,
    #[serde(default = "default_storage_secret_key")]
    pub secret_key: String,
    #[serde(default = "default_storage_region")]
    pub region: String,
    #[serde(default = "default_storage_bucket")]
    pub bucket: String,
    #[serde(default = "default_storage_local_path")]
    pub local_path: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            backend: StorageBackend::S3,
            endpoint: default_storage_endpoint(),
            access_key: default_storage_access_key(),
            secret_key: default_storage_secret_key(),
            region: default_storage_region(),
            bucket: default_storage_bucket(),
            local_path: default_storage_local_path(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthConfig {
    /// OIDC issuer URL. Required when dev auth is disabled (validated).
    #[serde(default)]
    pub issuer_url: String,
    /// Expected `aud` claim. Required (non-empty) in production, where the
    /// validator enforces it; optional only for development use.
    #[serde(default)]
    pub audience: Option<String>,
    /// Explicit JWKS URL override. When unset, the JWKS location is resolved
    /// through OIDC discovery (`{issuer_url}/.well-known/openid-configuration`).
    #[serde(default)]
    pub jwks_url: Option<String>,
    #[serde(default)]
    pub dev_secret: Option<Secret<String>>,
    #[serde(default)]
    pub dev_auth_enabled: bool,
    /// Server-side development grants; never sourced from request headers.
    #[serde(default)]
    pub dev_permissions: BTreeSet<String>,
    #[serde(default)]
    pub dev_tenant_id: Option<uuid::Uuid>,
    #[serde(default)]
    pub dev_user_id: Option<uuid::Uuid>,
    #[serde(default)]
    pub dev_subject: Option<String>,
    #[serde(default)]
    pub dev_roles: BTreeSet<String>,
    /// PLAN-0013 §5 compatibility bridge switch. While `true`, the
    /// server-trusted `management_permissions` claim set (or the dev-auth
    /// server config set) may grant the seven governance permissions
    /// through the bounded compat bridge (reason
    /// `AllowCompatManagementClaim`). Never grants IAM or reserved
    /// permissions; membership/user status always overrides. Default true
    /// per the locked preflight; the sunset plan flips it to false in a
    /// follow-up release once `AllowCompatManagementClaim` reaches zero.
    #[serde(default = "default_compat_enabled")]
    pub management_permission_compat_enabled: bool,
    /// Server-controlled cold-start bootstrap (PLAN-0013 §7). HTTP never
    /// triggers bootstrap; this section is consumed only by the
    /// composition root at startup.
    #[serde(default = "default_bootstrap_config")]
    pub bootstrap: BootstrapAdminConfig,
}

/// `[auth.bootstrap]` — explicit production bootstrap administrator
/// (PLAN-0013 §7 mode 1). All fields are explicit; there is no "first
/// user becomes admin" path anywhere.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct BootstrapAdminConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub tenant_id: Option<uuid::Uuid>,
    #[serde(default)]
    pub issuer: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    /// Deliberate repetition knob: re-running a bootstrap requires a
    /// version bump (audited).
    #[serde(default = "default_bootstrap_version")]
    pub version: i64,
}

fn default_compat_enabled() -> bool {
    true
}

/// The whole-section default must match the field-level serde default
/// (`version = 1`), not the derived `Default` (which would give 0).
fn default_bootstrap_config() -> BootstrapAdminConfig {
    BootstrapAdminConfig {
        version: default_bootstrap_version(),
        ..BootstrapAdminConfig::default()
    }
}

fn default_bootstrap_version() -> i64 {
    1
}

#[derive(Debug, Clone, Deserialize)]
pub struct ObservabilityConfig {
    #[serde(default = "default_service_name")]
    pub service_name: String,
    #[serde(default)]
    pub otlp_endpoint: Option<String>,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    /// `text` (development default) or `json` (preproduction/production).
    #[serde(default = "default_log_format")]
    pub log_format: String,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            service_name: default_service_name(),
            otlp_endpoint: None,
            log_level: default_log_level(),
            log_format: default_log_format(),
        }
    }
}

impl BusinessApiConfig {
    pub fn load() -> Result<Self, ConfigLoadError> {
        load_process_config("BUSINESS_API")
    }

    #[allow(clippy::too_many_lines)]
    pub fn validate(&self) -> Result<(), ConfigValidationError> {
        let mut messages = Vec::new();
        if self.server.port == 0 {
            messages.push("server.port must be > 0".to_string());
        }
        if self.server.request_timeout_secs == 0 {
            messages.push("server.request_timeout_secs must be > 0".to_string());
        }
        if self.server.body_limit_bytes == 0 {
            messages.push("server.body_limit_bytes must be > 0".to_string());
        }
        if self.storage.backend == StorageBackend::S3
            && (self.storage.endpoint.trim().is_empty() || self.storage.bucket.trim().is_empty())
        {
            messages.push("storage endpoint and bucket must be configured".to_string());
        }
        if self.env == RuntimeEnvironment::Production
            && self.storage.backend == StorageBackend::Local
        {
            messages.push("storage.backend must not be local in production".to_string());
        }
        if self.database.max_connections == 0 {
            messages.push("database.max_connections must be > 0".to_string());
        } else if self.database.backend == DatabaseBackend::Sqlite
            && self.database.max_connections > document_sqlite::MAX_SQLITE_CONNECTIONS
        {
            messages.push(format!(
                "database.max_connections must be <= {} for sqlite",
                document_sqlite::MAX_SQLITE_CONNECTIONS
            ));
        } else if self.database.backend == DatabaseBackend::Postgres
            && self.database.max_connections > 200
        {
            messages.push("database.max_connections must be <= 200 for postgres".to_string());
        }
        if self.database.acquire_timeout_secs == 0 {
            messages.push("database.acquire_timeout_secs must be > 0".to_string());
        }
        if self.auth.dev_auth_enabled {
            if self
                .auth
                .dev_secret
                .as_ref()
                .is_none_or(|secret| secret.expose().trim().is_empty())
            {
                messages.push(
                    "auth.dev_secret must be configured when dev auth is enabled".to_string(),
                );
            }
            if self.auth.dev_tenant_id.is_none_or(|id| id.is_nil()) {
                messages.push(
                    "auth.dev_tenant_id must be a non-nil UUID when dev auth is enabled"
                        .to_string(),
                );
            }
            if self.auth.dev_user_id.is_none_or(|id| id.is_nil()) {
                messages.push(
                    "auth.dev_user_id must be a non-nil UUID when dev auth is enabled".to_string(),
                );
            }
            if self
                .auth
                .dev_subject
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            {
                messages.push(
                    "auth.dev_subject must be configured when dev auth is enabled".to_string(),
                );
            }
            if self
                .auth
                .dev_roles
                .iter()
                .any(|value| value.trim().is_empty())
            {
                messages.push("auth.dev_roles must not contain empty values".to_string());
            }
        }
        // PLAN-0013 §7 mode 1: when bootstrap is enabled every target must
        // be explicit and the issuer must be https (mirrors
        // `identity::application::BootstrapAdministratorConfig::validate`,
        // so a malformed section fails at startup, not mid-bootstrap).
        if self.auth.bootstrap.enabled {
            if self.auth.bootstrap.tenant_id.is_none_or(|id| id.is_nil()) {
                messages.push(
                    "auth.bootstrap.tenant_id must be a non-nil UUID when bootstrap is enabled"
                        .to_string(),
                );
            }
            match self.auth.bootstrap.issuer.as_deref() {
                None => messages.push(
                    "auth.bootstrap.issuer must be configured when bootstrap is enabled"
                        .to_string(),
                ),
                Some(issuer) if !is_https_url(issuer) => messages.push(
                    "auth.bootstrap.issuer must use https when bootstrap is enabled".to_string(),
                ),
                Some(issuer) if issuer.trim().is_empty() => messages.push(
                    "auth.bootstrap.issuer must not be blank when bootstrap is enabled".to_string(),
                ),
                Some(_) => {}
            }
            if self
                .auth
                .bootstrap
                .subject
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            {
                messages.push(
                    "auth.bootstrap.subject must be configured when bootstrap is enabled"
                        .to_string(),
                );
            }
            if self.auth.bootstrap.version < 1 {
                messages.push(
                    "auth.bootstrap.version must be >= 1 when bootstrap is enabled".to_string(),
                );
            }
        }
        let scheme = self.database.url.expose().split(':').next();
        match self.database.backend {
            DatabaseBackend::Postgres if !matches!(scheme, Some("postgres" | "postgresql")) => {
                messages.push(
                    "database.url must use a PostgreSQL scheme for postgres backend".to_string(),
                );
            }
            DatabaseBackend::Sqlite if scheme != Some("sqlite") => {
                messages
                    .push("database.url must use a SQLite scheme for sqlite backend".to_string());
            }
            _ => {}
        }
        if self.env == RuntimeEnvironment::Production {
            if self.database.backend == DatabaseBackend::Sqlite {
                messages.push("database.backend must not be sqlite in production".to_string());
            }
            if self.auth.dev_auth_enabled {
                messages.push("auth.dev_auth_enabled must be false in production".to_string());
            }
            if self.auth.dev_secret.is_some() {
                messages.push("auth.dev_secret must be absent in production".to_string());
            }
            if self.auth.dev_tenant_id.is_some()
                || self.auth.dev_user_id.is_some()
                || self.auth.dev_subject.is_some()
                || !self.auth.dev_roles.is_empty()
                || !self.auth.dev_permissions.is_empty()
            {
                messages.push("development identity must be absent in production".to_string());
            }
            if self.auth.issuer_url.trim().is_empty() {
                messages.push("auth.issuer_url must not be empty in production".to_string());
            } else if !is_https_url(&self.auth.issuer_url) {
                messages.push("auth.issuer_url must use https in production".to_string());
            }
            // PLAN-0012 release hardening: production tokens must be bound to
            // this audience, otherwise any client token from the same issuer
            // (same realm, other applications) would be accepted here.
            if self
                .auth
                .audience
                .as_deref()
                .is_none_or(|audience| audience.trim().is_empty())
            {
                messages.push("auth.audience must be configured in production".to_string());
            }
            // PLAN-0012 release closure: a configured-but-blank override is a
            // silent misconfiguration — `Some(" ")` suppresses OIDC discovery
            // and every JWKS fetch would fail at runtime, so production must
            // reject it at startup instead of shipping an auth-broken API.
            if let Some(jwks_url) = self.auth.jwks_url.as_deref() {
                if jwks_url.trim().is_empty() {
                    messages.push(
                        "auth.jwks_url must not be blank when configured in production".to_string(),
                    );
                } else if !is_https_url(jwks_url) {
                    messages.push("auth.jwks_url must use https in production".to_string());
                }
            }
            // PLAN-0012 release hardening: production log streams are machine
            // parsed; the human-readable text default would break ingestion.
            if !self
                .observability
                .log_format
                .trim()
                .eq_ignore_ascii_case("json")
            {
                messages.push("observability.log_format must be json in production".to_string());
            }
            // Wildcard CORS is a development convenience only (see the
            // wildcard default in `config/default.toml`); production
            // origins must be enumerated explicitly.
            if self.server.cors_origins.iter().any(|origin| origin == "*") {
                messages.push("server.cors_origins must not contain * in production".to_string());
            }
        } else if !self.auth.dev_auth_enabled && self.auth.issuer_url.trim().is_empty() {
            // Without dev auth the only authentication path is OIDC; a missing
            // issuer would leave the API unreachable-by-design (fail closed).
            messages
                .push("auth.issuer_url must be configured when dev auth is disabled".to_string());
        }
        if messages.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError { messages })
        }
    }
}

fn default_storage_endpoint() -> String {
    "http://localhost:9000".to_string()
}
fn default_storage_access_key() -> String {
    "minioadmin".to_string()
}
fn default_storage_secret_key() -> String {
    "minioadmin".to_string()
}
fn default_storage_region() -> String {
    "us-east-1".to_string()
}
fn default_storage_bucket() -> String {
    "enterprise-documents".to_string()
}
fn default_storage_local_path() -> String {
    ".data/storage".to_string()
}
fn default_host() -> String {
    "0.0.0.0".to_string()
}

const fn default_port() -> u16 {
    3000
}

const fn default_request_timeout_secs() -> u64 {
    30
}

const fn default_body_limit_bytes() -> usize {
    10 * 1024 * 1024
}

const fn default_max_connections() -> u32 {
    20
}

const fn default_min_connections() -> u32 {
    2
}

const fn default_acquire_timeout_secs() -> u64 {
    10
}

fn default_log_format() -> String {
    "text".to_string()
}

/// True when the URL carries an explicit `https://` scheme (case-insensitive).
fn is_https_url(value: &str) -> bool {
    value.trim().to_ascii_lowercase().starts_with("https://")
}
fn default_service_name() -> String {
    "business-api".to_string()
}

fn default_log_level() -> String {
    "info".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATABASE_PASSWORD: &str = "DO_NOT_LEAK_DATABASE_PASSWORD";

    fn valid_config() -> BusinessApiConfig {
        BusinessApiConfig {
            env: RuntimeEnvironment::Development,
            server: ServerConfig {
                host: "127.0.0.1".to_string(),
                port: 3000,
                request_timeout_secs: 30,
                cors_origins: Vec::new(),
                body_limit_bytes: 1024,
            },
            database: DatabaseConfig {
                backend: DatabaseBackend::Postgres,
                url: SecretUrl::parse(&format!(
                    "postgres://user:{DATABASE_PASSWORD}@db.internal/platform"
                ))
                .unwrap_or_else(|_| unreachable!()),
                max_connections: 10,
                min_connections: 0,
                acquire_timeout_secs: 1,
            },
            storage: StorageConfig::default(),
            auth: AuthConfig {
                // Dev auth is disabled in this fixture, so OIDC must be
                // configured for validation to pass (fail-closed rule).
                issuer_url: "https://identity.example.test/realms/test".to_string(),
                audience: None,
                jwks_url: None,
                dev_secret: None,
                dev_auth_enabled: false,
                dev_permissions: BTreeSet::new(),
                dev_tenant_id: None,
                dev_user_id: None,
                dev_subject: None,
                dev_roles: BTreeSet::new(),
                management_permission_compat_enabled: true,
                bootstrap: BootstrapAdminConfig::default(),
            },
            observability: ObservabilityConfig::default(),
        }
    }

    #[test]
    fn api_configuration_does_not_require_storage_or_messaging() {
        assert!(valid_config().validate().is_ok());
    }

    #[test]
    fn development_without_an_issuer_requires_complete_dev_auth() {
        let mut config = valid_config();
        config.auth.issuer_url.clear();
        assert!(config.validate().is_err());

        config.auth.dev_auth_enabled = true;
        config.auth.dev_secret = Some(Secret::new("development-token".to_string()));
        config.auth.dev_tenant_id = Some(uuid::Uuid::now_v7());
        config.auth.dev_user_id = Some(uuid::Uuid::now_v7());
        assert!(config.validate().is_err());
        config.auth.dev_subject = Some("demo-user".to_string());
        assert!(config.validate().is_ok());

        config.auth.dev_auth_enabled = false;
        assert!(config.validate().is_err());
    }

    #[test]
    fn development_allows_wildcard_cors_default() {
        // `config/default.toml` ships the wildcard CORS default and the
        // multi-process E2E harness boots with `ENV=development`; only
        // production enumerates origins, so this must keep validating.
        let mut config = valid_config();
        config.server.cors_origins = vec!["*".to_string()];
        assert!(config.validate().is_ok());
    }

    #[test]
    fn production_rejects_development_auth_and_wildcard_cors_without_secret_leakage() {
        let mut config = valid_config();
        config.env = RuntimeEnvironment::Production;
        config.auth.dev_auth_enabled = true;
        config.auth.dev_secret = Some(Secret::new("development-token".to_string()));
        config.server.cors_origins = vec!["*".to_string()];

        let Err(error) = config.validate() else {
            unreachable!();
        };
        let rendered = error.to_string();
        assert!(rendered.contains("auth.dev_auth_enabled"));
        assert!(rendered.contains("auth.dev_secret"));
        assert!(rendered.contains("server.cors_origins"));
        assert!(!rendered.contains(DATABASE_PASSWORD));
        assert!(!rendered.contains("development-token"));
    }

    #[test]
    fn production_rejects_sqlite_before_connecting() {
        let mut config = valid_config();
        config.env = RuntimeEnvironment::Production;
        config.database.backend = DatabaseBackend::Sqlite;
        config.database.url = SecretUrl::parse("sqlite://data/business-platform.db")
            .unwrap_or_else(|_| unreachable!());
        config.auth.issuer_url = "https://identity.example.test".to_string();
        let Err(error) = config.validate() else {
            unreachable!()
        };
        assert!(error.to_string().contains("database.backend"));
    }

    #[test]
    fn sqlite_pool_limit_is_fail_closed() {
        let mut config = valid_config();
        config.database.backend = DatabaseBackend::Sqlite;
        config.database.url = SecretUrl::parse("sqlite://data/business-platform.db")
            .unwrap_or_else(|_| unreachable!());
        config.database.max_connections = document_sqlite::MAX_SQLITE_CONNECTIONS + 1;
        let Err(error) = config.validate() else {
            unreachable!();
        };
        assert!(error.to_string().contains("max_connections"));
    }

    /// A production config that satisfies every production auth rule
    /// (PLAN-0012 release hardening): https issuer, non-empty audience,
    /// https jwks override.
    fn production_config() -> BusinessApiConfig {
        let mut config = valid_config();
        config.env = RuntimeEnvironment::Production;
        config.auth.issuer_url = "https://identity.example.test/realms/prod".to_string();
        config.auth.audience = Some("business-api".to_string());
        config.auth.jwks_url = Some("https://identity.example.test/realms/prod/certs".to_string());
        config.observability.log_format = "json".to_string();
        config
    }

    #[test]
    fn production_auth_passes_with_https_and_audience() {
        assert!(production_config().validate().is_ok());
    }

    #[test]
    fn production_rejects_missing_or_blank_audience() {
        for audience in [None, Some("   ".to_string())] {
            let mut config = production_config();
            config.auth.audience = audience;
            let Err(error) = config.validate() else {
                unreachable!();
            };
            assert!(error
                .to_string()
                .contains("auth.audience must be configured in production"));
        }
    }

    #[test]
    fn production_requires_an_issuer_even_with_development_auth_enabled() {
        let mut config = production_config();
        config.auth.dev_auth_enabled = true;
        config.auth.issuer_url.clear();
        let Err(error) = config.validate() else {
            unreachable!();
        };
        let message = error.to_string();
        assert!(message.contains("auth.dev_auth_enabled must be false in production"));
        assert!(message.contains("auth.issuer_url must not be empty in production"));
    }

    #[test]
    fn production_rejects_plaintext_issuer_url() {
        let mut config = production_config();
        config.auth.issuer_url = "http://identity.example.test/realms/prod".to_string();
        let Err(error) = config.validate() else {
            unreachable!();
        };
        assert!(error
            .to_string()
            .contains("auth.issuer_url must use https in production"));
    }

    #[test]
    fn production_rejects_plaintext_jwks_url() {
        let mut config = production_config();
        config.auth.jwks_url = Some("http://identity.example.test/realms/prod/certs".to_string());
        let Err(error) = config.validate() else {
            unreachable!();
        };
        assert!(error
            .to_string()
            .contains("auth.jwks_url must use https in production"));
    }

    #[test]
    fn production_rejects_blank_jwks_url() {
        // A blank override suppresses discovery and breaks every JWKS fetch at
        // runtime (PLAN-0012 release closure), so it must fail at startup.
        for jwks_url in [Some(String::new()), Some("   ".to_string())] {
            let mut config = production_config();
            config.auth.jwks_url = jwks_url;
            let Err(error) = config.validate() else {
                unreachable!();
            };
            assert!(error
                .to_string()
                .contains("auth.jwks_url must not be blank when configured in production"));
        }
    }

    #[test]
    fn production_requires_json_log_format() {
        for log_format in ["", "  ", "text", "syslog"] {
            let mut config = production_config();
            config.observability.log_format = log_format.to_string();
            let Err(error) = config.validate() else {
                unreachable!();
            };
            assert!(
                error
                    .to_string()
                    .contains("observability.log_format must be json in production"),
                "log_format {log_format:?} must be rejected in production"
            );
        }
        let mut config = production_config();
        config.observability.log_format = " JSON ".to_string();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn production_rejects_wildcard_scheme_audience_only_issuer_with_https() {
        // Discovery-based setups (no jwks_url override) remain valid; only an
        // explicitly configured plaintext jwks_url fails the transport rule.
        let mut config = production_config();
        config.auth.jwks_url = None;
        assert!(config.validate().is_ok());
    }

    // ------------------------------------------------------------------
    // PLAN-0013 Stage 7: compat bridge flag and bootstrap section.
    // ------------------------------------------------------------------

    #[test]
    fn compat_bridge_flag_defaults_to_true() {
        // The locked preflight requires the bridge to default ON so an
        // upgrade is behavior-preserving for claim-injected deployments.
        let config: AuthConfig =
            serde_json::from_value(serde_json::json!({})).unwrap_or_else(|_| unreachable!());
        assert!(config.management_permission_compat_enabled);
        assert!(!config.bootstrap.enabled);
        assert_eq!(config.bootstrap.version, 1);
    }

    #[test]
    fn bootstrap_requires_https_issuer_and_explicit_targets_when_enabled() {
        let mut config = valid_config();
        config.auth.bootstrap = BootstrapAdminConfig {
            enabled: true,
            tenant_id: Some(uuid::Uuid::new_v4()),
            issuer: Some("http://idp.example.test".to_string()),
            subject: Some("bootstrap-operator".to_string()),
            version: 1,
        };
        let Err(error) = config.validate() else {
            unreachable!();
        };
        assert!(error
            .to_string()
            .contains("auth.bootstrap.issuer must use https"));
        config.auth.bootstrap.issuer = Some("https://idp.example.test".to_string());
        assert!(config.validate().is_ok());
    }

    #[test]
    fn bootstrap_requires_non_nil_tenant_non_blank_subject_and_positive_version() {
        for (tenant_id, subject, version, expected) in [
            (
                Some(uuid::Uuid::nil()),
                "s".to_string(),
                1i64,
                "auth.bootstrap.tenant_id",
            ),
            (None, "s".to_string(), 1, "auth.bootstrap.tenant_id"),
            (
                Some(uuid::Uuid::new_v4()),
                "   ".to_string(),
                1,
                "auth.bootstrap.subject",
            ),
            (
                Some(uuid::Uuid::new_v4()),
                "s".to_string(),
                0,
                "auth.bootstrap.version",
            ),
        ] {
            let mut config = valid_config();
            config.auth.bootstrap = BootstrapAdminConfig {
                enabled: true,
                tenant_id,
                issuer: Some("https://idp.example.test".to_string()),
                subject: Some(subject.clone()),
                version,
            };
            let Err(error) = config.validate() else {
                unreachable!("config with version {version} must be rejected");
            };
            assert!(
                error.to_string().contains(expected),
                "expected {expected} in {error}"
            );
        }
        // A disabled bootstrap section is inert (no validation at all).
        let mut config = valid_config();
        config.auth.bootstrap = BootstrapAdminConfig {
            enabled: false,
            tenant_id: Some(uuid::Uuid::nil()),
            issuer: None,
            subject: None,
            version: 0,
        };
        assert!(config.validate().is_ok());
    }
}
