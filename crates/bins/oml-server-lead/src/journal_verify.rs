//! The verification checkpoint (ADR-0002 d7j, decided by the operator on
//! 2026-12-06; #604): every start's chain check, the fork check, the check
//! before a rotation (d7g) and the former-name read (ADR-0091 d4) is one pass
//! per tenant that resumes from the tenant's `journal_verified` row, so its
//! time follows the events written since; and the pre-flight's runs on the
//! running server (d7i), which this module's [`LeadJournalVerifier`] serves
//! to the journal-key routes.
//!
//! A row is trusted only when its signature verifies under the lead's key,
//! or under `journal.previous_public_key` below the rotation that retires it
//! and over an event that key signed;
//! its seq is at most the head's; and the stored event at its seq hashes to
//! its `head_hash`. Any other row is ignored, named in the log, and costs a
//! full check. A check that finds a chain failing at seq `s` deletes the
//! tenant's row at `s` or above.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oml_app::domain::{
    ChainHead, KeySet, Sha256Hash, SignedEnvelope, VerifyError, checkpoint_message,
    key_fingerprint, verify_chain_window, verify_rotation_cross_sig,
};
use oml_app::ed25519_dalek::{Signature, Signer as _, SigningKey, Verifier as _, VerifyingKey};
use oml_app::ports::JournalStore as _;
use oml_pg::{JournalCheckpoint, PgStore};
use oml_transport_http::journal_key::{JournalVerifier, RunOutcome, RunProgress, RunRequest};
use serde_json::{Value, json};
use uuid::Uuid;

/// How many events a long check verifies between two checkpoint writes: a
/// placeholder for the build to measure (ADR-0002 d7j).
pub const CHECKPOINT_EVERY: u64 = 100_000;

/// How often a tenant's long check logs `journal_verify_progress`: a
/// placeholder (ADR-0002 d7j).
pub const PROGRESS_EVERY: Duration = Duration::from_secs(10);

/// How many times a check tries to delete the row above a break it found
/// before it names the failure (ADR-0002 d7j; the note of 2026-12-08, J3).
const INVALIDATE_TRIES: u32 = 3;

/// The events one read pages.
const PAGE: usize = 1024;

/// The most former names a tenant's check keeps one by one.
const NAMES_KEPT: usize = crate::FORMER_NAMES_LISTED;

/// The rules the former-name map reads, by the records that decide them;
/// with the closed list of former event types they make the map's digest,
/// so a change to either is a new `names_map` (ADR-0002 d7j; ADR-0091 d4).
/// A change to the map's rules changes this text.
pub const NAMES_MAP_RULES: &str = "oml-former-names: ADR-0091 d4 rules 1-6; ADR-0093 d4 rule 7";

/// The digest of the running former-name map, as a checkpoint row's
/// `names_map` names it: SHA-256 over [`NAMES_MAP_RULES`] and each former
/// event type with its successor, one per line.
#[must_use]
pub fn names_map_digest() -> String {
    let mut text = String::from(NAMES_MAP_RULES);
    for (former, current) in oml_app::domain::former_names::FORMER_EVENT_TYPES {
        text.push('\n');
        text.push_str(former);
        text.push(' ');
        text.push_str(current);
    }
    Sha256Hash::digest(text.as_bytes()).to_prefixed()
}

/// How a check used the tenant's checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointUse {
    /// Trusted: the check verified from the row's seq on.
    Used,
    /// No row.
    None,
    /// A row the check did not trust, by reason: `signature_unknown`,
    /// `retired_key`, `beyond_head`, `hash_mismatch`, or `full` for a run
    /// that ignores every row.
    Ignored(&'static str),
}

impl CheckpointUse {
    /// The `checkpoint` field of `journal_verify_tenant`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            CheckpointUse::Used => "used",
            CheckpointUse::None => "none",
            CheckpointUse::Ignored(_) => "ignored",
        }
    }
}

/// Why a tenant's chain did not verify.
#[derive(Debug, PartialEq, Eq)]
pub enum ChainFailure {
    /// A tenants row with no chain.
    NoChain,
    /// The store could not be read: nothing is concluded of the chain.
    Unread(String),
    /// The chain fails at `seq`: the row at `seq` or above is deleted.
    Break { seq: u64, error: VerifyError },
}

impl std::fmt::Display for ChainFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChainFailure::NoChain => f.write_str("tenants row with no chain"),
            ChainFailure::Unread(e) => f.write_str(e),
            ChainFailure::Break { error, .. } => write!(f, "{error}"),
        }
    }
}

