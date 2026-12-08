//! `oml admin journal-key rotate`, the cross-sign helper, through the real
//! binary (ADR-0002, the note of 2026-12-05, d7h): it reads the old keyring
//! and the new key, signs d7c's rotation message with the old key, verifies
//! it, and prints the two settings the lead reads, with no server, no
//! setting and no API key; it never prints a private key and never
//! overwrites a keyring.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use oml_app::App;
use oml_app::app::JournalKeyOutcome;
use oml_app::domain::name::Name;
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_app::ed25519_dalek::SigningKey;
use oml_app::types::BootstrapRequest;
use sha2::{Digest as _, Sha256};

const OLD: [u8; 32] = [0x11; 32];
const NEW: [u8; 32] = [0x22; 32];

/// An empty directory of this test's own, under the OS temp directory.
fn scratch(test: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("oml-cli-journal-key-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A keyring file holding `seed` as the lead writes one, with `mode`.
fn keyring(dir: &Path, name: &str, seed: [u8; 32], mode: u32) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("{}\n", hex(&seed))).expect("the keyring is written");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("its mode");
    path
}

fn public_hex(seed: [u8; 32]) -> String {
    hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes())
}

fn key_id(seed: [u8; 32]) -> String {
    hex(&Sha256::digest(
        SigningKey::from_bytes(&seed).verifying_key().as_bytes(),
    ))
}

