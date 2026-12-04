//! The release groups of To do (ADR-0083 d11, amended 2026-11-18 and by
//! decision 14 of 2026-11-29; ADR-0085 d4, d9, d12; A4 of 2026-11-30): the
//! proposals a person's reviewer key may publish, the loosening withdrawals
//! it may acknowledge, and the workspaces whose approved content no
//! published release carries. Each is computed under the key's reviewer
//! grants, so it lists only what the key could already act on, and none
//! names a person (A5).

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use oml_domain::WorkspaceStatus;
use oml_domain::name::{NamedKind, Reference};
use oml_domain::release::{ReleaseRecord, ReleaseState};

use super::{App, Caller, require_person_reviewer};
use crate::ports::{Clock, IdGen, JournalStore, Scanner, Signer};
use crate::types::{AppError, Bearer, TODO_COUNT_CAP};

/// The most rows one release list answers; past it the list says
/// `truncated` (chosen, not measured, as the To do counts' cap).
pub const RELEASE_TODO_MAX: usize = 1_000;

/// A workspace whose approved content no published release carries
/// (ADR-0083 d11, amended 2026-11-18; decision 14 of 2026-11-29).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreleasedRow {
    pub workspace_id: Uuid,
    /// The promoted tips of its subtree that are members neither of its
    /// latest published release nor of a candidate; every promoted tip
    /// where it has no published release.
    pub approved_not_released: u64,
    /// Whether the workspace has a published release; false for a
    /// `protected` or `frozen` one with none, whose `latest` readers D2
    /// refuses.
    pub published: bool,
}

