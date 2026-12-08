//! `oml doctor --journal-key [--rotation <file>] [--full]` (ADR-0002 d7i):
//! the pre-flight of a journal key rotation, run as root on the server's host
//! against the running server, and the check of a rehearsal after its
//! restart. It reads the deployment token the lead wrote at its start to
//! `<operator.token_dir>/deployment.token`, starts one verification run,
//! polls it once a second with a progress line, and prints the result and
//! the journal lines.
//!
//! `--rotation` reads the cross-sign helper's output (d7h) in any of its
//! three forms: `json` directly, `toml` by its `[journal]` table, and `env`
//! by its two `OML_JOURNAL__` lines; in `toml` and `env` the new key's id and
//! public key are read from the comment line. A file it cannot parse, or one
//! with no new public key, is refused before any call, naming the line.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::client::{CliError, Client};

/// What `--rotation` names: the two settings the restart will read, and
/// the new key they name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rotation {
    pub new_key_id: Option<String>,
    pub new_public_key: String,
    pub previous_public_key: String,
    pub previous_key_cross_sig: String,
}

impl Rotation {
    /// The `rotation` member of the verify route's body.
    #[must_use]
    pub fn body(&self) -> Value {
        json!({
            "new_public_key": self.new_public_key,
            "previous_public_key": self.previous_public_key,
            "previous_key_cross_sig": self.previous_key_cross_sig,
        })
    }
}

/// The comment line every form but `json` starts with (d7h).
const COMMENT: &str = "# journal key rotation:";

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn refused(path: &str, line: Option<usize>, why: &str) -> CliError {
    match line {
        Some(n) => CliError::local(format!("the rotation file {path}: line {n}: {why}")),
        None => CliError::local(format!("the rotation file {path}: {why}")),
    }
}

/// The new key's id and public key from the comment line `# journal key
/// rotation: old <old id> -> new <new id> <new public key hex>`.
fn comment_keys(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix(COMMENT)?.trim();
    let (_, new) = rest.split_once("-> new ")?;
    let mut words = new.split_whitespace();
    let id = words.next()?.to_owned();
    let key = words.next()?.to_owned();
    Some((id, key))
}

/// Parses the helper's output, `text` read from `path`, in its `json`,
/// `toml` or `env` form.
///
/// # Errors
///
/// A form it cannot read, a missing setting or new public key, or a value
/// that is not the hex it must be, naming the file and, where one is to
/// blame, the line.
pub fn parse_rotation(path: &str, text: &str) -> Result<Rotation, CliError> {
    let trimmed = text.trim_start();
    let rotation = if trimmed.starts_with('{') {
        let value: Value = serde_json::from_str(text)
            .map_err(|e| refused(path, Some(e.line()), &format!("not JSON: {e}")))?;
        let field = |name: &str| -> Result<String, CliError> {
            value[name]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| refused(path, None, &format!("no {name}")))
        };
        Rotation {
            new_key_id: value["new_key_id"].as_str().map(str::to_owned),
            new_public_key: field("new_public_key")?,
            previous_public_key: field("previous_public_key")?,
            previous_key_cross_sig: field("previous_key_cross_sig")?,
        }
    } else {
        let mut new: Option<(String, String)> = None;
        let mut previous_public_key: Option<String> = None;
        let mut cross_sig: Option<String> = None;
        let mut table: Option<String> = None;
        for (index, raw) in text.lines().enumerate() {
            let n = index + 1;
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with(COMMENT) {
                new = Some(comment_keys(line).ok_or_else(|| {
                    refused(
                        path,
                        Some(n),
                        "the comment names no new key id and public key",
                    )
                })?);
                continue;
            }
            if line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                table = Some(
                    line.trim_matches(|c| c == '[' || c == ']')
                        .trim()
                        .to_owned(),
                );
                continue;
            }
            let (name, value) = line
                .split_once('=')
                .ok_or_else(|| refused(path, Some(n), "not a setting line"))?;
            let (name, value) = (name.trim(), value.trim().trim_matches('"'));
            let setting = match (table.as_deref(), name) {
                (None, "OML_JOURNAL__PREVIOUS_PUBLIC_KEY")
                | (Some("journal"), "previous_public_key") => &mut previous_public_key,
                (None, "OML_JOURNAL__PREVIOUS_KEY_CROSS_SIG")
                | (Some("journal"), "previous_key_cross_sig") => &mut cross_sig,
                _ => {
                    return Err(refused(
                        path,
                        Some(n),
                        &format!("{name} is not a journal key setting"),
                    ));
                }
            };
            *setting = Some(value.to_owned());
        }
        let (new_key_id, new_public_key) = new.ok_or_else(|| {
            refused(
                path,
                None,
                "no new public key: the helper's comment line is missing",
            )
        })?;
        Rotation {
            new_key_id: Some(new_key_id),
            new_public_key,
            previous_public_key: previous_public_key
                .ok_or_else(|| refused(path, None, "no previous public key setting"))?,
            previous_key_cross_sig: cross_sig
                .ok_or_else(|| refused(path, None, "no previous key cross-signature setting"))?,
        }
    };
    if !is_hex(&rotation.new_public_key, 64) {
        return Err(refused(
            path,
            None,
            "the new public key is not 64 hex characters",
        ));
    }
    if !is_hex(&rotation.previous_public_key, 64) {
        return Err(refused(
            path,
            None,
            "the previous public key is not 64 hex characters",
        ));
    }
    if !is_hex(&rotation.previous_key_cross_sig, 128) {
        return Err(refused(
            path,
            None,
            "the cross-signature is not 128 hex characters",
        ));
    }
    Ok(rotation)
}

