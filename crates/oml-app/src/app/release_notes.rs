//! What a release reaches and says (ADR-0085 d8, d10, d11; decisions 5 and
//! 13 of 2026-11-29; #416): the consumers read, counts by binding for a
//! person with reviewer on the node and key names for an admin, with the
//! public reach as its own bucket, `via_public`; the notes, generated on
//! read against the latest published release before the one read, each
//! item with its line diff, which is the change set; and `restore --to`,
//! which writes, as the calling person's own held writes, the
//! supersessions and retirements that return the subtree to a release.

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use oml_domain::binding::Binding;
use oml_domain::name::{NamedKind, Reference};
use oml_domain::release::{NoteItem, ReleaseRecord, ReleaseState, line_diff, release_notes};
use oml_domain::{MemoryStatus, Role, UsedBy};

use super::{App, Caller, ceiling_role, resolve};
use crate::ports::{Clock, IdGen, JournalStore, Scanner, Signer, WebStore};
use crate::types::{AppError, Bearer, KeyRecord, SupersedeRequest};

/// Keys counted by binding (ADR-0085 d8).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BindingCounts {
    pub tip: u64,
    pub latest: u64,
    pub pin: u64,
}

impl BindingCounts {
    fn add(&mut self, binding: &Binding) {
        match binding {
            Binding::Tip => self.tip += 1,
            Binding::Latest => self.latest += 1,
            Binding::Pin(_) => self.pin += 1,
        }
    }
}

/// One key a release reaches, as an admin's consumers read names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerKey {
    pub key_id: Uuid,
    pub name: Option<String>,
    pub binding: &'static str,
    /// It reads the node only through a public flag (decision 5).
    pub via_public: bool,
}

/// `GET /v2/workspaces/{w}/consumers` (ADR-0085 d8; decision 5 of
/// 2026-11-29).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consumers {
    pub workspace_id: Uuid,
    /// The live keys whose own scope reaches the node, by binding.
    pub by_binding: BindingCounts,
    /// The tenant's reading keys that read the node only through its or an
    /// ancestor's public flag, by binding.
    pub via_public: BindingCounts,
    /// The receiving scopes: each grant node on the node's chain, itself or
    /// an ancestor, that brings a key to the node, with how many it brings.
    pub scopes: Vec<(Uuid, u64)>,
    /// Every counted key, named; served to an admin key alone.
    pub keys: Option<Vec<ConsumerKey>>,
}

/// One note with the reviewer facts the notes carry and its line diff
/// (ADR-0085 d10, d11; ADR-0077 d2: never the reviewer's name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotedItem {
    pub item: NoteItem,
    /// The approving reviewer's kind, for an added or changed member.
    pub reviewer: Option<UsedBy>,
    pub same_user: Option<bool>,
    /// The line diff against the baseline's text, the change set's entry.
    pub diff: Vec<String>,
}

/// A release's notes, generated on read (ADR-0085 d10, O6): against the
/// latest published release before it, with a link to the last cut before
/// it whatever its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNotes {
    pub baseline: Option<(Uuid, Option<String>)>,
    pub last_cut: Option<Uuid>,
    pub items: Vec<NotedItem>,
}