/// The release groups of To do, under one reviewer key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseTodo {
    /// Releases to ratify: candidates the key may publish, oldest first.
    pub ratify: Vec<ReleaseRecord>,
    /// Withdrawal alerts: loosening withdrawals another person must
    /// acknowledge, oldest first.
    pub withdrawals: Vec<ReleaseRecord>,
    /// Approved, not in a release, by workspace in id order.
    pub unreleased: Vec<UnreleasedRow>,
    /// A list passed [`RELEASE_TODO_MAX`].
    pub truncated: bool,
    /// Each listed workspace's path as the key reads it (ADR-0025 d14).
    pub paths: BTreeMap<Uuid, String>,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `GET /v2/review/releases` and `GET /v2/review/withdrawals` (A4 of
    /// 2026-11-30): the release groups a person's reviewer key acts on at
    /// `workspace` and below, or across every workspace it reviews. A key
    /// that is not a person's reviewer key is refused as the held listing
    /// refuses it; a workspace the key cannot resolve answers nothing.
    ///
    /// # Errors
    /// The refusals above, the caller's authentication, and the store's.
    pub async fn release_todo(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Option<&Reference>,
    ) -> Result<ReleaseTodo, AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        require_person_reviewer(&caller.key)?;
        self.release_todo_of(&caller, workspace).await
    }

    /// [`Self::release_todo`] for an authenticated reviewer caller.
    pub(crate) async fn release_todo_of(
        &self,
        caller: &Caller,
        workspace: Option<&Reference>,
    ) -> Result<ReleaseTodo, AppError> {
        let key = &caller.key;
        let tenant_id = key.tenant_id;
        let (mut nodes, walked) = self.reviewer_nodes_walked(caller).await?;
        if let Some(workspace) = workspace {
            let root = match self.resolve(key, NamedKind::Workspace, workspace).await {
                Ok(root) => root,
                Err(AppError::NotFound) => return Ok(ReleaseTodo::default()),
                Err(e) => return Err(e),
            };
            let subtree: BTreeSet<Uuid> = self
                .journal
                .workspace_subtree(tenant_id, root)
                .await?
                .into_iter()
                .map(|w| w.workspace_id)
                .collect();
            nodes.retain(|n| subtree.contains(n));
        }
        if nodes.is_empty() {
            return Ok(ReleaseTodo::default());
        }
        let reviewed: BTreeSet<Uuid> = nodes.iter().copied().collect();
        let person = self.counted_person_of(key).await?;
        let mut releases = self.journal.releases(tenant_id, None, None).await?;
        releases.retain(|r| reviewed.contains(&r.workspace_id));
        releases.sort_by_key(|r| (r.proposed_seq, r.release_id));
        // A proposal another person cut: the publisher is never the
        // proposer's person (d4), nor the proposing key.
        let ratify: Vec<ReleaseRecord> = releases
            .iter()
            .filter(|r| {
                r.state == ReleaseState::Proposed
                    && r.proposer_key_id != key.key_id
                    && person.is_some()
                    && r.proposer_person.as_ref() != person.as_ref()
            })
            .cloned()
            .collect();
        // A loosening withdrawal another person than its withdrawer
        // acknowledges (d9).
        let withdrawals: Vec<ReleaseRecord> = releases
            .iter()
            .filter(|r| {
                r.awaits_acknowledgement()
                    && person.is_some()
                    && r.withdrawn_by_person.as_ref() != person.as_ref()
            })
            .cloned()
            .collect();
        let unreleased = self
            .unreleased_rows(tenant_id, &nodes, &walked, &releases)
            .await?;
        let truncated = ratify.len() > RELEASE_TODO_MAX || withdrawals.len() > RELEASE_TODO_MAX;
        let ratify: Vec<ReleaseRecord> = ratify.into_iter().take(RELEASE_TODO_MAX).collect();
        let withdrawals: Vec<ReleaseRecord> =
            withdrawals.into_iter().take(RELEASE_TODO_MAX).collect();
        let listed: BTreeSet<Uuid> = ratify
            .iter()
            .chain(&withdrawals)
            .map(|r| r.workspace_id)
            .chain(unreleased.iter().map(|u| u.workspace_id))
            .collect();
        let mut paths = BTreeMap::new();
        for id in listed {
            if let Some(ancestry) = self.journal.workspace_ancestry(tenant_id, id).await? {
                paths.insert(id, super::served_path(caller, &ancestry));
            }
        }
        Ok(ReleaseTodo {
            ratify,
            withdrawals,
            unreleased,
            truncated,
            paths,
        })
    }

    /// The "approved, not in a release" rows: each reviewed workspace with
    /// a published release, N the promoted tips of its subtree in neither
    /// its latest published release nor a candidate; and each reviewed
    /// `protected` or `frozen` workspace with approved content and no
    /// published release, N every promoted tip of its subtree. `universe`
    /// is never listed (O2). A workspace with N = 0 is not listed.
    async fn unreleased_rows(
        &self,
        tenant_id: Uuid,
        nodes: &[Uuid],
        walked: &BTreeMap<Uuid, crate::types::WorkspaceRecord>,
        releases: &[ReleaseRecord],
    ) -> Result<Vec<UnreleasedRow>, AppError> {
        let mut by_node: BTreeMap<Uuid, Vec<&ReleaseRecord>> = BTreeMap::new();
        for r in releases {
            by_node.entry(r.workspace_id).or_default().push(r);
        }
        let mut rows = Vec::new();
        let notes = self.notes_documents(tenant_id).await?;
        for &node in nodes {
            let Some(record) = walked.get(&node) else {
                continue;
            };
            if record.parent_id.is_none() {
                continue;
            }
            let own = by_node.get(&node).map(Vec::as_slice).unwrap_or_default();
            let latest = own
                .iter()
                .filter(|r| r.state == ReleaseState::Published)
                .max_by_key(|r| (r.published_seq, r.release_id));
            let production = matches!(
                record.status,
                WorkspaceStatus::Protected | WorkspaceStatus::Frozen
            );
            if latest.is_none() && !production {
                continue;
            }
            let subtree: Vec<Uuid> = self
                .journal
                .workspace_subtree(tenant_id, node)
                .await?
                .into_iter()
                .map(|w| w.workspace_id)
                .collect();
            let tips = self.journal.promoted_tip_ids(tenant_id, &subtree).await?;
            if tips.is_empty() {
                continue;
            }
            let mut carried: BTreeSet<Uuid> = BTreeSet::new();
            // A release's notes document is never "not in a release": a cut
            // to carry it would write notes of its own (ADR-0085 O6; N7 of
            // 2026-12-03); a person's version at its key is counted (N7 as
            // amended 2026-12-04).
            for (w, key) in notes.iter().filter(|(w, _)| subtree.contains(w)) {
                if let Some(tip) = self.journal.claim_tip(tenant_id, *w, key).await?
                    && super::release_notes::is_notes_document(&notes, &tip)
                {
                    carried.insert(tip.memory_id);
                }
            }
            for r in own.iter().filter(|r| {
                r.state == ReleaseState::Proposed
                    || latest.is_some_and(|l| l.release_id == r.release_id)
            }) {
                carried.extend(
                    self.journal
                        .release_members(tenant_id, r.release_id)
                        .await?
                        .into_iter()
                        .map(|m| m.memory_id),
                );
            }
            let n = tips.iter().filter(|t| !carried.contains(t)).count() as u64;
            if n > 0 {
                rows.push(UnreleasedRow {
                    workspace_id: node,
                    approved_not_released: n.min(TODO_COUNT_CAP),
                    published: latest.is_some(),
                });
            }
        }
        Ok(rows)
    }
}
