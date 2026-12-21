use std::{collections::BTreeSet, time::Duration};

use anyhow::{ensure, Context};
use document_processing::{
    ports::ProcessingFailureDisposition, DocumentFieldExtractor, ExtractionError,
    ExtractionRequest, FieldExtractionProfile,
};
use runtime_config::{Secret, SecretUrl};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use uuid::Uuid;

use super::ModelBackedExtractor;
use crate::{
    config::{AiProviderConfig, AiProviderMode},
    retry::classify_failure,
};

struct WireRequest {
    request_line: String,
    header_names: BTreeSet<String>,
    body: Value,
    raw_body: Vec<u8>,
}

async fn accept_fixture_request(
    listener: &TcpListener,
) -> anyhow::Result<(TcpStream, WireRequest)> {
    let (stream, peer) = listener.accept().await?;
    ensure!(peer.ip().is_loopback(), "non-loopback fixture connection");
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut header_names = BTreeSet::new();
    let mut content_length = None;
    for _ in 0..48 {
        let mut line = String::new();
        ensure!(
            reader.read_line(&mut line).await? > 0,
            "fixture headers ended early"
        );
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').context("fixture header syntax")?;
        let name = name.to_ascii_lowercase();
        if name == "content-length" {
            content_length = Some(value.trim().parse::<usize>()?);
        }
        // Discard all header values, including the intentionally fake credential.
        header_names.insert(name);
    }
    let content_length = content_length.context("fixture request has a bounded JSON body")?;
    ensure!(
        content_length <= 16 * 1024,
        "unexpected fixture request size"
    );
    let mut body = vec![0; content_length];
    reader.read_exact(&mut body).await?;
    Ok((
        reader.into_inner(),
        WireRequest {
            request_line: request_line.trim_end().to_owned(),
            header_names,
            body: serde_json::from_slice(&body)?,
            raw_body: body,
        },
    ))
}

#[derive(Clone, Copy)]
enum Protocol {
    ChatCompletions,
    Responses,
}

impl Protocol {
    fn api(self) -> &'static str {
        match self {
            Self::ChatCompletions => "openai_completions",
            Self::Responses => "openai_responses",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::ChatCompletions => "/v1/chat/completions",
            Self::Responses => "/v1/responses",
        }
    }

    fn reply(self, accepted_number: u32) -> Value {
        let text = json!({
            "fields": [{
                "field": "title", "value": "Fixture agreement", "line_start": 1, "line_end": 1
            }]
        })
        .to_string();
        let response_id = format!("fixture-response-{accepted_number}");
        match self {
            Self::ChatCompletions => json!({
                "id": response_id, "object": "chat.completion", "created": 1, "model": "fixture-model",
                "choices": [{
                    "index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"
                }]
            }),
            Self::Responses => json!({
                "id": response_id, "status": "completed", "model": "fixture-model",
                "output": [{
                    "type": "message", "id": format!("fixture-message-{accepted_number}"), "role": "assistant",
                    "content": [{"type": "output_text", "text": text}]
                }]
            }),
        }
    }
}

async fn respond(stream: &mut TcpStream, response: Value) -> anyhow::Result<()> {
    let body = serde_json::to_vec(&response)?;
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(headers.as_bytes()).await?;
    stream.write_all(&body).await?;
    stream.shutdown().await?;
    Ok(())
}

fn fixture_config(listener: &TcpListener, protocol: Protocol) -> anyhow::Result<AiProviderConfig> {
    let address = listener.local_addr()?;
    let base_url = SecretUrl::parse(&format!("http://{address}/v1"))?;
    Ok(AiProviderConfig {
        mode: AiProviderMode::Real,
        provider_id: "synthetic-wire-fixture".to_owned(),
        model: "fixture-model".to_owned(),
        api: protocol.api().to_owned(),
        base_url: Some(base_url),
        api_key: Some(Secret::new("synthetic-test-credential".to_owned())),
        request_timeout_secs: 2,
        max_output_tokens: Some(256),
        allow_private_http: false,
    })
}