/// Reads and parses the rotation file at `path`.
///
/// # Errors
///
/// As [`parse_rotation`], and a file that cannot be read, named by path and
/// the I/O error's kind.
pub fn read_rotation(path: &Path) -> Result<Rotation, CliError> {
    let shown = path.display().to_string();
    let text = std::fs::read_to_string(path)
        .map_err(|e| refused(&shown, None, &format!("cannot be read: {}", e.kind())))?;
    parse_rotation(&shown, &text)
}

/// The deployment token of the server's current start, from
/// `<dir>/deployment.token` (the note of 2026-12-06 on ADR-0097 answer 13).
/// Only root and the server's user read the file; the token is sent and
/// never printed.
///
/// # Errors
///
/// The file cannot be read or holds no token.
pub fn deployment_token(dir: &Path) -> Result<String, CliError> {
    let path = dir.join("deployment.token");
    let text = std::fs::read_to_string(&path).map_err(|e| {
        CliError::local(format!(
            "cannot read the deployment token {}: {} (oml doctor --journal-key runs as root on the server's host, with --token-dir naming the server's operator.token_dir)",
            path.display(),
            e.kind()
        ))
    })?;
    let token = text.trim();
    if token.is_empty() {
        return Err(CliError::local(format!(
            "{} holds no token",
            path.display()
        )));
    }
    Ok(token.to_owned())
}

/// The run's progress line.
#[must_use]
pub fn progress_line(run: &Value) -> String {
    format!(
        "journal.verify {}: {} of {} chains verified, {} events",
        run["state"].as_str().unwrap_or("?"),
        run["chains"]["verified"],
        run["chains"]["total"],
        run["events_verified"],
    )
}

