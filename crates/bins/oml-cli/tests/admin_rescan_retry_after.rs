//! `oml admin rescan` waits out a 429's `Retry-After` and resumes from its cursor, so a maintenance
//! key's request budget cannot fail a long rescan (#547; ADR-0097 d18). The fixture is a test
//! double that answers a window, then 429, then the last window, and records each `after_seq` it
//! was asked for.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use serde_json::{Value, json};
use std::collections::HashMap;

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oml-cli-rescan-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

#[derive(Default)]
struct Seen {
    asked: Vec<u64>,
    limited: bool,
}

type Shared = Arc<Mutex<Seen>>;

fn window(after: u64) -> Value {
    json!({
        "scanner_version": "oml-scan/1.3",
        "scanned": 3,
        "recorded": 0,
        "scanned_by_origin": {},
        "findings": [],
        "by_rule": [],
        "next_after_seq": if after < 10 { json!(after + 5) } else { Value::Null },
    })
}

/// Windows at 0 and 5 answer; the request for 5 is refused 429 once before it answers.
async fn rescan(
    State(seen): State<Shared>,
    Query(q): Query<HashMap<String, String>>,
) -> axum::response::Response {
    let after: u64 = q["after_seq"].parse().expect("after_seq");
    let mut seen = seen.lock().expect("lock");
    seen.asked.push(after);
    if after == 5 && !seen.limited {
        seen.limited = true;
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "1")],
            axum::Json(
                json!({"error": {"code": "rate_limited", "message": "slow down", "rule": ""}}),
            ),
        )
            .into_response();
    }
    axum::Json(window(after)).into_response()
}

async fn fixture() -> (String, Shared) {
    let seen: Shared = Arc::default();
    let router = axum::Router::new()
        .route("/v2/admin/rescan", get(rescan).post(rescan))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("fixture bind");
    let url = format!("http://{}", listener.local_addr().expect("fixture addr"));
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("fixture serve");
    });
    (url, seen)
}

fn oml(url: &str, dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_oml"));
    for name in ["OML_URL", "OML_API_KEY", "OML_CLI_KEY", "OML_CLI_SERVER"] {
        cmd.env_remove(name);
    }
    cmd.env("OML_CLI_CREDENTIALS", dir.join("credentials"))
        .args([
            "--url",
            url,
            "--api-key",
            "oml_fixture_maintenance",
            "--json",
        ])
        .args(args)
        .output()
        .expect("the oml binary runs")
}

async fn run(test: &str, args: &'static [&'static str]) -> (Output, Vec<u64>) {
    let (url, seen) = fixture().await;
    let dir = scratch(test);
    let out = tokio::task::spawn_blocking(move || oml(&url, &dir, args))
        .await
        .expect("join");
    let asked = seen.lock().expect("lock").asked.clone();
    (out, asked)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rescan_that_is_rate_limited_mid_journal_waits_and_resumes_from_its_cursor() {
    let (out, asked) = run("get", &["admin", "rescan"]).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(report["scanned"], 9, "three windows of three: {report}");
    assert_eq!(
        asked,
        vec![0, 5, 5, 10],
        "the refused window is asked again, not skipped"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recording_rescan_that_is_rate_limited_waits_and_resumes_from_its_cursor() {
    let (out, asked) = run("post", &["admin", "rescan", "--record-held"]).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(asked, vec![0, 5, 5, 10]);
}
