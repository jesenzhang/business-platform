//! Independent API processes; the test harness supplies the shared identity and object stores.
use super::{
    data, harness, http_fixture_call, json, managed_job_source, token, uuid, StatusCode, TestApp,
    TestWorker, Uuid, ROOT,
};
use std::{process::Command, time::Duration};

async fn launch(app: &TestApp, client: &reqwest::Client) -> (TestWorker, String) {
    let socket = std::net::TcpListener::bind("127.0.0.1:0").expect("local API port");
    let addr = socket.local_addr().expect("listen address");
    drop(socket);
    let url = format!("http://{addr}");
    let (jwks, storage) = app.postgres_test_endpoints();
    let executable = std::env::var_os("PLAN0017_TEST_BUSINESS_API_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_business-api").into());
    let mut command = Command::new(executable);
    command.env_clear().current_dir(storage);
    for name in [
        "SYSTEMROOT",
        "WINDIR",
        "TEMP",
        "TMP",
        "LD_LIBRARY_PATH",
        "PATH",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut child = TestWorker(
        command
            .env("BUSINESS_API__ENV", "development")
            .env("BUSINESS_API__DATABASE__BACKEND", "postgres")
            .env(
                "BUSINESS_API__DATABASE__URL",
                std::env::var_os("DATABASE_URL").expect("dedicated Postgres"),
            )
            .env("BUSINESS_API__SERVER__HOST", "127.0.0.1")
            .env("BUSINESS_API__SERVER__PORT", addr.port().to_string())
            .env("BUSINESS_API__STORAGE__BACKEND", "local")
            .env("BUSINESS_API__STORAGE__LOCAL_PATH", storage)
            .env("BUSINESS_API__AUTH__ISSUER_URL", harness::ISSUER)
            .env("BUSINESS_API__AUTH__AUDIENCE", harness::AUDIENCE)
            .env("BUSINESS_API__AUTH__JWKS_URL", jwks)
            .env("BUSINESS_API__OBSERVABILITY__LOG_LEVEL", "error")
            .spawn()
            .expect("start business-api"),
    );
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                child.0.try_wait().expect("child state").is_none(),
                "business-api exited"
            );
            if client
                .get(format!("{url}/health/live"))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    })
    .await
    .expect("business-api health");
    eprintln!("business-api ready pid={} endpoint={url}", child.0.id());
    (child, url)
}

fn stop(mut api: TestWorker) {
    api.0.kill().expect("terminate only this test child");
    assert!(!api.0.wait().expect("reap test child").success());
}

#[tokio::test]
#[ignore = "requires a dedicated migrated PostgreSQL via DATABASE_URL; starts local business-api processes"]
async fn postgres_http_replays_after_both_api_processes_exit() {
    let app = harness::postgres_app(Some(ROOT)).await;
    let (_, document, revision) = managed_job_source(&app).await;
    let path = format!("/api/v1/documents/{document}/processing-jobs");
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .expect("HTTP client");
    let bearer = token(ROOT, app.tenant, None);
    let post = |url: &str, key: &str, content_revision: u32| {
        http_fixture_call(
            client
                .post(format!("{url}{path}"))
                .bearer_auth(&bearer)
                .header("Idempotency-Key", key)
                .header("X-Request-Id", Uuid::now_v7().to_string())
                .json(&json!({"content_revision": content_revision})),
        )
    };
    let (first, a) = launch(&app, &client).await;
    let (second, b) = launch(&app, &client).await;
    assert_ne!(first.0.id(), second.0.id());
    assert_ne!(a, b);
    let ((first_status, original), (second_status, same)) =
        tokio::join!(post(&a, "first", 1), post(&b, "first", 1));
    assert!(
        matches!(
            (first_status, second_status),
            (StatusCode::CREATED, StatusCode::OK) | (StatusCode::OK, StatusCode::CREATED)
        ),
        "initial statuses: {first_status}, {second_status}"
    );
    assert_eq!(data(&original), data(&same));
    let id = uuid(data(&original), "job_id");
    assert_eq!(uuid(data(&original), "revision_id"), revision);
    assert_eq!(data(&original)["contract_run"]["run_no"], 1);
    assert_eq!(data(&original)["status"], "queued");
    eprintln!("original={id}");
    stop(first);
    stop(second);

    let (third, c) = launch(&app, &client).await;
    let (status, replay) = post(&c, "first", 1).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(data(&replay), data(&original));
    assert_eq!(post(&c, "first", 2).await.0, StatusCode::CONFLICT);
    let (status, cancelled) = http_fixture_call(
        client
            .post(format!("{c}/api/v1/processing-jobs/{id}/cancel"))
            .bearer_auth(&bearer)
            .header("Idempotency-Key", "stop-first")
            .header("X-Request-Id", Uuid::now_v7().to_string())
            .json(&json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(uuid(data(&cancelled), "job_id"), id);
    assert_eq!(data(&cancelled)["status"], "cancelled");
    stop(third);

    let (fourth, d) = launch(&app, &client).await;
    let (status, prior) =
        http_fixture_call(client.get(format!("{d}{path}")).bearer_auth(&bearer)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(data(&prior), &json!([data(&cancelled)]));
    let (status, next) = post(&d, "explicit-rerun", 1).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_ne!(uuid(data(&next), "job_id"), id);
    assert_eq!(data(&next)["contract_run"]["run_no"], 2);
    assert_eq!(data(&next)["status"], "queued");
    let (status, historical) = post(&d, "first", 1).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(data(&historical), data(&cancelled));
    let (status, jobs) =
        http_fixture_call(client.get(format!("{d}{path}")).bearer_auth(&bearer)).await;
    assert_eq!(status, StatusCode::OK);
    let jobs = data(&jobs).as_array().expect("public job list");
    assert_eq!(jobs.len(), 2);
    assert!(jobs.contains(data(&next)) && jobs.contains(data(&cancelled)));
    eprintln!("rerun={}", uuid(data(&next), "job_id"));
    stop(fourth);
}
