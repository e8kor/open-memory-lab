//! The production migration's root-reach row (ADR-0097, the production
//! migration; amendment of 2026-12-03, answer 34): at the first start of a
//! tenant that is not `sole_admin`, every grant a key holds on a node in
//! another person's root is revoked into a pending `add_grant` act, which
//! re-issues it when a second admin person confirms it, and every open
//! connection opened from a connect code an admin key minted for a key in a
//! person's root is revoked. Each act is the server's, `cause: upgrade`,
//! with no key acting. A later start finds nothing left to do.

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::admin_act::{AdminActCause, AdminActKind, AdminActState};
use oml_domain::name::{Name, NamedKind};
use oml_domain::oauth::{ConnectionState, RevokedCause};
use oml_domain::{Role, SignedEnvelope, event_types};

use super::App;
use super::admin_acts::{act_payload, grant_json, with_act_id};
use crate::ports::{Clock, ConnectionStore, IdGen, MetadataFold, Scanner, Signer, WebStore};
use crate::types::{AdminActRecord, AppError, KeyRecord};

/// The principal the server's upgrade acts seal under.
const SERVER: &str = "oml-server";

/// The tenant keys whose new memories a person's root refuses (ADR-0044
/// d16; #345, the operator's decision of 2026-12-03): keys that write, a
/// contributor or a submitter, that act for no person, with a submitter
/// grant on a node inside a person's root, by name or id; and the count of
/// such keys whose submitter grant covers `universe`'s subtree, which
/// reaches every root without naming one. A key in both is in the list
/// alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserRootWriters {
    pub keys: Vec<String>,
    pub universe_subtree: u64,
}