async fn accepted_then_unanswered(protocol: Protocol) -> anyhow::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let configuration = fixture_config(&listener, protocol)?;
    let upstream = tokio::spawn(async move {
        let (_withheld, first) = accept_fixture_request(&listener).await?;
        // This fixture counts a complete valid POST as admitted before any
        // response. Keep its socket open without sending headers until timeout.
        let (mut stream, retry) = accept_fixture_request(&listener).await?;
        respond(&mut stream, protocol.reply(2)).await?;
        let (mut stream, different_job) = accept_fixture_request(&listener).await?;
        respond(&mut stream, protocol.reply(3)).await?;
        Ok::<_, anyhow::Error>([first, retry, different_job])
    });
    let text = "Title: Fixture agreement";
    let request = ExtractionRequest {
        tenant_id: Uuid::now_v7(),
        job_id: Uuid::now_v7(),
        profile: FieldExtractionProfile::ContractFieldsV1,
        content_revision: 1,
        content_type: "text/plain".to_owned(),
        text: text.to_owned(),
        line_count: 1,
        character_count: u64::try_from(text.chars().count())?,
    };
    let first = ModelBackedExtractor::from_config(&configuration)?
        .extract(request.clone())
        .await;
    let Err(error) = first else {
        anyhow::bail!("first accepted request must time out, not produce a candidate");
    };
    assert_eq!(error, ExtractionError::AiProviderUnavailable);
    let failure = classify_failure(&error, 1);
    assert!(matches!(
        failure.disposition,
        ProcessingFailureDisposition::Retry { .. }
    ));

    // Explicit calls are made by this test, not an automatic queue or worker.
    let retried = ModelBackedExtractor::from_config(&configuration)?
        .extract(request.clone())
        .await?;
    assert_eq!(retried.job_id(), request.job_id);
    assert_eq!(retried.payload.title.as_deref(), Some("Fixture agreement"));
    let another = ExtractionRequest {
        job_id: Uuid::now_v7(),
        ..request
    };
    let ordinary = ModelBackedExtractor::from_config(&configuration)?
        .extract(another.clone())
        .await?;
    assert_eq!(ordinary.job_id(), another.job_id);
    assert_ne!(retried.job_id(), ordinary.job_id());

    let [first, retry, different_job] =
        tokio::time::timeout(Duration::from_secs(5), upstream).await???;
    assert_wire_observations(protocol, [first, retry, different_job]);
    println!("{}: accepted-before-timeout=1, explicit-same-job-posts=1, distinct-job-control=1, no operation identity observed", protocol.api());
    Ok(())
}

fn assert_wire_observations(protocol: Protocol, [first, retry, different_job]: [WireRequest; 3]) {
    let request_line = format!("POST {} HTTP/1.1", protocol.path());
    assert_eq!(first.request_line, request_line);
    assert_eq!(retry.request_line, request_line);
    assert_eq!(different_job.request_line, request_line);
    assert_eq!(first.body, retry.body);
    assert_eq!(
        first.body, different_job.body,
        "equal payloads can also represent distinct jobs"
    );
    for observed in [first, retry, different_job] {
        assert!(!observed.header_names.contains("idempotency-key"));
        assert!(!observed.header_names.contains("x-idempotency-key"));
        assert!(!observed.header_names.contains("x-client-request-id"));
        assert!(!observed.header_names.contains("x-request-id"));
        for field in [
            "metadata",
            "previous_response_id",
            "idempotency_key",
            "job_id",
            "operation_id",
        ] {
            assert!(
                observed.body.get(field).is_none(),
                "unexpected wire field {field}"
            );
        }
        if matches!(protocol, Protocol::Responses) {
            assert_eq!(observed.body["store"], false);
        }
    }
}

#[tokio::test]
async fn provider_wire_acceptance_timeout_has_no_job_deduplication_identity() -> anyhow::Result<()>
{
    tokio::time::timeout(Duration::from_secs(15), async {
        tokio::try_join!(
            accepted_then_unanswered(Protocol::ChatCompletions),
            accepted_then_unanswered(Protocol::Responses)
        )
    })
    .await??;
    Ok(())
}