/// One tenant's check.
#[derive(Debug)]
pub struct TenantCheck {
    pub tenant: Uuid,
    /// The first seq whose signature the check verified.
    pub from_seq: u64,
    pub head_seq: u64,
    /// The events whose signature the check verified.
    pub events: u64,
    /// The events read for former names only, under a row whose
    /// `names_map` is not the running map's.
    pub names_read: u64,
    pub checkpoint: CheckpointUse,
    /// The events the chain held past its checkpoint before the check: the
    /// head's seq where no row was trusted.
    pub behind: u64,
    /// The former names found, the first twenty by seq, type and
    /// name, and their count.
    pub former_names: Vec<String>,
    pub former_count: usize,
    pub write_failures: u64,
    /// A break was found and the row at or above it could not be deleted
    /// (d7j): the next start would trust that row.
    pub invalidate_failed: bool,
    /// The marker of a break the check found could not be written (J6): a
    /// restart would forget the break.
    pub marker_unwritten: bool,
    /// The row a deferring check would write, and whether it replaces
    /// the stored one: the caller writes it with [`ChainVerifier::write`]
    /// once it knows it keeps it (the note of 2026-12-08, J4).
    pub pending: Option<(JournalCheckpoint, bool)>,
    pub ms: u128,
    pub result: Result<ChainHead, ChainFailure>,
}

/// The checkpointed checks of the lead's key (ADR-0002 d7j).
pub struct ChainVerifier<'a> {
    store: &'a PgStore,
    signing: &'a SigningKey,
    previous: Option<VerifyingKey>,
    names_map: String,
    every: u64,
    on_break: Option<&'a (dyn Fn() + Send + Sync)>,
    defer: bool,
    markers: Option<&'a Path>,
}

fn break_seq(error: &VerifyError, window_first: u64) -> u64 {
    match error {
        VerifyError::SeqBroken { expected, .. } => *expected,
        VerifyError::BadGenesis | VerifyError::Empty => 1,
        VerifyError::TenantMixed { seq }
        | VerifyError::BadSignature { seq }
        | VerifyError::HashMismatch { seq }
        | VerifyError::PrevHashMismatch { seq }
        | VerifyError::NotCanonical { seq }
        | VerifyError::FieldMismatch { seq }
        | VerifyError::RotationInvalid { seq, .. } => *seq,
        VerifyError::KeyUnconfirmed { from_seq } => *from_seq,
        VerifyError::GenesisReference(_) | VerifyError::HeadMismatch => window_first,
    }
}

impl<'a> ChainVerifier<'a> {
    /// The checks under `signing`, the lead's key, trusting rows the
    /// configured `previous` key signed below its retiring rotation.
    #[must_use]
    pub fn new(
        store: &'a PgStore,
        signing: &'a SigningKey,
        previous: Option<VerifyingKey>,
    ) -> Self {
        Self {
            store,
            signing,
            previous,
            names_map: names_map_digest(),
            every: CHECKPOINT_EVERY,
            on_break: None,
            defer: false,
            markers: None,
        }
    }

    /// Calls `on_break` the moment a check finds a failing chain, before
    /// it deletes the row above the break and before the caller checks the
    /// next tenant: the running server closes writes there (ADR-0002 d7j;
    /// the note of 2026-12-08, J2).
    #[must_use]
    pub fn on_break(mut self, on_break: &'a (dyn Fn() + Send + Sync)) -> Self {
        self.on_break = Some(on_break);
        self
    }

    /// Checkpoints every `every` events in place of [`CHECKPOINT_EVERY`].
    #[must_use]
    pub fn every(mut self, every: u64) -> Self {
        self.every = every.max(1);
        self
    }

    /// Writes a tenant's chain-unverified marker under `dir`, the server's
    /// `operator.token_dir`, at every break a check finds, before it deletes
    /// the row above it (J6; journal-8).
    #[must_use]
    pub fn markers(mut self, dir: Option<&'a Path>) -> Self {
        self.markers = dir;
        self
    }

    /// Writes no row: each check keeps the last row it would write in
    /// [`TenantCheck::pending`], for d7g's check before a rotation, whose
    /// start may yet be refused `journal_key_changed` and then writes none.
    /// A break's delete is not deferred: a row kept above it would be
    /// trusted by the next start (B5 as the note of 2026-12-08, J4, amends
    /// it).
    #[must_use]
    pub fn deferring(mut self) -> Self {
        self.defer = true;
        self
    }

    /// Writes `row`, or keeps it pending when the verifier defers.
    async fn record(&self, check: &mut TenantCheck, row: JournalCheckpoint, replace: bool) {
        if self.defer {
            check.pending = Some((row, replace));
        } else if !self.write(&row, replace).await {
            check.write_failures += 1;
        }
    }

    /// The running map's digest in place of [`names_map_digest`], as a
    /// build whose map changed would run.
    #[must_use]
    pub fn names_map(mut self, names_map: &str) -> Self {
        names_map.clone_into(&mut self.names_map);
        self
    }

    /// The row the lead signs for `tenant`'s chain verified to `head`.
    #[must_use]
    pub fn checkpoint_row(&self, head: &ChainHead, names_map: &str) -> JournalCheckpoint {
        let message = checkpoint_message(head.tenant_id, head.seq, &head.hash.0, names_map);
        JournalCheckpoint {
            tenant_id: head.tenant_id,
            seq: head.seq,
            head_hash: head.hash.0,
            names_map: names_map.to_owned(),
            signer_key_id: key_fingerprint(&self.signing.verifying_key()),
            sig: self.signing.sign(&message).to_bytes(),
        }
    }

