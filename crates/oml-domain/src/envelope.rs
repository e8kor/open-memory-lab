//! The signed event envelope — the nine signed fields of
//! `docs/data/chain-format.md` with their canonical encodings, plus the
//! event-type spellings of `docs/data/event-catalog.md`.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::jcs::{self, JcsError};

/// Event-type spellings, exactly as `docs/data/event-catalog.md` names them.
/// The PoC's M1 slice emits these; the catalog holds the rest.
pub mod event_types {
    /// First event of every tenant chain (chain-format.md genesis rule).
    pub const TENANT_GENESIS: &str = "tenant.genesis";
    /// Tenant creation in the reserved provider tenant's chain.
    pub const TENANT_CREATED: &str = "tenant.created";
    /// New workspace node under an existing parent.
    pub const WORKSPACE_CREATE: &str = "workspace.create";
    /// A person's key set a workspace's mode; `standard` on an in-progress
    /// root is its commit (ADR-0030 d1, d6).
    pub const WORKSPACE_MODE_SET: &str = "workspace.mode_set";
    /// A workspace now names another crew record (ADR-0026 d8).
    pub const WORKSPACE_CREW_UPDATED: &str = "workspace.crew_updated";
    /// A person's key imported a bundle into an in-progress workspace: the
    /// manifest digest, the outcome counts, whether the signature was
    /// authenticated and allow_older, and the upload's digest (ADR-0084
    /// d11, d15).
    pub const WORKSPACE_IMPORTED: &str = "workspace.imported";
    /// A forward ladder step proposed by a reviewer or admin; pending until
    /// a second identity ratifies it (ADR-0009 d3).
    pub const WORKSPACE_STATUS_PROPOSED: &str = "workspace.status_proposed";
    /// The ratification of a pending `workspace.status_proposed` by a second
    /// identity, with the policy snapshot (ADR-0009 d3, d4).
    pub const WORKSPACE_STATUS_TRANSITION: &str = "workspace.status_transition";
    /// A named crew record, created by an admin (ADR-0026 d8).
    pub const CREW_CREATED: &str = "crew.created";
    /// A crew record's charter URI or external manager, corrected by an
    /// admin, the full new values; never its name (ADR-0026 d8).
    pub const CREW_UPDATED: &str = "crew.updated";
    /// Key issuance without its value (show-once ceremony).
    pub const KEY_ISSUED: &str = "key.issued";
    /// One grant on an issued key; its seq is the grant's epoch (ADR-0025 d2).
    pub const GRANT_ISSUED: &str = "grant.issued";
    /// A global per-key denial, deny-wins; its seq is the denial's epoch
    /// (ADR-0025 d2).
    pub const KEY_DENIED: &str = "key.denied";
    /// A global per-key denial lifted; its seq is the lift's epoch, and the
    /// denial row stays as history. The lead lifts every denial on an admin
    /// key in the commit that names its chain (ADR-0026 d11, rule 5).
    pub const KEY_DENIAL_LIFTED: &str = "key.denial_lifted";
    /// A key's revocation; journalled for a key whose issuance failed after
    /// its `key.issued` (ADR-0025 d2, reason `issuance_incomplete`).
    pub const KEY_REVOKED: &str = "key.revoked";
    /// A grant an admin act added, revoked by the decline of that act
    /// (ADR-0097 d10, the operator's decision of 2026-11-27).
    pub const GRANT_REVOKED: &str = "grant.revoked";
    /// A key authenticates nothing for now: an act against its admin
    /// person is open, or it stood unlinked at the upgrade (ADR-0097 d8,
    /// d21).
    pub const KEY_SUSPENDED: &str = "key.suspended";
    /// A suspension ends: the act against an admin was settled reversed, or
    /// the unlinked key's link was accepted (ADR-0097 d8, d21, d22).
    pub const KEY_SUSPENSION_LIFTED: &str = "key.suspension_lifted";
    /// An admin key set another key's expiry and request rate: both values
    /// as they stand after the change (ADR-0079 d5).
    pub const KEY_LIMITS_SET: &str = "key.limits_set";
    /// A key's binding changed: `{key_id, from, to, by_kind}`, widened by
    /// its issuer or its own person, narrowed by an admin, never by the key
    /// itself (ADR-0085 d7).
    pub const KEY_BINDING_SET: &str = "key.binding_set";
    /// An admin key converted itself into a `maintenance` key in place,
    /// keeping its id and hash: `{key_id, from: admin, to: maintenance}`
    /// (ADR-0097 d18).
    pub const KEY_CONVERTED: &str = "key.converted";
    /// A key's default workspace is set: a pending issuance's confirmation
    /// names the workspace it creates as the key's default (ADR-0097 d30,
    /// the operator's decision of 2026-11-27).
    pub const KEY_DEFAULT_SET: &str = "key.default_set";
    /// A key got a new value; the previous one works until
    /// `previous_valid_until`, or stopped at once (ADR-0096 d13).
    pub const KEY_ROTATED: &str = "key.rotated";
    /// An admin key linked a tenant key used by a person to that person's
    /// sign-in; the key acts for them once they accept it, or at once for
    /// the bootstrap's link, which the person makes (ADR-0085 d16, the
    /// operator's decision of 2026-11-19).
    pub const KEY_LINKED_PERSON: &str = "key.linked_person";
    /// An admin key ended that link, or withdrew one still pending
    /// (ADR-0085 d16).
    pub const KEY_UNLINKED_PERSON: &str = "key.unlinked_person";
    /// The person a console admin's link names accepted it from their own
    /// console session; the key acts for them from this event on
    /// (ADR-0085 d16, the operator's decision of 2026-11-19).
    pub const KEY_LINK_ACCEPTED: &str = "key.link_accepted";
    /// A disabled person's linked key passed to a successor, paused until
    /// rotated, or returned by a reversed disable of an admin person:
    /// `{key_id, from_user, to_user, act_id, paused, cause?}` (ADR-0097,
    /// amendment of 2026-12-05, S6, S11).
    pub const KEY_RELINKED: &str = "key.relinked";
    /// An agent or service key a disabled person issued now has the
    /// successor as its issuer person, or the restored person again:
    /// `{key_id, from_user, to_user, act_id, cause?}` (S1(b), S6, S11).
    pub const KEY_ISSUER_RELINKED: &str = "key.issuer_relinked";
    /// The successor keeps a key a `relinked_keys` notice names that is not
    /// paused: `{notice_id, key_id, kept_by}` (S8).
    pub const NOTICE_KEY_KEPT: &str = "notice.key_kept";
    /// A key with a submitter grant submits a memory; held on arrival.
    pub const SUBMISSION_REMEMBER: &str = "submission.remember";
    /// A derived claim with its lineage; a supersession whose successor is
    /// a `derived_fact` journals it too (ADR-0025 d10).
    pub const SUBMISSION_LEARN: &str = "submission.learn";
    /// Approving verdict from a valid serve.
    pub const REVIEW_APPROVE: &str = "review.approve";
    /// Rejecting verdict from a valid serve — the act behind "rejected".
    pub const REVIEW_REJECT: &str = "review.reject";
    /// The act that finds the review policy satisfied.
    pub const REVIEW_RATIFY: &str = "review.ratify";
    /// A reviewer(propose) key proposes a labelled claim↔claim edge; pending,
    /// it confers nothing (event-catalog.md, claim-edge family).
    pub const CLAIM_EDGE_PROPOSED: &str = "claim_edge.proposed";
    /// A claim proposed into a workspace's brief (ADR-0046 d7).
    pub const BRIEF_EDGE_PROPOSED: &str = "brief_edge.proposed";
    /// Ratified content becomes readable by others.
    pub const LIFECYCLE_PROMOTE: &str = "lifecycle.promote";
    /// A promoted supersession takes the tip from the version it replaces.
    pub const LIFECYCLE_SUPERSEDE: &str = "lifecycle.supersede";
    /// A statement that a promoted version's anchored span was compared
    /// with its source at a commit; it changes no text and no anchor and
    /// moves nothing through review (ADR-0057 d5, d18).
    pub const SOURCE_CHECKED: &str = "source.checked";
    /// A held version's author retracts it unreviewed: the version is kept
    /// as `withdrawn` with its text and leaves every review queue; no
    /// verdict is recorded (ADR-0083 d13).
    pub const MEMORY_WITHDRAWN: &str = "memory.withdrawn";
    /// An admin's `rescan --record-held` read held versions under the
    /// server's rule set: the rule set and each version's findings, an empty
    /// list when there are none, never the text (ADR-0065 d13, d15;
    /// ADR-0074 d28).
    pub const SCAN_FINDINGS_RECORDED: &str = "scan.findings_recorded";
    /// Crypto-shredding erasure (vector 3 of chain-format.md); since
    /// ADR-0089 d16 it names every version of one claim.
    pub const LIFECYCLE_ERASE: &str = "lifecycle.erase";
    /// A promoted version stops being served and the latest earlier
    /// promoted, non-demoted version of its claim is the tip again, or none
    /// is (ADR-0089 d16; ADR-0009 d5).
    pub const LIFECYCLE_DEMOTE: &str = "lifecycle.demote";
    /// Deployment signing-key rotation, first event the new key signs.
    pub const SYSTEM_SIGNING_KEY_ROTATED: &str = "system.signing_key_rotated";
    /// The names of a chain's rows that predate names, and the crew records
    /// made from their crew objects, journalled once per chain by the lead
    /// (ADR-0026 d11).
    pub const SYSTEM_NAMES_ASSIGNED: &str = "system.names_assigned";
    /// A connect code minted for a connector key: its id and expiry, never
    /// the code nor its digest; the commit voids the key's codes from which
    /// no connection opened (ADR-0031 d8).
    pub const CONNECTION_CODE_ISSUED: &str = "connection.code_issued";
    /// A connection opens at the token exchange and replaces the key's
    /// earlier open connection in the same commit (ADR-0031 d7, d12).
    /// A connect code voided by the decline of the admin act that minted
    /// it (ADR-0097 d10, the operator's decision of 2026-11-27).
    pub const CONNECTION_CODE_VOIDED: &str = "connection.code_voided";
    pub const CONNECTION_OPENED: &str = "connection.opened";
    /// A connection ends, by an admin or a reuse; the commit voids the
    /// key's codes from which no connection opened (ADR-0031 d8, d12).
    pub const CONNECTION_REVOKED: &str = "connection.revoked";
    /// An email joins the tenant's web allowlist: its digest, never the
    /// address, the user it signs in as and its admin flag (ADR-0045 d2).
    pub const WEB_EMAIL_ALLOWED: &str = "web.email_allowed";
    /// An allowlist entry's user or admin flag changes; the commit ends the
    /// entry's sessions (ADR-0045 d2, d5).
    pub const WEB_EMAIL_CHANGED: &str = "web.email_changed";
    /// An email leaves the allowlist; the commit ends its sessions, and the
    /// user's agent keys keep working (ADR-0045 d2, d13).
    pub const WEB_EMAIL_REMOVED: &str = "web.email_removed";
    /// The person a pending allowlist entry names accepted it from a
    /// console session they already had; the email signs in from this
    /// event on (ADR-0045 d2's note of 2026-11-19, the operator's
    /// decision).
    pub const WEB_EMAIL_ACCEPTED: &str = "web.email_accepted";
    /// A person signed up in open mode: the entry's email digest, the drawn
    /// user, the provider and the terms version they accepted (ADR-0068 d2).
    pub const WEB_SIGNED_UP: &str = "web.signed_up";
    /// An admin set or cleared one person's quota (ADR-0068 d5).
    pub const WEB_QUOTA_SET: &str = "web.quota_set";
    /// An admin set an account's quota profile and its overrides, replacing
    /// the ones it had (ADR-0071 d5).
    pub const ACCOUNT_PROFILE_SET: &str = "account.profile_set";
    /// An admin disabled a person: their entries and sessions end and
    /// their agent keys are cut off (ADR-0068 d8).
    pub const WEB_USER_DISABLED: &str = "web.user_disabled";
    /// A disabled person's entries sign in again: the contest of an act
    /// against an admin that disabled them, or its reversal (ADR-0097 d8).
    pub const WEB_USER_ENABLED: &str = "web.user_enabled";
    /// A person asked for their account to be deleted (ADR-0068 d6).
    pub const WEB_DELETION_REQUESTED: &str = "web.deletion_requested";
    /// An admin closed a deletion request by disabling the person; the
    /// bytes wait for erasure (ADR-0068 d6).
    pub const WEB_DELETION_CLOSED: &str = "web.deletion_closed";
    /// An admin key read memories' text and attribution: the ids served,
    /// the investigation it read under and, for a search, a digest of the
    /// query, never either text (ADR-0045 d21; ADR-0089 d10).
    pub const MEMORY_ADMIN_READ: &str = "memory.admin_read";
    /// An admin key opened an investigation: its id and its reason, in
    /// clear (ADR-0089 d10, d15).
    pub const ADMIN_INVESTIGATION_OPENED: &str = "admin.investigation_opened";
    /// An admin key closed its investigation (ADR-0089 d10).
    pub const ADMIN_INVESTIGATION_CLOSED: &str = "admin.investigation_closed";
    /// An admin's fix: its act, targets, reason and `loosens_guardrail`,
    /// and the ids of the lifecycle events it caused (ADR-0089 d3, d16).
    pub const ADMIN_FIX: &str = "admin.fix";
    /// One admin act's envelope (ADR-0097 d2): `act_id`, `act`, `class`,
    /// `target`, `reason`, `actor_person`, `state`, `confirmed_by_person`,
    /// `sole_admin` and `cause`, journalled in the commit of its effect and
    /// again, with the same `act_id`, at each change of its state.
    pub const ADMIN_ACT: &str = "admin.act";
    /// A notice written to the persons an act concerns, in the act's own
    /// commit (ADR-0097 d20).
    pub const NOTICE_WRITTEN: &str = "notice.written";
    /// A person dismissed a notice of their own (ADR-0097 d20).
    pub const NOTICE_DISMISSED: &str = "notice.dismissed";
    /// A person keeps an imported version whose source was erased, on
    /// purpose, clearing its erasure notice (ADR-0084 d13; decision 8 of
    /// 2026-11-29).
    pub const IMPORT_ERASURE_NOTICE_KEPT: &str = "import.erasure_notice_kept";
    /// The operator settled a frozen dispute from the host: the contested
    /// act confirmed or reversed, and nothing else (ADR-0097 d19).
    pub const OPERATOR_SETTLEMENT: &str = "operator.settlement";
    /// The operator asked to recover a dormant tenant from the host: the
    /// recovery's id, the admin person it names, the address's digest and
    /// the 30 days it read (ADR-0097 d19, answers 21, 22, 24).
    pub const OPERATOR_RECOVERY_REQUESTED: &str = "operator.recovery_requested";
    /// The server's sweep completed a recovery 72 hours after its request
    /// with no admin sign-in: the window and the admin keys it revoked
    /// (ADR-0097 d19, answer 22). One per request.
    pub const OPERATOR_RECOVERY: &str = "operator.recovery";
    /// An admin sign-in within the 72 hours cancelled a recovery (ADR-0097
    /// d19, answer 22).
    pub const OPERATOR_RECOVERY_CANCELLED: &str = "operator.recovery_cancelled";
    /// A person confirmed an admin's fix (ADR-0089 d8).
    pub const ADMIN_FIX_CONFIRMED: &str = "admin.fix_confirmed";
    /// A person reverted an admin's fix (ADR-0089 d8).
    pub const ADMIN_FIX_REVERTED: &str = "admin.fix_reverted";
    /// A person's key exported a workspace as a bundle: the manifest
    /// digest, the mode, the counts and the recipients' fingerprints, never
    /// a line of content (ADR-0084 d10).
    pub const WORKSPACE_EXPORTED: &str = "workspace.exported";
    /// The admin act that sets the tenant's export policy took effect
    /// (ADR-0084 d10, I9's note of 2026-12-03): `{policy, from, by_key_id,
    /// act_id}`.
    pub const TENANT_EXPORT_POLICY_SET: &str = "tenant.export_policy_set";
    /// The admin act that allows one workspace's export under `own_root`
    /// took effect (ADR-0084 d10): `{workspace_id, until, from, by_key_id,
    /// act_id}`; `from` is the allowance it replaced, `null` for none.
    pub const EXPORT_ALLOWANCE_SET: &str = "export.allowance_set";
    /// An admin key set the tenant's default search pipeline, or cleared
    /// it to follow the deployment's (ADR-0049 d4).
    pub const SEARCH_DEFAULT_SET: &str = "search.default_set";
    /// An admin key turned the tenant's recall query text on or off
    /// (ADR-0054 d3).
    pub const TELEMETRY_SETTINGS_SET: &str = "telemetry.settings_set";
    /// A tenant admin set the tenant's federation policy: `enabled`,
    /// `default_sources` and `max_sources` (ADR-0072 d5).
    pub const FEDERATION_POLICY_SET: &str = "federation.policy_set";
    /// A person's reviewer key or a tenant admin set a workspace's federation
    /// field, `accept_federated` (ADR-0072 d5).
    pub const WORKSPACE_FEDERATION_SET: &str = "workspace.federation_set";
    /// The admin act that sets or clears a workspace's `public` flag took
    /// effect (ADR-0098 d9): `{workspace_id, value, act_id, from}`.
    pub const WORKSPACE_PUBLIC_SET: &str = "workspace.public_set";
    /// One person's reviewer key cut a release candidate (ADR-0085 d1, D3):
    /// `{release_id, workspace_id, manifest_digest, members, breaking,
    /// proposed_by_key_id, proposer_person}`, no label.
    pub const WORKSPACE_RELEASE_PROPOSED: &str = "workspace.release_proposed";
    /// Another person published the candidate and bound its label (d4, D3):
    /// `{release_id, workspace_id, label, manifest_digest, ratified_by_key_id,
    /// publisher_person, gates}`.
    pub const WORKSPACE_RELEASE_RATIFIED: &str = "workspace.release_ratified";
    /// A person withdrew a published release (d9): `{release_id,
    /// workspace_id, reason, loosens_guardrail}`.
    pub const WORKSPACE_RELEASE_WITHDRAWN: &str = "workspace.release_withdrawn";
    /// A person other than the withdrawer acknowledged a loosening
    /// withdrawal (d9): `{release_id, workspace_id}`.
    pub const WORKSPACE_RELEASE_WITHDRAWAL_ACKNOWLEDGED: &str =
        "workspace.release_withdrawal_acknowledged";
    /// An admin's `release_repoint` fix re-pointed a workspace's `latest`,
    /// or its revert ended the re-point, `release_id` then null (ADR-0085
    /// d13; ADR-0089 A3 of 2026-11-30): `{workspace_id, release_id, fix_id,
    /// act_id, loosens_guardrail}`.
    pub const WORKSPACE_RELEASE_REPOINTED: &str = "workspace.release_repointed";
    /// The revert of an admin's `release_withdraw` fix published the
    /// release again (ADR-0089 d8; lane A's reading of 2026-11-30):
    /// `{release_id, workspace_id, fix_id}`.
    pub const WORKSPACE_RELEASE_REINSTATED: &str = "workspace.release_reinstated";
    /// A key ran a workspace's test suite (ADR-0086 d2, d3): `{run_id,
    /// workspace_id, against, release_id, target_digest, scope_digest,
    /// server_version, gate, cases: [{claim_key, version, outcome}]}`, never
    /// a query, a hit, a tool input or a decision's text.
    pub const WORKSPACE_TEST_RUN: &str = "workspace.test_run";
    /// A key computed an impact report on a candidate (ADR-0087 d7):
    /// `{release_id, workspace_id, manifest_digest, report_digest,
    /// scope_digest, blocking, gate}`, with no claim text.
    pub const WORKSPACE_IMPACT_REPORT: &str = "workspace.impact_report";
    /// A ratifier overrode one failing case of gate 3 or one blocking
    /// finding of gate 4 (ADR-0086 d6): `{release_id, workspace_id, gate,
    /// case | finding, reason, manifest_digest}`.
    pub const WORKSPACE_GATE_OVERRIDE: &str = "workspace.gate_override";
    /// One person's reviewer key proposed a workspace's gate list (ADR-0086
    /// d6; decision 15 of 2026-11-29): `{proposal_id, workspace_id, gates,
    /// proposed_by_key_id}`.
    pub const WORKSPACE_GATES_PROPOSED: &str = "workspace.gates_proposed";
    /// Another person's reviewer key ratified it and the list took effect
    /// (d6): `{proposal_id, workspace_id, gates, proposed_by_key_id,
    /// ratified_by_key_id}`.
    pub const WORKSPACE_GATES_SET: &str = "workspace.gates_set";
    /// A pending gate-list proposal withdrawn by its proposer's person
    /// (ADR-0086 F1-1 of 2026-12-01).
    pub const WORKSPACE_GATES_WITHDRAWN: &str = "workspace.gates_withdrawn";
    /// A pending gate-list proposal rejected by another person's reviewer
    /// key (ADR-0086 F1-1).
    pub const WORKSPACE_GATES_REJECTED: &str = "workspace.gates_rejected";
    /// A pending ladder move withdrawn by its proposer's person (ADR-0009
    /// d3 as ADR-0086 F1-1 amends it).
    pub const WORKSPACE_TRANSITION_WITHDRAWN: &str = "workspace.transition_withdrawn";
    /// A pending ladder move rejected by another person's reviewer key
    /// (ADR-0009 d3 as ADR-0086 F1-1 amends it).
    pub const WORKSPACE_TRANSITION_REJECTED: &str = "workspace.transition_rejected";
    /// An admin key read the tenant's recall events: how many, how many
    /// carried query text, and the page's bounds (ADR-0054 d2, as amended).
    pub const TELEMETRY_EVENTS_READ: &str = "telemetry.events_read";
    /// An admin key replayed the tenant's labelled recalls: the pipelines
    /// and how many ran, never a query (ADR-0054 d11, as amended).
    pub const TELEMETRY_REPLAYED: &str = "telemetry.replayed";
}