/// `oml admin journal-key rotate <args>` with a server URL and an API key
/// in the environment that point nowhere: the helper reads neither, and a
/// credentials file it must not read.
fn rotate(dir: &Path, args: &[&str]) -> Output {
    let credentials = dir.join("credentials.toml");
    std::fs::write(&credentials, "not toml at all [").expect("a credentials file");
    Command::new(env!("CARGO_BIN_EXE_oml"))
        .current_dir(dir)
        .env("OML_CLI_CREDENTIALS", &credentials)
        .env("OML_URL", "http://127.0.0.1:9")
        .env("OML_API_KEY", "oml_never_sent")
        .args(["admin", "journal-key", "rotate"])
        .args(args)
        .output()
        .expect("the oml binary runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

/// The private keys, as hex, and every 16-character run of them: no stream
/// carries any of it.
fn assert_no_private_key(out: &Output, seeds: &[[u8; 32]]) {
    let streams = format!("{}{}", text(&out.stdout), text(&out.stderr));
    for seed in seeds {
        let private = hex(seed);
        for start in (0..private.len() - 16).step_by(8) {
            assert!(
                !streams.contains(&private[start..start + 16]),
                "a private key's hex reached a stream: {streams}"
            );
        }
    }
}

const NEXT_STEP: &str = "Set both settings for the server, run oml doctor --journal-key --rotation <file> against the running server, then install the new keyring and restart.";

#[test]
fn the_rotate_helper_prints_both_settings_and_never_a_private_key() {
    let dir = scratch("prints");
    let old = keyring(&dir, "old-keyring", OLD, 0o600);
    let new = keyring(&dir, "new-keyring", NEW, 0o600);
    let comment = format!(
        "# journal key rotation: old {} -> new {} {}",
        key_id(OLD),
        key_id(NEW),
        public_hex(NEW)
    );

    // env, the default: three lines an EnvironmentFile reads as they stand.
    let out = rotate(
        &dir,
        &[
            "--old-keyring",
            old.to_str().expect("a path"),
            "--new-keyring",
            new.to_str().expect("a path"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    assert_eq!(lines[0], comment);
    assert_eq!(
        lines[1],
        format!("OML_JOURNAL__PREVIOUS_PUBLIC_KEY={}", public_hex(OLD))
    );
    let sig = lines[2]
        .strip_prefix("OML_JOURNAL__PREVIOUS_KEY_CROSS_SIG=")
        .expect("the cross-signature's line");
    assert_eq!(sig.len(), 128, "{sig}");
    assert!(
        sig.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(text(&out.stderr).trim_end(), NEXT_STEP);
    assert_no_private_key(&out, &[OLD, NEW]);

    // toml: the same comment and a [journal] table.
    let out = rotate(
        &dir,
        &[
            "--old-keyring",
            old.to_str().expect("a path"),
            "--new-public-key",
            &public_hex(NEW),
            "--format",
            "toml",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert_eq!(stdout.lines().next(), Some(comment.as_str()), "{stdout}");
    let doc: toml::Value = stdout.parse().expect("the toml form parses");
    assert_eq!(
        doc["journal"]["previous_public_key"].as_str(),
        Some(public_hex(OLD).as_str())
    );
    assert_eq!(doc["journal"]["previous_key_cross_sig"].as_str(), Some(sig));
    assert_eq!(doc.as_table().expect("a table").len(), 1, "{stdout}");
    assert_no_private_key(&out, &[OLD, NEW]);

    // json: the six fields, and nothing else on stdout.
    let out = rotate(
        &dir,
        &[
            "--old-keyring",
            old.to_str().expect("a path"),
            "--new-keyring",
            new.to_str().expect("a path"),
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the json form parses");
    assert_eq!(
        doc,
        serde_json::json!({
            "old_key_id": key_id(OLD),
            "old_public_key": public_hex(OLD),
            "new_key_id": key_id(NEW),
            "new_public_key": public_hex(NEW),
            "previous_public_key": public_hex(OLD),
            "previous_key_cross_sig": sig,
        })
    );
    assert_eq!(text(&out.stderr).trim_end(), NEXT_STEP);
    assert_no_private_key(&out, &[OLD, NEW]);

    // A new keyring that does not exist is created, 0600, and its key is
    // never printed either.
    let created = dir.join("made-keyring");
    let out = rotate(
        &dir,
        &[
            "--old-keyring",
            old.to_str().expect("a path"),
            "--new-keyring",
            created.to_str().expect("a path"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let mode = std::fs::metadata(&created)
        .expect("created")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "the new keyring is 0600 (ADR-0023 d4)");
    let minted = std::fs::read_to_string(&created).expect("readable");
    let minted = minted.trim();
    assert_eq!(minted.len(), 64);
    let seed: [u8; 32] = (0..32)
        .map(|i| u8::from_str_radix(&minted[2 * i..2 * i + 2], 16).expect("hex"))
        .collect::<Vec<_>>()
        .try_into()
        .expect("32 bytes");
    assert!(text(&out.stdout).contains(&public_hex(seed)));
    assert_no_private_key(&out, &[OLD, seed]);
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}

/// The lead's own reading of the helper's output: the env form as the
/// environment and the toml form as the configuration file give the
/// `journal.previous_*` settings, and with them a lead holding the new key
/// journals the rotation on a chain the old key signed (d7c, d7h).
#[tokio::test]
async fn the_rotate_helpers_cross_signature_is_the_one_the_lead_verifies() {
    let dir = scratch("lead");
    let old = keyring(&dir, "old-keyring", OLD, 0o600);
    let new = keyring(&dir, "new-keyring", NEW, 0o600);
    let args = |format: &str| {
        vec![
            "--old-keyring".to_owned(),
            old.to_str().expect("a path").to_owned(),
            "--new-keyring".to_owned(),
            new.to_str().expect("a path").to_owned(),
            "--format".to_owned(),
            format.to_owned(),
        ]
    };
    let run = |format: &str| {
        let args = args(format);
        let out = rotate(&dir, &args.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        text(&out.stdout)
    };
    let required = [
        ("OML_POSTGRES__URL", "postgres://never/db"),
        ("OML_POSTGRES__OWNER_URL", "postgres://never-owner/db"),
    ];

    let env_form = run("env");
    let mut env: std::collections::HashMap<String, String> = required
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    for line in env_form.lines().filter(|l| !l.starts_with('#')) {
        let (name, value) = line.split_once('=').expect("NAME=value");
        env.insert(name.to_owned(), value.to_owned());
    }
    let from_env = oml_server_lead::Config::from_sources(None, &|k| env.get(k).cloned())
        .expect("the lead reads the env form")
        .previous_journal_key
        .expect("both settings are set");

    let toml_form = run("toml");
    let base: std::collections::HashMap<String, String> = required
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let from_file =
        oml_server_lead::Config::from_sources(Some(&toml_form), &|k| base.get(k).cloned())
            .expect("the lead reads the toml form as its file")
            .previous_journal_key
            .expect("both settings are set");
    assert_eq!(from_env, from_file);

    let store = MemStore::new();
    let app = |seed: [u8; 32]| {
        App::new(
            store.clone(),
            MemSigner::new(seed),
            FixedClock::new(),
            SeqIdGen::new(),
            MarkerScanner::default(),
        )
    };
    let boot = app(OLD)
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: Name::parse("acme").expect("a name"),
            admin_key_name: Name::parse("root-admin").expect("a name"),
            admin_principal: "acme-admin".to_owned(),
        })
        .await
        .expect("bootstrap under the old key");
    let outcome = app(NEW)
        .journal_key_at_start(boot.tenant_id, Some(&from_env))
        .await
        .expect("the store");
    assert_eq!(outcome, Ok(JournalKeyOutcome::Rotated));
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}

#[test]
fn the_rotate_helper_refuses_a_keyring_others_can_read() {
    let dir = scratch("perms");
    for mode in [0o644, 0o640, 0o604] {
        let old = keyring(&dir, "old-keyring", OLD, mode);
        let out = rotate(
            &dir,
            &[
                "--old-keyring",
                old.to_str().expect("a path"),
                "--new-public-key",
                &public_hex(NEW),
            ],
        );
        assert_eq!(out.status.code(), Some(1), "{mode:o}");
        assert!(out.stdout.is_empty(), "{mode:o}: nothing on stdout");
        let stderr = text(&out.stderr);
        assert!(stderr.contains("keyring_permissions"), "{mode:o}: {stderr}");
        assert!(
            stderr.contains("old-keyring"),
            "{mode:o}: names the file: {stderr}"
        );
        assert_no_private_key(&out, &[OLD]);
    }
    // An existing new keyring is read under the same rule.
    let old = keyring(&dir, "old-keyring", OLD, 0o600);
    let new = keyring(&dir, "new-keyring", NEW, 0o644);
    let out = rotate(
        &dir,
        &[
            "--old-keyring",
            old.to_str().expect("a path"),
            "--new-keyring",
            new.to_str().expect("a path"),
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(text(&out.stderr).contains("keyring_permissions"));
    assert!(text(&out.stderr).contains("new-keyring"));
    assert_no_private_key(&out, &[OLD, NEW]);
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}

#[test]
fn the_rotate_helper_refuses_the_old_key_as_the_new_one() {
    let dir = scratch("same");
    let old = keyring(&dir, "old-keyring", OLD, 0o600);
    let copy = keyring(&dir, "copy-keyring", OLD, 0o600);
    for new in [
        vec!["--new-keyring", old.to_str().expect("a path")],
        vec!["--new-keyring", copy.to_str().expect("a path")],
        vec!["--new-public-key", &public_hex(OLD)],
    ] {
        let mut args = vec!["--old-keyring", old.to_str().expect("a path")];
        args.extend(new.iter().copied());
        let out = rotate(&dir, &args);
        assert_eq!(out.status.code(), Some(1), "{new:?}");
        assert!(out.stdout.is_empty(), "{new:?}");
        assert!(text(&out.stderr).contains("same_key"), "{new:?}");
        assert_no_private_key(&out, &[OLD]);
    }
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}

#[test]
fn the_rotate_helper_never_overwrites_an_existing_new_keyring() {
    let dir = scratch("overwrite");
    let old = keyring(&dir, "old-keyring", OLD, 0o600);
    let new = keyring(&dir, "new-keyring", NEW, 0o600);
    let before = std::fs::read(&new).expect("the new keyring");
    for format in ["env", "toml", "json"] {
        let out = rotate(
            &dir,
            &[
                "--old-keyring",
                old.to_str().expect("a path"),
                "--new-keyring",
                new.to_str().expect("a path"),
                "--format",
                format,
            ],
        );
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert!(text(&out.stdout).contains(&public_hex(NEW)), "{format}");
        assert_eq!(
            std::fs::read(&new).expect("still there"),
            before,
            "{format}"
        );
    }
    // A corrupt new keyring is refused, never replaced.
    std::fs::write(&new, "not a key\n").expect("corrupted");
    let out = rotate(
        &dir,
        &[
            "--old-keyring",
            old.to_str().expect("a path"),
            "--new-keyring",
            new.to_str().expect("a path"),
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("keyring_corrupt"));
    assert!(
        !text(&out.stderr).contains("not a key"),
        "never the content"
    );
    assert_eq!(std::fs::read(&new).expect("still there"), b"not a key\n");
    // A keyring made once is read, not made again: two runs print one key.
    let made = dir.join("made-keyring");
    let first = rotate(
        &dir,
        &[
            "--old-keyring",
            old.to_str().expect("a path"),
            "--new-keyring",
            made.to_str().expect("a path"),
        ],
    );
    let minted = std::fs::read(&made).expect("created");
    let second = rotate(
        &dir,
        &[
            "--old-keyring",
            old.to_str().expect("a path"),
            "--new-keyring",
            made.to_str().expect("a path"),
        ],
    );
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(std::fs::read(&made).expect("still there"), minted);
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}

/// Each of d7h's refusals by its name, exit 1 with nothing on stdout; a
/// usage error exits 2.
#[test]
fn the_rotate_helper_names_each_refusal_and_prints_nothing_on_stdout() {
    let dir = scratch("refusals");
    let old = keyring(&dir, "old-keyring", OLD, 0o600);
    let new = keyring(&dir, "new-keyring", NEW, 0o600);
    let corrupt = keyring(&dir, "corrupt-keyring", OLD, 0o600);
    std::fs::write(&corrupt, "0123456789abcdef-not-a-key\n").expect("corrupted");
    let missing = dir.join("missing-keyring");
    let (old_s, new_s) = (old.to_str().expect("a path"), new.to_str().expect("a path"));
    let new_pub = public_hex(NEW);
    // Not a point on the curve: the first small y with no x.
    let off_curve = (2_u8..)
        .map(|y| {
            let mut bytes = [0_u8; 32];
            bytes[0] = y;
            bytes
        })
        .find(|bytes| oml_app::ed25519_dalek::VerifyingKey::from_bytes(bytes).is_err())
        .expect("some small y is off the curve");
    let off_curve = hex(&off_curve);
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (
            vec![
                "--old-keyring",
                missing.to_str().expect("a path"),
                "--new-public-key",
                &new_pub,
            ],
            "keyring_unreadable",
        ),
        (
            vec![
                "--old-keyring",
                corrupt.to_str().expect("a path"),
                "--new-public-key",
                &new_pub,
            ],
            "keyring_corrupt",
        ),
        (
            vec![
                "--old-keyring",
                old_s,
                "--new-keyring",
                new_s,
                "--new-public-key",
                &new_pub,
            ],
            "new_key_ambiguous",
        ),
        (vec!["--old-keyring", old_s], "new_key_ambiguous"),
        (
            vec!["--old-keyring", old_s, "--new-public-key", "abcd"],
            "public_key_invalid",
        ),
        (
            vec!["--old-keyring", old_s, "--new-public-key", &off_curve],
            "public_key_invalid",
        ),
    ];
    for (args, reason) in cases {
        let out = rotate(&dir, &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}: nothing on stdout");
        let stderr = text(&out.stderr);
        assert!(stderr.contains(reason), "{args:?}: {stderr}");
        assert!(
            !stderr.contains("0123456789abcdef"),
            "never the content: {stderr}"
        );
        assert_no_private_key(&out, &[OLD, NEW]);
    }
    assert!(!missing.exists(), "a missing old keyring is never created");
    let usage = rotate(
        &dir,
        &[
            "--old-keyring",
            old_s,
            "--new-keyring",
            new_s,
            "--format",
            "xml",
        ],
    );
    assert_eq!(usage.status.code(), Some(2));
    assert!(usage.stdout.is_empty());
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}
