//! The release gates of ADR-0086 d6 once tests and impact are built
//! (#420; decisions 1 and 15 of 2026-11-29; A7 of 2026-11-30): the gate
//! list in a workspace's review policy, changed by one person's proposal
//! and another's ratification (`workspace.gates_set`); a ratifier's
//! override of one failing case or blocking finding; the gates a publish
//! needs cleared for the candidate's digest; and the Gate overrides group
//! of `GET /v2/review/gates`.

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::name::{Name, NamedKind, Reference};
use oml_domain::release::{
    Gate, GateList, GateOutcome, GateOverride, GateRecord, ReleaseRecord, ReleaseState,
};
use oml_domain::{MemoryKind, Role, UsedBy, event_types};

use super::{App, require_admissible};
use crate::ports::{Clock, IdGen, JournalStore, MetadataFold, Scanner, Signer};
use crate::types::{AppError, Bearer, GateListProposal, ProposalEnd};

/// Gate 3 or 4 on one candidate as `GET /v2/review/gates` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockingGate {
    pub release_id: Uuid,
    pub workspace_id: Uuid,
    pub manifest_digest: String,
    pub gate: Gate,
    /// `pending` (not recorded for the digest) or `failed`.
    pub state: &'static str,
    /// The failing cases or blocking findings no override waives yet.
    pub open: Vec<String>,
}

/// What `GET /v2/review/gates` answers the calling person: the blocking
/// gates on candidates its key would ratify, and the gate-list proposals
/// it would ratify (ADR-0083 d11; ADR-0086 d6).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReviewGates {
    pub gates: Vec<BlockingGate>,
    pub proposals: Vec<GateListProposal>,
}