/// The doctor's journal lines from the status route and the finished run
/// (ADR-0002 d7i, d7j), and whether they pass: with `rotation`, the run
/// passed; without, the run passed, writes are open and no chain is
/// refused.
#[must_use]
pub fn journal_lines(status: &Value, run: &Value, rotation: bool) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    let passed = run["state"] == "passed";
    if passed {
        lines.push(format!(
            "ok journal.verify: passed, {} chains, {} events verified",
            run["chains"]["verified"], run["events_verified"]
        ));
    } else {
        lines.push(format!(
            "fail journal.verify: {}: {}",
            run["state"].as_str().unwrap_or("?"),
            run["detail"].as_str().unwrap_or("no detail")
        ));
    }
    let writes_open = status["writes_open"].as_bool().unwrap_or(false);
    if status["detail"] == "chain_unverified" {
        lines.push(
            "critical journal.chain_unverified: a check of the journal found an event that does not verify, and writes are closed until a start whose check passes; run oml audit verify-chain to find the first event that fails, and restore from a backup taken before it"
                .to_owned(),
        );
    }
    let invalidate_failed = run["checkpoint_invalidate_failed"].as_u64().unwrap_or(0)
        + checkpoints_invalidate_failed(status);
    if invalidate_failed > 0 {
        lines.push(format!(
            "critical journal.checkpoint_invalidate_failed: {invalidate_failed} checkpoints above a failing event could not be deleted, so the next start would trust them and skip the break; do not restart: fix the database fault (read the lead log's journal_checkpoint_invalidate_failed lines) and run oml doctor --journal-key --full again, which deletes them"
        ));
    }
    let markers = marker_lines(&status["checkpoints"]);
    let marked = !markers.is_empty();
    lines.extend(markers);
    let refused = status["chains"]["refused"].as_u64().unwrap_or(0);
    lines.push(format!(
        "{} journal.key: {} ({}), writes {}, chains {} current, {} rotated at start, {} refused",
        if writes_open && refused == 0 {
            "ok"
        } else {
            "fail"
        },
        status["key_id"].as_str().unwrap_or("?"),
        status["public_key"].as_str().unwrap_or("?"),
        if writes_open { "open" } else { "closed" },
        status["chains"]["current"],
        status["chains"]["rotated_at_start"],
        refused,
    ));
    let checkpoints = &status["checkpoints"];
    if let Some(ignored) = checkpoints["ignored"].as_object()
        && !ignored.is_empty()
    {
        let reasons: Vec<String> = ignored.iter().map(|(r, n)| format!("{r} {n}")).collect();
        lines.push(format!(
            "warn journal.checkpoint_ignored: the last start verified chains in full past checkpoints it did not trust ({})",
            reasons.join(", ")
        ));
    }
    lines.push(format!(
        "info journal.checkpoint_behind: the most events any chain held past its checkpoint at the last start: {}",
        checkpoints["behind"].as_u64().unwrap_or(0)
    ));
    let write_failed = checkpoints["write_failed"].as_u64().unwrap_or(0);
    if write_failed > 0 {
        lines.push(format!(
            "warn journal.checkpoint_write_failed: {write_failed} checkpoints could not be written at the last start; the next start verifies more (read the start log's journal_checkpoint_write_failed lines)"
        ));
    }
    let ok =
        passed && invalidate_failed == 0 && !marked && (rotation || (writes_open && refused == 0));
    (lines, ok)
}

/// The critical lines of the chain-unverified markers (ADR-0002 d7j, the
/// note of 2026-12-08, J6), from the status route's `checkpoints`, read
/// after the run: a passing full run has removed those of the tenants it
/// verified.
fn marker_lines(checkpoints: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    let count = |name: &str| checkpoints[name].as_u64().unwrap_or(0);
    let markers = count("markers");
    if markers > 0 {
        lines.push(format!(
            "critical journal.unverified_marker: {markers} chain-unverified markers in operator.token_dir: a check found a break whose checkpoint it could not delete, so every start keeps writes closed (chain_unverified); fix the database fault (read the lead log's journal_unverified_marker lines), restore from a backup taken before the break where oml audit verify-chain finds one, and run oml doctor --journal-key --full, whose pass removes them; writes reopen at the next start"
        ));
    }
    let unknown = count("markers_unknown");
    if unknown > 0 {
        lines.push(format!(
            "critical journal.unverified_marker_unknown: {unknown} chain-unverified markers name no tenant this server holds, so no run removes them and writes stay closed; find why the tenant is gone (a removed tenants row hides its chain), and remove the marker by hand only once its removal is known to be intended"
        ));
    }
    if checkpoints["markers_unread"].as_bool().unwrap_or(false) {
        lines.push(
            "critical journal.unverified_marker_unread: the chain-unverified markers in operator.token_dir could not be read, so writes stay closed; fix the directory's owner and mode and restart"
                .to_owned(),
        );
    }
    let unwritten = count("marker_unwritten");
    if unwritten > 0 {
        lines.push(format!(
            "critical journal.unverified_marker_unwritten: {unwritten} chain-unverified markers could not be written, so a restart would trust the checkpoint above a break and reopen writes; do not restart: fix operator.token_dir (read the lead log's journal_unverified_marker_unwritten lines) and run oml doctor --journal-key --full again"
        ));
    }
    lines
}