/// What `restore --to` did for one claim key (decision 13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    pub workspace_id: Uuid,
    pub claim_key: String,
    /// `superseded` (held, back to the release's text), `retired` (held,
    /// a key the release did not have), or `skipped` (its tip is not a
    /// promoted version, so nothing serves to supersede).
    pub action: &'static str,
    pub artifact_id: Option<Uuid>,
    /// Why a key was skipped: `not_promoted` (its tip is not a promoted
    /// version), `erased` (the release's version is erased),
    /// `vocabulary` (a term, mapping or vocabulary release, never retired)
    /// or `release_notes` (a release's notes document, never retired);
    /// `None` for a write.
    pub reason: Option<&'static str>,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The notes of `record` (ADR-0085 d10, d11; O6): generated on read
    /// against the newest release of its node published before it (for a
    /// candidate, the newest published now), never stored; each item
    /// carries its line diff, the change set.
    ///
    /// # Errors
    /// The store's.
    pub(crate) async fn notes_of(&self, record: &ReleaseRecord) -> Result<ReleaseNotes, AppError> {
        let tenant_id = record.tenant_id;
        let node = self
            .journal
            .releases(tenant_id, Some(record.workspace_id), None)
            .await?;
        let before = |r: &&ReleaseRecord| match (record.published_seq, r.published_seq) {
            (Some(own), Some(other)) => other < own,
            (None, Some(_)) => true,
            _ => false,
        };
        let baseline = node
            .iter()
            .filter(|r| r.release_id != record.release_id && r.state == ReleaseState::Published)
            .filter(before)
            .max_by_key(|r| r.published_seq);
        let last_cut = node
            .iter()
            .filter(|r| r.release_id != record.release_id && r.proposed_seq < record.proposed_seq)
            .max_by_key(|r| r.proposed_seq)
            .map(|r| r.release_id);
        let old = match baseline {
            Some(b) => {
                self.journal
                    .release_members(tenant_id, b.release_id)
                    .await?
            }
            None => Vec::new(),
        };
        let new = self
            .journal
            .release_members(tenant_id, record.release_id)
            .await?;
        let kept: BTreeSet<(Uuid, &str)> = new.iter().map(|m| m.claim()).collect();
        let mut retired = BTreeSet::new();
        for m in old.iter().filter(|m| !kept.contains(&m.claim())) {
            if self
                .journal
                .claim_tip(tenant_id, m.workspace_id, &m.claim_key)
                .await?
                .is_some_and(|t| t.retirement)
            {
                retired.insert((m.workspace_id, m.claim_key.clone()));
            }
        }
        let olds: BTreeMap<(Uuid, &str), Uuid> =
            old.iter().map(|m| (m.claim(), m.memory_id)).collect();
        let mut items = Vec::new();
        for item in release_notes(&old, &new, &retired) {
            let next = match item.memory_id {
                Some(id) => self.journal.memory(tenant_id, id).await?,
                None => None,
            };
            let prev = match olds.get(&(item.workspace_id, item.claim_key.as_str())) {
                Some(id) => self.journal.memory(tenant_id, *id).await?,
                None => None,
            };
            let text = |m: &Option<crate::types::MemoryRecord>| {
                m.as_ref()
                    .filter(|m| m.status != MemoryStatus::Erased)
                    .map(|m| m.body.clone())
                    .unwrap_or_default()
            };
            let approval = next.as_ref().and_then(|m| m.approval.as_ref());
            items.push(NotedItem {
                reviewer: approval.map(|a| a.used_by),
                same_user: approval.and_then(|a| a.same_user),
                diff: line_diff(&text(&prev), &text(&next)),
                item,
            });
        }
        Ok(ReleaseNotes {
            baseline: baseline.map(|b| (b.release_id, b.label.clone())),
            last_cut,
            items,
        })
    }

    /// `POST /v2/workspaces/{w}/restore {to}` (ADR-0085 d11; decision 13 of
    /// 2026-11-29): for the published or withdrawn release `to` of the
    /// node, writes as the caller's own held writes a supersession back to
    /// the release's version, its kind's fields, title, format, anchor and
    /// valid time with its text, for every member whose claim's promoted tip
    /// now differs, and a retirement for every promoted claim key of the
    /// subtree the release did not have. Each write is reviewed and cut
    /// like any change. A claim whose tip is not promoted, or whose release
    /// version is erased, and a key of a vocabulary kind, which is never
    /// retired, are skipped and named with the reason. The writes commit as
    /// one transaction after the head read that precedes every read they
    /// are planned from: one refused write refuses the restore and writes
    /// none (the reading of 2026-12-01). The caller's key needs what a
    /// supersession needs.
    ///
    /// # Errors
    /// A label the node does not hold or a candidate (absent), a person's
    /// reviewer key, a write the supersession refuses, and the store's.
    pub async fn restore_release(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        to: &str,
    ) -> Result<Vec<Restored>, AppError> {
        let bearer = bearer.into();
        let caller = self.authenticate_bearer(bearer).await?;
        super::refuse_disabled_person(&caller.key, "restore_release")?;
        if caller.key.used_by != UsedBy::Person || caller.key.role == Role::Admin {
            return Err(AppError::VerbCeiling {
                role: caller.key.role,
                verb: "restore_release",
            });
        }
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        self.require_access(&caller, workspace_id, Role::Reader, "restore_release")
            .await?;
        let mut attempt = 0;
        loop {
            match self.restore_once(&caller, workspace_id, to).await {
                Err(e)
                    if super::imports::head_moved(&e)
                        && attempt + 1 < super::BULK_CHAIN_RETRIES =>
                {
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    /// One attempt of [`Self::restore_release`]: the head first, then the
    /// release, its members and the tips, then every write staged on that
    /// head and committed as one chain.
    async fn restore_once(
        &self,
        caller: &Caller,
        workspace_id: Uuid,
        to: &str,
    ) -> Result<Vec<Restored>, AppError> {
        let tenant_id = caller.key.tenant_id;
        let mut chain = super::StagedChain {
            head: self.head_event(tenant_id).await?,
            requests: Vec::new(),
        };
        let record = self
            .journal
            .releases(tenant_id, Some(workspace_id), None)
            .await?
            .into_iter()
            .find(|r| {
                r.label.as_deref() == Some(to)
                    && matches!(r.state, ReleaseState::Published | ReleaseState::Withdrawn)
            })
            .ok_or(AppError::NotFound)?;
        let members = self
            .journal
            .release_members(tenant_id, record.release_id)
            .await?;
        let nodes: Vec<Uuid> = self
            .journal
            .workspace_subtree(tenant_id, workspace_id)
            .await?
            .iter()
            .map(|w| w.workspace_id)
            .collect();
        let tips: Vec<crate::types::MemoryRecord> = self
            .journal
            .export_versions(tenant_id, &nodes, &[])
            .await?
            .into_iter()
            .filter(|m| m.is_tip)
            .collect();
        let in_release: BTreeSet<(Uuid, &str)> = members.iter().map(|m| m.claim()).collect();
        let mut out = Vec::new();
        let mut staged: Vec<(Uuid, SupersedeRequest)> = Vec::new();
        for member in &members {
            let Some(tip) = tips
                .iter()
                .find(|t| t.workspace_id == member.workspace_id && t.claim_key == member.claim_key)
            else {
                out.push(skipped(
                    member.workspace_id,
                    &member.claim_key,
                    "not_promoted",
                ));
                continue;
            };
            if tip.status != MemoryStatus::Promoted {
                out.push(skipped(
                    member.workspace_id,
                    &member.claim_key,
                    "not_promoted",
                ));
                continue;
            }
            if tip.memory_id == member.memory_id {
                continue;
            }
            let Some(text) = self.journal.memory(tenant_id, member.memory_id).await? else {
                out.push(skipped(member.workspace_id, &member.claim_key, "erased"));
                continue;
            };
            if text.status == MemoryStatus::Erased {
                out.push(skipped(member.workspace_id, &member.claim_key, "erased"));
                continue;
            }
            if !tip.retirement && same_version_content(tip, &text) {
                continue;
            }
            let req = restore_request(record.release_id, to, tip, Some(&text));
            let receipt = self
                .supersede_pipeline(Bearer::Session(caller), &req, None, None, Some(&mut chain))
                .await?
                .ok_or_else(|| {
                    crate::ports::StoreError::Backend("a staged write answered nothing".to_owned())
                })?
                .receipt;
            staged.push((receipt.replaces.artifact_id, req));
            out.push(Restored {
                workspace_id: member.workspace_id,
                claim_key: member.claim_key.clone(),
                action: "superseded",
                artifact_id: Some(receipt.memory_id),
                reason: None,
            });
        }
        let notes = self.notes_documents(tenant_id).await?;
        for tip in tips.iter().filter(|t| {
            t.status == MemoryStatus::Promoted
                && !t.retirement
                && !in_release.contains(&(t.workspace_id, t.claim_key.as_str()))
        }) {
            // A release's notes document describes a release that stays
            // listed, so a restore never retires it (ADR-0085 O6; N7 of
            // 2026-12-03); a person's version at its key is any claim (N7
            // as amended 2026-12-04).
            if is_notes_document(&notes, tip) {
                out.push(skipped(tip.workspace_id, &tip.claim_key, "release_notes"));
                continue;
            }
            // A term, mapping or vocabulary release is never retired
            // (ADR-0025 d12), so it is named, not written.
            if matches!(
                tip.kind,
                oml_domain::MemoryKind::Term
                    | oml_domain::MemoryKind::TermMapping
                    | oml_domain::MemoryKind::VocabRelease
            ) {
                out.push(skipped(tip.workspace_id, &tip.claim_key, "vocabulary"));
                continue;
            }
            let req = restore_request(record.release_id, to, tip, None);
            let receipt = self
                .supersede_pipeline(Bearer::Session(caller), &req, None, None, Some(&mut chain))
                .await?
                .ok_or_else(|| {
                    crate::ports::StoreError::Backend("a staged write answered nothing".to_owned())
                })?
                .receipt;
            staged.push((receipt.replaces.artifact_id, req));
            out.push(Restored {
                workspace_id: tip.workspace_id,
                claim_key: tip.claim_key.clone(),
                action: "retired",
                artifact_id: Some(receipt.memory_id),
                reason: None,
            });
        }
        self.commit_staged(chain).await?;
        // Each staged supersession reports as one sent alone does, once the
        // chain committed (ADR-0054 d5; ADR-0030 d9).
        for (replaced, req) in &staged {
            self.superseded(&caller.key, *replaced, req);
        }
        Ok(out)
    }
}

/// Whether the tip says what the release's version says: the text, kind,
/// a guardrail's fields, the kind's object, title, format, anchor and valid
/// time.
fn same_version_content(
    tip: &crate::types::MemoryRecord,
    version: &crate::types::MemoryRecord,
) -> bool {
    tip.body_digest == version.body_digest
        && tip.kind == version.kind
        && tip.guardrail == version.guardrail
        && tip.kind_fields == version.kind_fields
        && tip.format.media_type == version.format.media_type
        && tip.format.title == version.format.title
        && tip.anchor == version.anchor
        && tip.valid == version.valid
}

/// The held write `restore --to` stages for one tip: a supersession that
/// re-sends every field of the release's `version`, or, with none, a
/// retirement of a key the release did not have. Idempotent on the release
/// and the tip it replaces.
fn restore_request(
    release_id: Uuid,
    to: &str,
    tip: &crate::types::MemoryRecord,
    version: Option<&crate::types::MemoryRecord>,
) -> SupersedeRequest {
    let retirement = version.is_none();
    let mut req = SupersedeRequest {
        idempotency_key: format!("restore:{release_id}:{}:{retirement}", tip.memory_id),
        on_similar: Default::default(),
        target_id: tip.memory_id,
        body: format!("retired by restore to {to}"),
        kind: None,
        retirement,
        derives_from: Vec::new(),
        reason: Some(format!("restore to {to}")),
        workspace: None,
        refuse_vocabulary_target: false,
        severity: None,
        rule: None,
        kind_fields: None,
        valid_from: None,
        valid_until: None,
        anchor: None,
        format: None,
        title: None,
        origin: None,
        expected_version: tip.version,
    };
    if let Some(v) = version {
        req.body.clone_from(&v.body);
        req.kind = Some(v.kind);
        req.severity = v.guardrail.as_ref().map(|g| g.severity);
        req.rule = v.guardrail.as_ref().and_then(|g| g.rule.clone());
        req.kind_fields = v.kind_fields.as_deref().cloned();
        req.valid_from = v.valid.from.as_ref().map(|e| e.as_str().to_owned());
        req.valid_until = v.valid.until.as_ref().map(|e| e.as_str().to_owned());
        req.anchor = v.anchor.as_deref().cloned();
        req.format = Some(v.format.media_type.clone());
        req.title.clone_from(&v.format.title);
        req.origin = v.origin_kind;
    }
    req
}

fn skipped(workspace_id: Uuid, claim_key: &str, reason: &'static str) -> Restored {
    Restored {
        workspace_id,
        claim_key: claim_key.to_owned(),
        action: "skipped",
        artifact_id: None,
        reason: Some(reason),
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore + WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `GET /v2/workspaces/{w}/consumers` (ADR-0085 d8; decision 5 of
    /// 2026-11-29): every live, unexpired bearer key of the tenant that is
    /// not an admin's and reads the node, counted by binding: through its
    /// own scope, or, in `via_public`, only through the node's or an
    /// ancestor's public flag. A person's key with reviewer on the node
    /// reads the counts and the receiving scopes; an admin key also reads
    /// the keys' names. Journals nothing; reads no claim text.
    ///
    /// # Errors
    /// Any other key (`access.verb_ceiling`), the caller's access, and the
    /// store's.
    pub async fn consumers(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
    ) -> Result<Consumers, AppError> {
        const VERB: &str = "consumers";
        let caller = self.authenticate_bearer(bearer.into()).await?;
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        let admin = caller.key.role == Role::Admin;
        if !admin {
            if caller.key.used_by != UsedBy::Person {
                return Err(AppError::VerbCeiling {
                    role: caller.key.role,
                    verb: VERB,
                });
            }
            self.require_access(&caller, workspace_id, Role::Reviewer, VERB)
                .await?;
        }
        self.consumers_of(tenant_id, workspace_id, admin).await
    }

    /// [`Self::consumers`] once the caller is admitted: the counts, and
    /// the keys named when `admin`; an impact report reads the counts
    /// through it (ADR-0087 d2, d6).
    pub(crate) async fn consumers_of(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        admin: bool,
    ) -> Result<Consumers, AppError> {
        let ancestry = self.ancestry(tenant_id, workspace_id).await?;
        let now = self.clock.now();
        let mut out = Consumers {
            workspace_id,
            by_binding: BindingCounts::default(),
            via_public: BindingCounts::default(),
            scopes: Vec::new(),
            keys: admin.then(Vec::new),
        };
        let mut scopes: BTreeMap<Uuid, u64> = BTreeMap::new();
        for key in self.journal.live_reading_keys(tenant_id).await? {
            if key.expired_at(&now) {
                continue;
            }
            let access = self.access_of(&key).await?;
            let own = access.clone().map(|mut a| {
                a.public_nodes.clear();
                a
            });
            let reaches = |c: &Caller| {
                resolve(
                    ceiling_role(&c.key, Role::Reader),
                    &c.effective(&ancestry),
                    Role::Reader,
                )
                .is_ok()
            };
            let scoped = reaches(&Caller::of(key.clone(), own));
            let public = !scoped && reaches(&Caller::of(key.clone(), access.clone()));
            if !scoped && !public {
                continue;
            }
            // A pin with no entry on the node's chain resolves as latest
            // there (B3 of 2026-11-30; review finding write-9).
            let binding = &match &key.binding.binding {
                pin @ Binding::Pin(_) if pin.pin_for(&ancestry).is_none() => Binding::Latest,
                other => other.clone(),
            };
            if scoped {
                out.by_binding.add(binding);
                for g in access.iter().flat_map(|a| a.grants.iter()) {
                    if ancestry.contains(&g.grant.node) {
                        *scopes.entry(g.grant.node).or_default() += 1;
                    }
                }
            } else {
                out.via_public.add(binding);
            }
            if let Some(keys) = out.keys.as_mut() {
                keys.push(ConsumerKey {
                    binding: binding.kind(),
                    ..consumer_key(&key, public)
                });
            }
        }
        out.scopes = scopes.into_iter().collect();
        Ok(out)
    }
}

fn consumer_key(key: &KeyRecord, via_public: bool) -> ConsumerKey {
    ConsumerKey {
        key_id: key.key_id,
        name: key.name.as_ref().map(|n| n.as_str().to_owned()),
        binding: key.binding.binding.kind(),
        via_public,
    }
}

/// The claim key of a release's notes document (ADR-0085 O6).
#[must_use]
pub fn notes_claim_key(label: &str) -> String {
    format!("doc/releases/{label}")
}

/// The notes document's body (ADR-0085 O6, N6 of 2026-12-03): a level-1
/// heading `Release <label>`, then one line per note item in the notes'
/// order, `added`, `changed` or `removed` (a retired or dropped key), the
/// claim key and the version: the new one for an added or changed key, the
/// baseline's for a removed one. Line diffs stay generated on read.
#[must_use]
pub fn notes_markdown(label: &str, items: &[NotedItem]) -> String {
    use oml_domain::release::NoteChange;
    let mut out = format!("# Release {label}\n");
    if !items.is_empty() {
        out.push('\n');
    }
    for noted in items {
        let i = &noted.item;
        let (word, version) = match i.change {
            NoteChange::Added => ("added", i.version),
            NoteChange::Changed => ("changed", i.version),
            NoteChange::Retired | NoteChange::Dropped => ("removed", i.from_version),
        };
        let version = version.map_or_else(String::new, |v| format!(" version {v}"));
        out.push_str(&format!("- {word} `{}`{version}\n", i.claim_key));
    }
    out
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The version the publish writes `doc/releases/<label>` at, read after
    /// the head (ADR-0085 O6): `None` in a frozen workspace, which gets no
    /// document (N4 of 2026-12-03); the key's greatest version plus one, or
    /// 1, when no held or approved version holds it (ADR-0089 d16); and
    /// [`AppError::ReleaseNotesKeyTaken`], counted for the doctor, when one
    /// does (N5).
    ///
    /// # Errors
    /// The refusal above, and the store's.
    pub(crate) async fn notes_document_version(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        claim_key: &str,
    ) -> Result<Option<u32>, AppError> {
        let frozen = self
            .journal
            .workspace(tenant_id, workspace_id)
            .await?
            .is_some_and(|w| {
                oml_domain::ladder::frozen_refuses(w.status, oml_domain::ladder::FrozenOp::Write)
            });
        if frozen {
            return Ok(None);
        }
        let state = self
            .journal
            .claim_key_state(tenant_id, workspace_id, claim_key)
            .await?;
        if state.live {
            *self
                .notes_key_taken
                .lock()
                .expect("notes key refusals")
                .entry(tenant_id)
                .or_default() += 1;
            return Err(AppError::ReleaseNotesKeyTaken {
                workspace: workspace_id,
                claim_key: claim_key.to_owned(),
            });
        }
        let version = state
            .greatest_version
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| {
                AppError::Store(crate::ports::StoreError::Backend(format!(
                    "claim_key {claim_key:?} has no next ordinal"
                )))
            })?;
        Ok(Some(version))
    }

    /// The notes document keys of `tenant_id`'s releases, each exempt only
    /// where [`is_notes_document`] says the server wrote its tip:
    /// `(workspace, doc/releases/<label>)` for each release that bound a
    /// label (ADR-0085 O6).
    ///
    /// # Errors
    /// The store's.
    pub(crate) async fn notes_documents(
        &self,
        tenant_id: Uuid,
    ) -> Result<BTreeSet<(Uuid, String)>, AppError> {
        Ok(self
            .journal
            .releases(tenant_id, None, None)
            .await?
            .iter()
            .filter_map(|r| {
                r.label
                    .as_deref()
                    .map(|l| (r.workspace_id, notes_claim_key(l)))
            })
            .collect())
    }

    /// Publishes this process refused `release.notes_key_taken` in
    /// `tenant_id` since it started (the doctor's line; N5 of 2026-12-03).
    #[must_use]
    pub fn notes_key_taken_refusals(&self, tenant_id: Uuid) -> u64 {
        self.notes_key_taken
            .lock()
            .expect("notes key refusals")
            .get(&tenant_id)
            .copied()
            .unwrap_or(0)
    }

    /// The links that write `record`'s notes document at `version`, sealed
    /// on `prev`, the publish's `workspace.release_ratified` (ADR-0085 O6;
    /// N6 of 2026-12-03): the tenant's reserved server key's issuance the
    /// first time, the document's `submission.remember` by that key
    /// (`provenance: release_notes`), the publisher's `review.approve` and
    /// `lifecycle.promote`, so the server is its author and the publishing
    /// person its reviewer (R2).
    ///
    /// # Errors
    /// R2 and the approval class against `publisher`, and the store's.
    pub(crate) async fn notes_document_links(
        &self,
        publisher: &KeyRecord,
        record: &ReleaseRecord,
        version: u32,
        prev: &oml_domain::SignedEnvelope,
    ) -> Result<Vec<crate::ports::CommitRequest>, AppError> {
        use super::{
            claim_review_policy, commit_request, with_format_fields, with_kind_fields,
            with_valid_time,
        };
        use crate::ports::MetadataFold;
        use crate::types::{Approval, FormatFields, KindFields, MemoryRecord};
        use oml_domain::origin::OriginKind;
        use oml_domain::{MemoryKind, event_types, sha256_digest_string};
        use serde_json::{Value, json};

        let tenant_id = record.tenant_id;
        let label = record.label.clone().unwrap_or_default();
        let claim_key = notes_claim_key(&label);
        let notes = self.notes_of(record).await?;
        let body = notes_markdown(&label, &notes.items);
        let (server, mut links) = self.server_key(tenant_id, Some(prev)).await?;
        let last = links
            .last()
            .map_or_else(|| prev.clone(), |l| l.event.clone());
        let kind_fields = KindFields::Document {
            title: Some(format!("Release {label}")),
        };
        let doc = MemoryRecord {
            decided_at: None,
            memory_id: self.ids.new_id(),
            tenant_id,
            workspace_id: record.workspace_id,
            claim_key: claim_key.clone(),
            version,
            kind: MemoryKind::Document,
            body_bytes: body.len() as u64,
            body_digest: sha256_digest_string(body.as_bytes()),
            body,
            status: MemoryStatus::Held,
            is_tip: false,
            promoted_at: None,
            retirement: false,
            replaces: None,
            author_principal: server.principal.clone(),
            author_key_id: server.key_id,
            author_person: None,
            derives_from: Vec::new(),
            lineage_principals: vec![server.principal.clone()],
            lineage_key_ids: vec![server.key_id],
            scan_finding: None,
            scanned_under: self.scanner.version().map(str::to_owned),
            created_at: self.clock.now(),
            guardrail: None,
            kind_fields: Some(Box::new(kind_fields)),
            valid: Box::default(),
            anchor: None,
            origin_kind: Some(OriginKind::Manual),
            source_check: None,
            approval: None,
            format: Box::new(FormatFields {
                media_type: "text/markdown".to_owned(),
                ..FormatFields::default()
            }),
        };
        // R2 and the class rule, as any verdict meets them (ADR-0085 O6).
        oml_domain::check_reviewer(
            publisher.role,
            &publisher.principal,
            publisher.key_id,
            &doc.lineage_closure(),
        )?;
        let person = oml_domain::is_person_reviewer(
            publisher.role,
            publisher.used_by,
            publisher.crew_id.is_some(),
            publisher.profile.is_some(),
        );
        oml_domain::check_approval_class(
            doc.kind,
            publisher.role,
            publisher.used_by,
            publisher.crew_id.is_some(),
            publisher.profile.is_some(),
        )?;
        let mut payload = json!({
            "artifact_id": doc.memory_id.to_string(),
            "workspace_id": doc.workspace_id.to_string(),
            "claim_key": doc.claim_key,
            "version": doc.version,
            "kind": doc.kind.as_str(),
            "plaintext_digest": doc.body_digest,
            "body_bytes": doc.body_bytes,
            "ciphertext_digest": Value::Null,
            "attachments": [],
            "derives_from": [],
            "anchor": Value::Null,
            "origin": OriginKind::Manual.to_json(),
            "provenance": "release_notes",
            "release_id": record.release_id.to_string(),
            "simulation_id": Value::Null,
            "replaces": Value::Null,
            "retirement": false,
            "scan": {
                "result": "pass",
                "scanner_version": self.scanner.version(),
                "finding": Value::Null,
            },
        });
        payload = with_kind_fields(payload, doc.kind_fields.as_deref());
        with_valid_time(&mut payload, &doc.valid);
        with_format_fields(&mut payload, &doc.format);
        let submitted = self.seal(
            Some(&last),
            tenant_id,
            event_types::SUBMISSION_REMEMBER,
            &server.principal,
            Some(server.key_id),
            payload,
        )?;
        let verdict = self.seal(
            Some(&submitted),
            tenant_id,
            event_types::REVIEW_APPROVE,
            &publisher.principal,
            Some(publisher.key_id),
            json!({
                "artifact_id": doc.memory_id.to_string(),
                "verdict": "approve",
                "reason": format!("notes of release {label}"),
                "served_body_digest": doc.body_digest,
                "format": doc.format.media_type,
            }),
        )?;
        let promotion = self.seal(
            Some(&verdict),
            tenant_id,
            event_types::LIFECYCLE_PROMOTE,
            "oml-server",
            None,
            json!({
                "artifact_id": doc.memory_id.to_string(),
                "version": doc.version,
                "workspace_id": doc.workspace_id.to_string(),
                "claim_key": doc.claim_key,
                "ratification_event_id": verdict.envelope.event_id.to_string(),
                "previous_tip_version": Value::Null,
                "self_signed": false,
                "same_user": false,
                "policy": claim_review_policy(doc.kind, None),
            }),
        )?;
        let approval = Approval {
            used_by: publisher.used_by,
            same_user: Some(false),
            person: Some(person),
            at: verdict.envelope.at.clone(),
            fix: None,
        };
        let memory_id = doc.memory_id;
        let mut held = commit_request(
            submitted,
            MetadataFold::MemoryHeld {
                memory: doc,
                enqueue: true,
                findings: Vec::new().into(),
                imported: None,
            },
            None,
        );
        held.written = Some(crate::ports::Written {
            author_account: None,
            starts_chain: false,
        });
        links.push(held);
        links.push(commit_request(
            verdict,
            MetadataFold::VerdictRecorded {
                memory_id,
                reviewer_key_id: publisher.key_id,
            },
            None,
        ));
        links.push(commit_request(
            promotion,
            MetadataFold::MemoryPromoted {
                memory_id,
                approval: Some(Box::new(approval)),
            },
            None,
        ));
        Ok(links)
    }
}

/// Whether `tip` is a release's notes document: a version at one of the
/// `notes` keys that the tenant's reserved server key wrote, as O6's
/// publish writes it. A person's version at that key, written in a frozen
/// workspace or superseding the server's document, is not (ADR-0085 O6;
/// N7 as amended 2026-12-04; review finding export-6).
pub(crate) fn is_notes_document(
    notes: &BTreeSet<(Uuid, String)>,
    tip: &crate::types::MemoryRecord,
) -> bool {
    tip.author_key_id == super::fixes::server_key_id(tip.tenant_id)
        && notes.contains(&(tip.workspace_id, tip.claim_key.clone()))
}