    /// Whether `row` is trusted (d7j, 605-2, 605-12): the stored event at
    /// its seq, or the reason it is ignored.
    async fn trusted(
        &self,
        row: &JournalCheckpoint,
        head: &ChainHead,
        rotations: &[SignedEnvelope],
    ) -> Result<Result<SignedEnvelope, &'static str>, String> {
        let message = checkpoint_message(row.tenant_id, row.seq, &row.head_hash, &row.names_map);
        let sig = Signature::from_bytes(&row.sig);
        let mut by_previous = None;
        if self.signing.verifying_key().verify(&message, &sig).is_err() {
            let Some(previous) = self.previous.filter(|p| p.verify(&message, &sig).is_ok()) else {
                return Ok(Err("signature_unknown"));
            };
            // A retired key vouches for nothing it did not sign: only below
            // the rotation that names it as old, and only over an event it
            // signed. A chain that holds no such rotation, as every tenant
            // created after it, or one whose rotation row was edited out of
            // the index, trusts no row it signed (the note of 2026-12-08,
            // J1).
            let previous_hex = hex(previous.as_bytes());
            let retired_at = rotations.iter().find(|r| {
                r.envelope
                    .payload
                    .get("old_public_key")
                    .and_then(Value::as_str)
                    == Some(previous_hex.as_str())
            });
            if !retired_at.is_some_and(|r| row.seq < r.envelope.seq) {
                return Ok(Err("retired_key"));
            }
            by_previous = Some(previous);
        }
        if row.seq > head.seq {
            return Ok(Err("beyond_head"));
        }
        let event = self
            .store
            .events_range(row.tenant_id, row.seq, 1)
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|e| e.envelope.seq == row.seq);
        match event {
            Some(event) if Sha256Hash::digest(&event.signed_bytes).0 == row.head_hash => {
                if by_previous.is_some_and(|p| p.verify(&event.signed_bytes, &event.sig).is_err()) {
                    return Ok(Err("retired_key"));
                }
                Ok(Ok(event))
            }
            _ => Ok(Err("hash_mismatch")),
        }
    }

    /// Writes `row`, logging `journal_checkpoint_write_failed` when it
    /// cannot: nothing else changes, and the next check verifies more.
    pub async fn write(&self, row: &JournalCheckpoint, replace: bool) -> bool {
        match self.store.write_journal_checkpoint(row, replace).await {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!(
                    event = "journal_checkpoint_write_failed",
                    tenant = %row.tenant_id,
                    seq = row.seq,
                    error = %e,
                    "a journal checkpoint could not be written; the next check verifies more (ADR-0002 d7j)"
                );
                false
            }
        }
    }

    /// One tenant's check under `keys`: from its trusted checkpoint, or from
    /// seq 1 where none is trusted or `full` ignores every row, to the head
    /// read first; writing a row every [`Self::every`] events and at the
    /// head, and deleting the row at the failing seq or above on a break.
    /// `progress` counts the events a run verifies.
    pub async fn check_tenant(
        &self,
        tenant: Uuid,
        keys: &KeySet,
        full: bool,
        progress: Option<&RunProgress>,
    ) -> TenantCheck {
        let started = Instant::now();
        let mut check = TenantCheck {
            tenant,
            from_seq: 1,
            head_seq: 0,
            events: 0,
            names_read: 0,
            checkpoint: CheckpointUse::None,
            behind: 0,
            former_names: Vec::new(),
            former_count: 0,
            write_failures: 0,
            invalidate_failed: false,
            marker_unwritten: false,
            pending: None,
            ms: 0,
            result: Err(ChainFailure::NoChain),
        };
        check.result = self.run_check(&mut check, keys, full, progress).await;
        let delete_from = match &check.result {
            Err(ChainFailure::Break { seq, .. }) => Some(*seq),
            Err(ChainFailure::NoChain) => Some(1),
            _ => None,
        };
        if delete_from.is_some()
            && let Some(on_break) = self.on_break
        {
            on_break();
        }
        if let Some(from) = delete_from {
            check.pending = None;
            // The marker first, whatever the delete then does: a deleted
            // row is validly signed, so a database writer could put it back
            // and the next start would trust it (J6, journal-8).
            if let Some(dir) = self.markers {
                check.marker_unwritten = !mark(dir, tenant, from);
            }
            check.invalidate_failed = !self.invalidate(tenant, from).await;
        }
        check.ms = started.elapsed().as_millis();
        tracing::info!(
            event = "journal_verify_tenant",
            tenant = %tenant,
            from_seq = check.from_seq,
            head_seq = check.head_seq,
            events = check.events,
            ms = u64::try_from(check.ms).unwrap_or(u64::MAX),
            checkpoint = check.checkpoint.as_str(),
            "a tenant's chain checked (ADR-0002 d7j)"
        );
        check
    }

    /// Deletes `tenant`'s row at `from` or above, at the finding of a break
    /// there, tried [`INVALIDATE_TRIES`] times. A delete that still fails
    /// logs `journal_checkpoint_invalidate_failed` and answers false: the
    /// row survives, and the next start would trust it and skip the break,
    /// so doctor names it critical (ADR-0002 d7j; the note of 2026-12-08,
    /// J3).
    async fn invalidate(&self, tenant: Uuid, from: u64) -> bool {
        let mut last = String::new();
        for attempt in 0..INVALIDATE_TRIES {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(100 << attempt)).await;
            }
            match self
                .store
                .delete_journal_checkpoint_from(tenant, from)
                .await
            {
                Ok(_) => return true,
                Err(e) => last = e.to_string(),
            }
        }
        tracing::error!(
            event = "journal_checkpoint_invalidate_failed",
            tenant = %tenant,
            seq = from,
            error = %last,
            "the checkpoint at or above a failing event could not be deleted, and the next start would trust it and skip the break: writes stay closed; do not restart; fix the database fault and run oml doctor --journal-key --full again, which deletes it (ADR-0002 d7j)"
        );
        false
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one pass: the row, the names read, the windows and the head, in the order the check runs them"
    )]
    async fn run_check(
        &self,
        check: &mut TenantCheck,
        keys: &KeySet,
        full: bool,
        progress: Option<&RunProgress>,
    ) -> Result<ChainHead, ChainFailure> {
        let tenant = check.tenant;
        let unread = |e: &dyn std::fmt::Display| ChainFailure::Unread(e.to_string());
        // The head first: every state the check classifies is read after it.
        let head = self
            .store
            .chain_head(tenant)
            .await
            .map_err(|e| unread(&e))?
            .ok_or(ChainFailure::NoChain)?;
        check.head_seq = head.seq;
        check.behind = head.seq;
        let rotations = self
            .store
            .journal_rotations(tenant, head.seq)
            .await
            .map_err(|e| unread(&e))?;
        let row = self
            .store
            .journal_checkpoint(tenant)
            .await
            .map_err(|e| unread(&e))?;
        let mut trusted: Option<(JournalCheckpoint, SignedEnvelope)> = None;
        if let Some(row) = row {
            if full {
                check.checkpoint = CheckpointUse::Ignored("full");
            } else {
                match self
                    .trusted(&row, &head, &rotations)
                    .await
                    .map_err(|e| unread(&e))?
                {
                    Ok(event) => {
                        check.checkpoint = CheckpointUse::Used;
                        check.behind = head.seq - row.seq;
                        trusted = Some((row, event));
                    }
                    Err(reason) => {
                        tracing::warn!(
                            event = "journal_checkpoint_ignored",
                            tenant = %tenant,
                            reason,
                            "a journal checkpoint is not trusted; the chain is verified from seq 1 (ADR-0002 d7j)"
                        );
                        check.checkpoint = CheckpointUse::Ignored(reason);
                    }
                }
            }
        }
        let replace = check.checkpoint != CheckpointUse::Used;
        // A row whose map is not the running map's spares the prefix its
        // signature and hash checks; the prefix is read for names only.
        if let Some((row, _)) = &trusted
            && row.names_map != self.names_map
        {
            let mut next = 1_u64;
            while next <= row.seq {
                let page = self
                    .store
                    .events_range(tenant, next, PAGE)
                    .await
                    .map_err(|e| unread(&e))?;
                if page.is_empty() {
                    break;
                }
                for event in page.iter().filter(|e| e.envelope.seq <= row.seq) {
                    note_names(check, event);
                    check.names_read += 1;
                }
                next += page.len() as u64;
            }
        }
        let names_for = |check: &TenantCheck| {
            if check.former_count == 0 {
                self.names_map.clone()
            } else {
                format!("unmapped:{}", self.names_map)
            }
        };
        let (mut carried, mut next, mut verified) = match trusted {
            Some((row, event)) => {
                check.from_seq = row.seq + 1;
                let verified = ChainHead {
                    tenant_id: tenant,
                    seq: row.seq,
                    hash: Sha256Hash(row.head_hash),
                };
                (Some(event), row.seq + 1, verified)
            }
            None => (
                None,
                1,
                ChainHead {
                    tenant_id: tenant,
                    seq: 0,
                    hash: Sha256Hash::ZERO,
                },
            ),
        };
        let mut last_log = Instant::now();
        while next <= head.seq {
            let mut window: Vec<SignedEnvelope> = carried.take().into_iter().collect();
            let overlap = window.len();
            let first = next;
            while next <= head.seq && ((window.len() - overlap) as u64) < self.every {
                let want = usize::try_from(
                    (head.seq - next + 1).min(self.every - (window.len() - overlap) as u64),
                )
                .unwrap_or(PAGE)
                .min(PAGE);
                let page = self
                    .store
                    .events_range(tenant, next, want)
                    .await
                    .map_err(|e| unread(&e))?;
                let page: Vec<_> = page
                    .into_iter()
                    .filter(|e| e.envelope.seq <= head.seq)
                    .collect();
                if page.is_empty() {
                    break;
                }
                next += page.len() as u64;
                window.extend(page);
                if last_log.elapsed() >= PROGRESS_EVERY {
                    last_log = Instant::now();
                    tracing::info!(
                        event = "journal_verify_progress",
                        tenant = %tenant,
                        from_seq = check.from_seq,
                        verified_seq = verified.seq,
                        head_seq = head.seq,
                        "a tenant's chain check is under way (ADR-0002 d7j)"
                    );
                }
            }
            if window.len() == overlap {
                // The store holds fewer events than its head names.
                return Err(ChainFailure::Break {
                    seq: first,
                    error: VerifyError::HeadMismatch,
                });
            }
            for event in &window[overlap..] {
                note_names(check, event);
            }
            let end = verify_chain_window(&rotations, &window, keys).map_err(|error| {
                ChainFailure::Break {
                    seq: break_seq(&error, first),
                    error,
                }
            })?;
            let counted = (window.len() - overlap) as u64;
            check.events += counted;
            if let Some(progress) = progress {
                progress.events.fetch_add(counted, Ordering::SeqCst);
            }
            verified = end;
            if end.seq < head.seq {
                let row = self.checkpoint_row(&end, &names_for(check));
                self.record(check, row, replace).await;
            }
            carried = window.pop();
        }
        if verified != head {
            return Err(ChainFailure::Break {
                seq: head.seq.min(verified.seq + 1).max(1),
                error: VerifyError::HeadMismatch,
            });
        }
        let row = self.checkpoint_row(&head, &names_for(check));
        self.record(check, row, replace).await;
        Ok(head)
    }
}

