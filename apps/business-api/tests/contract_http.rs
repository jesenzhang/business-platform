#![allow(clippy::expect_used)]

mod harness;
#[path = "contract_http/process_replay.rs"]
mod process_replay;

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use harness::{
    bind, call, create_membership, data, get_as, post_as, sqlite_app, token, TestApp, ROOT,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

const READER: &str = "contract-metadata-reader";
const REVIEWER: &str = "contract-fixture-reviewer";
const OTHER_EDITOR: &str = "contract-fixture-other-editor";
const SAMPLE: &str = include_str!("../../../docs/plans/current/contract-v1-fixtures/txt-valid.txt");

fn uuid(value: &Value, key: &str) -> Uuid {
    serde_json::from_value(value[key].clone()).expect("a UUID in the public response")
}

async fn grant(app: &TestApp, subject: &str, permissions: &[&str], key: &str) -> Value {
    let (status, role) = post_as(
        app,
        "/api/v1/admin/roles",
        ROOT,
        json!({
            "stable_key": key,
            "display_name": key,
            "permission_keys": permissions,
        }),
        key,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    bind(
        app,
        harness::derived_user_id(subject),
        uuid(data(&role), "role_id"),
        &format!("bind-{key}"),
    )
    .await
}

async fn create_contract(app: &TestApp, organization: Uuid, key: &str) -> Uuid {
    let (status, contract) = post_as(
        app,
        "/api/v1/contracts",
        ROOT,
        json!({
            "organization_unit_id": organization,
            "title": "Draft title",
        }),
        key,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{contract}");
    uuid(data(&contract), "contract_id")
}

async fn upload(app: &TestApp, contract: Uuid, content: &str) -> (StatusCode, Value) {
    upload_fixture(
        app,
        contract,
        "agreement.txt",
        "text/plain",
        content,
        "source-multipart",
    )
    .await
}

async fn upload_fixture(
    app: &TestApp,
    contract: Uuid,
    name: &str,
    mime: &str,
    content: &str,
    key: &str,
) -> (StatusCode, Value) {
    let boundary = "contract-upload-fixture";
    let body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n{content}\r\n--{boundary}--\r\n");
    let request = Request::post(format!("/api/v1/contracts/{contract}/documents/upload"))
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", token(ROOT, app.tenant, None)),
        )
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header("Idempotency-Key", key)
        .body(Body::from(body))
        .expect("multipart request");
    call(app.router.clone(), request).await
}

#[tokio::test]
async fn formal_contract_writes_require_canonical_civil_dates_before_replay() {
    let app = sqlite_app(Some(ROOT)).await;
    grant(
        &app,
        ROOT,
        &["contract.read", "contract.create", "contract.update"],
        "contract-date-editor",
    )
    .await;
    let (status, unit) = post_as(
        &app,
        "/api/v1/admin/organization-units",
        ROOT,
        json!({"unit_type":"company", "name":"Civil date fixture"}),
        "date-unit",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{unit}");
    let organization = uuid(data(&unit), "unit_id");
    let created = exercise_date_write(
        &app,
        Method::POST,
        "/api/v1/contracts",
        "create-date",
        json!({"organization_unit_id":organization, "title":"First", "effective_on":"2028-02-29"}),
        "effective_on",
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(created["version_no"], 1);
    let id = uuid(&created, "contract_id");
    let uri = format!("/api/v1/contracts/{id}");
    let updated = exercise_date_write(
        &app,
        Method::PATCH,
        &format!("{uri}/draft"),
        "edit-date",
        json!({
            "expected_version": 1, "title": "Second",
            "effective_on": null, "expires_on": "2028-02-29",
        }),
        "expires_on",
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["version_no"], 2);
    let (status, detail) = get_as(&app, &uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(data(&detail)["aggregate_version"], 2);
    assert_eq!(data(&detail)["fields"]["effective_on"], Value::Null);
    assert_eq!(data(&detail)["fields"]["expires_on"], "2028-02-29");
}

async fn exercise_date_write(
    app: &TestApp,
    method: Method,
    target: &str,
    key: &str,
    body: Value,
    leap_field: &str,
    success: StatusCode,
) -> Value {
    let bearer = token(ROOT, app.tenant, None);
    let write = |payload| {
        call(
            app.router.clone(),
            harness::request(
                method.clone(),
                target,
                Some(&bearer),
                Some(payload),
                Some(key),
            ),
        )
    };
    for field in ["effective_on", "expires_on"] {
        for value in [
            "2028-2-29",
            "2028-02-9",
            "2028- 2-29",
            "+2028-02-29",
            "2027-02-29",
            "0000-01-01",
        ] {
            let mut invalid = body.clone();
            invalid[field] = json!(value);
            let (status, error) = write(invalid).await;
            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{method} {field}={value}: {error}"
            );
            assert_eq!(error["code"], "CONTRACT_VALIDATION_FAILED");
        }
    }
    let (status, result) = write(body.clone()).await;
    assert_eq!(status, success, "{result}");
    let mut alias = body.clone();
    alias[leap_field] = json!("2028-2-29");
    let (status, error) = write(alias).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{error}");
    assert_eq!(error["code"], "CONTRACT_VALIDATION_FAILED");
    let mut changed = body.clone();
    changed[leap_field] = json!("2028-03-01");
    let (status, conflict) = write(changed).await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSE");
    let (status, replay) = write(body).await;
    assert_eq!(status, success, "{replay}");
    assert_eq!(data(&result), data(&replay));
    data(&result).clone()
}

#[tokio::test]
async fn managed_upload_replays_exact_revision_and_legacy_reads_enforce_scope() {
    exercise_contract_http(sqlite_app(Some(ROOT)).await, WorkerMode::None).await;
}

#[tokio::test]
#[ignore = "requires a dedicated PostgreSQL database via DATABASE_URL; real infrastructure CI runs it"]
async fn postgres_http_enforces_managed_source_visibility() {
    exercise_contract_http(harness::postgres_app(Some(ROOT)).await, WorkerMode::None).await;
}

#[tokio::test]
#[ignore = "requires the real business-worker, business-cli and agent-adapter binaries via the PLAN0017_TEST environment"]
async fn real_inline_worker_review_apply_and_sign() {
    exercise_contract_http(sqlite_app(Some(ROOT)).await, WorkerMode::InlineSqlite).await;
}

#[tokio::test]
#[ignore = "requires dedicated PostgreSQL, MinIO and four built PLAN0017_TEST binaries; infrastructure CI runs it"]
async fn real_postgres_minio_separate_workers_review_apply_and_sign() {
    exercise_contract_http(
        harness::postgres_minio_app(Some(ROOT)).await,
        WorkerMode::SeparatePostgres,
    )
    .await;
}

#[derive(Clone, Copy)]
enum WorkerMode {
    None,
    InlineSqlite,
    SeparatePostgres,
}

#[allow(clippy::too_many_lines)]
async fn exercise_contract_http(app: TestApp, mode: WorkerMode) {
    create_membership(&app, READER, "create-metadata-reader").await;
    let editor = grant(
        &app,
        ROOT,
        &[
            "contract.read",
            "contract.create",
            "contract.update",
            "contract.review",
            "contract.sign",
            "document.read",
            "document.review",
        ],
        "contract-test-editor",
    )
    .await;
    grant(
        &app,
        READER,
        &[
            "contract.read",
            "audit.read",
            "integrity.scan",
            "integrity.read",
        ],
        "contract-test-metadata-reader",
    )
    .await;
    let (status, unit) = post_as(
        &app,
        "/api/v1/admin/organization-units",
        ROOT,
        json!({"unit_type": "company", "name": "Contract test company"}),
        "organization",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{unit}");
    let organization = uuid(data(&unit), "unit_id");
    let contract = create_contract(&app, organization, "contract-one").await;
    let other_contract = create_contract(&app, organization, "contract-two").await;
    check_upload_limits(&app, contract).await;
    let scans = "/api/v1/admin/integrity/scans";
    let (status, denied) = post_as(
        &app,
        scans,
        READER,
        json!({}),
        "scan-with-no-protected-source",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    for uri in [
        "/api/v1/contracts/invalid-id",
        "/api/v1/contracts?page_size=invalid",
    ] {
        let (status, invalid) = get_as(&app, uri, ROOT).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{invalid}");
        assert_eq!(invalid["code"], "CONTRACT_VALIDATION_FAILED");
        let _ = uuid(&invalid, "request_id");
    }

    let ((status, first), (second_status, second)) = tokio::join!(
        upload(&app, contract, SAMPLE),
        upload(&app, contract, SAMPLE)
    );
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(second_status, StatusCode::CREATED, "{second}");
    assert_eq!(data(&first), data(&second));
    let source = data(&first);
    assert_eq!(source["content_revision"], 1);
    let document = uuid(source, "document_id");
    let revision = uuid(source, "revision_id");
    let (status, mismatch) = upload(&app, contract, "changed bytes").await;
    assert_eq!(status, StatusCode::CONFLICT, "{mismatch}");
    assert_eq!(mismatch["code"], "IDEMPOTENCY_KEY_REUSE");
    let (status, mismatch) = upload(&app, other_contract, SAMPLE).await;
    assert_eq!(status, StatusCode::CONFLICT, "{mismatch}");

    let payload = json!({"document_id": document, "revision_id": revision, "content_revision": 1, "expected_version": 1});
    let (status, wrong_target) = post_as(
        &app,
        &format!("/api/v1/contracts/{other_contract}/document-link"),
        ROOT,
        payload.clone(),
        "wrong-link",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{wrong_target}");
    let (status, linked) = post_as(
        &app,
        &format!("/api/v1/contracts/{contract}/document-link"),
        ROOT,
        payload,
        "link",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{linked}");
    let (status, unknown) = get_as(&app, &format!("/api/v1/contracts/{contract}"), READER).await;
    assert_eq!(status, StatusCode::OK, "{unknown}");
    assert!(data(&unknown).get("linked_source").is_none());
    let latest = format!(
        "/api/v1/contracts/{contract}/documents/{document}/revisions/{revision}/latest-run"
    );
    let other_tenant = token(ROOT, Uuid::now_v7(), None);
    for path in [
        format!("/api/v1/contracts/{contract}"),
        format!("/api/v1/documents/{document}"),
        latest.clone(),
    ] {
        let (status, _) = call(
            app.router.clone(),
            harness::request(Method::GET, &path, Some(&other_tenant), None, None),
        )
        .await;
        assert!(matches!(
            status,
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ));
    }
    let wrong_revision = format!(
        "/api/v1/contracts/{contract}/documents/{document}/revisions/{}/latest-run",
        Uuid::now_v7()
    );
    let (status, unknown) = get_as(&app, &wrong_revision, ROOT).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");
    let (status, no_run) = get_as(&app, &latest, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{no_run}");
    assert_eq!(no_run.get("data"), Some(&Value::Null));

    let preview =
        format!("/api/v1/contracts/{contract}/documents/{document}/revisions/{revision}/preview");
    let bearer = token(ROOT, app.tenant, None);
    let response = app
        .router
        .clone()
        .oneshot(harness::request(
            Method::GET,
            &preview,
            Some(&bearer),
            None,
            None,
        ))
        .await
        .expect("preview");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(response.headers()["X-Content-Type-Options"], "nosniff");
    assert_eq!(
        response
            .into_body()
            .collect()
            .await
            .expect("content")
            .to_bytes(),
        SAMPLE.as_bytes()
    );

    let jobs = format!("/api/v1/documents/{document}/processing-jobs");
    let (status, queued) = post_as(
        &app,
        &jobs,
        ROOT,
        json!({"content_revision": 1}),
        "contract-run",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{queued}");
    assert_eq!(
        data(&queued)["contract_run"],
        json!({"run_no": 1, "review_decision": null, "apply_eligible": false})
    );
    let job = uuid(data(&queued), "job_id");
    let (status, latest_job) = get_as(&app, &latest, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{latest_job}");
    assert_eq!(data(&latest_job), data(&queued));
    let (status, denied) = post_as(
        &app,
        scans,
        READER,
        json!({}),
        "scan-with-hidden-protected-source",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    let (status, invalid) = post_as(
        &app,
        scans,
        ROOT,
        json!({"resource_type":"document", "resource_id":job}),
        "invalid-scan-kind",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
    let (status, run) = post_as(
        &app,
        scans,
        ROOT,
        json!({"resource_type":"processing_job", "resource_id":job}),
        "authorized-exact-job-scan",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{run}");
    let scan = uuid(data(&run), "id");
    let (status, hidden) = get_as(&app, &format!("{scans}/{scan}"), READER).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{hidden}");
    for uri in [
        preview,
        latest,
        format!("/api/v1/documents/{document}"),
        jobs,
        format!("/api/v1/processing-jobs/{job}"),
    ] {
        let (status, response) = get_as(&app, &uri, READER).await;
        assert!(
            matches!(status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN),
            "{uri} exposed {response}"
        );
    }
    let (status, overview) = get_as(&app, "/api/v1/operations/overview", READER).await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let overview = data(&overview);
    assert_eq!(overview["document_total"], 0);
    assert_eq!(overview["processing_by_status"]["queued"], 0);
    assert_eq!(overview["recent_jobs"], json!([]));
    assert!(!overview.to_string().contains(&document.to_string()));
    assert!(!overview.to_string().contains(&job.to_string()));
    for (kind, resource) in [("document", document), ("processing_job", job)] {
        let uri = format!(
            "/api/v1/admin/audit-events?resource_type={kind}&resource_id={resource}&limit=1"
        );
        let (status, visible) = get_as(&app, &uri, ROOT).await;
        assert_eq!(status, StatusCode::OK, "{visible}");
        assert_eq!(
            data(&visible)["items"].as_array().expect("items").len(),
            1,
            "{visible}"
        );
        let audit = uuid(&data(&visible)["items"][0], "id");
        let (status, hidden) = get_as(&app, &uri, READER).await;
        assert_eq!(status, StatusCode::OK, "{hidden}");
        assert_eq!(data(&hidden)["items"], json!([]));
        assert!(data(&hidden)["next_cursor"].is_null());
        let (status, _) =
            get_as(&app, &format!("/api/v1/admin/audit-events/{audit}"), READER).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let verify = "/api/v1/admin/audit/verify-chain";
    let (status, verified) = post_as(&app, verify, ROOT, json!({}), "verify-full-audit").await;
    assert_eq!(status, StatusCode::OK, "{verified}");
    assert_eq!(data(&verified)["valid"], true);
    let (status, denied) = post_as(&app, verify, READER, json!({}), "verify-hidden-chain").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    if matches!(
        mode,
        WorkerMode::InlineSqlite | WorkerMode::SeparatePostgres
    ) {
        create_membership(&app, REVIEWER, "create-fixture-reviewer").await;
        grant(
            &app,
            REVIEWER,
            &[
                "contract.read",
                "contract.review",
                "document.read",
                "document.review",
            ],
            "fixture-reviewer",
        )
        .await;
        create_membership(&app, OTHER_EDITOR, "create-other-editor").await;
        grant(
            &app,
            OTHER_EDITOR,
            &[
                "contract.read",
                "contract.update",
                "contract.sign",
                "document.read",
            ],
            "fixture-other-editor",
        )
        .await;
        verify_legacy_clients(&app, document).await;
        let _workers = match mode {
            WorkerMode::InlineSqlite => vec![TestWorker::start_inline(&app)],
            WorkerMode::SeparatePostgres => vec![
                TestWorker::start_separate("BUSINESS_WORKER", "PLAN0017_TEST_BUSINESS_WORKER_BIN"),
                TestWorker::start_separate("AI_WORKER", "PLAN0017_TEST_AI_WORKER_BIN"),
            ],
            WorkerMode::None => unreachable!("worker branch requires a worker"),
        };
        if matches!(mode, WorkerMode::InlineSqlite) {
            recover_interrupted_upload(&app, contract, document, revision).await;
        }
        approve_and_sign(&app, contract, document, job, &editor).await;
        verify_other_frozen_fixtures(&app, organization, mode).await;
        // Do not let the encoding signature hide a competing amount, or
        // shift the evidence lines of a valid source during Apply.
        for fixture in [
            FrozenFixture {
                filename: "bom-conflict.txt",
                media_type: "text/plain",
                content: "\u{feff}Amount: CNY 900\nTitle: Pilot\nAmount: CNY 90",
                expected: None,
            },
            FrozenFixture {
                filename: "bom-unique.md",
                media_type: "text/markdown",
                content: "\u{feff}# Pilot\n- Amount: CNY 90",
                expected: Some(("Pilot", "90.00", "CNY", 1, 2)),
            },
        ] {
            verify_fixture_apply(&app, organization, &fixture, mode).await;
        }
        // A reviewer accepting a candidate does not turn a positional
        // amount into evidence for Apply. This is not a frozen v1 sample.
        verify_fixture_apply(
            &app,
            organization,
            &FrozenFixture {
                filename: "array-amount.json",
                media_type: "application/json",
                content: r#"{"title":"Fixture","amount":["125.00","USD"]}"#,
                expected: None,
            },
            mode,
        )
        .await;
    } else {
        let (status, cancelled) = post_as(
            &app,
            &format!("/api/v1/processing-jobs/{job}/cancel"),
            ROOT,
            json!({}),
            "close-fixture-job",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{cancelled}");
        assert_eq!(data(&cancelled)["status"], "cancelled");
        let (status, replay) = post_as(
            &app,
            &format!("/api/v1/processing-jobs/{job}/cancel"),
            ROOT,
            json!({}),
            "close-fixture-job-again",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{replay}");
        assert_eq!(data(&replay), data(&cancelled));
        assert_job_audit(&app, job, "processing_cancel_requested", "user").await;
        assert_job_audit(&app, job, "processing_cancelled", "user").await;
    }
}

async fn assert_job_audit(app: &TestApp, job: Uuid, action: &str, actor: &str) {
    let uri = format!(
        "/api/v1/admin/audit-events?resource_type=processing_job&resource_id={job}&action=document_processing.{action}&actor={actor}&limit=2"
    );
    let (status, page) = get_as(app, &uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let entries = data(&page)["items"].as_array().expect("audit items");
    assert_eq!(entries.len(), 1, "{action} by {actor}: {page}");
    assert_eq!(uuid(&entries[0], "resource_id"), job);
    assert_eq!(
        entries[0]["action"],
        format!("document_processing.{action}")
    );
    let (status, hidden) = get_as(app, &uri, READER).await;
    assert_eq!(status, StatusCode::OK, "{hidden}");
    assert_eq!(data(&hidden)["items"], json!([]));
}

async fn check_upload_limits(app: &TestApp, contract: Uuid) {
    let api = format!("/api/v1/contracts/{contract}/documents/upload");
    let bearer = format!("Bearer {}", token(ROOT, app.tenant, None));
    let prefix = bytes::Bytes::from_static(b"--limit-check\r\nContent-Disposition: form-data; name=\"file\"; filename=\"large.txt\"\r\nContent-Type: text/plain\r\n\r\n");
    let large_chunk = bytes::Bytes::from(vec![b'a'; 1024 * 1024]);
    let stream = futures_util::stream::iter([Ok::<_, std::io::Error>(prefix), Ok(large_chunk)]);
    let streamed = Request::post(&api)
        .body(Body::from_stream(stream))
        .expect("stream request");
    let declared = Request::post(&api)
        .header(header::CONTENT_LENGTH, "1048577")
        .body(Body::empty())
        .expect("known oversized request");
    for mut request in [streamed, declared] {
        let headers = request.headers_mut();
        headers.insert(header::AUTHORIZATION, bearer.parse().expect("auth header"));
        headers.insert(
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=limit-check"
                .parse()
                .expect("content header"),
        );
        headers.insert(
            "Idempotency-Key",
            "oversized-upload".parse().expect("fixture key"),
        );
        let (status, rejected) = call(app.router.clone(), request).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{rejected}");
        assert_eq!(rejected["code"], "CONTRACT_VALIDATION_FAILED");
        let _ = uuid(&rejected, "request_id");
    }
}

async fn verify_legacy_clients(app: &TestApp, document: Uuid) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("fixture HTTP listener");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("fixture HTTP address")
    );
    let router = app.router.clone();
    let api_server = tokio::spawn(async move { axum::serve(listener, router).await });
    let cli =
        std::env::var_os("PLAN0017_TEST_BUSINESS_CLI_BIN").expect("path to real business-cli");
    let document_id = document.to_string();
    for (actor, permitted) in [(ROOT, true), (READER, false)] {
        let bearer = token(actor, app.tenant, None);
        let result = tokio::process::Command::new(&cli)
            .args(["--json", "documents", "get", &document_id])
            .env("BUSINESS_API_URL", &base_url)
            .env("BUSINESS_API_TOKEN", &bearer)
            .kill_on_drop(true)
            .output()
            .await
            .expect("run real CLI");
        assert_eq!(result.status.success(), permitted);
        if permitted {
            let response: Value = serde_json::from_slice(&result.stdout).expect("CLI document DTO");
            assert_eq!(uuid(&response, "id"), document);
        } else {
            assert!(!String::from_utf8_lossy(&result.stdout).contains(&document_id));
        }
        verify_mcp_document(&base_url, &bearer, document, permitted).await;
    }
    api_server.abort();
}

async fn verify_mcp_document(api: &str, bearer: &str, document: Uuid, permitted: bool) {
    const TEST_TOKEN: &str = "fixture-only-adapter-token";
    let binary =
        std::env::var_os("PLAN0017_TEST_AGENT_ADAPTER_BIN").expect("path to real agent-adapter");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("MCP fixture port");
    let port = listener.local_addr().expect("MCP fixture address").port();
    drop(listener);
    let _adapter = TestWorker(
        std::process::Command::new(binary)
            .env("AGENT_ADAPTER__ENV", "development")
            .env("AGENT_ADAPTER__SERVER__HOST", "127.0.0.1")
            .env("AGENT_ADAPTER__SERVER__PORT", port.to_string())
            .env("AGENT_ADAPTER__BUSINESS_API__BASE_URL", api)
            .env("AGENT_ADAPTER__BUSINESS_API__BEARER_TOKEN", bearer)
            .env("AGENT_ADAPTER__AUTH__BEARER_TOKEN", TEST_TOKEN)
            .spawn()
            .expect("launch actual MCP adapter"),
    );
    let url = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::new();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if client
                .get(format!("{url}/health/live"))
                .send()
                .await
                .is_ok_and(|result| result.status().is_success())
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("MCP server ready");
    let result: Value = client.post(format!("{url}/mcp")).bearer_auth(TEST_TOKEN)
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"document.get","arguments":{"id":document}}}))
        .send().await.expect("real MCP request").json().await.expect("MCP response");
    if permitted {
        assert!(result["error"].is_null(), "{result}");
        assert_eq!(uuid(&result["result"]["structuredContent"], "id"), document);
    } else {
        assert_eq!(result["error"]["code"], -32003, "{result}");
        assert!(!result.to_string().contains(&document.to_string()));
    }
}

async fn recover_interrupted_upload(
    app: &TestApp,
    contract: Uuid,
    kept_document: Uuid,
    kept_revision: Uuid,
) {
    use document::application::{CreateDocumentCommand, CreateDocumentMetadata};
    use document::domain::{ContentRevision, DocumentContentReference};
    use object_storage::{LocalStorageClient, ObjectKey, ObjectStorageClient};
    use sha2::{Digest, Sha256};
    use std::sync::Arc;

    let (url, directory) = app.sqlite_worker_paths();
    let pool = document_sqlite::connect(&url, 1)
        .await
        .expect("fixture pool");
    let create = CreateDocumentMetadata::new(Arc::new(
        document_sqlite::SqliteCreateDocumentUnitOfWork::new(pool.clone()),
    ));
    let storage = LocalStorageClient::new(directory)
        .await
        .expect("fixture storage");
    let document = Uuid::now_v7();
    let revision = Uuid::now_v7();
    let body = bytes::Bytes::from_static(b"Title: Interrupted upload\n");
    let command = CreateDocumentCommand {
        tenant_id: app.tenant,
        user_id: harness::derived_user_id(ROOT),
        original_filename: "interrupted.txt".to_owned(),
        content_type: "text/plain".to_owned(),
        object_key: "source".to_owned(),
        size_bytes: i64::try_from(body.len()).ok(),
        sha256: Some(hex::encode(Sha256::digest(&body))),
        revision_id: Some(revision),
        idempotency_key: "interrupted-upload".to_owned(),
    };
    let key = |document, revision| {
        let reference = DocumentContentReference::new_revision(
            app.tenant,
            document,
            revision,
            ContentRevision::new(1).expect("valid revision"),
        )
        .expect("canonical object reference");
        ObjectKey::new(reference.as_storage_key()).expect("stored object key")
    };
    let interrupted = key(document, revision);
    let committed = key(kept_document, kept_revision);
    create
        .reserve_managed(document, contract, command.clone())
        .await
        .expect("durable upload reservation");
    storage
        .put_object(&interrupted, body, "text/plain")
        .await
        .expect("write object before interruption");
    assert!(storage
        .exists(&interrupted)
        .await
        .expect("staged object exists"));
    sqlx::query("UPDATE document_managed_upload_reservations SET expires_at = unixepoch() - 1, cleanup_after = unixepoch() - 1 WHERE tenant_id=?1 AND document_id=?2")
        .bind(app.tenant.to_string()).bind(document.to_string()).execute(&pool).await.expect("expire the abandoned test reservation");
    assert!(create
        .execute_managed(document, contract, command)
        .await
        .is_err());
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while storage
            .exists(&interrupted)
            .await
            .expect("worker cleanup object check")
        {
            tokio::time::sleep(std::time::Duration::from_millis(125)).await;
        }
    })
    .await
    .expect("business worker reclaims the abandoned object");
    assert_eq!(
        storage
            .get_object(&committed)
            .await
            .expect("committed source remains readable"),
        SAMPLE.as_bytes()
    );
}

struct TestWorker(std::process::Child);

impl TestWorker {
    fn start_inline(app: &TestApp) -> Self {
        let program =
            std::env::var_os("PLAN0017_TEST_BUSINESS_WORKER_BIN").expect("path to built worker");
        let (database, storage) = app.sqlite_worker_paths();
        let child = std::process::Command::new(program)
            .env("BUSINESS_WORKER__ENV", "development")
            .env("BUSINESS_WORKER__DATABASE__BACKEND", "sqlite")
            .env("BUSINESS_WORKER__DATABASE__URL", database)
            .env("BUSINESS_WORKER__STORAGE__BACKEND", "local")
            .env("BUSINESS_WORKER__STORAGE__BASE_DIR", storage)
            .env("BUSINESS_WORKER__CONCURRENCY", "1")
            .env("BUSINESS_WORKER__AI_MODE", "inline")
            .spawn()
            .expect("launch real business worker");
        Self(child)
    }

    fn start_separate(prefix: &str, binary_env: &str) -> Self {
        let program = std::env::var_os(binary_env).expect("path to built worker");
        let database = std::env::var_os("DATABASE_URL").expect("dedicated PostgreSQL database");
        let mut command = std::process::Command::new(program);
        for (key, value) in [
            ("ENV", "development".to_owned()),
            ("DATABASE__BACKEND", "postgres".to_owned()),
            ("STORAGE__BACKEND", "s3".to_owned()),
            (
                "STORAGE__ENDPOINT",
                harness::minio_setting("MINIO_ENDPOINT", "http://127.0.0.1:9000"),
            ),
            (
                "STORAGE__BUCKET",
                harness::minio_setting("MINIO_BUCKET", "contract-test-bucket"),
            ),
            (
                "STORAGE__ACCESS_KEY",
                harness::minio_setting("MINIO_ACCESS_KEY", "minioadmin"),
            ),
            (
                "STORAGE__SECRET_KEY",
                harness::minio_setting("MINIO_SECRET_KEY", "minioadmin"),
            ),
            ("CONCURRENCY", "2".to_owned()),
        ] {
            command.env(format!("{prefix}__{key}"), value);
        }
        command.env(format!("{prefix}__DATABASE__URL"), database);
        if prefix == "BUSINESS_WORKER" {
            command.env("BUSINESS_WORKER__AI_MODE", "separate");
        } else {
            command.env("AI_WORKER__AI_PROVIDER__MODE", "deterministic");
        }
        Self(command.spawn().expect("launch real separate worker"))
    }
}

impl Drop for TestWorker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn accept_candidate(app: &TestApp, job: Uuid) -> (Uuid, i64) {
    let job_uri = format!("/api/v1/processing-jobs/{job}");
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let (status, body) = get_as(app, &job_uri, ROOT).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let job = data(&body);
            assert_ne!(job["status"], "failed", "{body}");
            if job["status"] == "waiting_for_review" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(125)).await;
        }
    })
    .await
    .expect("worker prepares a verified candidate");
    let (status, candidate) = get_as(app, &format!("{job_uri}/candidate"), ROOT).await;
    assert_eq!(status, StatusCode::OK, "{candidate}");
    let candidate = data(&candidate);
    let candidate_id = uuid(candidate, "candidate_id");
    let version = candidate["version"].as_i64().expect("candidate version");
    let (status, review) = post_as(
        app,
        &format!("{job_uri}/review"),
        REVIEWER,
        json!({"candidate_version":version,"decision":"accepted"}),
        &format!("accept-{job}"),
    )
    .await;
    assert!(status.is_success(), "{review}");
    let (status, reviewed_job) = get_as(app, &job_uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{reviewed_job}");
    let run = &data(&reviewed_job)["contract_run"];
    assert_eq!(run["review_decision"], "accepted");
    assert_eq!(run["apply_eligible"], true);
    (candidate_id, version)
}

#[allow(clippy::too_many_lines)]
async fn approve_and_sign(
    app: &TestApp,
    contract: Uuid,
    document: Uuid,
    job: Uuid,
    editor: &Value,
) {
    let (candidate_id, version) = accept_candidate(app, job).await;
    assert_job_audit(app, job, "candidate_waiting_for_review", "worker").await;
    assert_job_audit(app, job, "review_finalized", "user").await;
    let contract_uri = format!("/api/v1/contracts/{contract}");
    let (status, draft) = get_as(app, &contract_uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{draft}");
    assert_eq!(data(&draft)["fields"]["title"], "Draft title");
    let applications = format!("{contract_uri}/candidate-applications");
    let preparation = json!({"job_id":job,"candidate_id":candidate_id,"candidate_version":version,"selected_fields":["title","amount"],"expected_version":2});
    let (status, prepared) = post_as(app, &applications, ROOT, preparation, "prepare-apply").await;
    assert_eq!(status, StatusCode::CREATED, "{prepared}");
    let preparation_id = uuid(data(&prepared), "preparation_id");
    let preview_uri = format!("{applications}/{preparation_id}");
    let (status, _) = get_as(app, &preview_uri, OTHER_EDITOR).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, preview) = get_as(app, &preview_uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let preview = data(&preview);
    assert_eq!(
        preview["impact"]["changes"]
            .as_array()
            .expect("evidenced changes")
            .len(),
        2
    );
    let confirm_uri = format!("{preview_uri}/confirm");
    let confirmation = confirmation_for(preview);
    let (status, denied) = post_as(
        app,
        &confirm_uri,
        OTHER_EDITOR,
        confirmation.clone(),
        "cross-principal-apply",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{denied}");
    let mut forged = confirmation.clone();
    forged["preview_digest"] = json!("0".repeat(64));
    let (status, denied) = post_as(app, &confirm_uri, ROOT, forged, "forged-apply").await;
    assert_eq!(status, StatusCode::CONFLICT, "{denied}");
    assert_eq!(denied["code"], "CONFIRMATION_MISMATCH");
    let binding = uuid(editor, "binding_id");
    let uri = format!("/api/v1/admin/role-bindings/{binding}/revoke");
    let (status, revoked) = post_as(
        app,
        &uri,
        ROOT,
        json!({"expected_version":editor["version"]}),
        "revoke-editor",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{revoked}");
    let (status, denied) = post_as(
        app,
        &confirm_uri,
        ROOT,
        confirmation.clone(),
        "revoked-editor-apply",
    )
    .await;
    assert!(
        matches!(status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN),
        "{denied}"
    );
    bind(
        app,
        harness::derived_user_id(ROOT),
        uuid(editor, "role_id"),
        "restore-editor",
    )
    .await;
    let (status, queued) = post_as(
        app,
        &format!("/api/v1/documents/{document}/processing-jobs"),
        ROOT,
        json!({"content_revision":1}),
        "run-replacement",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{queued}");
    let next_job = uuid(data(&queued), "job_id");
    let (status, denied) = post_as(app, &confirm_uri, ROOT, confirmation, "old-run-apply").await;
    assert_eq!(status, StatusCode::CONFLICT, "{denied}");
    assert_eq!(denied["code"], "CANDIDATE_STALE");

    let (new_candidate, new_version) = accept_candidate(app, next_job).await;
    let (status, preparation) = post_as(app, &applications, ROOT, json!({"job_id":next_job,"candidate_id":new_candidate,"candidate_version":new_version,"selected_fields":["title","amount"],"expected_version":2}), "prepare-new-apply").await;
    assert_eq!(status, StatusCode::CREATED, "{preparation}");
    let preparation_id = uuid(data(&preparation), "preparation_id");
    let preview_uri = format!("{applications}/{preparation_id}");
    let (status, preview) = get_as(app, &preview_uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let confirmation = confirmation_for(data(&preview));
    let confirm_uri = format!("{preview_uri}/confirm");
    let (status, applied) = post_as(
        app,
        &confirm_uri,
        ROOT,
        confirmation.clone(),
        "confirm-apply",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{applied}");
    assert_eq!(data(&applied)["aggregate_version"], 3);
    assert_eq!(data(&applied)["version_no"], 2);
    let (status, detail) = get_as(app, &contract_uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(
        uuid(&data(&detail)["candidate"], "candidate_id"),
        new_candidate
    );
    let (status, repeated) = post_as(app, &confirm_uri, ROOT, confirmation, "confirm-apply").await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(data(&applied), data(&repeated));
    let (status, locked) = get_as(app, &preview_uri, ROOT).await;
    assert_eq!(status, StatusCode::CONFLICT, "{locked}");
    assert_eq!(locked["code"], "CONFIRMATION_CONSUMED");

    let (status, prepared) = post_as(
        app,
        &format!("{contract_uri}/signatures"),
        ROOT,
        json!({"version_no":2,"expected_version":3}),
        "prepare-sign",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{prepared}");
    let prep = uuid(data(&prepared), "preparation_id");
    let sign_uri = format!("{contract_uri}/signatures/{prep}");
    let (status, preview) = get_as(app, &sign_uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let (status, signed) = post_as(
        app,
        &format!("{sign_uri}/confirm"),
        ROOT,
        confirmation_for(data(&preview)),
        "confirm-sign",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{signed}");
    let bearer = token(ROOT, app.tenant, None);
    let (status, immutability) = call(
        app.router.clone(),
        harness::request(
            Method::PATCH,
            &format!("{contract_uri}/draft"),
            Some(&bearer),
            Some(json!({"expected_version":4,"title":"changed after signature"})),
            Some("must-not-edit"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{immutability}");
    assert_eq!(immutability["code"], "SIGNED_VERSION_IMMUTABLE");
    let (status, signed) = get_as(app, &contract_uri, READER).await;
    assert_eq!(status, StatusCode::OK, "{signed}");
    let signed = data(&signed);
    assert_eq!(signed["status"], "signed");
    assert_eq!(signed["fields"]["title"], "Facility Inspection Agreement");
    assert!(signed.get("source").is_none());
    assert!(signed.get("candidate").is_none());
}

fn confirmation_for(preview: &Value) -> Value {
    json!({"expected_version":preview["expected_version"],"preview_digest":preview["preview_digest"],"confirmation_nonce":preview["confirmation_nonce"]})
}

struct FrozenFixture {
    filename: &'static str,
    media_type: &'static str,
    content: &'static str,
    expected: Option<(&'static str, &'static str, &'static str, u32, u32)>,
}

async fn verify_other_frozen_fixtures(app: &TestApp, organization: Uuid, mode: WorkerMode) {
    for fixture in [
        FrozenFixture {
            filename: "markdown-valid.md",
            media_type: "text/markdown",
            content: include_str!(
                "../../../docs/plans/current/contract-v1-fixtures/markdown-valid.md"
            ),
            expected: Some(("Equipment Lease Agreement", "2400.00", "USD", 1, 2)),
        },
        FrozenFixture {
            filename: "json-valid.json",
            media_type: "application/json",
            content: include_str!(
                "../../../docs/plans/current/contract-v1-fixtures/json-valid.json"
            ),
            expected: Some(("Maintenance Services Agreement", "700.25", "EUR", 2, 3)),
        },
        FrozenFixture {
            filename: "txt-missing.txt",
            media_type: "text/plain",
            content: include_str!(
                "../../../docs/plans/current/contract-v1-fixtures/txt-missing.txt"
            ),
            expected: None,
        },
        FrozenFixture {
            filename: "markdown-conflicting.md",
            media_type: "text/markdown",
            content: include_str!(
                "../../../docs/plans/current/contract-v1-fixtures/markdown-conflicting.md"
            ),
            expected: None,
        },
        FrozenFixture {
            filename: "json-missing.json",
            media_type: "application/json",
            content: include_str!(
                "../../../docs/plans/current/contract-v1-fixtures/json-missing.json"
            ),
            expected: None,
        },
    ] {
        verify_fixture_apply(app, organization, &fixture, mode).await;
    }
}

async fn verify_fixture_apply(
    app: &TestApp,
    organization: Uuid,
    fixture: &FrozenFixture,
    mode: WorkerMode,
) {
    let label = fixture.filename;
    let contract = create_contract(app, organization, &format!("create-{label}")).await;
    let content = fixture.content.replace("\r\n", "\n");
    let (status, uploaded) = upload_fixture(
        app,
        contract,
        label,
        fixture.media_type,
        &content,
        &format!("upload-{label}"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{label}: {uploaded}");
    let source = data(&uploaded);
    let document = uuid(source, "document_id");
    let revision = uuid(source, "revision_id");
    let uri = format!("/api/v1/contracts/{contract}");
    let (status, linked) = post_as(app, &format!("{uri}/document-link"), ROOT, json!({"document_id":document,"revision_id":revision,"content_revision":1,"expected_version":1}), &format!("link-{label}")).await;
    assert_eq!(status, StatusCode::OK, "{label}: {linked}");
    let (status, queued) = post_as(
        app,
        &format!("/api/v1/documents/{document}/processing-jobs"),
        ROOT,
        json!({"content_revision":1}),
        &format!("job-{label}"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{label}: {queued}");
    let job = uuid(data(&queued), "job_id");
    let (candidate, version) = accept_candidate(app, job).await;
    let applications = format!("{uri}/candidate-applications");
    let (status, prepared) = post_as(app, &applications, ROOT, json!({"job_id":job,"candidate_id":candidate,"candidate_version":version,"selected_fields":["title","amount"],"expected_version":2}), &format!("prepare-{label}")).await;
    let Some((title, amount, currency, title_line, amount_line)) = fixture.expected else {
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label}: {prepared}"
        );
        assert_eq!(prepared["code"], "EVIDENCE_MISSING", "{label}: {prepared}");
        let (status, contract) = get_as(app, &uri, ROOT).await;
        assert_eq!(status, StatusCode::OK, "{contract}");
        assert_eq!(data(&contract)["version_no"], 1);
        assert_eq!(data(&contract)["fields"]["title"], "Draft title");
        if label == "txt-missing.txt" {
            reject_superseded_document_source(
                app,
                &applications,
                document,
                job,
                candidate,
                version,
                &content,
                mode,
            )
            .await;
        }
        return;
    };
    assert_eq!(status, StatusCode::CREATED, "{label}: {prepared}");
    let preparation = uuid(data(&prepared), "preparation_id");
    let preview_uri = format!("{applications}/{preparation}");
    let (status, preview) = get_as(app, &preview_uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{label}: {preview}");
    let preview = data(&preview);
    let changes = preview["impact"]["changes"]
        .as_array()
        .expect("evidenced changes");
    for (field, line) in [("title", title_line), ("amount", amount_line)] {
        let change = changes
            .iter()
            .find(|change| change["field"] == field)
            .expect("selected field");
        assert_eq!(change["evidence"]["revision_id"], json!(revision));
        assert_eq!(change["evidence"]["line_start"], line);
        assert_eq!(change["evidence"]["line_end"], line);
    }
    let confirmation = confirmation_for(preview);
    let key = format!("confirm-{label}");
    let confirm_uri = format!("{preview_uri}/confirm");
    let (status, applied) = post_as(app, &confirm_uri, ROOT, confirmation.clone(), &key).await;
    assert_eq!(status, StatusCode::OK, "{label}: {applied}");
    let (status, replay) = post_as(app, &confirm_uri, ROOT, confirmation, &key).await;
    assert_eq!(status, StatusCode::OK, "{label}: {replay}");
    assert_eq!(data(&applied), data(&replay));
    let (status, detail) = get_as(app, &uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{label}: {detail}");
    let detail = data(&detail);
    assert_eq!(detail["version_no"], 2);
    assert_eq!(detail["fields"]["title"], title);
    assert_eq!(
        detail["fields"]["amount"],
        json!({"value":amount,"currency":currency})
    );
    assert_eq!(
        uuid(&detail["candidate"], "reviewer_id"),
        harness::derived_user_id(REVIEWER)
    );
}

#[allow(clippy::too_many_arguments)]
async fn reject_superseded_document_source(
    app: &TestApp,
    applications: &str,
    document_id: Uuid,
    job: Uuid,
    candidate: Uuid,
    version: i64,
    content: &str,
    mode: WorkerMode,
) {
    use object_storage::ObjectKey;
    use sha2::{Digest, Sha256};

    let (status, prepared) = post_as(app, applications, ROOT, json!({"job_id":job,"candidate_id":candidate,"candidate_version":version,"selected_fields":["title"],"expected_version":2}), "prepare-before-doc-replacement").await;
    assert_eq!(status, StatusCode::CREATED, "{prepared}");
    let id = uuid(data(&prepared), "preparation_id");
    let preview_uri = format!("{applications}/{id}");
    let (status, preview) = get_as(app, &preview_uri, ROOT).await;
    assert_eq!(status, StatusCode::OK, "{preview}");

    let (owner, storage) = test_document_owner(app, mode).await;
    let mut document = owner
        .load(app.tenant, document_id)
        .await
        .expect("Document owner read")
        .expect("existing managed source");
    let expected = document.aggregate_version();
    let replacement = document
        .replace_content_revision_with_sha256(
            "source".to_owned(),
            Some("fixture replacement".to_owned()),
            Some(hex::encode(Sha256::digest(content))),
        )
        .expect("new immutable revision");
    let key = ObjectKey::new(replacement.source_object_ref()).expect("new revision key");
    storage
        .put_object(
            &key,
            bytes::Bytes::copy_from_slice(content.as_bytes()),
            "text/plain",
        )
        .await
        .expect("write replacement bytes");
    owner
        .save(&document, Some(&replacement), expected)
        .await
        .expect("advance Document owner revision");
    let (status, rejected) = post_as(
        app,
        &format!("{preview_uri}/confirm"),
        ROOT,
        confirmation_for(data(&preview)),
        "reject-old-doc-revision",
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{rejected}");
    assert_eq!(rejected["code"], "CONTENT_REVISION_MISMATCH");
}

async fn test_document_owner(
    app: &TestApp,
    mode: WorkerMode,
) -> (
    Box<dyn document::domain::DocumentRepository>,
    Box<dyn object_storage::ObjectStorageClient>,
) {
    match mode {
        WorkerMode::InlineSqlite => {
            let (url, path) = app.sqlite_worker_paths();
            let pool = document_sqlite::connect(&url, 1)
                .await
                .expect("Document owner pool");
            (
                Box::new(document_sqlite::SqliteCreateDocumentUnitOfWork::new(pool)),
                Box::new(
                    object_storage::LocalStorageClient::new(path)
                        .await
                        .expect("fixture storage"),
                ),
            )
        }
        WorkerMode::SeparatePostgres => {
            let url = std::env::var("DATABASE_URL").expect("dedicated PostgreSQL database");
            let pool = sqlx::PgPool::connect(&url)
                .await
                .expect("Document owner pool");
            (
                Box::new(document_postgres::PostgresCreateDocumentUnitOfWork::new(
                    pool,
                )),
                Box::new(object_storage::S3Client::new(
                    &harness::minio_setting("MINIO_ENDPOINT", "http://127.0.0.1:9000"),
                    &harness::minio_setting("MINIO_ACCESS_KEY", "minioadmin"),
                    &harness::minio_setting("MINIO_SECRET_KEY", "minioadmin"),
                    &harness::minio_setting("MINIO_BUCKET", "contract-test-bucket"),
                    "us-east-1",
                )),
            )
        }
        WorkerMode::None => unreachable!("requires a processing worker"),
    }
}

async fn loopback_api(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("isolated API listener");
    let address = listener.local_addr().expect("listen address");
    // The test runtime owns and stops the listener task, including on assertion failure.
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve API");
    });
    format!("http://{address}")
}

#[tokio::test]
#[ignore = "requires a dedicated PostgreSQL database via DATABASE_URL; real infrastructure CI runs it"]
async fn postgres_http_replays_request_across_independent_service_instances() {
    let app = harness::postgres_app(Some(ROOT)).await;
    let (contract, document, revision) = managed_job_source(&app).await;
    let request_uri = format!("/api/v1/documents/{document}/processing-jobs");
    let peer = harness::postgres_peer(&app).await;
    let a = loopback_api(app.router.clone()).await;
    let b = loopback_api(peer).await;
    assert_ne!(a, b);
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .expect("loopback HTTP client");
    let bearer = token(ROOT, app.tenant, None);
    let post = |base: &str, path: &str, key: &str, body: Value| {
        http_fixture_call(
            client
                .post(format!("{base}{path}"))
                .bearer_auth(&bearer)
                .header("Idempotency-Key", key)
                .header("X-Request-Id", Uuid::now_v7().to_string())
                .json(&body),
        )
    };
    let get = |base: &str, path: &str| {
        http_fixture_call(client.get(format!("{base}{path}")).bearer_auth(&bearer))
    };
    let initial = json!({"content_revision": 1});
    let ((status_a, job_a), (status_b, job_b)) = tokio::join!(
        post(&a, &request_uri, "original", initial.clone()),
        post(&b, &request_uri, "original", initial.clone())
    );
    assert!(
        (status_a, status_b) == (StatusCode::CREATED, StatusCode::OK)
            || (status_a, status_b) == (StatusCode::OK, StatusCode::CREATED),
        "unexpected create/replay HTTP results: {status_a} {status_b}",
    );
    assert_eq!(data(&job_a), data(&job_b));
    assert_eq!(data(&job_a)["contract_run"]["run_no"], 1);
    assert_eq!(data(&job_a)["status"], "queued");
    assert_eq!(uuid(data(&job_a), "revision_id"), revision);
    let original = uuid(data(&job_a), "job_id");

    let (status, mismatch) =
        post(&b, &request_uri, "original", json!({"content_revision": 2})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{mismatch}");
    let (status, jobs) = get(&a, &request_uri).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(data(&jobs), &json!([data(&job_a)]));

    let (status, cancelled) = post(
        &b,
        &format!("/api/v1/processing-jobs/{original}/cancel"),
        "cancel-original",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(data(&cancelled)["status"], "cancelled");
    let (status, next) = post(&a, &request_uri, "explicit-rerun", initial.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{next}");
    assert_eq!(data(&next)["contract_run"]["run_no"], 2);
    assert_eq!(data(&next)["status"], "queued");
    assert_ne!(uuid(data(&next), "job_id"), original);
    let (status, replay) = post(&b, &request_uri, "original", initial).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(data(&replay), data(&cancelled));
    let (status, latest) = get(
        &b,
        &format!(
            "/api/v1/contracts/{contract}/documents/{document}/revisions/{revision}/latest-run"
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{latest}");
    assert_eq!(data(&latest), data(&next));
    let (status, jobs) = get(&a, &request_uri).await;
    assert_eq!(status, StatusCode::OK);
    let jobs = data(&jobs).as_array().expect("public list of two runs");
    assert_eq!(jobs.len(), 2);
    assert!(jobs.contains(data(&next)));
    assert!(jobs.contains(data(&cancelled)));
}

async fn http_fixture_call(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let response = request.send().await.expect("fixture HTTP transport");
    let status = response.status();
    (status, response.json().await.expect("fixture HTTP JSON"))
}

async fn managed_job_source(app: &TestApp) -> (Uuid, Uuid, Uuid) {
    grant(
        app,
        ROOT,
        &[
            "contract.read",
            "contract.create",
            "contract.update",
            "document.read",
            "document.review",
        ],
        "contract-http-replay-editor",
    )
    .await;
    let (status, unit) = post_as(
        app,
        "/api/v1/admin/organization-units",
        ROOT,
        json!({"unit_type": "company", "name": "Processing replay fixture"}),
        "contract-http-replay-org",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{unit}");
    let contract = create_contract(app, uuid(data(&unit), "unit_id"), "contract-http-replay").await;
    let (status, source) = upload(app, contract, SAMPLE).await;
    assert_eq!(status, StatusCode::CREATED, "{source}");
    let document = uuid(data(&source), "document_id");
    let revision = uuid(data(&source), "revision_id");
    let (status, linked) = post_as(
        app,
        &format!("/api/v1/contracts/{contract}/document-link"),
        ROOT,
        json!({"document_id": document, "revision_id": revision, "content_revision": 1, "expected_version": 1}),
        "contract-http-replay-link",
    ).await;
    assert_eq!(status, StatusCode::OK, "{linked}");
    (contract, document, revision)
}
