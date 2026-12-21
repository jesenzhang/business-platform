#![allow(clippy::expect_used)]

use std::error::Error;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use async_nats::jetstream::{self, consumer::pull, stream};
use chrono::{TimeDelta, Utc};
use contract::application::{
    Commit, ContractStore, Effect, Event, EventKind, Operation, ReplayAccess, RequestIdentity,
    Response, Target, WriteKey,
};
use contract::domain::{Contract, ContractStatus, Fields};
use contract_persistence::SqlContractStore;
use futures_util::StreamExt;
use messaging::{DomainEvent, InboxIdempotency, ReliableOutbox};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

const STREAM: &str = "BUSINESS_CONTRACT_V1";
const SUBJECT: &str = "business.contract.events.v1";
const CONSUMER: &str = "contract-outbox-proof";
const RECOVERY_BUDGET: Duration = Duration::from_secs(120);
const PAUSED: &str = "contract Outbox reached test interruption point";

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

struct Worker {
    child: Child,
    log: PathBuf,
}

impl Worker {
    fn ensure_running(&mut self) -> TestResult {
        assert!(
            self.child.try_wait()?.is_none(),
            "Worker quit before reaching its test checkpoint. See {}",
            self.log.display()
        );
        Ok(())
    }

    async fn wait_for_log(&mut self, marker: &str) -> TestResult {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                self.ensure_running()?;
                if fs::read_to_string(&self.log)?.contains(marker) {
                    return Ok::<(), Box<dyn Error + Send + Sync>>(());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await?
    }

    fn kill(&mut self) -> TestResult {
        self.ensure_running()?;
        self.child.kill()?;
        assert!(!self.child.wait()?.success());
        Ok(())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Workers {
    database_url: String,
    broker_url: String,
    storage: PathBuf,
}

impl Workers {
    fn start(&self, id: &str, pause: Option<&str>) -> TestResult<Worker> {
        let log = self.storage.join(format!("{id}.log"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_business-worker"));
        command
            .env("BUSINESS_WORKER__ENV", "development")
            .env("BUSINESS_WORKER__DATABASE__BACKEND", "postgres")
            .env("BUSINESS_WORKER__DATABASE__URL", &self.database_url)
            .env("BUSINESS_WORKER__WORKER_ID", id)
            .env("BUSINESS_WORKER__STORAGE__BACKEND", "local")
            .env("BUSINESS_WORKER__STORAGE__BASE_DIR", &self.storage)
            .env("BUSINESS_WORKER__CONTRACT_OUTBOX__URL", &self.broker_url)
            .env("RUST_LOG", "info")
            .env_remove("BUSINESS_WORKER__CONTRACT_OUTBOX__USERNAME")
            .env_remove("BUSINESS_WORKER__CONTRACT_OUTBOX__PASSWORD")
            .env_remove("BUSINESS_WORKER__CONTRACT_OUTBOX__TOKEN")
            .env_remove("BUSINESS_WORKER__CONTRACT_OUTBOX__TEST_PAUSE")
            .stdout(Stdio::from(File::create(&log)?));
        if let Some(pause) = pause {
            command.env("BUSINESS_WORKER__CONTRACT_OUTBOX__TEST_PAUSE", pause);
        }
        Ok(Worker {
            child: command.spawn()?,
            log,
        })
    }
}

async fn commit_contract(pool: &PgPool, key: &str) -> TestResult<(Uuid, Value)> {
    let store = SqlContractStore::postgres(pool.clone());
    let now = Utc::now();
    let request = RequestIdentity::new(
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        now + TimeDelta::minutes(10),
    )?;
    let contract = Contract::create(
        Uuid::now_v7().try_into()?,
        request.tenant_id.try_into()?,
        Uuid::now_v7().try_into()?,
        Fields::new("Contract Outbox fixture", None, None, None)?,
        request.principal_id.try_into()?,
        now,
    )?;
    let target = Target::from(&contract);
    let id = Uuid::now_v7();
    store
        .commit(Commit {
            request,
            key: WriteKey {
                tenant_id: request.tenant_id,
                principal_id: request.principal_id,
                operation: Operation::Create,
                key: key.to_owned(),
                fingerprint: [7; 32],
            },
            access: ReplayAccess::Create {
                organization_unit_id: target.organization_unit_id,
            },
            effect: Effect::Create(contract),
            response: Response::Contract {
                target,
                aggregate_version: 1,
                version_no: 1,
                status: ContractStatus::Draft,
            },
            events: vec![Event {
                id,
                target,
                aggregate_version: 1,
                version_no: 1,
                kind: EventKind::Created {
                    organization_unit_id: target.organization_unit_id,
                },
            }],
            expires_at: now + TimeDelta::hours(24),
        })
        .await?;
    assert!(store
        .get(target.tenant_id, target.contract_id)
        .await?
        .is_some());
    let payload = sqlx::query_scalar("SELECT payload FROM outbox_events WHERE event_id = $1")
        .bind(id)
        .fetch_one(pool)
        .await?;
    Ok((id, payload))
}

async fn outbox_state(pool: &PgPool, id: Uuid) -> TestResult<(String, i64)> {
    Ok(
        sqlx::query_as("SELECT status, claim_version FROM outbox_events WHERE event_id = $1")
            .bind(id)
            .fetch_one(pool)
            .await?,
    )
}

async fn next_delivery(
    consumer: &jetstream::consumer::Consumer<pull::Config>,
    expected: &Value,
) -> Result<jetstream::Message, Box<dyn Error + Send + Sync>> {
    let mut messages = consumer
        .fetch()
        .max_messages(1)
        .expires(Duration::from_secs(5))
        .messages()
        .await?;
    let message = messages.next().await.expect("expected broker delivery")?;
    assert_eq!(
        &serde_json::from_slice::<Value>(&message.payload)?,
        expected
    );
    Ok(message)
}

async fn consume_once(
    consumer: &jetstream::consumer::Consumer<pull::Config>,
    pool: &PgPool,
    id: Uuid,
    expected: &Value,
) -> TestResult {
    let message = next_delivery(consumer, expected).await?;
    let sequence = message.info()?.stream_sequence;
    let mut tx = pool.begin().await?;
    assert!(InboxIdempotency::record_if_new(&mut tx, CONSUMER, id).await?);
    tx.commit().await?;

    // The local commit succeeded, but the broker must deliver the same event again.
    message.ack_with(jetstream::AckKind::Nak(None)).await?;
    let redelivered = next_delivery(consumer, expected).await?;
    let info = redelivered.info()?;
    assert_eq!(info.stream_sequence, sequence);
    assert!(info.delivered >= 2);
    let mut replay = pool.begin().await?;
    assert!(!InboxIdempotency::record_if_new(&mut replay, CONSUMER, id).await?);
    replay.commit().await?;
    redelivered.double_ack().await?;
    Ok(())
}

async fn verify_recovery(
    workers: &Workers,
    pool: &PgPool,
    stream: &mut stream::Stream,
    consumer: &jetstream::consumer::Consumer<pull::Config>,
    phase: &str,
    (event_id, payload): (Uuid, Value),
) -> TestResult {
    let initial_count = stream.info().await?.state.messages;
    let mut original = workers.start(phase, Some(phase))?;
    original.wait_for_log(PAUSED).await?;
    assert_eq!(
        outbox_state(pool, event_id).await?,
        ("processing".to_owned(), 1)
    );
    assert_eq!(
        stream.info().await?.state.messages,
        initial_count + u64::from(phase == "after_ack"),
    );
    original.kill()?;
    let start = Instant::now();
    let mut replacement = workers.start(&format!("replacement-{phase}"), None)?;
    tokio::time::timeout(RECOVERY_BUDGET, async {
        loop {
            replacement.ensure_running()?;
            if outbox_state(pool, event_id).await? == ("published".to_owned(), 2) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        consume_once(consumer, pool, event_id, &payload).await
    })
    .await??;
    assert_eq!(stream.info().await?.state.messages, initial_count + 1);
    println!(
        "Contract Outbox {phase} recovery and observation: {} ms",
        start.elapsed().as_millis()
    );
    Ok(())
}

fn stream_config(window_secs: u64) -> stream::Config {
    stream::Config {
        name: STREAM.to_owned(),
        subjects: vec![SUBJECT.to_owned()],
        storage: stream::StorageType::File,
        duplicate_window: Duration::from_secs(window_secs),
        ..Default::default()
    }
}

async fn start_fixture_workers(
    storage: &Path,
) -> TestResult<(Workers, PgPool, jetstream::Context)> {
    let workers = Workers {
        database_url: std::env::var("CONTRACT_OUTBOX_TEST_DATABASE_URL")?,
        broker_url: std::env::var("CONTRACT_OUTBOX_TEST_NATS_URL")?,
        storage: storage.to_path_buf(),
    };
    let pool = PgPool::connect(&workers.database_url).await?;
    runtime_migration::MIGRATOR.run(&pool).await?;
    let context = jetstream::new(async_nats::connect(&workers.broker_url).await?);
    Ok((workers, pool, context))
}

#[tokio::test]
#[ignore = "requires dedicated PostgreSQL and JetStream with empty Contract stream; infrastructure gate"]
async fn contract_events_recover_with_broker_ack_and_idempotent_consumer() -> TestResult {
    let storage = PathBuf::from(std::env::var("CONTRACT_OUTBOX_TEST_STORAGE")?);
    fs::create_dir_all(&storage)?;
    let (workers, pool, context) = start_fixture_workers(&storage).await?;
    let mut stream = context.create_stream(stream_config(60)).await?;
    assert_eq!(
        stream.info().await?.state.messages,
        0,
        "a fresh test stream is required"
    );
    let before_ack = commit_contract(&pool, "contract-crash-after-claim").await?;
    let other = DomainEvent::new(
        "document.created",
        "test-tenant",
        "test-document",
        "document",
        json!({}),
    );
    let mut tx = pool.begin().await?;
    ReliableOutbox::append_in_tx(&mut tx, &other).await?;
    tx.commit().await?;

    let mut rejected = workers.start("incompatible-stream", None)?;
    rejected
        .wait_for_log("contract Outbox stream configuration unavailable or incompatible")
        .await?;
    assert_eq!(
        outbox_state(&pool, before_ack.0).await?,
        ("pending".to_owned(), 0)
    );
    assert_eq!(stream.info().await?.state.messages, 0);
    rejected.kill()?;
    context.update_stream(stream_config(600)).await?;

    let consumer = stream
        .create_consumer(pull::Config {
            durable_name: Some(CONSUMER.to_owned()),
            ..Default::default()
        })
        .await?;
    verify_recovery(
        &workers,
        &pool,
        &mut stream,
        &consumer,
        "after_claim",
        before_ack,
    )
    .await?;
    let after_ack = commit_contract(&pool, "contract-crash-after-ack").await?;
    verify_recovery(
        &workers,
        &pool,
        &mut stream,
        &consumer,
        "after_ack",
        after_ack,
    )
    .await?;
    assert_eq!(
        outbox_state(&pool, other.event_id).await?,
        ("pending".to_owned(), 0)
    );
    Ok(())
}

fn start_production_worker(
    workers: &Workers,
    ca: &Path,
    username: &str,
    password: &str,
) -> TestResult<Worker> {
    let log = workers.storage.join(format!("{username}.log"));
    let output = File::create(&log)?;
    let child = Command::new(env!("CARGO_BIN_EXE_business-worker"))
        .env("BUSINESS_WORKER__ENV", "production")
        .env("BUSINESS_WORKER__DATABASE__BACKEND", "postgres")
        .env("BUSINESS_WORKER__DATABASE__URL", &workers.database_url)
        .env("BUSINESS_WORKER__WORKER_ID", username)
        .env("BUSINESS_WORKER__AI_MODE", "separate")
        .env("BUSINESS_WORKER__STORAGE__BACKEND", "s3")
        .env(
            "BUSINESS_WORKER__STORAGE__ENDPOINT",
            std::env::var("MINIO_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:9000".to_owned()),
        )
        .env(
            "BUSINESS_WORKER__STORAGE__BUCKET",
            std::env::var("MINIO_BUCKET").unwrap_or_else(|_| "contract-test-bucket".to_owned()),
        )
        .env(
            "BUSINESS_WORKER__STORAGE__ACCESS_KEY",
            std::env::var("MINIO_ACCESS_KEY").unwrap_or_else(|_| "minioadmin".to_owned()),
        )
        .env(
            "BUSINESS_WORKER__STORAGE__SECRET_KEY",
            std::env::var("MINIO_SECRET_KEY").unwrap_or_else(|_| "minioadmin".to_owned()),
        )
        .env("BUSINESS_WORKER__OBSERVABILITY__LOG_FORMAT", "json")
        .env(
            "BUSINESS_WORKER__OBSERVABILITY__METRICS_ADDR",
            "127.0.0.1:0",
        )
        .env("BUSINESS_WORKER__CONTRACT_OUTBOX__URL", &workers.broker_url)
        .env("BUSINESS_WORKER__CONTRACT_OUTBOX__USERNAME", username)
        .env("BUSINESS_WORKER__CONTRACT_OUTBOX__PASSWORD", password)
        .env("SSL_CERT_FILE", ca)
        .env("RUST_LOG", "info")
        .env_remove("BUSINESS_WORKER__CONTRACT_OUTBOX__TOKEN")
        .env_remove("BUSINESS_WORKER__CONTRACT_OUTBOX__TEST_PAUSE")
        .env_remove("BUSINESS_WORKER__TEST_STEP_DELAY_MILLIS")
        .stdout(Stdio::from(output.try_clone()?))
        .stderr(Stdio::from(output))
        .spawn()?;
    Ok(Worker { child, log })
}

fn tls_connection(ca: &Path, username: &str, password: &str) -> async_nats::ConnectOptions {
    async_nats::ConnectOptions::new()
        .require_tls(true)
        .add_root_certificates(ca.to_path_buf())
        .user_and_password(username.to_owned(), password.to_owned())
}

async fn acl_probe(
    broker: &str,
    ca: &Path,
    username: &str,
    password: &str,
) -> TestResult<(
    async_nats::Client,
    tokio::sync::mpsc::UnboundedReceiver<async_nats::ServerError>,
)> {
    let (send, receive) = tokio::sync::mpsc::unbounded_channel();
    let client = tls_connection(ca, username, password)
        .event_callback(move |event| {
            let send = send.clone();
            async move {
                if let async_nats::Event::ServerError(error) = event {
                    let _ = send.send(error);
                }
            }
        })
        .connect(broker)
        .await?;
    Ok((client, receive))
}

async fn assert_publish_denied(
    client: &async_nats::Client,
    errors: &mut tokio::sync::mpsc::UnboundedReceiver<async_nats::ServerError>,
    subject: &'static str,
) -> TestResult {
    client.publish(subject, bytes::Bytes::new()).await?;
    client.flush().await?;
    let error = tokio::time::timeout(Duration::from_secs(5), errors.recv())
        .await?
        .expect("expected JetStream server permission error");
    assert!(
        matches!(
            error,
            async_nats::ServerError::Other(ref message)
                if message.to_ascii_lowercase().contains("permissions violation for publish")
                    && message.contains(subject)
        ),
        "server must deny publishing to the exact fixture subject {subject}: {error}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires dedicated PostgreSQL, MinIO and authenticated TLS JetStream fixtures; infrastructure gate"]
async fn real_contract_outbox_production_tls_requires_scoped_jetstream_permissions() -> TestResult {
    async_nats::rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| std::io::Error::other("could not initialize fixture TLS crypto provider"))?;
    let storage =
        PathBuf::from(std::env::var("CONTRACT_OUTBOX_TEST_STORAGE")?).join("production-tls");
    fs::create_dir_all(&storage)?;
    let workers = Workers {
        database_url: std::env::var("CONTRACT_OUTBOX_TEST_TLS_DATABASE_URL")?,
        broker_url: std::env::var("CONTRACT_OUTBOX_TEST_TLS_NATS_URL")?,
        storage,
    };
    let ca = PathBuf::from(std::env::var("CONTRACT_OUTBOX_TEST_TLS_CA")?);
    let admin_password = std::env::var("CONTRACT_OUTBOX_TEST_NATS_ADMIN_PASSWORD")?;
    let denied_password = std::env::var("CONTRACT_OUTBOX_TEST_NATS_DENIED_PASSWORD")?;
    let publisher_password = std::env::var("CONTRACT_OUTBOX_TEST_NATS_PUBLISHER_PASSWORD")?;
    let pool = PgPool::connect(&workers.database_url).await?;
    runtime_migration::MIGRATOR.run(&pool).await?;

    let admin = tls_connection(&ca, "fixture-admin", &admin_password)
        .connect(&workers.broker_url)
        .await?;
    let context = jetstream::new(admin);
    let mut stream = context.create_stream(stream_config(600)).await?;
    assert_eq!(stream.info().await?.state.messages, 0);
    let consumer = stream
        .create_consumer(pull::Config {
            durable_name: Some(CONSUMER.to_owned()),
            ..Default::default()
        })
        .await?;
    let (event_id, payload) = commit_contract(&pool, "contract-production-acl").await?;

    let (denied_probe, mut denied_errors) = acl_probe(
        &workers.broker_url,
        &ca,
        "contract-denied",
        &denied_password,
    )
    .await?;
    assert_publish_denied(
        &denied_probe,
        &mut denied_errors,
        "$JS.API.STREAM.INFO.BUSINESS_CONTRACT_V1",
    )
    .await?;
    let mut denied_worker =
        start_production_worker(&workers, &ca, "contract-denied", &denied_password)?;
    denied_worker
        .wait_for_log("contract Outbox stream configuration unavailable or incompatible")
        .await?;
    denied_worker.kill()?;
    assert_eq!(
        outbox_state(&pool, event_id).await?,
        ("pending".to_owned(), 0)
    );
    assert_eq!(stream.info().await?.state.messages, 0);
    println!("Production TLS deny: contract event remains pending with no claim");

    let (publisher_probe, mut publisher_errors) = acl_probe(
        &workers.broker_url,
        &ca,
        "contract-publisher",
        &publisher_password,
    )
    .await?;
    for subject in ["business.fixture.unrelated.v1", "$JS.API.STREAM.NAMES"] {
        assert_publish_denied(&publisher_probe, &mut publisher_errors, subject).await?;
    }
    println!("Scoped broker ACL rejected unrelated business and JetStream control-plane subjects");

    let mut publisher =
        start_production_worker(&workers, &ca, "contract-publisher", &publisher_password)?;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            publisher.ensure_running()?;
            if outbox_state(&pool, event_id).await? == ("published".to_owned(), 1) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        consume_once(&consumer, &pool, event_id, &payload).await
    })
    .await??;
    assert_eq!(stream.info().await?.state.messages, 1);
    println!(
        "Production TLS publisher delivered one matching copy of the original committed event"
    );
    Ok(())
}