/// What the root-reach row did at a start: keys whose grants in another
/// person's root now wait on a pending act, and connections revoked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RootReachSweep {
    pub grants_pended: u64,
    pub connections_revoked: u64,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: WebStore + ConnectionStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The root-reach row at a start, in each of `tenants` that is not
    /// `sole_admin` (ADR-0097, the production migration; amendment of
    /// 2026-12-03, answer 34). The chain head is read before the keys, so a
    /// grant or a connection that moves between the two reads fails the
    /// tenant's commit and the next start reads it again. One chain per
    /// tenant; a tenant with nothing to do journals nothing.
    ///
    /// # Errors
    /// The store's.
    pub async fn pend_root_reach(&self, tenants: &[Uuid]) -> Result<RootReachSweep, AppError> {
        let mut sweep = RootReachSweep::default();
        for &tenant_id in tenants {
            let mut last = self.head_event(tenant_id).await?;
            if self.journal.admin_standing(tenant_id).await?.sole_admin {
                continue;
            }
            let mut links: Vec<(SignedEnvelope, MetadataFold)> = Vec::new();
            for key in self.journal.live_keys(tenant_id).await? {
                let own = self.key_person_root(&key).await?;
                let grants = self
                    .journal
                    .key_access(tenant_id, key.key_id)
                    .await?
                    .map(|a| a.grants)
                    .unwrap_or_default();
                let mut reach = Vec::new();
                let mut persons = std::collections::BTreeSet::new();
                for g in grants {
                    let Some(root) = self.root_of(tenant_id, g.grant.node).await? else {
                        continue;
                    };
                    // Only a grant an admin key added before admin acts is
                    // the row's: one an admin act issued, a confirmed one or
                    // this row's own re-issue among them, names its act, and
                    // one no admin key sealed, a d31 child's among them, is
                    // no admin's (the note of 2026-12-04, R-34a).
                    if Some(root.0) == own
                        || !self
                            .admin_added_before_acts(tenant_id, key.key_id, g.epoch)
                            .await?
                    {
                        continue;
                    }
                    persons.insert(root.1.as_str().to_owned());
                    reach.push(g.grant);
                }
                if !reach.is_empty() {
                    sweep.grants_pended += 1;
                    let fresh: Vec<Value> = reach
                        .iter()
                        .map(|g| {
                            let mut again = g.clone();
                            again.grant_id = self.ids.new_id();
                            grant_json(&again)
                        })
                        .collect();
                    let nodes: Vec<_> = reach.iter().map(|g| (g.node, g.covers)).collect();
                    let in_progress = self.in_progress_nodes(tenant_id, &nodes).await?;
                    let (event, record) = self.server_act(
                        last.as_ref(),
                        tenant_id,
                        AdminActKind::AddGrant,
                        json!({
                            "key_id": key.key_id.to_string(),
                            "name": key.name.as_ref().map(Name::as_str),
                            "role": key.role.as_str(),
                            "principal": key.principal,
                            "root_persons": persons,
                            "in_progress": in_progress.iter().map(Uuid::to_string).collect::<Vec<_>>(),
                        }),
                        json!({ "key_id": key.key_id.to_string(), "grants": fresh }),
                    )?;
                    let act_id = record.act_id;
                    last = Some(event.clone());
                    links.push((event, MetadataFold::AdminAct(Box::new(record))));
                    for g in reach {
                        let event = self.seal(
                            last.as_ref(),
                            tenant_id,
                            event_types::GRANT_REVOKED,
                            SERVER,
                            None,
                            with_act_id(
                                json!({
                                    "key_id": key.key_id.to_string(),
                                    "grant_id": g.grant_id.to_string(),
                                    "revoked_by_key_id": Value::Null,
                                    "cause": AdminActCause::Upgrade.as_str(),
                                }),
                                act_id,
                            ),
                        )?;
                        last = Some(event.clone());
                        links.push((
                            event,
                            MetadataFold::GrantRevoked {
                                key_id: key.key_id,
                                grant_id: g.grant_id,
                            },
                        ));
                    }
                }
                if let Some(own) = own {
                    for connection_id in self.admin_minted_connections(&key, own).await? {
                        sweep.connections_revoked += 1;
                        let (event, record) = self.server_act(
                            last.as_ref(),
                            tenant_id,
                            AdminActKind::RevokeConnection,
                            json!({
                                "connection_id": connection_id.to_string(),
                                "key_id": key.key_id.to_string(),
                            }),
                            json!({}),
                        )?;
                        let act_id = record.act_id;
                        last = Some(event.clone());
                        links.push((event, MetadataFold::AdminAct(Box::new(record))));
                        let event = self.seal(
                            last.as_ref(),
                            tenant_id,
                            event_types::CONNECTION_REVOKED,
                            SERVER,
                            None,
                            with_act_id(
                                json!({
                                    "connection_id": connection_id.to_string(),
                                    "key_id": key.key_id.to_string(),
                                    "revoked_by_key_id": Value::Null,
                                    "cause": RevokedCause::Admin.as_str(),
                                    "reason_digest": Value::Null,
                                }),
                                act_id,
                            ),
                        )?;
                        last = Some(event.clone());
                        links.push((
                            event,
                            MetadataFold::ConnectionRevoked {
                                connection_id,
                                cause: RevokedCause::Admin,
                            },
                        ));
                    }
                }
            }
            if !links.is_empty() {
                let reqs: Vec<_> = links
                    .into_iter()
                    .map(|(event, fold)| super::commit_request(event, fold, None))
                    .collect();
                self.commit_requests(reqs).await?;
            }
        }
        Ok(sweep)
    }

    /// [`UserRootWriters`] of `tenant_id`, read now (ADR-0044 d16; #345).
    ///
    /// # Errors
    /// The store's.
    pub async fn user_root_writers(&self, tenant_id: Uuid) -> Result<UserRootWriters, AppError> {
        let mut out = UserRootWriters::default();
        let universe = self.universe(tenant_id).await?;
        for key in self.journal.live_keys(tenant_id).await? {
            if key.user.is_some()
                || key.session_user.is_some()
                || !matches!(key.role, Role::Contributor | Role::Submitter)
            {
                continue;
            }
            let grants = self
                .journal
                .key_access(tenant_id, key.key_id)
                .await?
                .map(|a| a.grants)
                .unwrap_or_default();
            let mut in_root = false;
            let mut over_universe = false;
            for g in grants.iter().filter(|g| g.grant.role == Role::Submitter) {
                if self.root_of(tenant_id, g.grant.node).await?.is_some() {
                    in_root = true;
                } else if g.grant.node == universe
                    && g.grant.covers == oml_domain::access::Covers::Subtree
                {
                    over_universe = true;
                }
            }
            if in_root {
                out.keys.push(
                    key.name
                        .as_ref()
                        .map_or_else(|| key.key_id.to_string(), |n| n.as_str().to_owned()),
                );
            } else if over_universe {
                out.universe_subtree += 1;
            }
        }
        Ok(out)
    }

    /// [`Self::user_root_writers`] for the doctor's rescan read, to an admin
    /// key; a `maintenance` key reads the counts alone and no key is named
    /// (ADR-0097 d18).
    ///
    /// # Errors
    /// The caller's key, and the store's.
    pub async fn admin_user_root_writers(
        &self,
        bearer: impl Into<crate::types::Bearer<'_>>,
    ) -> Result<(UserRootWriters, u64), AppError> {
        let admin = self.counts_caller(bearer, "rescan").await?.key;
        let writers = self.user_root_writers(admin.tenant_id).await?;
        let count = writers.keys.len() as u64;
        if admin.role == Role::Maintenance {
            return Ok((
                UserRootWriters {
                    keys: Vec::new(),
                    ..writers
                },
                count,
            ));
        }
        Ok((writers, count))
    }

    /// The server's own admin act of `kind`, `cause: upgrade`, with no key
    /// acting and no person: pending for widening, at once otherwise,
    /// sealed on `prev` (ADR-0097 d2, the production migration).
    fn server_act(
        &self,
        prev: Option<&SignedEnvelope>,
        tenant_id: Uuid,
        kind: AdminActKind,
        target: Value,
        effect: Value,
    ) -> Result<(SignedEnvelope, AdminActRecord), AppError> {
        let state = if kind.class() == oml_domain::admin_act::AdminActClass::Widening {
            AdminActState::PendingConfirmation
        } else {
            AdminActState::Effective
        };
        let mut record = AdminActRecord {
            act_id: self.ids.new_id(),
            act: kind,
            target,
            reason: None,
            actor_key_id: None,
            actor_person: None,
            state,
            confirmed_by_person: None,
            settled_by_key_id: None,
            confirm_reason: None,
            sole_admin: false,
            cause: Some(AdminActCause::Upgrade),
            at: self.clock.now(),
            settled_at: None,
            effect,
        };
        let event = self.seal(
            prev,
            tenant_id,
            event_types::ADMIN_ACT,
            SERVER,
            None,
            act_payload(&record),
        )?;
        record.at = event.envelope.at.clone();
        Ok((event, record))
    }

    /// Whether the event at `seq` names an admin act: it was taken under
    /// one, on or after the build of admin acts (ADR-0097 d2).
    async fn names_an_act(&self, tenant_id: Uuid, seq: u64) -> Result<bool, AppError> {
        Ok(self
            .journal
            .events_range(tenant_id, seq, 1)
            .await?
            .first()
            .and_then(|e| e.envelope.payload.get("act_id"))
            .is_some_and(|a| !a.is_null()))
    }

    /// Whether the `grant.issued` at `seq`, a grant of `holder`, is one an
    /// admin key added before admin acts (answer 34; the note of
    /// 2026-12-04, R-34a): it names no act, and was sealed by an admin key,
    /// or a key d18 converted to `maintenance`, other than `holder`, or by
    /// no key at all. Every admin key's grant names its act since v0.8.6,
    /// so a later start reads the same answer.
    async fn admin_added_before_acts(
        &self,
        tenant_id: Uuid,
        holder: Uuid,
        seq: u64,
    ) -> Result<bool, AppError> {
        let Some(issued) = self
            .journal
            .events_range(tenant_id, seq, 1)
            .await?
            .into_iter()
            .next()
        else {
            return Ok(false);
        };
        if issued
            .envelope
            .payload
            .get("act_id")
            .is_some_and(|a| !a.is_null())
        {
            return Ok(false);
        }
        let Some(issuer) = issued.envelope.api_key_id else {
            return Ok(true);
        };
        if issuer == holder {
            return Ok(false);
        }
        Ok(self
            .journal
            .key(tenant_id, issuer)
            .await?
            .is_some_and(|k| matches!(k.role, Role::Admin | Role::Maintenance)))
    }

    /// The root of the person `key` acts for: a user key's root, the root
    /// its accepted or pending link names, or a session key's person's.
    async fn key_person_root(&self, key: &KeyRecord) -> Result<Option<Uuid>, AppError> {
        if let Some(root) = key.user.or(key.linked_user).or(key.link_pending) {
            return Ok(Some(root));
        }
        let Some(user) = &key.session_user else {
            return Ok(None);
        };
        Ok(self
            .journal
            .resolve_name(key.tenant_id, NamedKind::Workspace, user)
            .await?)
    }

    /// The user root `node` lies in, with its person's name, or `None` for
    /// a node of the shared tree.
    async fn root_of(&self, tenant_id: Uuid, node: Uuid) -> Result<Option<(Uuid, Name)>, AppError> {
        Ok(self
            .journal
            .workspace_ancestry(tenant_id, node)
            .await?
            .unwrap_or_default()
            .into_iter()
            .find(|w| w.user_root)
            .map(|w| (w.workspace_id, w.name)))
    }

    /// The open connections of `key`, whose person's root is `own`, opened
    /// from a connect code an admin key minted, the admin counting as
    /// another person: each code's issuer is read from its own
    /// `connection.code_issued` (ADR-0097 d6).
    async fn admin_minted_connections(
        &self,
        key: &KeyRecord,
        own: Uuid,
    ) -> Result<Vec<Uuid>, AppError> {
        let tenant_id = key.tenant_id;
        let open: Vec<_> = self
            .journal
            .connections(tenant_id, key.key_id)
            .await?
            .into_iter()
            .filter(|c| c.state == ConnectionState::Open)
            .collect();
        if open.is_empty() {
            return Ok(Vec::new());
        }
        let codes = self.journal.connect_codes(tenant_id, key.key_id).await?;
        let mut out = Vec::new();
        for c in open {
            let Some(code) = codes.iter().find(|k| k.code_id == c.code_id) else {
                continue;
            };
            if self.names_an_act(tenant_id, code.issued_seq).await? {
                continue;
            }
            let Some(issued) = self
                .journal
                .events_range(tenant_id, code.issued_seq, 1)
                .await?
                .into_iter()
                .next()
            else {
                continue;
            };
            let Some(issuer) = issued
                .envelope
                .payload
                .get("issued_by_key_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
            else {
                continue;
            };
            let Some(issuer) = self.journal.key(tenant_id, issuer).await? else {
                continue;
            };
            if issuer.role != Role::Admin {
                continue;
            }
            let issuer_root = self.key_person_root(&issuer).await?;
            if issuer_root != Some(own) {
                out.push(c.connection_id);
            }
        }
        Ok(out)
    }
}