/// Writes `tenant`'s marker under `dir`, logging it by the tenant alone;
/// false, logged `journal_unverified_marker_unwritten`, where it cannot
/// (J6).
fn mark(dir: &Path, tenant: Uuid, seq: u64) -> bool {
    match write_marker(dir, tenant, seq) {
        Ok(()) => {
            tracing::error!(
                event = "journal_unverified_marker_written",
                tenant = %tenant,
                seq,
                "a chain-unverified marker written: every start keeps writes closed until a passing oml doctor --journal-key --full removes it (ADR-0002 d7j, J6)"
            );
            true
        }
        Err(kind) => {
            tracing::error!(
                event = "journal_unverified_marker_unwritten",
                tenant = %tenant,
                seq,
                error = %kind,
                "the chain-unverified marker could not be written, so a restart would trust the checkpoint above the break: writes stay closed for this process; do not restart; fix operator.token_dir and run oml doctor --journal-key --full again (ADR-0002 d7j, J6)"
            );
            false
        }
    }
}

/// Counts and keeps the former names `event` still holds once read
/// through the map (ADR-0091 d4).
fn note_names(check: &mut TenantCheck, event: &SignedEnvelope) {
    let envelope = &event.envelope;
    for name in oml_app::domain::former_names::unmapped_former_names(
        &envelope.event_type,
        &envelope.payload,
    ) {
        check.former_count += 1;
        if check.former_names.len() < NAMES_KEPT {
            check.former_names.push(format!(
                "tenant {} seq {} {} names {name:?}",
                check.tenant, envelope.seq, envelope.event_type
            ));
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The suffix of a tenant's chain-unverified marker under
/// `operator.token_dir` (the note of 2026-12-08 on ADR-0002, J6).
pub const MARKER_SUFFIX: &str = ".chain_unverified";

/// The file `tenant`'s chain-unverified marker is written to under `dir`.
#[must_use]
pub fn marker_path(dir: &Path, tenant: Uuid) -> PathBuf {
    dir.join(format!("{tenant}{MARKER_SUFFIX}"))
}

/// Writes `tenant`'s chain-unverified marker under `dir`, for a break a
/// check found at `seq` (J6; journal-8): mode 0600 in
/// a 0700 directory, written beside its final name and renamed, so a start
/// reads it whole or not at all. It holds the tenant id and the seq.
///
/// # Errors
///
/// The directory or the file cannot be written, named by the I/O error's
/// kind alone: no path is in the reason, which the log carries.
pub fn write_marker(dir: &Path, tenant: Uuid, seq: u64) -> Result<(), String> {
    let kind = |e: std::io::Error| e.kind().to_string();
    std::fs::create_dir_all(dir).map_err(kind)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(kind)?;
    }
    let staged = dir.join(format!("{tenant}{MARKER_SUFFIX}.new"));
    let _ = std::fs::remove_file(&staged);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    {
        use std::io::Write as _;
        let mut file = options.open(&staged).map_err(kind)?;
        file.write_all(format!("tenant {tenant}\nseq {seq}\n").as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(kind)?;
    }
    std::fs::rename(&staged, marker_path(dir, tenant)).map_err(|e| {
        let _ = std::fs::remove_file(&staged);
        kind(e)
    })
}

/// The chain-unverified markers under a directory (J6): the tenants they
/// name, and the count of marker files whose name is no tenant id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Markers {
    pub tenants: Vec<Uuid>,
    pub unparsed: u64,
}

impl Markers {
    /// Every marker file found.
    #[must_use]
    pub fn count(&self) -> u64 {
        self.tenants.len() as u64 + self.unparsed
    }

    /// The markers naming no tenant of `known`, the unparsed ones included.
    #[must_use]
    pub fn unknown(&self, known: &[Uuid]) -> u64 {
        self.tenants.iter().filter(|t| !known.contains(t)).count() as u64 + self.unparsed
    }
}

/// The markers under `dir`; a directory that does not exist holds none.
///
/// # Errors
///
/// The directory cannot be read, named by the I/O error's kind.
pub fn read_markers(dir: &Path) -> Result<Markers, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Markers::default()),
        Err(e) => return Err(e.kind().to_string()),
    };
    let mut markers = Markers::default();
    for entry in entries {
        let entry = entry.map_err(|e| e.kind().to_string())?;
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(MARKER_SUFFIX)) else {
            continue;
        };
        match Uuid::parse_str(stem) {
            Ok(tenant) => markers.tenants.push(tenant),
            Err(_) => markers.unparsed += 1,
        }
    }
    markers.tenants.sort_unstable();
    Ok(markers)
}