/// The start's rows above a break it could not delete, from the status
/// route's `checkpoints` (ADR-0002, the note of 2026-12-08, J3).
fn checkpoints_invalidate_failed(status: &Value) -> u64 {
    status["checkpoints"]["invalidate_failed"]
        .as_u64()
        .unwrap_or(0)
}

/// The pre-flight: one run, polled once a second, then the journal lines;
/// `Ok(true)` when it passes.
///
/// # Errors
///
/// The server refused a call, or could not be reached.
pub fn run(
    client: &Client,
    token: &str,
    rotation: Option<&Rotation>,
    full: bool,
    json_out: bool,
) -> Result<bool, CliError> {
    let mut body = json!({ "full": full });
    if let Some(rotation) = rotation {
        body["rotation"] = rotation.body();
    }
    let (_, started) = client.post_operator("/v2/operator/journal-key/verify", &body, token)?;
    let run_id = started["run_id"]
        .as_str()
        .ok_or_else(|| CliError::local("the server answered no run_id".to_owned()))?
        .to_owned();
    let mut last_line = String::new();
    let run = loop {
        let (_, run) =
            client.get_operator(&format!("/v2/operator/journal-key/verify/{run_id}"), token)?;
        if run["state"] != "running" {
            break run;
        }
        let line = progress_line(&run);
        if !json_out && line != last_line {
            println!("{line}");
            last_line = line;
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    let (_, status) = client.get_operator("/v2/operator/journal-key", token)?;
    let (lines, ok) = journal_lines(&status, &run, rotation.is_some());
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "run": run, "status": status, "ok": ok }))
                .unwrap_or_default()
        );
    } else {
        for line in lines {
            println!("{line}");
        }
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const OLD: &str = "2222222222222222222222222222222222222222222222222222222222222222";
    const NEW_ID: &str = "3333333333333333333333333333333333333333333333333333333333333333";

    fn sig() -> String {
        "ab".repeat(64)
    }

    fn comment() -> String {
        format!("# journal key rotation: old 4444 -> new {NEW_ID} {NEW}")
    }

    /// ADR-0002 d7i (605-13): `json` directly, `toml` by its `[journal]`
    /// table, `env` by its two lines, the new key read from the comment in
    /// the last two; a file with no comment is refused, naming what is
    /// missing, and a bad line is named by number.
    #[test]
    fn the_doctor_reads_each_of_the_helpers_three_forms_with_the_env_forms_new_key_from_its_comment()
     {
        let want = Rotation {
            new_key_id: Some(NEW_ID.to_owned()),
            new_public_key: NEW.to_owned(),
            previous_public_key: OLD.to_owned(),
            previous_key_cross_sig: sig(),
        };
        let env = format!(
            "{}\nOML_JOURNAL__PREVIOUS_PUBLIC_KEY={OLD}\nOML_JOURNAL__PREVIOUS_KEY_CROSS_SIG={}\n",
            comment(),
            sig()
        );
        assert_eq!(parse_rotation("r.env", &env).expect("env"), want);
        let toml = format!(
            "{}\n[journal]\nprevious_public_key = \"{OLD}\"\nprevious_key_cross_sig = \"{}\"\n",
            comment(),
            sig()
        );
        assert_eq!(parse_rotation("r.toml", &toml).expect("toml"), want);
        let json = json!({
            "old_key_id": "4444", "old_public_key": OLD,
            "new_key_id": NEW_ID, "new_public_key": NEW,
            "previous_public_key": OLD, "previous_key_cross_sig": sig(),
        })
        .to_string();
        assert_eq!(parse_rotation("r.json", &json).expect("json"), want);

        let no_comment = format!(
            "OML_JOURNAL__PREVIOUS_PUBLIC_KEY={OLD}\nOML_JOURNAL__PREVIOUS_KEY_CROSS_SIG={}\n",
            sig()
        );
        let refused = parse_rotation("r.env", &no_comment).expect_err("no new key");
        assert!(
            format!("{refused:?}").contains("no new public key"),
            "{refused:?}"
        );
        let stray = format!("{}\nSOMETHING_ELSE=1\n", comment());
        let refused = parse_rotation("r.env", &stray).expect_err("a stray line");
        assert!(format!("{refused:?}").contains("line 2"), "{refused:?}");
    }

    /// ADR-0002 d7j (journal-3): a run that could not delete the row above
    /// a break it found prints a critical line that says the next start
    /// would trust that row, and the doctor fails; so does a start that
    /// could not.
    #[test]
    fn the_doctor_names_a_checkpoint_the_run_could_not_invalidate_as_critical() {
        let status = json!({
            "writes_open": false, "detail": "chain_unverified", "key_id": "k",
            "public_key": "p", "chains": {"current": 1, "rotated_at_start": 0, "refused": 0},
            "checkpoints": {"ignored": {}, "behind": 0, "write_failed": 0, "invalidate_failed": 0},
        });
        let run = json!({
            "state": "failed", "detail": "chain_unverified",
            "chains": {"total": 1, "verified": 0}, "events_verified": 0,
            "checkpoint_invalidate_failed": 1,
        });
        let (lines, ok) = journal_lines(&status, &run, false);
        assert!(!ok);
        let line = lines
            .iter()
            .find(|l| l.starts_with("critical journal.checkpoint_invalidate_failed"))
            .unwrap_or_else(|| panic!("no critical line: {lines:?}"));
        assert!(line.contains("do not restart"), "{line}");

        let mut at_start = status.clone();
        at_start["checkpoints"]["invalidate_failed"] = json!(1);
        let passed = json!({
            "state": "passed", "chains": {"total": 1, "verified": 1}, "events_verified": 0,
        });
        let (lines, _) = journal_lines(&at_start, &passed, false);
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("critical journal.checkpoint_invalidate_failed")),
            "{lines:?}"
        );
    }

    /// ADR-0002 d7j (journal-6, J6): a chain-unverified marker, one naming
    /// no tenant, an unreadable marker directory and a marker that could not
    /// be written are each a critical line, and the doctor fails on any.
    #[test]
    fn the_doctor_names_each_chain_unverified_marker_state_as_critical() {
        let status = |markers: Value| {
            let mut checkpoints = json!({"ignored": {}, "behind": 0, "write_failed": 0, "invalidate_failed": 0,
                "markers": 0, "markers_unknown": 0, "markers_unread": false, "marker_unwritten": 0});
            for (k, v) in markers.as_object().expect("an object") {
                checkpoints[k] = v.clone();
            }
            json!({
                "writes_open": true, "detail": null, "key_id": "k", "public_key": "p",
                "chains": {"current": 1, "rotated_at_start": 0, "refused": 0},
                "checkpoints": checkpoints,
            })
        };
        let passed = json!({
            "state": "passed", "chains": {"total": 1, "verified": 1}, "events_verified": 0,
            "checkpoint_invalidate_failed": 0,
        });
        let (_, ok) = journal_lines(&status(json!({})), &passed, false);
        assert!(ok, "no marker, no critical line");
        for (field, value, line) in [
            ("markers", json!(1), "critical journal.unverified_marker:"),
            (
                "markers_unknown",
                json!(1),
                "critical journal.unverified_marker_unknown:",
            ),
            (
                "markers_unread",
                json!(true),
                "critical journal.unverified_marker_unread:",
            ),
            (
                "marker_unwritten",
                json!(1),
                "critical journal.unverified_marker_unwritten:",
            ),
        ] {
            let (lines, ok) = journal_lines(&status(json!({ field: value })), &passed, false);
            assert!(!ok, "{field}: {lines:?}");
            assert!(
                lines.iter().any(|l| l.starts_with(line)),
                "{field}: {lines:?}"
            );
        }
    }
}
