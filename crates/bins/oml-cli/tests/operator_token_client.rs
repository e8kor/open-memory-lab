//! `oml operator settle` and `oml operator recover` through the real binary
//! (ADR-0097 d19; the note of 2026-12-08 on ADR-0002, J5, as the note of
//! 2026-12-09, J7, extends it to every operator token): the per-tenant
//! operator token goes only to the server the operator named, over https or
//! to a loopback address, and never follows a redirect to another host.
#![cfg(unix)]

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

const TENANT: &str = "0193a5c0-0000-7000-8000-000000000001";
const TOKEN: &str = "omlop_tenant_operator_token_under_test";

/// An empty directory of this test's own, holding `<tenant>.token`.
fn token_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "oml-cli-operator-token-{test}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    std::fs::write(dir.join(format!("{TENANT}.token")), format!("{TOKEN}\n")).expect("the token");
    dir
}

/// `oml operator <args>` against `url`, with a credentials file it must not
/// need.
fn operator(dir: &Path, url: &str, args: &[&str]) -> Output {
    let credentials = dir.join("credentials.toml");
    std::fs::write(&credentials, "not toml at all [").expect("a credentials file");
    Command::new(env!("CARGO_BIN_EXE_oml"))
        .current_dir(dir)
        .env("OML_CLI_CREDENTIALS", &credentials)
        .env_remove("OML_API_KEY")
        .env("OML_URL", url)
        .arg("operator")
        .args(args)
        .arg("--token-dir")
        .arg(dir)
        .output()
        .expect("the oml binary runs")
}

fn settle(dir: &Path, url: &str) -> Output {
    operator(dir, url, &["settle", TENANT, "act_1", "--confirm"])
}

fn recover(dir: &Path, url: &str) -> Output {
    operator(
        dir,
        url,
        &[
            "recover",
            TENANT,
            "--person",
            "rescuer",
            "--email",
            "rescuer@example.com",
        ],
    )
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

/// A server on a loopback port the OS picks: it reads each request, keeps
/// it, and answers `answer`.
fn listening(answer: String) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let url = format!("http://{}", listener.local_addr().expect("its address"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut request = Vec::new();
            let mut buf = [0_u8; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            kept.lock()
                .expect("the requests")
                .push(String::from_utf8_lossy(&request).into_owned());
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    (url, seen)
}

/// An `http` server that is not a loopback address is refused before any
/// call, naming `insecure_server`, and the token is printed nowhere.
fn refuses_plain_http(out: &Output) {
    let stderr = text(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(
        stderr.contains("insecure_server"),
        "the refusal names why: {stderr}"
    );
    assert!(!stderr.contains(TOKEN) && !text(&out.stdout).contains(TOKEN));
}

/// A redirect is not followed: the host it names gets no request, and the
/// command fails naming the redirect.
fn refuses_a_redirect(run: impl Fn(&Path, &str) -> Output, test: &str) {
    let dir = token_dir(test);
    let (elsewhere, reached) = listening(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}"
            .to_owned(),
    );
    let (named, asked) = listening(format!(
        "HTTP/1.1 302 Found\r\nlocation: {elsewhere}/v2/operator/elsewhere\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    ));
    let out = run(&dir, &named);
    let stderr = text(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert_eq!(
        asked.lock().expect("the requests").len(),
        1,
        "the server named gets the one request"
    );
    assert!(
        reached.lock().expect("the requests").is_empty(),
        "the redirect's host is never called: {:?}",
        reached.lock().expect("the requests")
    );
    assert!(
        stderr.contains("redirect"),
        "the refusal names it: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oml_operator_settle_refuses_a_plain_http_server_that_is_not_loopback() {
    let dir = token_dir("settle-http");
    refuses_plain_http(&settle(&dir, "http://oml.example.invalid"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oml_operator_recover_refuses_a_plain_http_server_that_is_not_loopback() {
    let dir = token_dir("recover-http");
    refuses_plain_http(&recover(&dir, "http://oml.example.invalid"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oml_operator_settle_follows_no_redirect_with_the_operator_token() {
    refuses_a_redirect(settle, "settle-redirect");
}

#[test]
fn oml_operator_recover_follows_no_redirect_with_the_operator_token() {
    refuses_a_redirect(recover, "recover-redirect");
}
