//! Exercise the packaged CLI with its own process configuration and a disposable local database.
#![allow(clippy::expect_used)]

use std::process::{Command, Output};

fn run_migration(url: &str, action: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_migration"))
        .args(["--backend", "sqlite", action])
        .env_remove("DATABASE_URL")
        .env("MIGRATION__DATABASE__URL", url)
        .output()
        .expect("start migration command")
}

#[tokio::test]
async fn sqlite_cli_reports_all_catalogs_and_rejects_a_ledger_gap() {
    let directory = tempfile::tempdir().expect("temporary database directory");
    let file = directory.path().join("catalog.sqlite");
    let url = format!("sqlite://{}", file.to_string_lossy().replace('\\', "/"));

    for _ in 0..2 {
        let result = run_migration(&url, "up");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let status = run_migration(&url, "status");
    assert!(status.status.success());
    let text = String::from_utf8_lossy(&status.stdout);
    assert!(text.contains("Document processing migrations:"));
    assert!(!text.contains("[pending]"));
    for (name, version) in [
        ("Identity", 2),
        ("Organization", 2),
        ("Policy", 3),
        ("Contract", 1),
    ] {
        assert!(text.contains(&format!("[applied] {version} {name}")));
    }

    let pool = sqlx::SqlitePool::connect(&url)
        .await
        .expect("connect test database");
    sqlx::query("DELETE FROM policy_migrations WHERE version = 2")
        .execute(&pool)
        .await
        .expect("create a gap in the disposable ledger");
    pool.close().await;

    let invalid = run_migration(&url, "status");
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr)
        .contains("policy_migrations does not contain a contiguous version prefix"));
}