/// A SHA-256 value. Displayed and journalled as `sha256:` + 64 lowercase hex
/// characters (chain-format.md: "Digests are strings, everywhere").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sha256Hash(pub [u8; 32]);

/// A malformed `sha256:<64 hex>` digest string.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a `sha256:` + 64 lowercase hex digest string: {0:?}")]
pub struct DigestParseError(pub String);

impl Sha256Hash {
    /// The genesis `prev_hash`: 32 zero bytes (chain-format.md genesis rule).
    pub const ZERO: Self = Self([0_u8; 32]);

    /// SHA-256 of `bytes`.
    #[must_use]
    pub fn digest(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    /// The canonical string spelling: `sha256:` + 64 lowercase hex.
    #[must_use]
    pub fn to_prefixed(&self) -> String {
        format!("sha256:{}", hex::encode(self.0))
    }

    /// Parses the canonical `sha256:<64 lowercase hex>` spelling.
    pub fn from_prefixed(s: &str) -> Result<Self, DigestParseError> {
        let err = || DigestParseError(s.to_owned());
        let hex_part = s.strip_prefix("sha256:").ok_or_else(err)?;
        if hex_part.len() != 64 || hex_part.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err(err());
        }
        let raw = hex::decode(hex_part).map_err(|_| err())?;
        let arr: [u8; 32] = raw.try_into().map_err(|_| err())?;
        Ok(Self(arr))
    }
}

