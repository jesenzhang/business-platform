#![allow(clippy::expect_used)]

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use async_nats::{jetstream, HeaderMap};
use futures_util::StreamExt;
use messaging::{DomainEvent, InboxIdempotency, ReliableOutbox};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const STREAM: &str = "BUSINESS_CONTRACT_V1";
const SUBJECT: &str = "business.contract.events.v1";

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn contract_event() -> DomainEvent {
    let tenant = Uuid::now_v7();
    let contract = Uuid::now_v7();
    let mut event = DomainEvent::new(
        "contract.created.v1",
        tenant.to_string(),
        contract.to_string(),
        "contract",
        json!({}),
    );
    event.payload = json!({
        "event_id": event.event_id,
        "event_type": event.event_type,
        "tenant_id": tenant,
        "producer": "contract",
        "schema_version": 1,
        "occurred_at": event.occurred_at,
        "subject_ref": {"resource_kind":"contract","resource_id":contract},
        "trace_id": Uuid::now_v7(),
        "correlation_id": Uuid::now_v7(),
        "causation_id": Uuid::now_v7(),
        "payload": {
            "contract_id":contract, "aggregate_version":1, "version_no":1,
            "organization_unit_id": Uuid::now_v7(),
        }
    });
    event
}

#[tokio::test]
#[ignore = "requires dedicated PostgreSQL and JetStream with empty Contract stream; infrastructure gate"]
async fn contract_events_recover_with_broker_ack_and_idempotent_consumer(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let database_url = std::env::var("CONTRACT_OUTBOX_TEST_DATABASE_URL")?;
    let broker_url = std::env::var("CONTRACT_OUTBOX_TEST_NATS_URL")?;
    let storage = std::env::var("CONTRACT_OUTBOX_TEST_STORAGE")?;
    let pool = PgPool::connect(&database_url).await?;
    runtime_migration::MIGRATOR.run(&pool).await?;
    let context = jetstream::new(async_nats::connect(&broker_url).await?);
    let mut stream = context
        .create_stream(jetstream::stream::Config {
            name: STREAM.to_owned(),
            subjects: vec![SUBJECT.to_owned()],
            duplicate_window: Duration::from_secs(600),
            ..Default::default()
        })
        .await?;

    let before_ack = contract_event();
    let after_ack = contract_event();
    let other = DomainEvent::new(
        "document.created",
        "test-tenant",
        "test-document",
        "document",
        json!({}),
    );
    let mut tx = pool.begin().await?;
    for event in [&before_ack, &after_ack, &other] {
        ReliableOutbox::append_in_tx(&mut tx, event).await?;
    }
    tx.commit().await?;

    // The abandoned relay leaves two actual leases in PostgreSQL. JetStream has
    // accepted the second event, but neither lease has a persisted completion.
    let abandoned =
        ReliableOutbox::new(pool.clone(), "abandoned".to_owned(), Duration::from_secs(2));
    let leased = abandoned.claim_contract_events(2).await?;
    assert_eq!(leased.len(), 2);
    let mut headers = HeaderMap::new();
    headers.insert("Nats-Msg-Id", after_ack.event_id.to_string());
    context
        .publish_with_headers(
            SUBJECT,
            headers,
            serde_json::to_vec(&after_ack.payload)?.into(),
        )
        .await?
        .await?;

    let start = Instant::now();
    let mut worker = Worker(
        Command::new(env!("CARGO_BIN_EXE_business-worker"))
            .env("BUSINESS_WORKER__ENV", "development")
            .env("BUSINESS_WORKER__DATABASE__BACKEND", "postgres")
            .env("BUSINESS_WORKER__DATABASE__URL", &database_url)
            .env("BUSINESS_WORKER__WORKER_ID", "replacement")
            .env("BUSINESS_WORKER__STORAGE__BACKEND", "local")
            .env("BUSINESS_WORKER__STORAGE__BASE_DIR", storage)
            .env("BUSINESS_WORKER__CONTRACT_OUTBOX__URL", &broker_url)
            .spawn()?,
    );
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            assert!(worker.0.try_wait()?.is_none(), "replacement Worker exited");
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE event_id = ANY($1) AND status = 'published' AND claim_version = 2")
                .bind(vec![before_ack.event_id, after_ack.event_id])
                .fetch_one(&pool).await?;
            if count == 2 {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }).await??;
    assert_eq!(stream.info().await?.state.messages, 2);
    let consumer = stream
        .create_consumer(jetstream::consumer::pull::Config {
            durable_name: Some("contract-outbox-proof".to_owned()),
            ..Default::default()
        })
        .await?;
    let mut messages = consumer
        .fetch()
        .max_messages(2)
        .expires(Duration::from_secs(5))
        .messages()
        .await?;
    let mut observed = Vec::new();
    while let Some(message) = messages.next().await {
        let message = message?;
        let payload: serde_json::Value = serde_json::from_slice(&message.payload)?;
        let id: Uuid = serde_json::from_value(payload["event_id"].clone())?;
        let original = [&before_ack, &after_ack]
            .into_iter()
            .find(|event| event.event_id == id)
            .expect("observed a fixture Contract event");
        assert_eq!(payload, original.payload);
        let mut tx = pool.begin().await?;
        assert!(InboxIdempotency::record_if_new(&mut tx, "proof", id).await?);
        tx.commit().await?;
        let mut replay = pool.begin().await?;
        assert!(!InboxIdempotency::record_if_new(&mut replay, "proof", id).await?);
        replay.commit().await?;
        observed.push(id);
        message.ack().await?;
    }
    assert_eq!(observed.len(), 2);
    assert!(start.elapsed() < Duration::from_secs(120));
    let state: (String, i32) =
        sqlx::query_as("SELECT status, attempt_count FROM outbox_events WHERE event_id = $1")
            .bind(other.event_id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(state, ("pending".to_owned(), 0));
    println!(
        "Contract Outbox recovery and observation: {} ms",
        start.elapsed().as_millis()
    );
    Ok(())
}