/// What a start found of the markers (J6), for its writes-open state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarkerFinding {
    pub markers: u64,
    pub unknown: u64,
    /// The directory could not be read: writes stay closed.
    pub unread: bool,
}

impl MarkerFinding {
    /// Whether the start keeps writes closed as `chain_unverified`.
    #[must_use]
    pub fn closes(&self) -> bool {
        self.markers > 0 || self.unread
    }
}

/// The start's read of the markers under `dir`, before it opens writes:
/// each named in the log by its tenant alone, with whether the start found
/// that tenant (J6).
#[must_use]
pub fn start_markers(dir: &Path, tenants: &[Uuid]) -> MarkerFinding {
    match read_markers(dir) {
        Ok(markers) => {
            for tenant in &markers.tenants {
                tracing::error!(
                    event = "journal_unverified_marker",
                    tenant = %tenant,
                    known = tenants.contains(tenant),
                    "a chain-unverified marker: a check found a break, so writes stay closed until a passing oml doctor --journal-key --full removes the marker (ADR-0002 d7j, J6)"
                );
            }
            if markers.unparsed > 0 {
                tracing::error!(
                    event = "journal_unverified_marker",
                    unparsed = markers.unparsed,
                    "chain-unverified markers whose name is no tenant id: writes stay closed until the operator removes them (ADR-0002 d7j, J6)"
                );
            }
            MarkerFinding {
                markers: markers.count(),
                unknown: markers.unknown(tenants),
                unread: false,
            }
        }
        Err(kind) => {
            tracing::error!(
                event = "journal_unverified_markers_unread",
                error = %kind,
                "the chain-unverified markers could not be read, so writes stay closed; fix operator.token_dir and restart (ADR-0002 d7j, J6)"
            );
            MarkerFinding {
                markers: 0,
                unknown: 0,
                unread: true,
            }
        }
    }
}

