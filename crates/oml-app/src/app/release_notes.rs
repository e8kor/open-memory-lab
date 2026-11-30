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
    /// the release's text for every member whose claim's promoted tip now
    /// differs, and a retirement for every promoted claim key of the
    /// subtree the release did not have. Each write is reviewed and cut
    /// like any change; a claim whose tip is not promoted is skipped and
    /// named. The caller's key needs what a supersession needs.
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
        if caller.key.used_by != UsedBy::Person || caller.key.role == Role::Admin {
            return Err(AppError::VerbCeiling {
                role: caller.key.role,
                verb: "restore_release",
            });
        }
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        self.require_access(&caller, workspace_id, Role::Reader, "restore_release")
            .await?;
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
        let write =
            |m: &crate::types::MemoryRecord, body: String, retirement: bool| SupersedeRequest {
                idempotency_key: format!(
                    "restore:{}:{}:{}",
                    record.release_id, m.memory_id, retirement
                ),
                on_similar: Default::default(),
                target_id: m.memory_id,
                body,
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
                expected_version: m.version,
            };
        for member in &members {
            let Some(tip) = tips
                .iter()
                .find(|t| t.workspace_id == member.workspace_id && t.claim_key == member.claim_key)
            else {
                out.push(skipped(member.workspace_id, &member.claim_key));
                continue;
            };
            if tip.status != MemoryStatus::Promoted {
                out.push(skipped(member.workspace_id, &member.claim_key));
                continue;
            }
            if !tip.retirement && tip.body_digest == member.digest {
                continue;
            }
            let Some(text) = self.journal.memory(tenant_id, member.memory_id).await? else {
                out.push(skipped(member.workspace_id, &member.claim_key));
                continue;
            };
            if text.status == MemoryStatus::Erased {
                out.push(skipped(member.workspace_id, &member.claim_key));
                continue;
            }
            let receipt = self
                .supersede(bearer, &write(tip, text.body.clone(), false))
                .await?
                .receipt;
            out.push(Restored {
                workspace_id: member.workspace_id,
                claim_key: member.claim_key.clone(),
                action: "superseded",
                artifact_id: Some(receipt.memory_id),
            });
        }
        for tip in tips.iter().filter(|t| {
            t.status == MemoryStatus::Promoted
                && !t.retirement
                && !in_release.contains(&(t.workspace_id, t.claim_key.as_str()))
        }) {
            let receipt = self
                .supersede(
                    bearer,
                    &write(tip, format!("retired by restore to {to}"), true),
                )
                .await?
                .receipt;
            out.push(Restored {
                workspace_id: tip.workspace_id,
                claim_key: tip.claim_key.clone(),
                action: "retired",
                artifact_id: Some(receipt.memory_id),
            });
        }
        Ok(out)
    }
}

fn skipped(workspace_id: Uuid, claim_key: &str) -> Restored {
    Restored {
        workspace_id,
        claim_key: claim_key.to_owned(),
        action: "skipped",
        artifact_id: None,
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
            let binding = &key.binding.binding;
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
                keys.push(consumer_key(&key, public));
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