fn contract_request(tenant_id: Uuid, text: &[u8]) -> anyhow::Result<(ExtractionRequest, String)> {
    let artifact = document_processing::extract_text_artifact("text/plain", 1, text, 1024)?;
    Ok((
        ExtractionRequest {
            tenant_id,
            job_id: Uuid::now_v7(),
            profile: FieldExtractionProfile::ContractFieldsV1,
            content_revision: artifact.content_revision,
            content_type: "text/plain".to_owned(),
            text: artifact.text,
            line_count: artifact.line_count,
            character_count: artifact.character_count,
        },
        artifact.content_hash,
    ))
}

async fn observe_binding(
    listener: &TcpListener,
    protocol: Protocol,
) -> anyhow::Result<[WireRequest; 4]> {
    let (mut stream, original) = accept_fixture_request(listener).await?;
    respond(&mut stream, protocol.reply(1)).await?;
    let (mut stream, changed_limit) = accept_fixture_request(listener).await?;
    respond(&mut stream, protocol.reply(2)).await?;
    let (mut stream, other_source) = accept_fixture_request(listener).await?;
    respond(&mut stream, protocol.reply(3)).await?;
    let (mut stream, rejected_output) = accept_fixture_request(listener).await?;
    // A well-formed protocol response with an ID, but invalid extraction content.
    let mut reply = protocol.reply(4);
    let content = match protocol {
        Protocol::ChatCompletions => "/choices/0/message/content",
        Protocol::Responses => "/output/0/content/0/text",
    };
    *reply
        .pointer_mut(content)
        .context("fixture response shape")? = json!("not-json");
    ensure!(reply["id"] == "fixture-response-4");
    respond(&mut stream, reply).await?;
    Ok([original, changed_limit, other_source, rejected_output])
}

async fn check_binding(protocol: Protocol) -> anyhow::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let config = fixture_config(&listener, protocol)?;
    let extractor = ModelBackedExtractor::from_config(&config)?;
    let mut changed = config.clone();
    changed.max_output_tokens = Some(512);
    let second = ModelBackedExtractor::from_config(&changed)?;
    let tenant = Uuid::now_v7();
    let (request, hash) = contract_request(tenant, b"Title: Fixture agreement\n")?;
    let (crlf, other_hash) = contract_request(tenant, b"Title: Fixture agreement\r\n")?;
    ensure!(request.job_id != crlf.job_id && hash != other_hash);

    // Independent probes, not a policy that retries a successful extraction.
    let probe = async {
        let original = extractor.extract(request.clone()).await?;
        let drift = second.extract(request.clone()).await?;
        let other = extractor.extract(crlf.clone()).await?;
        ensure!(original.job_id() == request.job_id && drift.job_id() == request.job_id);
        ensure!(other.job_id() == crlf.job_id);
        ensure!(original.payload.title.as_deref() == Some("Fixture agreement"));
        ensure!(original.payload == drift.payload && original.evidence == drift.evidence);
        ensure!(original.provider == drift.provider && original.model == drift.model);
        ensure!(original.prompt_version == drift.prompt_version);
        let Err(error) = extractor.extract(request).await else {
            anyhow::bail!("response ID alone must not yield a candidate");
        };
        assert_eq!(error, ExtractionError::AiInvalidResponse);
        assert!(matches!(
            classify_failure(&error, 1).disposition,
            ProcessingFailureDisposition::Permanent
        ));
        Ok::<_, anyhow::Error>(())
    };
    let ([original, mut drift, other, rejected], ()) =
        tokio::try_join!(observe_binding(&listener, protocol), probe)?;
    let path = format!("POST {} HTTP/1.1", protocol.path());
    for observed in [&original, &drift, &other, &rejected] {
        ensure!(observed.request_line == path);
    }
    ensure!(original.raw_body != drift.raw_body);
    let limit = match protocol {
        Protocol::ChatCompletions => "max_tokens",
        Protocol::Responses => "max_output_tokens",
    };
    ensure!(original.body[limit] == 256 && drift.body[limit] == 512);
    drift.body[limit] = json!(256);
    ensure!(
        original.body == drift.body,
        "only the token limit may differ"
    );
    ensure!(original.raw_body == other.raw_body && original.raw_body == rejected.raw_body);
    println!("{}: 4 loopback POSTs; option drift changed body; LF/CRLF converged; HTTP 200 invalid output rejected", protocol.api());
    Ok(())
}

