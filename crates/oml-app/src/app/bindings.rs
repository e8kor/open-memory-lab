//! A key's binding (ADR-0085 d5, d6, d7): what it reads through, `tip`,
//! `latest` or a pin, set at issuance and changed by `key.binding_set` only,
//! widened by the key's issuer or its own person, narrowed by an admin, never
//! by the key itself; and how each workspace of a read resolves under it.

use std::collections::BTreeSet;

use serde_json::json;
use uuid::Uuid;

use oml_domain::access::effective_roles;
use oml_domain::admin_act::AdminActKind;
use oml_domain::binding::{
    Binding, BindingActor, BindingRefusal, Direction, KeyBinding, NamedRelease, Reach, ReadKind,
    Resolution, WorkspaceFacts, change_check_over, default_binding, moved_pins, resolve,
    tip_issuance,
};
use oml_domain::name::{NamedKind, Reference};
use oml_domain::release::ReleaseState;
use oml_domain::{Role, UsedBy, event_types};

use super::{App, Caller};
use crate::federation::{CutReport, SkippedSource, SourcesReport};
use crate::ports::{Clock, IdGen, JournalStore, MetadataFold, Scanner, Signer};
use crate::types::{
    AppError, Bearer, Credential, IssueKeyRequest, KeyRecord, MemoryRecord, WorkspaceRecord,
};
use oml_domain::{MemoryKind, MemoryStatus};

/// How a read is served across its workspaces once every binding is
/// resolved: which workspaces fall back to the tip, which are skipped and
/// which are served from a release.
#[derive(Debug, Clone, Default)]
pub struct ServedBinding {
    /// Workspaces served the promoted tip, each hit marked
    /// `binding_fallback: tip`, and never another key's held item.
    pub fallback: BTreeSet<Uuid>,
    /// Workspaces left out of the read and named `none_published`.
    pub skipped: BTreeSet<Uuid>,
    /// Workspaces served from a release, with it.
    pub released: Vec<(Uuid, NamedRelease)>,
    /// The key is a `reviewer_tip` key read as `latest` because its
    /// issuer's person no longer qualifies: every item is marked
    /// `reviewer_tip_lapsed` (ADR-0085 R4 of 2026-12-01).
    pub lapsed: bool,
}

impl ServedBinding {
    /// Whether `workspace` is served from a pinned release since withdrawn,
    /// each item marked `withdrawn: true` (ADR-0085 d6).
    #[must_use]
    pub fn withdrawn(&self, workspace: Uuid) -> bool {
        self.released
            .iter()
            .any(|(w, r)| *w == workspace && r.withdrawn)
    }
}

/// What this process served release-bound keys of one tenant since it
/// started: the doctor's `binding.fallback` and `release.none_published`
/// lines (ADR-0085 d12, D2).
#[derive(Debug, Clone, Default)]
pub struct BindingReads {
    /// Keys served at least one item marked `binding_fallback` because a
    /// workspace they read has no published release (D2).
    pub fallback_keys: BTreeSet<Uuid>,
    /// Person's keys served a workspace's tip, marked `binding_fallback`,
    /// because their person is an admin person or reviews it (R1(a) of
    /// 2026-12-01), apart from `fallback_keys` (finding r2-new-5).
    pub reviewer_tip_read_keys: BTreeSet<Uuid>,
    /// Refusals `release.none_published`, by workspace.
    pub refused: std::collections::BTreeMap<Uuid, u64>,
    /// Keys served a guardrail set from a `protected` or `frozen`
    /// workspace with no published release, each with that workspace
    /// (decision 3 of 2026-11-29), apart from `fallback_keys`.
    pub guardrail_fallbacks: BTreeSet<(Uuid, Uuid)>,
}

/// The keys the doctor's binding lines name (ADR-0085 d12; decisions 3 and
/// 4 of 2026-11-29): never claim text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BindingNames {
    /// Live keys pinned to a release since withdrawn: (key, workspace,
    /// label), `binding.pin_withdrawn`.
    pub withdrawn_pins: Vec<(Uuid, Uuid, String)>,
    /// (key, workspace) pairs this process served a guardrail set at the
    /// promoted tip, `binding.guardrail_fallback`.
    pub guardrail_fallbacks: Vec<(Uuid, Uuid)>,
    /// Live keys an admin issued at `tip` marked `one_person`, still at
    /// `tip`, `binding.one_person_key`.
    pub one_person_keys: Vec<Uuid>,
    /// Live keys an admin or a reviewer of their workspace issued at `tip`
    /// marked `reviewer_tip`, still at `tip`, `binding.reviewer_tip_key`
    /// (R1(b) of 2026-12-01); a key whose issuer lapsed is not among them.
    pub reviewer_tip_keys: Vec<Uuid>,
    /// Live keys marked `reviewer_tip`, still at `tip`, whose issuer's
    /// person no longer qualifies, so they read as `latest`,
    /// `binding.reviewer_tip_lapsed` (R4 of 2026-12-01).
    pub reviewer_tip_lapsed: Vec<Uuid>,
    /// The tenant's persons, its user roots (B4 of 2026-11-30).
    pub persons: u64,
}

/// The rows a read serves from its released workspaces.
#[derive(Debug, Clone, Default)]
pub(crate) struct ReleaseRows {
    /// The workspaces served from a release, whose tips are not served.
    pub workspaces: BTreeSet<Uuid>,
    /// The members, promoted still.
    pub rows: Vec<MemoryRecord>,
    pub ids: BTreeSet<Uuid>,
}

