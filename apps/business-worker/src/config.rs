use runtime_config::{load_process_config, ConfigLoadError, RuntimeEnvironment, Secret, SecretUrl};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AiMode {
    #[default]
    Separate,
    Inline,
}

#[derive(Debug, Clone, Copy, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorkerDatabaseBackend {
    #[default]
    Postgres,
    Sqlite,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WorkerDatabaseConfig {
    #[serde(default)]
    pub backend: WorkerDatabaseBackend,
    pub url: Option<SecretUrl>,
}

impl Default for WorkerDatabaseConfig {
    fn default() -> Self {
        Self {
            backend: WorkerDatabaseBackend::Postgres,
            url: None,
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct WorkerStorageConfig {
    #[serde(default = "default_storage_backend")]
    pub backend: String,
    #[serde(default)]
    pub base_dir: Option<String>,
    #[serde(default)]
    pub endpoint: Option<SecretUrl>,
    #[serde(default)]
    pub bucket: Option<String>,
    #[serde(default)]
    pub access_key: Option<String>,
    #[serde(default)]
    pub secret_key: Option<Secret<String>>,
    #[serde(default = "default_region")]
    pub region: String,
}

impl Default for WorkerStorageConfig {
    fn default() -> Self {
        Self {
            backend: default_storage_backend(),
            base_dir: None,
            endpoint: None,
            bucket: None,
            access_key: None,
            secret_key: None,
            region: default_region(),
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct BusinessWorkerConfig {
    #[serde(default)]
    pub env: RuntimeEnvironment,
    #[serde(default)]
    pub database: WorkerDatabaseConfig,
    #[serde(default)]
    pub storage: WorkerStorageConfig,
    #[serde(default = "default_worker_id")]
    pub worker_id: String,
    #[serde(default = "default_concurrency")]
    pub concurrency: u32,
    #[serde(default = "default_lease_duration")]
    pub lease_duration_secs: i64,
    #[serde(default = "default_heartbeat_interval")]
    pub heartbeat_interval_secs: i64,
    #[serde(default = "default_poll_interval")]
    pub poll_interval_millis: u64,
    #[serde(default = "default_max_content_bytes")]
    pub max_content_bytes: usize,
    /// Test-only deterministic delay used by the process crash-recovery E2E.
    #[serde(default)]
    pub test_step_delay_millis: u64,
    #[serde(default)]
    pub ai_mode: AiMode,
    #[serde(default)]
    pub contract_outbox: Option<ContractOutboxConfig>,
    #[serde(default)]
    pub observability: ObservabilityConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractOutboxConfig {
    pub url: SecretUrl,
    pub username: Option<String>,
    pub password: Option<Secret<String>>,
    pub test_pause: Option<ContractOutboxTestPause>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ContractOutboxTestPause {
    AfterClaim,
    AfterAck,
}

impl ContractOutboxConfig {
    fn validate(&self, environment: RuntimeEnvironment) -> Result<(), String> {
        let url = url::Url::parse(self.url.expose()).map_err(|_| "invalid contract Outbox URL")?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
        if !matches!(url.scheme(), "nats" | "tls")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/")
            || url.host_str().is_none()
        {
            return Err("invalid contract Outbox URL".to_owned());
        }
        match (&self.username, &self.password) {
            (None, None) if environment == RuntimeEnvironment::Development && local => Ok(()),
            (None, None) => {
                Err("contract Outbox requires TLS and broker authentication".to_owned())
            }
            (Some(user), Some(password))
                if !user.trim().is_empty() && !password.expose().trim().is_empty() =>
            {
                if url.scheme() == "tls" {
                    Ok(())
                } else {
                    Err("contract Outbox credentials require TLS".to_owned())
                }
            }
            _ => Err("contract Outbox username and password must both be nonempty".to_owned()),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ObservabilityConfig {
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default)]
    pub otlp_endpoint: Option<String>,
    /// `text` (development default) or `json` (preproduction/production).
    #[serde(default = "default_log_format")]
    pub log_format: String,
    /// Prometheus scrape listen address serving `GET /metrics`
    /// (PLAN-0012 T4.2). Required in production.
    #[serde(default)]
    pub metrics_addr: Option<String>,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            log_level: default_log_level(),
            otlp_endpoint: None,
            log_format: default_log_format(),
            metrics_addr: None,
        }
    }
}

impl BusinessWorkerConfig {
    pub fn load() -> Result<Self, ConfigLoadError> {
        load_process_config("BUSINESS_WORKER")
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.worker_id.trim().is_empty() {
            return Err("worker_id must not be empty".to_string());
        }
        if self.concurrency == 0 {
            return Err("concurrency must be positive".to_string());
        }
        if self.lease_duration_secs <= 0
            || self.heartbeat_interval_secs <= 0
            || self.heartbeat_interval_secs * 2 >= self.lease_duration_secs
        {
            return Err("heartbeat interval must be less than half the lease duration".to_string());
        }
        let sqlite = self.database.backend == WorkerDatabaseBackend::Sqlite
            || self
                .database
                .url
                .as_ref()
                .is_some_and(|url| url.expose().starts_with("sqlite:"));
        if sqlite && self.concurrency != 1 {
            return Err("SQLite worker concurrency must be exactly 1".to_string());
        }
        if sqlite && self.ai_mode == AiMode::Separate {
            return Err("SQLite only supports inline AI mode".to_string());
        }
        if sqlite && self.env == RuntimeEnvironment::Production {
            return Err("SQLite is local-only and cannot be used in production".to_string());
        }
        if let Some(outbox) = &self.contract_outbox {
            if sqlite {
                return Err("contract Outbox relay requires PostgreSQL".to_owned());
            }
            outbox.validate(self.env)?;
            if self.env != RuntimeEnvironment::Development && outbox.test_pause.is_some() {
                return Err("contract Outbox fault injection requires development".to_owned());
            }
        }
        if self.max_content_bytes == 0 {
            return Err("max_content_bytes must be positive".to_string());
        }
        if self.env == RuntimeEnvironment::Production && self.test_step_delay_millis != 0 {
            return Err("test_step_delay_millis must be zero in production".to_string());
        }
        // PLAN-0012 release hardening: production log streams are machine
        // parsed; the human-readable text default would break ingestion.
        if self.env == RuntimeEnvironment::Production
            && !self
                .observability
                .log_format
                .trim()
                .eq_ignore_ascii_case("json")
        {
            return Err("observability.log_format must be json in production".to_string());
        }
        // PLAN-0012 T4.2: production workers must expose a scrape endpoint,
        // otherwise the throughput/queue/lease signals are operationally dark.
        if self.env == RuntimeEnvironment::Production
            && self
                .observability
                .metrics_addr
                .as_deref()
                .is_none_or(|addr| addr.trim().is_empty())
        {
            return Err("observability.metrics_addr must be configured in production".to_string());
        }
        Ok(())
    }
}

fn default_storage_backend() -> String {
    "local".to_string()
}
fn default_region() -> String {
    "us-east-1".to_string()
}
fn default_worker_id() -> String {
    format!("business-worker-{}", std::process::id())
}
const fn default_concurrency() -> u32 {
    1
}
const fn default_lease_duration() -> i64 {
    30
}
const fn default_heartbeat_interval() -> i64 {
    10
}
const fn default_poll_interval() -> u64 {
    500
}
const fn default_max_content_bytes() -> usize {
    16 * 1024 * 1024
}
fn default_log_format() -> String {
    "text".to_string()
}
fn default_log_level() -> String {
    "info".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_rejects_separate_ai_and_parallelism() {
        let mut config = BusinessWorkerConfig {
            database: WorkerDatabaseConfig {
                backend: WorkerDatabaseBackend::Sqlite,
                url: None,
            },
            ai_mode: AiMode::Separate,
            ..BusinessWorkerConfig::default_for_test()
        };
        assert!(config.validate().is_err());
        config.ai_mode = AiMode::Inline;
        config.concurrency = 2;
        assert!(config.validate().is_err());
    }

    #[test]
    fn production_requires_json_log_format() {
        let mut config = BusinessWorkerConfig {
            env: RuntimeEnvironment::Production,
            observability: ObservabilityConfig {
                metrics_addr: Some("127.0.0.1:9464".to_string()),
                ..ObservabilityConfig::default()
            },
            ..BusinessWorkerConfig::default_for_test()
        };
        assert_eq!(
            config.validate().err().as_deref(),
            Some("observability.log_format must be json in production")
        );
        config.observability.log_format = "JSON".to_string();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn production_requires_metrics_addr() {
        let mut config = BusinessWorkerConfig {
            env: RuntimeEnvironment::Production,
            observability: ObservabilityConfig {
                log_format: "json".to_string(),
                ..ObservabilityConfig::default()
            },
            ..BusinessWorkerConfig::default_for_test()
        };
        assert_eq!(
            config.validate().err().as_deref(),
            Some("observability.metrics_addr must be configured in production")
        );
        config.observability.metrics_addr = Some("   ".to_string());
        assert!(config.validate().is_err());
        config.observability.metrics_addr = Some("127.0.0.1:9464".to_string());
        assert!(config.validate().is_ok());
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn contract_outbox_requires_postgres() {
        let local = ContractOutboxConfig {
            url: SecretUrl::parse("nats://127.0.0.1:4222").expect("loopback fixture"),
            username: None,
            password: None,
            test_pause: None,
        };
        let sqlite = BusinessWorkerConfig {
            database: WorkerDatabaseConfig {
                backend: WorkerDatabaseBackend::Sqlite,
                ..WorkerDatabaseConfig::default()
            },
            contract_outbox: Some(local),
            ..BusinessWorkerConfig::default_for_test()
        };
        assert_eq!(
            sqlite.validate().err().as_deref(),
            Some("contract Outbox relay requires PostgreSQL")
        );
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn contract_outbox_validates_credential_pair_and_tls() {
        use RuntimeEnvironment::{Development, Production};
        const LOOPBACK: &str = "nats://127.0.0.1:4222";
        const TLS_LOOPBACK: &str = "tls://127.0.0.1:4222";
        const REMOTE: &str = "nats://broker.example.test:4222";
        const TLS_REMOTE: &str = "tls://broker.example.test:4222";
        const USER: Option<&str> = Some("publisher");
        const PASSWORD: Option<&str> = Some("fixture-publisher-password");
        for (env, endpoint, username, password, accepted) in [
            (Development, LOOPBACK, None, None, true),
            (Development, "nats://[::1]:4222", None, None, true),
            (Development, "nats://localhost:4222", None, None, false),
            (Production, LOOPBACK, None, None, false),
            (Production, TLS_LOOPBACK, None, None, false),
            (Development, TLS_REMOTE, None, None, false),
            (Development, LOOPBACK, USER, PASSWORD, false),
            (Development, REMOTE, USER, PASSWORD, false),
            (Development, TLS_LOOPBACK, USER, PASSWORD, true),
            (Production, TLS_REMOTE, USER, PASSWORD, true),
            (Production, REMOTE, USER, PASSWORD, false),
            (Development, LOOPBACK, USER, None, false),
            (Development, LOOPBACK, None, PASSWORD, false),
            (Production, TLS_REMOTE, Some("  "), PASSWORD, false),
            (Production, TLS_REMOTE, USER, Some("  "), false),
        ] {
            let config = ContractOutboxConfig {
                url: SecretUrl::parse(endpoint).expect("URL fixture"),
                username: username.map(str::to_owned),
                password: password.map(|value| Secret::new(value.to_owned())),
                test_pause: None,
            };
            let result = config.validate(env);
            assert_eq!(result.is_ok(), accepted, "{env:?} {endpoint}: {result:?}");
            assert!(!format!("{config:?} {result:?}").contains("fixture-publisher-password"));
        }
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn contract_outbox_rejects_legacy_token_and_embedded_credentials() {
        let legacy_token = serde_json::from_value::<ContractOutboxConfig>(serde_json::json!({
            "url": "nats://127.0.0.1:4222",
            "token": "fixture-retired-token",
        }))
        .expect_err("legacy token must be rejected");
        assert!(!legacy_token.to_string().contains("fixture-retired-token"));

        let config: ContractOutboxConfig = serde_json::from_value(serde_json::json!({
            "url": "tls://publisher:fixture-embedded-password@broker.example.test:4222",
        }))
        .expect("parse URL fixture");
        let error = config
            .validate(RuntimeEnvironment::Development)
            .expect_err("embedded credentials must be rejected");
        assert_eq!(error, "invalid contract Outbox URL");
        assert!(!format!("{config:?} {error}").contains("fixture-embedded-password"));
    }

    impl BusinessWorkerConfig {
        fn default_for_test() -> Self {
            Self {
                env: RuntimeEnvironment::Development,
                database: WorkerDatabaseConfig::default(),
                storage: WorkerStorageConfig::default(),
                worker_id: "worker".to_string(),
                concurrency: 1,
                lease_duration_secs: 30,
                heartbeat_interval_secs: 10,
                poll_interval_millis: 10,
                max_content_bytes: 1024,
                test_step_delay_millis: 0,
                ai_mode: AiMode::Inline,
                contract_outbox: None,
                observability: ObservabilityConfig::default(),
            }
        }
    }
}
