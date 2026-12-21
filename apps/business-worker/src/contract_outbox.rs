use std::time::Duration;

use async_nats::{jetstream, Client, ConnectOptions, HeaderMap};
use messaging::{OutboxRecord, ReliableOutbox};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use crate::config::{ContractOutboxConfig, ContractOutboxTestPause};

pub(crate) const STREAM: &str = "BUSINESS_CONTRACT_V1";
pub(crate) const SUBJECT: &str = "business.contract.events.v1";
pub(crate) const LEASE: Duration = Duration::from_secs(15);
const ACK_TIMEOUT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(500);
const DEDUP_WINDOW: Duration = Duration::from_secs(600);
const PUBLISHER_INBOX_PREFIX: &str = "_INBOX.BP_CONTRACT_PUBLISHER";

pub(crate) async fn run(
    store: ReliableOutbox,
    config: ContractOutboxConfig,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut client = None;
    loop {
        let busy = tokio::select! {
            biased;
            _ = shutdown.changed() => return,
            busy = tick(&store, &config, &mut client) => busy,
        };
        if !busy {
            tokio::select! {
                _ = shutdown.changed() => return,
                () = sleep(POLL) => {}
            }
        }
    }
}

async fn tick(
    outbox: &ReliableOutbox,
    config: &ContractOutboxConfig,
    client: &mut Option<Client>,
) -> bool {
    if client.is_none() {
        let mut options = ConnectOptions::new()
            .ignore_discovered_servers()
            .custom_inbox_prefix(PUBLISHER_INBOX_PREFIX);
        if let Some((username, password)) = config.username.as_ref().zip(config.password.as_ref()) {
            options = options
                .user_and_password(username.clone(), password.expose().clone())
                .require_tls(true);
        }
        let connected = timeout(ACK_TIMEOUT, options.connect(config.url.expose())).await;
        let Ok(Ok(connected)) = connected else {
            tracing::warn!("contract Outbox broker unavailable");
            return false;
        };
        *client = Some(connected);
    }
    let Some(connected) = client.as_ref() else {
        return false;
    };
    if connected.connection_state() != async_nats::connection::State::Connected {
        return false;
    }
    let context = jetstream::new(connected.clone());
    if !matches!(
        timeout(ACK_TIMEOUT, validate_stream(&context)).await,
        Ok(Ok(()))
    ) {
        tracing::warn!("contract Outbox stream configuration unavailable or incompatible");
        return false;
    }
    if outbox.recover_contract_leases().await.is_err() {
        tracing::warn!("contract Outbox lease recovery will retry");
        return false;
    }
    let Ok(mut records) = outbox.claim_contract_events(1).await else {
        tracing::warn!("contract Outbox claim will retry");
        return false;
    };
    let Some(record) = records.pop() else {
        return false;
    };
    let Some(token) = record.claim_token else {
        tracing::error!("contract Outbox claim lacks a fence");
        return false;
    };
    pause_for_test(config, ContractOutboxTestPause::AfterClaim).await;
    let result = if let Ok(Ok(())) = timeout(ACK_TIMEOUT, publish(&context, &record)).await {
        pause_for_test(config, ContractOutboxTestPause::AfterAck).await;
        outbox
            .mark_published(record.event_id, token, record.claim_version)
            .await
    } else {
        tracing::warn!(event_id = %record.event_id, "contract Outbox publication lacked confirmation");
        outbox
            .mark_failed(
                record.event_id,
                token,
                record.claim_version,
                "contract publication not confirmed",
            )
            .await
    };
    if result.is_err() {
        tracing::warn!(event_id = %record.event_id, "contract Outbox completion was not persisted");
        return false;
    }
    true
}

async fn pause_for_test(config: &ContractOutboxConfig, phase: ContractOutboxTestPause) {
    if config.test_pause == Some(phase) {
        tracing::info!(?phase, "contract Outbox reached test interruption point");
        std::future::pending::<()>().await;
    }
}

async fn validate_stream(context: &jetstream::Context) -> anyhow::Result<()> {
    let stream = context.get_stream(STREAM).await?;
    validate_stream_config(&stream.cached_info().config)
}

fn validate_stream_config(config: &jetstream::stream::Config) -> anyhow::Result<()> {
    anyhow::ensure!(
        config.storage == jetstream::stream::StorageType::File
            && !config.no_ack
            && config.duplicate_window >= DEDUP_WINDOW
            && config.subjects == [SUBJECT],
        "contract event stream must be durable, acknowledge publishes and match the configured subject"
    );
    Ok(())
}

async fn publish(context: &jetstream::Context, record: &OutboxRecord) -> anyhow::Result<()> {
    let mut headers = HeaderMap::new();
    headers.insert("Nats-Msg-Id", record.event_id.to_string());
    headers.insert("Nats-Expected-Stream", STREAM);
    let bytes = serde_json::to_vec(&record.payload)?;
    let ack = context
        .publish_with_headers(SUBJECT, headers, bytes.into())
        .await?
        .await?;
    anyhow::ensure!(ack.stream == STREAM, "unexpected contract event stream");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetstream::stream::{Config, StorageType};

    fn contract_stream() -> Config {
        Config {
            name: STREAM.to_owned(),
            storage: StorageType::File,
            subjects: vec![SUBJECT.to_owned()],
            duplicate_window: Duration::from_secs(600),
            ..Default::default()
        }
    }

    #[test]
    fn preflight_requires_publish_acknowledgements() {
        let mut config = contract_stream();
        assert!(validate_stream_config(&config).is_ok());
        config.no_ack = true;
        assert!(validate_stream_config(&config).is_err());
        config.no_ack = false;
        assert!(validate_stream_config(&config).is_ok());
    }

    #[test]
    fn enabling_acks_does_not_relax_the_other_stream_requirements() {
        for config in [
            Config {
                storage: StorageType::Memory,
                ..contract_stream()
            },
            Config {
                subjects: vec![SUBJECT.to_owned(), "unrelated.v1".to_owned()],
                ..contract_stream()
            },
            Config {
                duplicate_window: Duration::from_secs(599),
                ..contract_stream()
            },
        ] {
            assert!(validate_stream_config(&config).is_err());
        }
    }
}
