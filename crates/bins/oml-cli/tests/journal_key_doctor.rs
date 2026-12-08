//! `oml doctor --journal-key` through the real binary (ADR-0002 d7i; the
//! note of 2026-12-06 on ADR-0097 answer 13; the note of 2026-12-08 on
//! ADR-0002, journal-5): the deployment token goes only to the server the
//! operator named, over https or to a loopback address, and never follows
//! a redirect to another host.
#![cfg(unix)]

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "omlop_deployment_token_under_test";

/// An empty directory of this test's own, holding `deployment.token`.
fn token_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "oml-cli-journal-doctor-{test}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    std::fs::write(dir.join("deployment.token"), format!("{TOKEN}\n")).expect("the token");
    dir
}

/// `oml doctor --journal-key` against `url`, with a credentials file it
/// must not need.
fn doctor(dir: &Path, url: &str) -> Output {
    let credentials = dir.join("credentials.toml");
    std::fs::write(&credentials, "not toml at all [").expect("a credentials file");
    Command::new(env!("CARGO_BIN_EXE_oml"))
        .current_dir(dir)
        .env("OML_CLI_CREDENTIALS", &credentials)
        .env_remove("OML_API_KEY")
        .env("OML_URL", url)
        .args(["doctor", "--journal-key", "--token-dir"])
        .arg(dir)
        .output()
        .expect("the oml binary runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

/// A one-shot server on a loopback port the OS picks: it reads one
/// request, keeps it, and answers `answer`.
fn one_shot(answer: String) -> (String, Arc<Mutex<Vec<String>>>) {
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

/// journal-5: an `http` server that is not a loopback address is refused
/// before any call, naming why, so the token never crosses the network in
/// clear.
#[test]
fn the_journal_key_doctor_refuses_a_plain_http_server_that_is_not_loopback() {
    let dir = token_dir("http");
    let out = doctor(&dir, "http://oml.example.invalid");
    let stderr = text(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(
        stderr.contains("insecure_server"),
        "the refusal names why: {stderr}"
    );
    assert!(!stderr.contains(TOKEN) && !text(&out.stdout).contains(TOKEN));
    let _ = std::fs::remove_dir_all(&dir);
}

/// journal-5: a redirect is not followed: the server named gets the one
/// request, the host the redirect names gets none, and the doctor fails
/// naming the redirect.
#[test]
fn the_journal_key_doctor_refuses_a_redirect() {
    let dir = token_dir("redirect");
    let (elsewhere, reached) = one_shot(
        "HTTP/1.1 404 Not Found\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}"
            .to_owned(),
    );
    let (named, _) = one_shot(format!(
        "HTTP/1.1 302 Found\r\nlocation: {elsewhere}/v2/operator/journal-key/verify\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    ));
    let out = doctor(&dir, &named);
    let stderr = text(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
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
