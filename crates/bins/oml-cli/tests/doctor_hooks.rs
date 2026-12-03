//! `oml doctor` prints the `hooks` line while the plugin's bypass is set, through the real binary
//! (ADR-0037 d9, amended 2026-11-26; #540). The server is a lead over the in-memory store, as in
//! `doctor_server_version.rs`; the line is read from the doctor's own output, not from the unit
//! that builds it.

use std::process::Command;
use std::sync::Arc;

use serde_json::Value;

use oml_app::App;
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_transport_http::ApiState;

async fn serve() -> (String, tokio::task::JoinHandle<()>) {
    let store = MemStore::new();
    let app = App::new(
        store.clone(),
        MemSigner::new([9; 32]),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let router = ApiState::new(
        Arc::new(app),
        store,
        Arc::new(|| Box::pin(async { true })),
        true,
        None,
    )
    .with_build(oml_server_lead::build_info())
    .into_router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("an ephemeral port");
    let url = format!("http://{}", listener.local_addr().expect("an address"));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (url, server)
}

fn doctor(url: &str, bypass: Option<&str>) -> (String, Value) {
    let run = |json: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_oml"));
        if json {
            cmd.arg("--json");
        }
        cmd.arg("--url").arg(url).arg("doctor");
        for name in [
            "OML_URL",
            "OML_API_KEY",
            "OML_CLI_KEY",
            "OML_CLI_SERVER",
            "OML_HOOK_DISABLE",
        ] {
            cmd.env_remove(name);
        }
        if let Some(value) = bypass {
            cmd.env("OML_HOOK_DISABLE", value);
        }
        cmd.env("OML_CLI_CREDENTIALS", "/nonexistent/oml-credentials");
        String::from_utf8_lossy(&cmd.output().expect("the oml binary runs").stdout).into_owned()
    };
    let text = run(false);
    let json = serde_json::from_str(run(true).trim()).expect("doctor --json");
    (text, json)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oml_doctor_prints_hooks_off_when_the_bypass_is_set_and_nothing_when_it_is_not() {
    let (url, server) = serve().await;
    let probe = url.clone();
    let runs = tokio::task::spawn_blocking(move || {
        [None, Some("0"), Some(""), Some("1"), Some("yes")]
            .map(|value| (value, doctor(&probe, value)))
    })
    .await
    .expect("the doctors run");
    server.abort();

    for (value, (text, json)) in runs {
        let hooks: Vec<&str> = json["hooks"]
            .as_array()
            .expect("a hooks array")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let printed: Vec<&str> = text
            .lines()
            .filter_map(|l| l.strip_prefix("hooks       : "))
            .collect();
        assert_eq!(
            hooks, printed,
            "text and --json agree for {value:?}:\n{text}"
        );
        match value {
            None | Some("0" | "") => {
                assert!(
                    hooks.is_empty(),
                    "{value:?} prints no hooks line: {hooks:?}"
                );
            }
            Some("1") => {
                assert_eq!(hooks.len(), 1, "{hooks:?}");
                assert!(
                    hooks[0].starts_with("warn hooks_off: OML_HOOK_DISABLE=1")
                        && hooks[0].contains("older than the bypass ignores it"),
                    "{hooks:?}"
                );
            }
            Some(other) => {
                assert_eq!(hooks.len(), 1, "{other:?}: {hooks:?}");
                assert!(
                    hooks[0].contains(&format!("{other:?}")) && hooks[0].contains("takes 1 or 0"),
                    "{hooks:?}"
                );
            }
        }
    }
}