/// What the start's checks found of the checkpoints: the rows ignored by
/// reason, the most events any chain held past its checkpoint, and the rows
/// that could not be written, for doctor's `journal.checkpoint_*` lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckpointStats {
    pub ignored: BTreeMap<&'static str, u64>,
    pub behind: u64,
    pub write_failed: u64,
    /// Rows above a break the start found that it could not delete (J3).
    pub invalidate_failed: u64,
    /// Markers of those deletes the start could not write (J6).
    pub marker_unwritten: u64,
}

impl CheckpointStats {
    fn add(&mut self, check: &TenantCheck) {
        if let CheckpointUse::Ignored(reason) = check.checkpoint
            && reason != "full"
        {
            *self.ignored.entry(reason).or_default() += 1;
        }
        self.behind = self.behind.max(check.behind);
        self.write_failed += check.write_failures;
        self.invalidate_failed += u64::from(check.invalidate_failed);
        self.marker_unwritten += u64::from(check.marker_unwritten);
    }

    /// The counts as the status route answers them.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "ignored": self.ignored,
            "behind": self.behind,
            "write_failed": self.write_failed,
            "invalidate_failed": self.invalidate_failed,
        })
    }
}

/// The start's journal checks over every tenant (ADR-0002 d7, d7j; ADR-0091
/// d4): each chain from its trusted checkpoint, under the lead's key and the
/// rotations in it; the fork check's result, the former-names check's, the
/// checkpoint counts and each tenant's check.
pub struct JournalChecks {
    pub fork: Result<(), String>,
    pub former_names: Result<(), String>,
    pub stats: CheckpointStats,
    pub tenants: Vec<TenantCheck>,
}