impl std::fmt::Display for Sha256Hash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_prefixed())
    }
}

/// Convenience for payload digest fields: `sha256:<64 lowercase hex>` of `bytes`.
#[must_use]
pub fn sha256_digest_string(bytes: &[u8]) -> String {
    Sha256Hash::digest(bytes).to_prefixed()
}

/// The envelope `at` value: RFC 3339 UTC with exactly six fractional digits
/// and a `Z` suffix — fixed width, never trimmed in the signed form
/// (chain-format.md, "`at` is fixed-width").
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EventTime(String);

/// A timestamp that is not in the fixed-width signed form.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a `YYYY-MM-DDTHH:MM:SS.ffffffZ` UTC timestamp: {0:?}")]
pub struct TimeParseError(pub String);

impl EventTime {
    /// Validates the fixed 27-byte form `YYYY-MM-DDTHH:MM:SS.ffffffZ`.
    pub fn parse(s: &str) -> Result<Self, TimeParseError> {
        let err = || TimeParseError(s.to_owned());
        let b = s.as_bytes();
        if b.len() != 27 {
            return Err(err());
        }
        let digit_positions = [
            0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18, 20, 21, 22, 23, 24, 25,
        ];
        if digit_positions.iter().any(|&i| !b[i].is_ascii_digit()) {
            return Err(err());
        }
        if b[4] != b'-'
            || b[7] != b'-'
            || b[10] != b'T'
            || b[13] != b':'
            || b[16] != b':'
            || b[19] != b'.'
            || b[26] != b'Z'
        {
            return Err(err());
        }
        let two = |i: usize| (b[i] - b'0') * 10 + (b[i + 1] - b'0');
        let (month, day, hour, minute, second) = (two(5), two(8), two(11), two(14), two(17));
        if !(1..=12).contains(&month)
            || !(1..=31).contains(&day)
            || hour > 23
            || minute > 59
            || second > 59
        {
            return Err(err());
        }
        Ok(Self(s.to_owned()))
    }