/// A workspace's gate list as its review policy serves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateListView {
    pub workspace_id: Uuid,
    pub gates: GateList,
    /// Whether a ratified proposal set it; `false` is d6's default.
    pub set: bool,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The gate list in force on `workspace_id` (d6): its newest ratified
    /// proposal's, else the default.
    pub(crate) async fn gate_list(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<GateListView, AppError> {
        let set = self
            .journal
            .gate_lists(tenant_id, Some(workspace_id))
            .await?
            .into_iter()
            .filter(|p| p.ratified)
            .max_by(|a, b| {
                a.ratified_at
                    .as_ref()
                    .map(oml_domain::EventTime::unix_micros)
                    .cmp(
                        &b.ratified_at
                            .as_ref()
                            .map(oml_domain::EventTime::unix_micros),
                    )
            });
        Ok(GateListView {
            workspace_id,
            gates: set.as_ref().map_or(GateList::DEFAULT, |p| p.gates),
            set: set.is_some(),
        })
    }

    /// The review policy object a workspace read serves (ADR-0012 d3, as
    /// ADR-0086 d6 amends it): `k`, the roles, and the gate list.
    pub(crate) async fn review_policy_of(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Value, AppError> {
        let list = self.gate_list(tenant_id, workspace_id).await?;
        let mut policy = super::review_policy();
        policy["gates"] = json!(list.gates.names());
        policy["gates_default"] = json!(!list.set);
        Ok(policy)
    }

    /// The key a gate-list act or an override runs under (d6): a person's
    /// reviewer key on the node, counting as a person; an admin, agent or
    /// service key is `access.verb_ceiling`. Answers the person.
    async fn gate_person(
        &self,
        caller: &super::Caller,
        workspace_id: Uuid,
        verb: &'static str,
    ) -> Result<Name, AppError> {
        let key = &caller.key;
        if key.role == Role::Admin || key.used_by != UsedBy::Person {
            return Err(AppError::VerbCeiling {
                role: key.role,
                verb,
            });
        }
        require_admissible(key, Role::Reviewer, verb)?;
        self.require_access(caller, workspace_id, Role::Reviewer, verb)
            .await?;
        self.counted_person_of(key)
            .await?
            .ok_or(AppError::CountsAsNoPerson { act: "gate list" })
    }

    /// `GET /v2/workspaces/{w}/gates` (d6): the list in force and the
    /// pending proposal, to a key that reads the node.
    ///
    /// # Errors
    /// The caller's key and access, and the store's.
    pub async fn workspace_gates(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
    ) -> Result<(GateListView, Option<GateListProposal>), AppError> {
        const VERB: &str = "workspace_gates";
        let caller = self.authenticate_bearer(bearer.into()).await?;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        self.require_access(&caller, workspace_id, Role::Reader, VERB)
            .await?;
        let tenant_id = caller.key.tenant_id;
        let pending = self
            .journal
            .gate_lists(tenant_id, Some(workspace_id))
            .await?
            .into_iter()
            .find(GateListProposal::pending);
        Ok((self.gate_list(tenant_id, workspace_id).await?, pending))
    }

    /// `POST /v2/workspaces/{w}/gates {gates}` (d6; decision 15): one
    /// person's reviewer key proposes the node's gate list, the names of
    /// gates 1, 3 and 4 it applies, journalled `workspace.gates_proposed`;
    /// the list in force is unchanged until another person ratifies. A
    /// name other than `scan`, `tests` and `impact`, or one given twice,
    /// is `request.validation` naming `gates`; a second proposal while one
    /// is pending is `proposal.pending`.
    ///
    /// # Errors
    /// The refusals above, the caller's key and access, and the store's.
    pub async fn propose_gates(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        names: &[String],
    ) -> Result<GateListProposal, AppError> {
        const VERB: &str = "propose_gates";
        let caller = self.approval_caller(bearer.into(), VERB).await?;
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        let person = self.gate_person(&caller, workspace_id, VERB).await?;
        let gates = GateList::from_names(names).map_err(|word| AppError::AdminField {
            field: "gates",
            message: format!(
                "gates names scan, tests and impact, each at most once; review and publish always apply, not {word:?}"
            ),
        })?;
        // The head before the pending proposal is read, so one committed in
        // between fails this commit and the retry finds it (ADR-0097 d2).
        let prev = self.head_event(tenant_id).await?;
        if let Some(live) = self
            .journal
            .gate_lists(tenant_id, Some(workspace_id))
            .await?
            .into_iter()
            .find(GateListProposal::pending)
        {
            return Err(AppError::GateListPending {
                proposal_id: live.proposal_id,
            });
        }
        let proposal_id = self.ids.new_id();
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::WORKSPACE_GATES_PROPOSED,
            &caller.key.principal,
            Some(caller.key.key_id),
            json!({
                "proposal_id": proposal_id.to_string(),
                "workspace_id": workspace_id.to_string(),
                "gates": gates.names(),
                "proposed_by_key_id": caller.key.key_id.to_string(),
                "proposer_person": person.as_str(),
            }),
        )?;
        let proposal = GateListProposal {
            proposal_id,
            tenant_id,
            workspace_id,
            gates,
            ratified: false,
            proposer_key_id: caller.key.key_id,
            proposer_person: Some(person),
            ratifier_key_id: None,
            proposed_at: event.envelope.at.clone(),
            ratified_at: None,
            ended: None,
            ended_by_key_id: None,
        };
        self.commit(event, MetadataFold::GatesProposed(proposal.clone()), None)
            .await?;
        Ok(proposal)
    }

    /// `POST /v2/workspaces/{w}/gates/{proposal}/ratify` (d6; decision 15):
    /// a person other than the proposer's ratifies the pending proposal,
    /// and its list is in force, journalled `workspace.gates_set`. The
    /// proposer's own key or person is `review.ratifier_is_proposer`; a
    /// proposal already ratified, or one the node does not hold, is absent.
    /// The chain head is read before the proposal (ADR-0097 d2; #539).
    ///
    /// # Errors
    /// The refusals above, the caller's key and access, and the store's.
    pub async fn ratify_gates(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        proposal_id: Uuid,
    ) -> Result<GateListProposal, AppError> {
        const VERB: &str = "ratify_gates";
        let caller = self.approval_caller(bearer.into(), VERB).await?;
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        let person = self.gate_person(&caller, workspace_id, VERB).await?;
        let prev = self.head_event(tenant_id).await?;
        let mut proposal = self
            .journal
            .gate_lists(tenant_id, Some(workspace_id))
            .await?
            .into_iter()
            .find(|p| p.proposal_id == proposal_id && p.pending())
            .ok_or(AppError::NotFound)?;
        self.refuse_proposer(&caller, &proposal, &person).await?;
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::WORKSPACE_GATES_SET,
            &caller.key.principal,
            Some(caller.key.key_id),
            json!({
                "proposal_id": proposal_id.to_string(),
                "workspace_id": workspace_id.to_string(),
                "gates": proposal.gates.names(),
                "proposed_by_key_id": proposal.proposer_key_id.to_string(),
                "ratified_by_key_id": caller.key.key_id.to_string(),
                "ratifier_person": person.as_str(),
            }),
        )?;
        proposal.ratified = true;
        proposal.ratifier_key_id = Some(caller.key.key_id);
        proposal.ratified_at = Some(event.envelope.at.clone());
        self.commit(
            event,
            MetadataFold::GatesSet {
                proposal_id,
                ratifier_key_id: caller.key.key_id,
            },
            None,
        )
        .await?;
        Ok(proposal)
    }

    /// `POST /v2/workspaces/{w}/gates/{proposal}/withdraw` (ADR-0086 F1-1
    /// of 2026-12-01): the proposing key, or any key that counts as the
    /// proposer's person, ends the pending proposal `withdrawn`, journalled
    /// `workspace.gates_withdrawn`; the list in force is unchanged and the
    /// next proposal on the node is admitted. Any other key is
    /// `access.author_only`; a proposal no longer pending, or one the node
    /// does not hold, is absent. The chain head is read first, before the
    /// node's access and the proposal (ADR-0097 d2).
    ///
    /// # Errors
    /// The refusals above, the caller's key and access, and the store's.
    pub async fn withdraw_gates(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        proposal_id: Uuid,
    ) -> Result<GateListProposal, AppError> {
        const VERB: &str = "withdraw_gates";
        let caller = self.key_act_caller(bearer.into(), VERB).await?;
        let tenant_id = caller.key.tenant_id;
        let prev = self.head_event(tenant_id).await?;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        if caller.key.role != Role::Admin {
            self.require_access(&caller, workspace_id, Role::Reader, VERB)
                .await?;
        }
        let proposal = self
            .pending_gate_list(tenant_id, workspace_id, proposal_id)
            .await?;
        let own = proposal.proposer_key_id == caller.key.key_id || {
            let person = self.counted_person_of(&caller.key).await?;
            person.is_some() && person == proposal.proposer_person
        };
        if !own {
            return Err(AppError::ProposerOnly { act: "gate list" });
        }
        self.end_gate_list(&caller, prev.as_ref(), proposal, ProposalEnd::Withdrawn)
            .await
    }

    /// `POST /v2/workspaces/{w}/gates/{proposal}/reject` (ADR-0086 F1-1 of
    /// 2026-12-01): a person's reviewer key on the node that counts as a
    /// person other than the proposer's ends the pending proposal
    /// `rejected`, journalled `workspace.gates_rejected`; the list in force
    /// is unchanged. The proposer's own key or person is
    /// `review.ratifier_is_proposer`; an admin, agent or service key is
    /// `access.verb_ceiling`; a proposal no longer pending, or one the node
    /// does not hold, is absent. The chain head is read first (ADR-0097 d2).
    ///
    /// # Errors
    /// The refusals above, the caller's key and access, and the store's.
    pub async fn reject_gates(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        proposal_id: Uuid,
    ) -> Result<GateListProposal, AppError> {
        const VERB: &str = "reject_gates";
        let caller = self.key_act_caller(bearer.into(), VERB).await?;
        let tenant_id = caller.key.tenant_id;
        let prev = self.head_event(tenant_id).await?;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        let person = self.gate_person(&caller, workspace_id, VERB).await?;
        let proposal = self
            .pending_gate_list(tenant_id, workspace_id, proposal_id)
            .await?;
        self.refuse_proposer(&caller, &proposal, &person).await?;
        self.end_gate_list(&caller, prev.as_ref(), proposal, ProposalEnd::Rejected)
            .await
    }

    /// Refuses a ratifier or rejecter of `proposal` that is the proposer:
    /// its key or a key of the proposer's person (ADR-0097 d17), or a key
    /// of its principal, read off the proposing key as `override_gate`
    /// reads it, as the ladder refuses it (ADR-0009 d3; ADR-0010 R2;
    /// finding r2-new-6). Each answers `review.ratifier_is_proposer`.
    async fn refuse_proposer(
        &self,
        caller: &super::Caller,
        proposal: &GateListProposal,
        person: &Name,
    ) -> Result<(), AppError> {
        let key = &caller.key;
        super::relink::refuse_own_proposal(key, proposal.proposer_key_id)?;
        if proposal.proposer_key_id == key.key_id
            || proposal.proposer_person.as_ref() == Some(person)
        {
            return Err(AppError::RatifierSamePerson {
                issued_the_proposer: false,
            });
        }
        let proposer_principal = self
            .journal
            .key(key.tenant_id, proposal.proposer_key_id)
            .await?
            .map(|k| k.principal);
        if let Some(principal) = &proposer_principal
            && oml_domain::ladder::ratifier_is_proposer(
                proposal.proposer_key_id,
                principal,
                key.key_id,
                &key.principal,
            )
        {
            return Err(AppError::RatifierIsProposer);
        }
        Ok(())
    }

    /// The node's pending gate-list proposal `proposal_id`, absent when it
    /// is not pending or not the node's.
    async fn pending_gate_list(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        proposal_id: Uuid,
    ) -> Result<GateListProposal, AppError> {
        self.journal
            .gate_lists(tenant_id, Some(workspace_id))
            .await?
            .into_iter()
            .find(|p| p.proposal_id == proposal_id && p.pending())
            .ok_or(AppError::NotFound)
    }

    /// Journals `proposal`'s end, `workspace.gates_withdrawn` or
    /// `workspace.gates_rejected`, after `prev` (F1-1).
    async fn end_gate_list(
        &self,
        caller: &super::Caller,
        prev: Option<&oml_domain::SignedEnvelope>,
        mut proposal: GateListProposal,
        end: ProposalEnd,
    ) -> Result<GateListProposal, AppError> {
        let key = &caller.key;
        let (event_type, by) = match end {
            ProposalEnd::Withdrawn => (
                event_types::WORKSPACE_GATES_WITHDRAWN,
                "withdrawn_by_key_id",
            ),
            ProposalEnd::Rejected => (event_types::WORKSPACE_GATES_REJECTED, "rejected_by_key_id"),
        };
        let event = self.seal(
            prev,
            key.tenant_id,
            event_type,
            &key.principal,
            Some(key.key_id),
            json!({
                "proposal_id": proposal.proposal_id.to_string(),
                "workspace_id": proposal.workspace_id.to_string(),
                "gates": proposal.gates.names(),
                "proposed_by_key_id": proposal.proposer_key_id.to_string(),
                by: key.key_id.to_string(),
            }),
        )?;
        self.commit(
            event,
            MetadataFold::GatesEnded {
                proposal_id: proposal.proposal_id,
                end,
                key_id: key.key_id,
            },
            None,
        )
        .await?;
        proposal.ended = Some(end);
        proposal.ended_by_key_id = Some(key.key_id);
        Ok(proposal)
    }

    /// Whether `caller` may ratify `record` (d6): a person's reviewer key
    /// on the node that is neither the proposer's key nor a key of the
    /// proposer's person.
    pub(crate) async fn may_ratify(
        &self,
        caller: &super::Caller,
        record: &ReleaseRecord,
    ) -> Result<bool, AppError> {
        let key = &caller.key;
        if key.role == Role::Admin || key.used_by != UsedBy::Person {
            return Ok(false);
        }
        if require_admissible(key, Role::Reviewer, "ratify").is_err()
            || self
                .require_access(caller, record.workspace_id, Role::Reviewer, "ratify")
                .await
                .is_err()
        {
            return Ok(false);
        }
        let Some(person) = self.counted_person_of(key).await? else {
            return Ok(false);
        };
        Ok(
            record.proposer_key_id != key.key_id
                && record.proposer_person.as_ref() != Some(&person),
        )
    }

    /// `POST /v2/workspaces/{w}/releases/{id}/gates/{gate}/override
    /// {reason, case | finding}` (ADR-0086 d6): a ratifier waives one
    /// failing case of gate 3 or one blocking finding of gate 4 on the
    /// candidate, with a reason stored in clear and scanned, journalled
    /// `workspace.gate_override`. Refused: an agent, admin or service key,
    /// the proposer's own key or a key of the proposer's person
    /// ([`AppError::GateOverrideNotRatifier`]); `scan`, `review`,
    /// `publish` and an unknown gate, a gate with no record or one
    /// recorded `not_built` or `off`, an item the record does not list as
    /// open, and `case` on gate 4 or `finding` on gate 3, each
    /// `request.validation` naming the field; a candidate no longer
    /// `proposed`, `workspace.release_refused`, `state`. The chain head is
    /// read before the release and its gates (ADR-0097 d2).
    ///
    /// # Errors
    /// The refusals above, a reason the scan vetoes, the caller's access,
    /// and the store's.
    pub async fn override_gate(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        release_id: Uuid,
        gate: &str,
        reason: &str,
        item: (Option<&str>, Option<&str>),
    ) -> Result<GateRecord, AppError> {
        const VERB: &str = "override_gate";
        let caller = self.approval_caller(bearer.into(), VERB).await?;
        let key = &caller.key;
        if key.role == Role::Admin || key.used_by != UsedBy::Person {
            return Err(AppError::GateOverrideNotRatifier);
        }
        let tenant_id = key.tenant_id;
        let workspace_id = self.resolve(key, NamedKind::Workspace, &workspace).await?;
        require_admissible(key, Role::Reviewer, VERB)?;
        self.require_access(&caller, workspace_id, Role::Reviewer, VERB)
            .await?;
        let field = |field: &'static str, message: &str| AppError::AdminField {
            field,
            message: message.to_owned(),
        };
        let gate = match Gate::parse(gate) {
            None => return Err(field("gate", "gate is tests or impact")),
            Some(g) if !g.overridable() => {
                return Err(field(
                    "gate",
                    "scan and review have no override, and publish is the person's own act",
                ));
            }
            Some(g) => g,
        };
        let reason = reason.trim();
        if reason.is_empty() || reason.len() > 1024 {
            return Err(field("reason", "a reason of 1 to 1024 bytes is required"));
        }
        self.scan_veto_only(tenant_id, "reason", reason)?;
        let (case, finding) = item;
        let item = match (gate, case, finding) {
            (Gate::Tests, Some(c), None) => c,
            (Gate::Impact, None, Some(f)) => f,
            (Gate::Tests, _, _) => {
                return Err(field(
                    "case",
                    "a tests override names one case, and no finding",
                ));
            }
            _ => {
                return Err(field(
                    "finding",
                    "an impact override names one finding, and no case",
                ));
            }
        };
        let prev = self.head_event(tenant_id).await?;
        let record = self
            .journal
            .release(tenant_id, release_id)
            .await?
            .filter(|r| r.workspace_id == workspace_id)
            .ok_or(AppError::NotFound)?;
        let person = self.counted_person_of(key).await?;
        // Any key of the proposer's person or principal is refused (d6).
        let proposer_principal = self
            .journal
            .key(tenant_id, record.proposer_key_id)
            .await?
            .map(|k| k.principal);
        if record.proposer_key_id == key.key_id
            || (person.is_some() && record.proposer_person == person)
            || person.is_none()
            || proposer_principal.as_deref() == Some(key.principal.as_str())
        {
            return Err(AppError::GateOverrideNotRatifier);
        }
        if record.state != ReleaseState::Proposed {
            return Err(AppError::ReleaseRefused {
                workspace_id,
                reason: oml_domain::release::ReleaseRefusal::State,
                members: Vec::new(),
            });
        }
        let mut stored = self
            .journal
            .release_gates(tenant_id, release_id)
            .await?
            .into_iter()
            .find(|g| g.gate == gate && g.manifest_digest == record.manifest_digest)
            .filter(|g| !matches!(g.outcome, GateOutcome::NotBuilt | GateOutcome::Off))
            .ok_or_else(|| {
                field(
                    "gate",
                    "the gate is not recorded for this candidate: run it first",
                )
            })?;
        if !stored.open_items().iter().any(|i| i == item) {
            return Err(field(
                if gate == Gate::Tests {
                    "case"
                } else {
                    "finding"
                },
                "the gate lists no such open item",
            ));
        }
        let mut payload = json!({
            "release_id": release_id.to_string(),
            "workspace_id": workspace_id.to_string(),
            "gate": gate.as_str(),
            "reason": reason,
            "manifest_digest": record.manifest_digest,
        });
        payload[if gate == Gate::Tests {
            "case"
        } else {
            "finding"
        }] = json!(item);
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::WORKSPACE_GATE_OVERRIDE,
            &key.principal,
            Some(key.key_id),
            payload,
        )?;
        stored.overrides.push(GateOverride {
            item: item.to_owned(),
            reason: reason.to_owned(),
            key_id: key.key_id,
            at: event.envelope.at.as_str().to_owned(),
        });
        stored.outcome = stored.settled_outcome();
        self.commit(
            event,
            MetadataFold::GateOverridden {
                release_id,
                record: stored.clone(),
            },
            None,
        )
        .await?;
        self.observer.gate_overridden(gate.as_str());
        Ok(stored)
    }

    /// The gate records a publish of `record` writes, and the gates it
    /// leaves open (d6 gate 5): gate 5 passed; each of gates 3 and 4 the
    /// node's list applies must be recorded for the digest and cleared,
    /// else it is open; one the list does not apply is recorded `off`.
    /// Gate 4 not yet recorded is computed under the publisher's key, a
    /// ratifier's, and recorded with the publish when it finds nothing
    /// blocking (lane D's reading of 2026-11-30).
    pub(crate) async fn publish_gates(
        &self,
        caller: &super::Caller,
        record: &ReleaseRecord,
    ) -> Result<
        (
            Vec<GateRecord>,
            Vec<(&'static str, &'static str, Vec<String>)>,
        ),
        AppError,
    > {
        let tenant_id = record.tenant_id;
        let digest = record.manifest_digest.as_str();
        let list = self.gate_list(tenant_id, record.workspace_id).await?.gates;
        let suite = self
            .journal
            .release_members(tenant_id, record.release_id)
            .await?
            .iter()
            .any(|m| m.kind == MemoryKind::Test);
        let stored = self
            .journal
            .release_gates(tenant_id, record.release_id)
            .await?;
        let mut writes = vec![GateRecord::plain(
            Gate::Publish,
            digest,
            GateOutcome::Passed,
        )];
        let mut open = Vec::new();
        for gate in [Gate::Tests, Gate::Impact] {
            if !list.applies(gate, suite) {
                let mut off = GateRecord::plain(gate, digest, GateOutcome::Off);
                off.detail = json!({
                    "reason": if gate == Gate::Tests && list.tests { "no_suite" } else { "gate_list" },
                });
                writes.push(off);
                continue;
            }
            match stored
                .iter()
                .find(|g| g.gate == gate && g.manifest_digest == digest)
            {
                Some(g) if g.outcome.clears() => {}
                Some(g) if g.outcome == GateOutcome::Failed => {
                    open.push((gate.as_str(), "failed", g.open_items()));
                }
                _ if gate == Gate::Impact => {
                    let (report, _) = self.compute_impact(caller, record).await?;
                    let rec = Self::impact_gate(record, &report);
                    if rec.outcome.clears() {
                        writes.push(rec);
                    } else {
                        open.push((gate.as_str(), "failed", rec.open_items()));
                    }
                }
                _ => open.push((gate.as_str(), "pending", Vec::new())),
            }
        }
        Ok((writes, open))
    }

    /// `GET /v2/review/gates` (ADR-0083 d11; ADR-0086 d6; A7 of
    /// 2026-11-30): to a person's reviewer key, gate 3 or 4 pending or
    /// failing on each candidate of a node it reviews and would ratify,
    /// with the open cases and findings, and each pending gate-list
    /// proposal it would ratify. Any other key is served none.
    ///
    /// # Errors
    /// The caller's key, and the store's.
    pub async fn review_gates(
        &self,
        bearer: impl Into<Bearer<'_>>,
    ) -> Result<ReviewGates, AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        let key = &caller.key;
        let mut out = ReviewGates::default();
        if key.role == Role::Admin || key.used_by != UsedBy::Person {
            return Ok(out);
        }
        let tenant_id = key.tenant_id;
        let person = self.counted_person_of(key).await?;
        for record in self
            .journal
            .releases(tenant_id, None, Some(ReleaseState::Proposed))
            .await?
        {
            if !self.may_ratify(&caller, &record).await? {
                continue;
            }
            let list = self.gate_list(tenant_id, record.workspace_id).await?.gates;
            let suite = self
                .journal
                .release_members(tenant_id, record.release_id)
                .await?
                .iter()
                .any(|m| m.kind == MemoryKind::Test);
            let stored = self
                .journal
                .release_gates(tenant_id, record.release_id)
                .await?;
            for gate in [Gate::Tests, Gate::Impact] {
                if !list.applies(gate, suite) {
                    continue;
                }
                let found = stored
                    .iter()
                    .find(|g| g.gate == gate && g.manifest_digest == record.manifest_digest);
                let (state, open) = match found {
                    Some(g) if g.outcome.clears() => continue,
                    Some(g) if g.outcome == GateOutcome::Failed => ("failed", g.open_items()),
                    _ => ("pending", Vec::new()),
                };
                out.gates.push(BlockingGate {
                    release_id: record.release_id,
                    workspace_id: record.workspace_id,
                    manifest_digest: record.manifest_digest.clone(),
                    gate,
                    state,
                    open,
                });
            }
        }
        for p in self.journal.gate_lists(tenant_id, None).await? {
            if !p.pending()
                || p.proposer_key_id == key.key_id
                || (person.is_some() && p.proposer_person == person)
            {
                continue;
            }
            if require_admissible(key, Role::Reviewer, "ratify_gates").is_err()
                || self
                    .require_access(&caller, p.workspace_id, Role::Reviewer, "ratify_gates")
                    .await
                    .is_err()
            {
                continue;
            }
            out.proposals.push(p);
        }
        Ok(out)
    }
}