impl ReleaseRows {
    /// Whether a served item is admitted: anything outside a released
    /// workspace, and inside one the caller's own held rows and a member,
    /// never another key's held item (ADR-0085 d5, d6).
    #[must_use]
    pub fn admits(&self, workspace: Uuid, id: Uuid, own_held: bool) -> bool {
        !self.workspaces.contains(&workspace) || own_held || self.ids.contains(&id)
    }
}

impl ServedBinding {
    /// Whether a hit in `workspace` is marked `binding_fallback: tip`.
    #[must_use]
    pub fn falls_back(&self, workspace: Uuid) -> bool {
        self.fallback.contains(&workspace)
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The tenant's persons: its user roots, one per person (ADR-0044 d2),
    /// counted for decision 4 of 2026-11-29 (B4). A tenant with no user
    /// root reads its admin record: one person while it is `sole_admin`
    /// with at most one admin person, else at least two (the fix-round
    /// reading F4 of 2026-12-01).
    pub(crate) async fn tenant_persons(&self, tenant_id: Uuid) -> Result<u64, AppError> {
        let universe = self.universe(tenant_id).await?;
        let roots = self
            .journal
            .workspace_children(tenant_id, universe)
            .await?
            .iter()
            .filter(|w| w.user_root)
            .count() as u64;
        if roots > 0 {
            return Ok(roots);
        }
        let standing = self.journal.admin_standing(tenant_id).await?;
        let admins = standing.persons.len() as u64;
        Ok(if standing.sole_admin && admins <= 1 {
            1
        } else {
            admins.max(2)
        })
    }

    /// Whether `node` lies inside an in-progress root or at an ancestor of
    /// one: the audience of ADR-0080 d16, where d7 admits an agent key at
    /// `tip` outside a user root.
    pub(crate) async fn in_progress_audience(
        &self,
        tenant_id: Uuid,
        node: Uuid,
    ) -> Result<bool, AppError> {
        let ancestry = self
            .journal
            .workspace_ancestry(tenant_id, node)
            .await?
            .unwrap_or_default();
        if ancestry.iter().any(|w| w.in_progress) {
            return Ok(true);
        }
        Ok(self
            .journal
            .workspace_subtree(tenant_id, node)
            .await?
            .iter()
            .any(|w| w.in_progress))
    }

    /// Whether `key`'s scope lies inside or above an in-progress root,
    /// where d7 admits an agent key at `tip`: its default workspace, else
    /// every node it holds a grant on.
    pub(crate) async fn tip_audience(&self, key: &KeyRecord) -> Result<bool, AppError> {
        let nodes: Vec<Uuid> = match key.default_workspace {
            Some(node) => vec![node],
            None => self
                .journal
                .key_access(key.tenant_id, key.key_id)
                .await?
                .map(|a| a.grants.into_iter().map(|g| g.grant.node).collect())
                .unwrap_or_default(),
        };
        if nodes.is_empty() {
            return Ok(false);
        }
        for node in nodes {
            if !self.in_progress_audience(key.tenant_id, node).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The published release `label` names on `workspace`, a withdrawn one
    /// marked, or `None` for a label no published or withdrawn release of
    /// the workspace holds (a candidate never has one, D3).
    async fn published_release(
        &self,
        tenant_id: Uuid,
        workspace: Uuid,
        label: &str,
    ) -> Result<Option<NamedRelease>, AppError> {
        Ok(self
            .journal
            .releases(tenant_id, Some(workspace), None)
            .await?
            .into_iter()
            .find(|r| {
                r.label.as_deref() == Some(label)
                    && matches!(r.state, ReleaseState::Published | ReleaseState::Withdrawn)
            })
            .map(|r| NamedRelease {
                release_id: r.release_id,
                withdrawn: r.state == ReleaseState::Withdrawn,
            }))
    }

    /// Refuses a pin naming a label that is no published release of its
    /// workspace: a pin names only a published label, never a candidate
    /// (D3), and never newly a withdrawn one; a pin `from` already holds
    /// keeps its withdrawn label, served marked (d6).
    async fn check_pins(
        &self,
        tenant_id: Uuid,
        from: &Binding,
        binding: &Binding,
    ) -> Result<(), AppError> {
        let held = |workspace: &Uuid, label: &str| matches!(from, Binding::Pin(old) if old.get(workspace).map(String::as_str) == Some(label));
        if let Binding::Pin(pins) = binding {
            for (workspace, label) in pins {
                let named = self.published_release(tenant_id, *workspace, label).await?;
                if named.is_none_or(|n| n.withdrawn && !held(workspace, label)) {
                    return Err(AppError::Binding {
                        reason: "pin_unpublished",
                        message: format!(
                            "a pin names a published release: workspace {workspace} has none labelled {label}"
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    /// The binding an issuance gives its key (d7; decision 4; R1(b) of
    /// 2026-12-01): the one it sends, or the default by `used_by` and the
    /// user root. An agent or service key at `tip` outside a user root is
    /// admitted inside or above an in-progress root; marked `one_person`,
    /// while the tenant has one person; and marked `reviewer_tip`, when its
    /// issuer's person is an admin person or reviews the key's workspace
    /// (R6: an admin key that counts as no person does not qualify). Any
    /// other is refused `request.validation`, `details.reason:
    /// tip_outside_in_progress`.
    pub(super) async fn issued_binding(
        &self,
        tenant_id: Uuid,
        issuer: &KeyRecord,
        req: &IssueKeyRequest,
        user_key: bool,
        scope: Option<Uuid>,
    ) -> Result<KeyBinding, AppError> {
        let used_by = req.used_by.unwrap_or(UsedBy::Agent);
        let default = default_binding(used_by, user_key);
        let Some(sent) = &req.binding else {
            return Ok(default.into());
        };
        self.check_pins(tenant_id, &Binding::Tip, sent).await?;
        if *sent == Binding::Tip && default != Binding::Tip {
            let audience = match scope {
                Some(node) => self.in_progress_audience(tenant_id, node).await?,
                None => false,
            };
            let persons = self.tenant_persons(tenant_id).await?;
            // R1(b) admits the issuer only where the person it counts as
            // passes R4's test, the one every read of the key applies: an
            // admin key that counts as no person would issue a key that
            // reads as `latest` from its first read (R6 of 2026-12-01;
            // finding r3-new-5).
            let issuer_reviews = match scope {
                Some(node) if !audience && persons != 1 => !self
                    .reviewer_tip_reads(issuer, &[(node, Reach::Scope)], true)
                    .await?
                    .is_empty(),
                _ => false,
            };
            return match tip_issuance(audience, persons, issuer_reviews) {
                Some(mark) => Ok(KeyBinding::marked(Binding::Tip, mark)),
                None if issuer.role == Role::Admin
                    && scope.is_some()
                    && !audience
                    && persons != 1
                    && self.counted_person_of(issuer).await?.is_none() =>
                {
                    Err(AppError::Binding {
                        reason: "tip_outside_in_progress",
                        message: format!(
                            "admin key {} counts as no person, so it issues no agent or service key at tip outside an in-progress workspace: link it to its person (oml keys link-self --person <name> --reason <why>, then the person accepts) first",
                            issuer
                                .name
                                .as_ref()
                                .map_or_else(|| issuer.key_id.to_string(), |n| n.as_str().to_owned())
                        ),
                    })
                }
                None => Err(AppError::Binding {
                    reason: "tip_outside_in_progress",
                    message: "an agent or service key is issued at tip outside a user root only inside or above an in-progress workspace, while the tenant has one person, or by a key whose person is an admin person or reviews its workspace".to_owned(),
                }),
            };
        }
        Ok(sent.clone().into())
    }

    /// The pin entries `to` adds that serve newer content than the node
    /// read under `from` (d7, B3): the release the new entry names was cut
    /// after the one the node read before, the nearest pinned ancestor's
    /// or else its latest; one that cannot be compared is counted, the
    /// stricter class. A node that read no release is narrowed by a pin.
    async fn widening_adds(
        &self,
        tenant_id: Uuid,
        from: &Binding,
        to: &Binding,
    ) -> Result<BTreeSet<Uuid>, AppError> {
        let mut out = BTreeSet::new();
        let Binding::Pin(new) = to else {
            return Ok(out);
        };
        let releases = self.journal.releases(tenant_id, None, None).await?;
        let cut = |workspace: Uuid, label: &str| {
            releases
                .iter()
                .find(|r| r.workspace_id == workspace && r.label.as_deref() == Some(label))
                .map(|r| r.proposed_seq)
        };
        for (workspace, label) in new {
            if matches!(from, Binding::Pin(old) if old.contains_key(workspace)) {
                continue;
            }
            let ancestry: Vec<Uuid> = self
                .journal
                .workspace_ancestry(tenant_id, *workspace)
                .await?
                .unwrap_or_default()
                .iter()
                .map(|w| w.workspace_id)
                .collect();
            let before = match from.pin_for(&ancestry) {
                Some((node, old)) => Some(cut(node, old)),
                None => self
                    .journal
                    .latest_published(tenant_id, *workspace)
                    .await?
                    .map(|r| Some(r.proposed_seq)),
            };
            let Some(before) = before else {
                continue;
            };
            match (before, cut(*workspace, label)) {
                (Some(b), Some(a)) if a <= b => {}
                _ => {
                    out.insert(*workspace);
                }
            }
        }
        Ok(out)
    }

    /// Classes `caller` against `target` for a binding change (d7, O7).
    async fn binding_actor(
        &self,
        caller: &Caller,
        target: &KeyRecord,
        from: &Binding,
        to: &Binding,
    ) -> Result<BindingActor, AppError> {
        let key = caller.key();
        if key.key_id == target.key_id {
            return Ok(BindingActor::Itself);
        }
        if key.role == Role::Admin {
            return Ok(BindingActor::Admin);
        }
        if key.used_by != UsedBy::Person {
            return Ok(BindingActor::Other);
        }
        if target.issued_by == Some(key.key_id) {
            return Ok(BindingActor::Issuer);
        }
        // The workspaces the change reaches: the pins it moves, or the
        // target's grant nodes.
        let affected: Vec<Uuid> = match moved_pins(from, to) {
            pins if !pins.is_empty() => pins,
            _ => self
                .journal
                .key_access(target.tenant_id, target.key_id)
                .await?
                .map(|a| a.grants.into_iter().map(|g| g.grant.node).collect())
                .unwrap_or_default(),
        };
        let mut reviews_all = !affected.is_empty();
        for node in &affected {
            if self
                .require_access(caller, *node, Role::Reviewer, "set_key_binding")
                .await
                .is_err()
            {
                reviews_all = false;
                break;
            }
        }
        let same_person = match (
            key.user.or(key.linked_user),
            target.user.or(target.linked_user),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => target.used_by == UsedBy::Person && key.principal == target.principal,
        };
        Ok(match (same_person, reviews_all) {
            (true, true) => BindingActor::OwnPerson,
            (false, true) if matches!(from, Binding::Pin(_)) => BindingActor::PinReviewer,
            _ => BindingActor::Other,
        })
    }

    /// `POST /v2/keys/{key}/binding` (ADR-0085 d7, d12): the key's binding
    /// becomes `to`, journalled `key.binding_set {key_id, from, to,
    /// by_kind}`. An admin narrowing is an `admin.act` `narrow_binding` of
    /// class narrowing, at once (ADR-0097 d3); a person's widening or
    /// narrowing journals `key.binding_set` alone. The key itself, an
    /// admin's widening and every other key are refused
    /// `request.validation`, `details.field: binding`, by reason; a key the
    /// tenant does not hold is absent; a revoked or session key is refused.
    pub async fn set_key_binding(
        &self,
        bearer: impl Into<Bearer<'_>>,
        key: Reference,
        to: Binding,
        reason: Option<&str>,
    ) -> Result<KeyRecord, AppError> {
        self.set_key_binding_expecting(bearer, key, to, reason, None)
            .await
    }

    /// [`Self::set_key_binding`] with the binding the caller showed: a key
    /// whose binding, read after the chain head, is not `expected` is
    /// refused [`AppError::Binding`] `changed_since` and nothing is
    /// journalled (ADR-0085, note of 2026-12-04; console-3).
    ///
    /// # Errors
    /// As [`Self::set_key_binding`], and `changed_since`.
    pub async fn set_key_binding_expecting(
        &self,
        bearer: impl Into<Bearer<'_>>,
        key: Reference,
        to: Binding,
        reason: Option<&str>,
        expected: Option<&Binding>,
    ) -> Result<KeyRecord, AppError> {
        let caller = self
            .key_act_caller(bearer.into(), "set_key_binding")
            .await?;
        let actor_key = caller.key().clone();
        let tenant_id = actor_key.tenant_id;
        let key_id = self.resolve(&actor_key, NamedKind::Key, &key).await?;
        // The chain head before the key the change is classed against, so a
        // commit between the two fails the chain check (ADR-0097 d2).
        let prev = self.head_event(tenant_id).await?;
        let Some(mut target) = self.journal.key(tenant_id, key_id).await? else {
            return Err(AppError::NotFound);
        };
        if target.revoked_at.is_some() {
            return Err(AppError::Binding {
                reason: "revoked",
                message: "a revoked key's binding does not change".to_owned(),
            });
        }
        if target.credential == Credential::Session {
            return Err(AppError::Binding {
                reason: "session_key",
                message: "a session key reads at tip and its binding does not change".to_owned(),
            });
        }
        let from = target.binding.binding.clone();
        // The binding the caller showed, compared after the chain head, so
        // the change applies to it or not at all (lesson (d); ADR-0085,
        // note of 2026-12-04).
        if expected.is_some_and(|e| *e != from) {
            return Err(AppError::Binding {
                reason: "changed_since",
                message: "the key's binding changed since the caller read it".to_owned(),
            });
        }
        let actor = self.binding_actor(&caller, &target, &from, &to).await?;
        let widening_adds = self.widening_adds(tenant_id, &from, &to).await?;
        let direction =
            change_check_over(&from, &to, actor, &widening_adds).map_err(binding_refused)?;
        // A person's widening, or an O7 pin move, counts the caller as a
        // person: a key linked to a disabled person takes none; a narrowing
        // stays open (ADR-0085 N19; review finding read-11).
        if matches!(
            actor,
            BindingActor::Issuer | BindingActor::OwnPerson | BindingActor::PinReviewer
        ) && direction != Direction::Narrow
        {
            super::refuse_disabled_person(&actor_key, "set_key_binding")?;
        }
        self.check_pins(tenant_id, &from, &to).await?;
        let by_kind = match actor {
            BindingActor::Admin => "admin",
            BindingActor::Issuer => "issuer",
            BindingActor::OwnPerson => "own_person",
            BindingActor::PinReviewer => "pin_reviewer",
            BindingActor::Itself | BindingActor::Other => unreachable!("refused above"),
        };
        let binding = KeyBinding {
            binding: to,
            one_person: target.binding.one_person,
            reviewer_tip: target.binding.reviewer_tip,
        };
        let payload = json!({
            "key_id": key_id.to_string(),
            "from": target.binding.to_json(),
            "to": binding.to_json(),
            "by_kind": by_kind,
        });
        let fold = MetadataFold::KeyBindingSet {
            key_id,
            binding: binding.clone(),
        };
        let act = if actor == BindingActor::Admin {
            debug_assert_eq!(direction, Direction::Narrow);
            Some(
                self.begin_admin_act(
                    &actor_key,
                    AdminActKind::NarrowBinding,
                    json!({
                        "key_id": key_id.to_string(),
                        "name": target.name.as_ref().map(|n| n.as_str()),
                    }),
                    reason,
                    json!({
                        "key_id": key_id.to_string(),
                        "from": target.binding.to_json(),
                        "to": binding.to_json(),
                    }),
                    prev.as_ref(),
                )
                .await?,
            )
        } else {
            None
        };
        let event = self.seal(
            act.as_ref().map_or(prev.as_ref(), |a| Some(&a.event)),
            tenant_id,
            event_types::KEY_BINDING_SET,
            &actor_key.principal,
            Some(actor_key.key_id),
            match &act {
                Some(a) => super::admin_acts::with_act_id(payload, a.act_id()),
                None => payload,
            },
        )?;
        self.commit_with_act(act, vec![(event, fold)]).await?;
        target.binding = binding;
        Ok(target)
    }

    /// How each of `workspaces` is served to `caller` under its binding,
    /// for a read of `read` kind: [`AppError::NonePublished`] naming the
    /// first workspace the key's own scope serves that is `protected` or
    /// `frozen`, holds an approved claim and has no published release
    /// (D2, O2); skipped and fallback workspaces otherwise named (O3;
    /// decisions 2 and 3).
    pub(crate) async fn served_binding(
        &self,
        caller: &Caller,
        workspaces: &[(Uuid, Reach)],
        read: ReadKind,
    ) -> Result<ServedBinding, AppError> {
        let key = caller.key();
        let binding = caller.binding();
        let mut served = ServedBinding {
            lapsed: caller.binding_lapsed(),
            ..ServedBinding::default()
        };
        // A release or candidate test run reads that release in its
        // subtree and the tip elsewhere, whatever the key's binding
        // (ADR-0086 d2, d5).
        if let Some((node, release_id)) = caller.run_release {
            for (workspace, reach) in workspaces {
                if *reach == Reach::Federated {
                    served.skipped.insert(*workspace);
                    continue;
                }
                let inside = self
                    .journal
                    .workspace_ancestry(key.tenant_id, *workspace)
                    .await?
                    .unwrap_or_default()
                    .iter()
                    .any(|w| w.workspace_id == node);
                if inside {
                    served.released.push((
                        *workspace,
                        NamedRelease {
                            release_id,
                            withdrawn: false,
                        },
                    ));
                }
            }
            return Ok(served);
        }
        // A tip key reads its scope and the public nodes as before; only a
        // federated source resolves for it (O3), which the federation
        // planner asks for apart.
        if !binding.release_bound() && workspaces.iter().all(|(_, r)| *r != Reach::Federated) {
            return Ok(served);
        }
        let tenant_id = key.tenant_id;
        let universe = self.universe(tenant_id).await?;
        // R1(a) of 2026-12-01: a release-bound person's key whose person is
        // an admin person or reviews the workspace reads its tip, marked.
        let reviewer_tip = if binding.release_bound() {
            self.reviewer_tip_reads(key, workspaces, false).await?
        } else {
            BTreeSet::new()
        };
        let mut refused: Option<Uuid> = None;
        // The workspaces served the tip under R1(a), counted apart from
        // D2's fallbacks (finding r2-new-5).
        let mut r1_tip = false;
        let mut d2_fallback: BTreeSet<Uuid> = BTreeSet::new();
        for (workspace, reach) in workspaces {
            let Some(record) = self.journal.workspace(tenant_id, *workspace).await? else {
                continue;
            };
            let facts = WorkspaceFacts {
                status: record.status,
                universe: record.workspace_id == universe,
                holds_approved: self.holds_approved(tenant_id, &record).await?,
                reach: *reach,
                release: self.named_release(caller, &record, *reach).await?,
            };
            let r1 = reviewer_tip.contains(workspace) && !facts.universe;
            let resolution = if r1 {
                Resolution::Fallback
            } else {
                resolve(binding, &facts, read)
            };
            match resolution {
                Resolution::Tip => {}
                Resolution::Release(r) => served.released.push((*workspace, r)),
                Resolution::Fallback if r1 => {
                    r1_tip = true;
                    served.fallback.insert(*workspace);
                }
                Resolution::Fallback => {
                    d2_fallback.insert(*workspace);
                    served.fallback.insert(*workspace);
                }
                Resolution::Skip => {
                    served.skipped.insert(*workspace);
                }
                Resolution::Refuse => {
                    refused.get_or_insert(*workspace);
                }
            }
        }
        if let Some(workspace) = refused {
            self.observer.binding_refused();
            *self
                .binding_reads
                .lock()
                .expect("binding reads")
                .entry(tenant_id)
                .or_default()
                .refused
                .entry(workspace)
                .or_default() += 1;
            return Err(AppError::NonePublished {
                workspace,
                binding: binding.kind(),
            });
        }
        if r1_tip && caller.first_reviewer_tip_read() {
            // R1(a)'s read is no fallback: its own count and info line,
            // never D2's warning (finding r2-new-5), counted once a request
            // however many times the request resolves its binding, as a
            // recall does for its hits and its skill offer (finding
            // r3-new-3).
            self.observer.binding_reviewer_tip();
            self.binding_reads
                .lock()
                .expect("binding reads")
                .entry(tenant_id)
                .or_default()
                .reviewer_tip_read_keys
                .insert(key.key_id);
        }
        if !d2_fallback.is_empty() {
            // One count a request, however many times the request resolves
            // its binding (#565); the doctor's sets below are idempotent.
            if caller.first_binding_fallback() {
                self.observer.binding_fallback();
            }
            let mut reads = self.binding_reads.lock().expect("binding reads");
            let reads = reads.entry(tenant_id).or_default();
            // A guardrail set served at the tip is decision 3's own line,
            // named by key and workspace; every other fallback is D2's.
            if read == ReadKind::GuardrailSet {
                for workspace in &d2_fallback {
                    reads.guardrail_fallbacks.insert((key.key_id, *workspace));
                }
            } else {
                reads.fallback_keys.insert(key.key_id);
            }
        }
        Ok(served)
    }

    /// The workspaces of `workspaces`, outside a federated source's reach,
    /// whose tip `key`'s person reads whatever their releases (R1 of
    /// 2026-12-01), as [`Self::person_tip_nodes`] reads that person. A key
    /// that counts as no person reads none this way, and so does a key not
    /// used by a person unless `any_use` (an issuer's own key, R1(b)).
    pub(crate) async fn reviewer_tip_reads(
        &self,
        key: &KeyRecord,
        workspaces: &[(Uuid, Reach)],
        any_use: bool,
    ) -> Result<BTreeSet<Uuid>, AppError> {
        if !any_use && key.used_by != UsedBy::Person {
            return Ok(BTreeSet::new());
        }
        let Some(person) = self.counted_person_of(key).await? else {
            return Ok(BTreeSet::new());
        };
        let nodes: Vec<Uuid> = workspaces
            .iter()
            .filter(|(_, reach)| *reach != Reach::Federated)
            .map(|(w, _)| *w)
            .collect();
        self.person_tip_nodes(key.tenant_id, &person, &nodes).await
    }

    /// The nodes of `nodes` whose tip `person` reads under R1 of 2026-12-01,
    /// read now: every one when the person is a live admin person, else
    /// each on which a live person's key of theirs, neither revoked,
    /// expired nor suspended, holds reviewer effective access, on it or an
    /// ancestor; none for a disabled person, who stands as neither (R1(a),
    /// R1(b) and R4; findings r2-new-3 and r2-new-7).
    pub(crate) async fn person_tip_nodes(
        &self,
        tenant_id: Uuid,
        person: &oml_domain::name::Name,
        nodes: &[Uuid],
    ) -> Result<BTreeSet<Uuid>, AppError> {
        let mut out = BTreeSet::new();
        if nodes.is_empty() || self.journal.person_disabled(tenant_id, person).await? {
            return Ok(out);
        }
        let admin = self
            .journal
            .admin_standing(tenant_id)
            .await?
            .persons
            .iter()
            .any(|p| &p.user == person && !p.disabled);
        if admin {
            out.extend(nodes.iter().copied());
            return Ok(out);
        }
        out.extend(self.person_reviewer_nodes(tenant_id, person, nodes).await?);
        Ok(out)
    }

    /// The nodes of `nodes` on which a live key of `person`'s, neither
    /// revoked, expired nor suspended, that counts as them holds reviewer
    /// effective access, on the node or an ancestor (R1 of 2026-12-01;
    /// ADR-0097 d5's reviewer person, amendment of 2026-12-03, answer 33).
    pub(crate) async fn person_reviewer_nodes(
        &self,
        tenant_id: Uuid,
        person: &oml_domain::name::Name,
        nodes: &[Uuid],
    ) -> Result<BTreeSet<Uuid>, AppError> {
        let mut out = BTreeSet::new();
        let now = self.clock.now();
        let mut reviewers = Vec::new();
        for r in self.journal.web_person_reviewers(tenant_id).await? {
            if r.key.revoked_at.is_none()
                && r.key.suspended.is_none()
                && !r.key.expired_at(&now)
                && self.counted_person_of(&r.key).await?.as_ref() == Some(person)
            {
                reviewers.push(r);
            }
        }
        if reviewers.is_empty() {
            return Ok(out);
        }
        for node in nodes {
            let ids: Vec<Uuid> = self
                .journal
                .workspace_ancestry(tenant_id, *node)
                .await?
                .unwrap_or_default()
                .iter()
                .map(|w| w.workspace_id)
                .collect();
            if reviewers
                .iter()
                .any(|r| effective_roles(&r.grants, &r.denials, &ids).contains(&Role::Reviewer))
            {
                out.insert(*node);
            }
        }
        Ok(out)
    }

    /// Whether `key`, marked `reviewer_tip` and at `tip`, reads as `latest`
    /// because its issuer's person no longer qualifies (R4 of 2026-12-01):
    /// that person, `issuer_person`, is neither a live admin person nor
    /// holds reviewer on the key's default workspace or an ancestor, or is
    /// disabled. An issuer that counted as no person, or a key with no
    /// default workspace, never qualifies. `false` for every other key.
    pub(crate) async fn reviewer_tip_lapsed(&self, key: &KeyRecord) -> Result<bool, AppError> {
        // A tenant key linked to a disabled person reads as `latest` too,
        // its items marked as R4's are (R7 of 2026-12-03; #563); the store
        // read the person's state with the key (#587).
        if key.binding.binding == Binding::Tip && key.linked_person_disabled {
            return Ok(true);
        }
        if !key.binding.reviewer_tip || key.binding.binding != Binding::Tip {
            return Ok(false);
        }
        let (Some(person), Some(node)) = (&key.issuer_person, key.default_workspace) else {
            return Ok(true);
        };
        Ok(!self
            .person_tip_nodes(key.tenant_id, person, &[node])
            .await?
            .contains(&node))
    }

    /// `search.sources` with each skipped workspace named `none_published`
    /// (O3; decision 2 of 2026-11-29); a scope read with none skipped keeps
    /// its report as it was.
    pub(crate) async fn name_skipped(
        &self,
        caller: &Caller,
        bound: &ServedBinding,
        report: Option<SourcesReport>,
    ) -> Result<Option<SourcesReport>, AppError> {
        if bound.skipped.is_empty() {
            return Ok(report);
        }
        let mut report = report.unwrap_or(SourcesReport {
            mode: "scope",
            considered: 0,
            searched: Vec::new(),
            cut: CutReport::default(),
            skipped: Vec::new(),
        });
        for workspace in &bound.skipped {
            let ancestry = self
                .journal
                .workspace_ancestry(caller.key().tenant_id, *workspace)
                .await?
                .unwrap_or_default();
            report.skipped.push(SkippedSource {
                workspace_id: *workspace,
                workspace_path: super::served_path(caller, &ancestry),
                reason: "none_published",
            });
        }
        Ok(Some(report))
    }

    /// The tenant's binding reads since this process started (the doctor's
    /// binding lines; ADR-0085 d12).
    #[must_use]
    pub fn binding_reads(&self, tenant_id: Uuid) -> BindingReads {
        self.binding_reads
            .lock()
            .expect("binding reads")
            .get(&tenant_id)
            .cloned()
            .unwrap_or_default()
    }

    /// The members a read serves from its released workspaces, of `kinds`
    /// (every kind when empty), with an admin fix overlaid (ADR-0085 d6;
    /// ADR-0089 d5): a member still its claim's tip is served as cut; for
    /// any other, a claim tip an unreverted fix serves stands in for it, the
    /// admin's version for an edit, the previous promoted version a
    /// demotion made the tip again, and nothing for a retirement; a member
    /// a reviewed change superseded is served until the next cut (O4); a
    /// member demoted or erased with no fix tip standing in drops out. One
    /// members read per release, one read of the member rows, and one tip
    /// read per member that is no longer its claim's tip.
    pub(crate) async fn release_rows(
        &self,
        caller: &Caller,
        bound: &ServedBinding,
        kinds: &[MemoryKind],
    ) -> Result<ReleaseRows, AppError> {
        let tenant_id = caller.key().tenant_id;
        let mut out = ReleaseRows::default();
        if bound.released.is_empty() {
            return Ok(out);
        }
        let started = std::time::Instant::now();
        // The release each workspace resolved to: a member is served only
        // in a workspace its own release serves, so nested releases never
        // mix, an ancestor's members never serving beside a child's own
        // release or pin (ADR-0085 d6, B3).
        let resolved: std::collections::BTreeMap<Uuid, Uuid> = bound
            .released
            .iter()
            .map(|(w, r)| (*w, r.release_id))
            .collect();
        out.workspaces = resolved.keys().copied().collect();
        let mut read: BTreeSet<Uuid> = BTreeSet::new();
        for (_, release) in &bound.released {
            if !read.insert(release.release_id) {
                continue;
            }
            let from =
                |m: &MemoryRecord| resolved.get(&m.workspace_id) == Some(&release.release_id);
            let ids: Vec<Uuid> = self
                .journal
                .release_members(tenant_id, release.release_id)
                .await?
                .into_iter()
                .filter(|m| kinds.is_empty() || kinds.contains(&m.kind))
                .map(|m| m.memory_id)
                .collect();
            if ids.is_empty() {
                continue;
            }
            for member in self.journal.memories(tenant_id, &ids).await? {
                if !from(&member) {
                    continue;
                }
                if member.status == MemoryStatus::Promoted && member.is_tip {
                    if !member.retirement {
                        out.rows.push(member);
                    }
                    continue;
                }
                let tip = self
                    .journal
                    .claim_tip(tenant_id, member.workspace_id, &member.claim_key)
                    .await?;
                match tip {
                    Some(tip)
                        if tip.memory_id != member.memory_id
                            && tip
                                .approval
                                .as_ref()
                                .and_then(|a| a.fix)
                                .is_some_and(|f| !f.reverted) =>
                    {
                        if !tip.retirement && (kinds.is_empty() || kinds.contains(&tip.kind)) {
                            out.rows.push(tip);
                        }
                    }
                    _ if member.status == MemoryStatus::Promoted && !member.retirement => {
                        out.rows.push(member);
                    }
                    _ => {}
                }
            }
        }
        out.ids = out.rows.iter().map(|m| m.memory_id).collect();
        self.observer
            .release_read_join(started.elapsed().as_secs_f64());
        Ok(out)
    }

    /// Whether `memory` is served under `bound`: `None` when no release
    /// serves its workspace, else whether the release serves this version,
    /// by [`Self::release_rows`]'s rule read for its one claim (ADR-0085
    /// d6; ADR-0089 d5): the member when it is the promoted tip or a
    /// promoted version an unreverted admin fix does not overlay, the
    /// fixing tip when one does, nothing for a retirement. A get by id
    /// reads the one member of its claim, never the whole manifest (#550).
    pub(crate) async fn release_serves(
        &self,
        caller: &Caller,
        bound: &ServedBinding,
        memory: &MemoryRecord,
    ) -> Result<Option<bool>, AppError> {
        let Some((_, release)) = bound
            .released
            .iter()
            .find(|(w, _)| *w == memory.workspace_id)
        else {
            return Ok(None);
        };
        let tenant_id = caller.key().tenant_id;
        let started = std::time::Instant::now();
        let served = self
            .release_served_of_claim(tenant_id, release.release_id, memory)
            .await?;
        self.observer
            .release_read_join(started.elapsed().as_secs_f64());
        Ok(Some(served == Some(memory.memory_id)))
    }

    /// The version `release_id` serves for `memory`'s claim, if any.
    async fn release_served_of_claim(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
        memory: &MemoryRecord,
    ) -> Result<Option<Uuid>, AppError> {
        let Some(entry) = self
            .journal
            .release_member(
                tenant_id,
                release_id,
                memory.workspace_id,
                &memory.claim_key,
            )
            .await?
        else {
            return Ok(None);
        };
        let member = if entry.memory_id == memory.memory_id {
            Some(memory.clone())
        } else {
            self.journal.memory(tenant_id, entry.memory_id).await?
        };
        let Some(member) = member else {
            return Ok(None);
        };
        if member.status == MemoryStatus::Promoted && member.is_tip {
            return Ok((!member.retirement).then_some(member.memory_id));
        }
        let tip = self
            .journal
            .claim_tip(tenant_id, member.workspace_id, &member.claim_key)
            .await?;
        Ok(match tip {
            Some(tip)
                if tip.memory_id != member.memory_id
                    && tip
                        .approval
                        .as_ref()
                        .and_then(|a| a.fix)
                        .is_some_and(|f| !f.reverted) =>
            {
                (!tip.retirement).then_some(tip.memory_id)
            }
            _ if member.status == MemoryStatus::Promoted && !member.retirement => {
                Some(member.memory_id)
            }
            _ => None,
        })
    }

    /// Whether the workspace's own promoted versions hold a claim (O2).
    async fn holds_approved(
        &self,
        tenant_id: Uuid,
        workspace: &WorkspaceRecord,
    ) -> Result<bool, AppError> {
        Ok(self
            .journal
            .workspace_holds_promoted(tenant_id, workspace.workspace_id)
            .await?)
    }

    /// The release `caller`'s binding names on `workspace`: the pinned one
    /// on the nearest pinned node, or the latest published, not withdrawn
    /// release whose subtree holds it, an admin re-point followed (d6, d13).
    /// A federated source reads its latest whatever the binding (O3).
    async fn named_release(
        &self,
        caller: &Caller,
        workspace: &WorkspaceRecord,
        reach: Reach,
    ) -> Result<Option<NamedRelease>, AppError> {
        let key = caller.key();
        if reach != Reach::Federated {
            let ancestry: Vec<Uuid> = self
                .journal
                .workspace_ancestry(key.tenant_id, workspace.workspace_id)
                .await?
                .unwrap_or_default()
                .iter()
                .map(|w| w.workspace_id)
                .collect();
            if let Some((node, label)) = caller.binding().pin_for(&ancestry) {
                return self.published_release(key.tenant_id, node, label).await;
            }
        }
        Ok(self
            .journal
            .latest_published(key.tenant_id, workspace.workspace_id)
            .await?
            .map(|r| NamedRelease {
                release_id: r.release_id,
                withdrawn: false,
            }))
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: crate::ports::WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The keys the doctor's binding lines name (ADR-0085 d12; decisions 3
    /// and 4 of 2026-11-29): live keys pinned to a withdrawn release, the
    /// guardrail-set fallbacks this process served, and the `one_person`
    /// keys still at `tip`, with the tenant's persons.
    ///
    /// # Errors
    /// The store's.
    pub async fn binding_names(&self, tenant_id: Uuid) -> Result<BindingNames, AppError> {
        let mut out = BindingNames {
            guardrail_fallbacks: self
                .binding_reads(tenant_id)
                .guardrail_fallbacks
                .into_iter()
                .collect(),
            persons: self.tenant_persons(tenant_id).await?,
            ..BindingNames::default()
        };
        // One read of the tenant's withdrawn releases resolves every pin,
        // not one read per pin entry (finding server-new-2).
        let withdrawn: BTreeSet<(Uuid, String)> = self
            .journal
            .releases(tenant_id, None, Some(ReleaseState::Withdrawn))
            .await?
            .into_iter()
            .filter_map(|r| r.label.map(|label| (r.workspace_id, label)))
            .collect();
        // One read of the tenant's reading keys serves the pin lines and
        // R7's (#587; review finding read-7).
        let reading = self.journal.live_reading_keys(tenant_id).await?;
        for key in &reading {
            if let Binding::Pin(pins) = &key.binding.binding {
                for (workspace, label) in pins {
                    if withdrawn.contains(&(*workspace, label.clone())) {
                        out.withdrawn_pins
                            .push((key.key_id, *workspace, label.clone()));
                    }
                }
            }
        }
        let tip_agents = self.journal.live_tip_agent_keys(tenant_id).await?;
        out.one_person_keys = tip_agents
            .iter()
            .filter(|k| k.binding.one_person)
            .map(|k| k.key_id)
            .collect();
        // R7 of 2026-12-03: a tenant key at `tip` linked to a disabled
        // person reads as latest, named on R4's line (#563); each key
        // carries its person's state from the one read of the keys (#587).
        out.reviewer_tip_lapsed.extend(
            reading
                .iter()
                .filter(|k| {
                    k.binding.binding == Binding::Tip
                        && !k.binding.reviewer_tip
                        && k.linked_person_disabled
                })
                .map(|k| k.key_id),
        );
        // R4 of 2026-12-01: a key whose issuer's person no longer
        // qualifies reads as latest, named on its own line.
        for key in tip_agents.iter().filter(|k| k.binding.reviewer_tip) {
            if self.reviewer_tip_lapsed(key).await? {
                out.reviewer_tip_lapsed.push(key.key_id);
            } else {
                out.reviewer_tip_keys.push(key.key_id);
            }
        }
        Ok(out)
    }

    /// [`Self::binding_names`] for the doctor's rescan window, to an admin
    /// key; a `maintenance` key reads the counts alone and no key is named
    /// (ADR-0097 d18).
    ///
    /// # Errors
    /// The caller's key, and the store's.
    pub async fn admin_binding_names(
        &self,
        bearer: impl Into<crate::types::Bearer<'_>>,
    ) -> Result<BindingNames, AppError> {
        let admin = self.counts_caller(bearer, "rescan").await?.key;
        if admin.role == Role::Maintenance {
            return Ok(BindingNames::default());
        }
        self.binding_names(admin.tenant_id).await
    }
}

/// The refusal of a binding change, by the domain's reason.
fn binding_refused(refusal: BindingRefusal) -> AppError {
    AppError::Binding {
        reason: refusal.reason(),
        message: refusal.to_string(),
    }
}

impl crate::types::RecallResult {
    /// Every steering row and hit from a fallback workspace marked
    /// `binding_fallback: tip` (D2: on every hit, not only the answer), and
    /// from a pinned release since withdrawn marked `withdrawn: true` (d6).
    #[must_use]
    pub(crate) fn mark_fallback(mut self, bound: &ServedBinding) -> Self {
        for served in &mut self.steering {
            served.binding_fallback = bound.falls_back(served.memory.workspace_id);
            served.release_withdrawn = bound.withdrawn(served.memory.workspace_id);
            served.reviewer_tip_lapsed = bound.lapsed;
        }
        for hit in &mut self.hits {
            hit.served.binding_fallback = bound.falls_back(hit.served.memory.workspace_id);
            hit.served.release_withdrawn = bound.withdrawn(hit.served.memory.workspace_id);
            hit.served.reviewer_tip_lapsed = bound.lapsed;
        }
        self
    }
}