    /// The validated string, exactly as signed.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Microseconds since the Unix epoch: the arithmetic an expiry check
    /// needs, such as a listing cursor's `api.cursor_ttl` (http-api.md
    /// pagination). The string stays the value signed and stored.
    #[must_use]
    pub fn unix_micros(&self) -> i64 {
        let b = self.0.as_bytes();
        let num = |from: usize, to: usize| {
            b[from..to]
                .iter()
                .fold(0_i64, |acc, d| acc * 10 + i64::from(d - b'0'))
        };
        let (year, month, day) = (num(0, 4), num(5, 7), num(8, 10));
        // Howard Hinnant's days_from_civil, exact over the proleptic
        // Gregorian calendar.
        let y = if month <= 2 { year - 1 } else { year };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        let secs = days * 86_400 + num(11, 13) * 3_600 + num(14, 16) * 60 + num(17, 19);
        secs * 1_000_000 + num(20, 26)
    }

    /// The instant `micros` microseconds after the Unix epoch, the inverse
    /// of [`EventTime::unix_micros`]: the arithmetic an expiry needs, such
    /// as a connect code's `oauth.connect_code_ttl` (ADR-0031 d8). `None`
    /// outside the years 0000 to 9999, which the fixed-width form cannot
    /// write.
    #[must_use]
    pub fn from_unix_micros(micros: i64) -> Option<Self> {
        let (secs, frac) = (micros.div_euclid(1_000_000), micros.rem_euclid(1_000_000));
        let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        // Howard Hinnant's civil_from_days, exact over the proleptic
        // Gregorian calendar.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        if !(0..=9_999).contains(&year) {
            return None;
        }
        Self::parse(&format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{frac:06}Z",
            rem / 3_600,
            (rem % 3_600) / 60,
            rem % 60
        ))
        .ok()
    }
}