#[tokio::test]
async fn wire_binding_separates_source_options_and_candidate_validity() -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(15), async {
        tokio::try_join!(
            check_binding(Protocol::ChatCompletions),
            check_binding(Protocol::Responses)
        )
    })
    .await??;
    Ok(())
}

fn anomalous_replies(protocol: Protocol) -> Vec<(&'static str, Value)> {
    // Keep the same valid, source-grounded JSON and response ID as the control.
    let mut cases = Vec::new();
    match protocol {
        Protocol::ChatCompletions => {
            for reason in ["length", "content_filter", "tool_calls", "unrecognized"] {
                let mut reply = protocol.reply(1);
                reply["choices"][0]["finish_reason"] = json!(reason);
                cases.push((reason, reply));
            }
            let mut missing = protocol.reply(1);
            missing["choices"][0]["finish_reason"] = Value::Null;
            cases.push(("null finish", missing));

            let mut mixed = protocol.reply(1);
            mixed["choices"][0]["message"]["tool_calls"] = json!([{
                "type": "function", "id": "fixture-call",
                "function": {"name": "fixture", "arguments": "{}"}
            }]);
            cases.push(("stop with tool call", mixed));
        }
        Protocol::Responses => {
            for reason in ["max_output_tokens", "content_filter", "unrecognized"] {
                let mut reply = protocol.reply(1);
                reply["status"] = json!("incomplete");
                reply["incomplete_details"] = json!({"reason": reason});
                cases.push((reason, reply));
            }
            let mut missing = protocol.reply(1);
            missing["status"] = json!("incomplete");
            cases.push(("incomplete without reason", missing));
        }
    }
    cases
}

async fn check_completion_gate(protocol: Protocol) -> anyhow::Result<Vec<&'static str>> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let extractor = ModelBackedExtractor::from_config(&fixture_config(&listener, protocol)?)?;
    let (request, _) = contract_request(Uuid::now_v7(), b"Title: Fixture agreement\n")?;
    let mut admitted = Vec::new();
    let mut baseline = None;
    let cases = std::iter::once(("control", protocol.reply(1))).chain(anomalous_replies(protocol));
    for (label, reply) in cases {
        let serve = async {
            let (mut stream, observed) = accept_fixture_request(&listener).await?;
            ensure!(observed.request_line == format!("POST {} HTTP/1.1", protocol.path()));
            ensure!(
                baseline.get_or_insert_with(|| observed.raw_body.clone()) == &observed.raw_body
            );
            respond(&mut stream, reply).await
        };
        let (server, result) = tokio::join!(serve, extractor.extract(request.clone()));
        server?;
        if label == "control" {
            let candidate = result?;
            ensure!(candidate.job_id() == request.job_id);
            ensure!(candidate.payload.title.as_deref() == Some("Fixture agreement"));
            ensure!(!candidate.evidence.is_empty());
        } else if let Err(error) = result {
            assert_eq!(error, ExtractionError::AiInvalidResponse, "{label}");
            assert!(matches!(
                classify_failure(&error, 1).disposition,
                ProcessingFailureDisposition::Permanent
            ));
        } else {
            admitted.push(label);
        }
    }
    Ok(admitted)
}

#[tokio::test]
async fn wire_requires_normal_completion_even_for_grounded_json() -> anyhow::Result<()> {
    let (chat, responses) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::try_join!(
            check_completion_gate(Protocol::ChatCompletions),
            check_completion_gate(Protocol::Responses)
        )
    })
    .await??;
    ensure!(
        chat.is_empty() && responses.is_empty(),
        "unexpected candidates: chat={chat:?}, responses={responses:?}"
    );
    Ok(())
}