/// [`JournalChecks`] for `tenants`, as the lead's start runs them, logging
/// `journal_verify_done`.
pub async fn startup_checks(verifier: &ChainVerifier<'_>, tenants: &[Uuid]) -> JournalChecks {
    let started = Instant::now();
    let keys = KeySet::new(vec![verifier.signing.verifying_key()]);
    let mut failures = Vec::new();
    let mut unread = Vec::new();
    let mut found: Vec<String> = Vec::new();
    let mut count = 0_usize;
    let mut stats = CheckpointStats::default();
    let mut checks = Vec::with_capacity(tenants.len());
    let mut events = 0_u64;
    for tenant in tenants {
        let check = verifier.check_tenant(*tenant, &keys, false, None).await;
        stats.add(&check);
        events += check.events;
        count += check.former_count;
        for name in &check.former_names {
            if found.len() < crate::FORMER_NAMES_LISTED {
                found.push(name.clone());
            }
        }
        match &check.result {
            Ok(_) => {}
            Err(ChainFailure::Unread(e)) => {
                unread.push(format!("tenant {tenant}: {e}"));
                failures.push(format!("tenant {tenant}: {e}"));
            }
            Err(e) => failures.push(format!("tenant {tenant}: {e}")),
        }
        checks.push(check);
    }
    tracing::info!(
        event = "journal_verify_done",
        tenants = tenants.len(),
        events,
        ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "every tenant's chain checked (ADR-0002 d7j)"
    );
    let fork = if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    };
    let former_names = if !unread.is_empty() {
        Err(format!(
            "journal_unmapped_former_name: the journal could not be read ({})",
            unread.join("; ")
        ))
    } else if count == 0 {
        Ok(())
    } else {
        let more = count.saturating_sub(found.len());
        Err(format!(
            "journal_unmapped_former_name: {count} former names the former-name map does not cover ({}{}) (ADR-0091 d4)",
            found.join("; "),
            if more > 0 {
                format!("; and {more} more")
            } else {
                String::new()
            }
        ))
    };
    JournalChecks {
        fork,
        former_names,
        stats,
        tenants: checks,
    }
}

/// What the start found of each chain's key (ADR-0002 d7b to d7d), for the
/// status route's `chains`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyChains {
    pub current: u64,
    pub rotated_at_start: u64,
    pub refused: u64,
}

/// The journal verifier the pre-flight and status routes run on the running
/// lead (ADR-0002 d7i): its key, what its start found, and runs over every
/// tenant enumerated when the run starts.
pub struct LeadJournalVerifier {
    store: PgStore,
    signing: SigningKey,
    previous: Option<VerifyingKey>,
    chains: KeyChains,
    stats: CheckpointStats,
    every: u64,
    /// The server's `operator.token_dir`, where the chain-unverified
    /// markers live (J6), and the tenants the last enumeration found.
    markers: Option<PathBuf>,
    known: Mutex<Vec<Uuid>>,
    /// Markers this process could not write, the start's and the runs'.
    marker_unwritten: AtomicU64,
}

impl LeadJournalVerifier {
    /// The verifier over `store` under `signing`, reporting `chains` and
    /// `stats` from the start.
    #[must_use]
    pub fn new(
        store: PgStore,
        signing: SigningKey,
        previous: Option<VerifyingKey>,
        chains: KeyChains,
        stats: CheckpointStats,
    ) -> Self {
        let marker_unwritten = AtomicU64::new(stats.marker_unwritten);
        Self {
            store,
            signing,
            previous,
            chains,
            stats,
            every: CHECKPOINT_EVERY,
            markers: None,
            known: Mutex::new(Vec::new()),
            marker_unwritten,
        }
    }

    /// Keeps the chain-unverified markers under `dir`, the server's
    /// `operator.token_dir`, for `tenants`, the ones its start found: a run
    /// writes one where a delete above a break fails, and a passing full
    /// run removes those of the tenants it verified (J6).
    #[must_use]
    pub fn markers(mut self, dir: Option<PathBuf>, tenants: Vec<Uuid>) -> Self {
        self.markers = dir;
        self.known = Mutex::new(tenants);
        self
    }

    /// Removes the markers of `verified`, the tenants a passing full run
    /// verified; a marker naming any other stays (J6).
    fn clear_markers(&self, verified: &[Uuid]) {
        let Some(dir) = &self.markers else { return };
        let markers = match read_markers(dir) {
            Ok(markers) => markers,
            Err(kind) => {
                tracing::error!(
                    event = "journal_unverified_markers_unread",
                    error = %kind,
                    "the chain-unverified markers could not be read, so a passing full run removed none (ADR-0002 d7j, J6)"
                );
                return;
            }
        };
        for tenant in markers.tenants.iter().filter(|t| verified.contains(t)) {
            match std::fs::remove_file(marker_path(dir, *tenant)) {
                Ok(()) => tracing::info!(
                    event = "journal_unverified_marker_removed",
                    tenant = %tenant,
                    "a passing full run removed the tenant's chain-unverified marker; writes reopen at the next start (ADR-0002 d7j, J6)"
                ),
                Err(e) => tracing::error!(
                    event = "journal_unverified_marker_unremoved",
                    tenant = %tenant,
                    error = %e.kind(),
                    "a passing full run could not remove the tenant's chain-unverified marker, so the next start keeps writes closed (ADR-0002 d7j, J6)"
                ),
            }
        }
    }