impl std::fmt::Display for EventTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The nine signed envelope fields, exactly as chain-format.md enumerates
/// them. `hash` and `sig` are derived and live on
/// [`crate::chain::SignedEnvelope`], never here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    pub tenant_id: Uuid,
    pub seq: u64,
    pub event_id: Uuid,
    pub event_type: String,
    pub prev_hash: Sha256Hash,
    pub principal: String,
    /// `None` journals as JSON `null` — the field is always present
    /// (chain-format.md: "The nine signed fields are always present").
    pub api_key_id: Option<Uuid>,
    pub at: EventTime,
    /// The event's payload object, canonicalized as part of the same document.
    pub payload: Value,
}

impl Envelope {
    /// The JSON object holding exactly the nine signed fields, with the
    /// canonical per-field encodings of chain-format.md.
    #[must_use]
    pub fn signed_value(&self) -> Value {
        let mut obj = Map::new();
        obj.insert(
            "tenant_id".to_owned(),
            Value::String(self.tenant_id.to_string()),
        );
        obj.insert("seq".to_owned(), Value::from(self.seq));
        obj.insert(
            "event_id".to_owned(),
            Value::String(self.event_id.to_string()),
        );
        obj.insert(
            "event_type".to_owned(),
            Value::String(self.event_type.clone()),
        );
        obj.insert(
            "prev_hash".to_owned(),
            Value::String(self.prev_hash.to_prefixed()),
        );
        obj.insert(
            "principal".to_owned(),
            Value::String(self.principal.clone()),
        );
        obj.insert(
            "api_key_id".to_owned(),
            match self.api_key_id {
                Some(id) => Value::String(id.to_string()),
                None => Value::Null,
            },
        );
        obj.insert("at".to_owned(), Value::String(self.at.as_str().to_owned()));
        obj.insert("payload".to_owned(), self.payload.clone());
        Value::Object(obj)
    }

    /// `signed_bytes`: RFC 8785 canonicalization of the nine signed fields.
    pub fn signed_bytes(&self) -> Result<Vec<u8>, JcsError> {
        jcs::canonical_bytes(&self.signed_value())
    }
}