    /// The status route's marker counts (J6): on disk now, of those naming
    /// no tenant the server holds, whether the directory could be read,
    /// and the markers this process could not write.
    fn marker_status(&self) -> Value {
        let (markers, unknown, unread) = match &self.markers {
            None => (0, 0, false),
            Some(dir) => match read_markers(dir) {
                Ok(markers) => {
                    let known = self.known.lock().map(|k| k.clone()).unwrap_or_default();
                    (markers.count(), markers.unknown(&known), false)
                }
                Err(_) => (0, 0, true),
            },
        };
        json!({
            "markers": markers,
            "markers_unknown": unknown,
            "markers_unread": unread,
            "marker_unwritten": self.marker_unwritten.load(Ordering::SeqCst),
        })
    }

    /// Checkpoints every `every` events in place of [`CHECKPOINT_EVERY`].
    #[must_use]
    pub fn every(mut self, every: u64) -> Self {
        self.every = every;
        self
    }

    async fn run_inner(
        &self,
        request: RunRequest,
        progress: Arc<RunProgress>,
        on_break: Arc<dyn Fn() + Send + Sync>,
    ) -> RunOutcome {
        let lead = self.signing.verifying_key();
        let failed = |detail: &str, break_found: bool| RunOutcome::Failed {
            detail: detail.to_owned(),
            break_found,
        };
        // What the restart will check, against the key the running lead
        // holds (d7i).
        if let Some(rotation) = &request.rotation {
            if rotation.previous_public_key != lead {
                return failed("previous_key_mismatch", false);
            }
            if verify_rotation_cross_sig(
                &lead,
                &rotation.new_public_key,
                &rotation.previous_key_cross_sig,
            )
            .is_err()
            {
                return failed("cross_sig_invalid", false);
            }
            if rotation.new_public_key == lead {
                return failed("same_key", false);
            }
        }
        let tenants = match crate::enumerate_tenants(self.store.pool()).await {
            Ok(tenants) => tenants,
            Err(e) => {
                tracing::error!(event = "journal_verify_unread", error = %e, "the journal verification could not enumerate the tenants");
                return failed("journal_unread", false);
            }
        };
        progress.total.store(tenants.len() as u64, Ordering::SeqCst);
        if let Ok(mut known) = self.known.lock() {
            known.clone_from(&tenants);
        }
        let verifier = ChainVerifier::new(&self.store, &self.signing, self.previous)
            .every(self.every)
            .on_break(&*on_break)
            .markers(self.markers.as_deref());
        let keys = KeySet::new(vec![lead]);
        let started = Instant::now();
        let (mut broke, mut unread, mut events) = (false, false, 0_u64);
        for tenant in &tenants {
            let check = verifier
                .check_tenant(*tenant, &keys, request.full, Some(&progress))
                .await;
            events += check.events;
            if check.invalidate_failed {
                progress.invalidate_failed.fetch_add(1, Ordering::SeqCst);
            }
            if check.marker_unwritten {
                self.marker_unwritten.fetch_add(1, Ordering::SeqCst);
            }
            match &check.result {
                Ok(_) => {
                    progress.verified.fetch_add(1, Ordering::SeqCst);
                }
                Err(ChainFailure::Unread(e)) => {
                    unread = true;
                    tracing::error!(event = "journal_verify_unread", tenant = %tenant, error = %e, "a tenant's chain could not be read");
                }
                Err(e) => {
                    broke = true;
                    tracing::error!(
                        event = "journal_chain_unverified",
                        tenant = %tenant,
                        error = %e,
                        "a journal verification found an event that does not verify (ADR-0002 d7j)"
                    );
                }
            }
        }
        tracing::info!(
            event = "journal_verify_done",
            tenants = tenants.len(),
            events,
            ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "every tenant's chain checked (ADR-0002 d7i)"
        );
        if broke {
            let detail = if request.rotation.is_some() {
                "previous_chain_unverified"
            } else {
                oml_transport_http::journal_key::CHAIN_UNVERIFIED
            };
            failed(detail, true)
        } else if unread {
            failed("journal_unread", false)
        } else {
            // Only a passing full run vouches for every chain from seq 1,
            // so only it removes a marker (J6).
            if request.full {
                self.clear_markers(&tenants);
            }
            RunOutcome::Passed
        }
    }
}

/// `base` with `more`'s members added.
fn merged(mut base: Value, more: Value) -> Value {
    if let (Some(base), Value::Object(more)) = (base.as_object_mut(), more) {
        base.extend(more);
    }
    base
}

impl JournalVerifier for LeadJournalVerifier {
    fn status(&self) -> Value {
        let lead = self.signing.verifying_key();
        json!({
            "key_id": key_fingerprint(&lead),
            "public_key": hex(lead.as_bytes()),
            "chains": {
                "current": self.chains.current,
                "rotated_at_start": self.chains.rotated_at_start,
                "refused": self.chains.refused,
            },
            "checkpoints": merged(self.stats.to_json(), self.marker_status()),
        })
    }

    fn run<'a>(
        &'a self,
        request: RunRequest,
        progress: Arc<RunProgress>,
        on_break: Arc<dyn Fn() + Send + Sync>,
    ) -> Pin<Box<dyn Future<Output = RunOutcome> + Send + 'a>> {
        Box::pin(self.run_inner(request, progress, on_break))
    }
}
