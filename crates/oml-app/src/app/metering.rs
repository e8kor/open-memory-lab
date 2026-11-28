//! Per-account usage metering's use cases (ADR-0071): an account's limits
//! from its quota profile and overrides, the ceiling a metered commit
//! carries, the pre-check before a write is signed, the usage reads, the
//! ledger export, a profile's assignment and the drift report. The counters
//! are the store's; the endpoints are the transport's.

use serde_json::json;
use uuid::Uuid;

use oml_domain::name::{Name, NamedKind};
use oml_domain::signup::{Quota, Quotas, check_charge};
use oml_domain::usage::{Meter, Month, meter_state, percent};
use oml_domain::{Role, SignedEnvelope, event_types};

use super::{App, Caller, require_role};
use crate::ports::{
    Ceiling, Clock, CommitReceipt, IdGen, IdempotencyPut, JournalStore, MetadataFold, Scanner,
    Signer,
};
use crate::types::{
    AccountUsage, AdminActRecord, AdminActRefusal, AppError, Bearer, KeyRecord, LedgerRow,
    MeterDrift, MeterReading, ProfileAssignment, QuotaProfiles, UserUsage,
};
use oml_domain::admin_act::{AdminActKind, AdminActState};

/// The drift report (ADR-0071 d3, d5): each meter whose counter differs
/// from its rows, and each account on an undeclared profile, with its
/// user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageDriftReport {
    pub drift: Vec<(MeterDrift, Option<Name>)>,
    pub undeclared: Vec<(Uuid, Option<Name>, String)>,
}

/// The limits an account is held to, and where they come from
/// (ADR-0071 d5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountLimits {
    /// The profile, `None` for an account under no limits.
    pub profile: Option<String>,
    /// Whether the configuration declares that profile.
    pub declared: bool,
    /// The limits with the account's overrides; `None` under no limits.
    pub quotas: Option<Quotas>,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The app with the deployment's quota profiles (ADR-0071 d5); without
    /// them, `default` alone, with ADR-0068's limits.
    #[must_use]
    pub fn with_quota_profiles(self, profiles: QuotaProfiles) -> Self {
        Self {
            profiles: std::sync::Arc::new(profiles),
            ..self
        }
    }

    /// The app handing each recall's count to `meter` without waiting for
    /// its write (ADR-0071 d2, d8).
    #[must_use]
    pub fn with_recall_meter(self, meter: std::sync::Arc<dyn crate::ports::RecallMeter>) -> Self {
        Self {
            recall_meter: Some(meter),
            ..self
        }
    }

    /// One recall on `root`'s account: handed to the meter, or, with none,
    /// counted through the store. A count that fails leaves the recall
    /// served (ADR-0071 d5, d8).
    pub(crate) async fn count_recall(&self, tenant_id: Uuid, root: Uuid) {
        let at = self.clock.now();
        match &self.recall_meter {
            Some(meter) => meter.count(tenant_id, root, &at),
            None => {
                let _ = self
                    .journal
                    .meter_recalls(tenant_id, root, oml_domain::usage::day_of(&at), 1)
                    .await;
            }
        }
    }

    /// The deployment's quota profiles.
    #[must_use]
    pub fn quota_profiles(&self) -> &QuotaProfiles {
        &self.profiles
    }

    /// An account's limits (ADR-0071 d5): its assigned profile's; else, in
    /// the sign-up tenant, `quota.signup_profile`'s; else none. A profile
    /// the configuration does not declare refuses every write, key and
    /// connection and keeps the deployment's request rate
    /// ([`Quotas::writes_refused`]). The account's overrides apply to a
    /// declared profile.
    pub async fn account_limits(
        &self,
        tenant_id: Uuid,
        root: Uuid,
    ) -> Result<AccountLimits, AppError> {
        let assigned = self.journal.account_profile(tenant_id, root).await?;
        let (profile, declared, base) = self.base_of(tenant_id, assigned);
        // The overrides are read only for a declared profile, which they
        // apply to.
        let quotas = match base {
            Some(base) if declared => Some(
                base.with_overrides(&self.journal.user_quota_overrides(tenant_id, root).await?),
            ),
            other => other,
        };
        Ok(AccountLimits {
            profile,
            declared,
            quotas,
        })
    }

    /// The limits an account of `tenant_id` assigned `assigned` with
    /// `overrides` is held to, as [`Self::account_limits`] reads them: an
    /// act on a quota or a profile classes itself by these before and after
    /// (ADR-0097 d15; re-review finding server-new-2).
    pub(crate) fn limits_with(
        &self,
        tenant_id: Uuid,
        assigned: Option<String>,
        overrides: &[(Quota, u64)],
    ) -> AccountLimits {
        let (profile, declared, base) = self.base_of(tenant_id, assigned);
        let quotas = match base {
            Some(base) if declared => Some(base.with_overrides(overrides)),
            other => other,
        };
        AccountLimits {
            profile,
            declared,
            quotas,
        }
    }

    /// An account's base before its overrides: its assigned profile, the
    /// sign-up profile in the sign-up tenant, an undeclared profile's
    /// writes refused, or no limits; with the profile's name and whether
    /// the configuration declares it (ADR-0071 d5).
    fn base_of(
        &self,
        tenant_id: Uuid,
        assigned: Option<String>,
    ) -> (Option<String>, bool, Option<Quotas>) {
        let in_signup_tenant = self
            .signup_policy()
            .is_some_and(|p| p.tenant_id == tenant_id);
        match assigned {
            Some(name) => match self.profiles.get(&name) {
                Some(quotas) => (Some(name), true, Some(quotas)),
                None => (Some(name), false, Some(self.undeclared_quotas())),
            },
            None if in_signup_tenant => {
                let name = self.profiles.signup_profile.clone();
                let quotas = self.profiles.get(&name);
                let declared = quotas.is_some();
                (
                    Some(name),
                    declared,
                    Some(quotas.unwrap_or_else(|| self.undeclared_quotas())),
                )
            }
            None => (None, true, None),
        }
    }

    /// What an account on an undeclared profile is held to: no write, and
    /// the `default` profile's request rate (ADR-0071 d5, d8).
    pub(crate) fn undeclared_quotas(&self) -> Quotas {
        Quotas::writes_refused(
            self.profiles
                .get(crate::types::DEFAULT_PROFILE)
                .unwrap_or_default()
                .requests_per_minute,
        )
    }

    /// The ceiling a commit charging `root`'s account carries, `None` for
    /// no account or one under no limits (ADR-0071 d3).
    pub(crate) async fn ceiling_for(
        &self,
        tenant_id: Uuid,
        root: Option<Uuid>,
    ) -> Result<Option<Ceiling>, AppError> {
        let Some(root) = root else { return Ok(None) };
        Ok(self
            .account_limits(tenant_id, root)
            .await?
            .quotas
            .map(|quotas| Ceiling {
                user_root: root,
                quotas,
            }))
    }

    /// A commit that charges an account, carrying its ceiling: the store
    /// refuses it, writing nothing, past a limit (ADR-0071 d3).
    pub(crate) async fn commit_charged(
        &self,
        event: SignedEnvelope,
        fold: MetadataFold,
        idempotency: Option<IdempotencyPut>,
        ceiling: Option<Ceiling>,
    ) -> Result<CommitReceipt, AppError> {
        let mut req = super::commit_request(event, fold, idempotency);
        req.ceiling = ceiling;
        Ok(self.commit_requests(vec![req]).await?)
    }

    /// [`Self::commit_charged`] of a version `author` wrote: the store is
    /// told what this request already read, the author's account (its key's
    /// root, or a person's `<user>-review` key's person's) and whether the
    /// version starts its chain, so it reads
    /// neither inside the commit, and a key of no account that starts a
    /// claim touches no meter (ADR-0071 d1, d3).
    pub(crate) async fn commit_written(
        &self,
        event: SignedEnvelope,
        fold: MetadataFold,
        idempotency: Option<IdempotencyPut>,
        author: &KeyRecord,
        starts_chain: bool,
        ceiling: Option<Ceiling>,
    ) -> Result<CommitReceipt, AppError> {
        // A person's review session key has no root of its own; its writes
        // are its person's. Curation is charged to no one (ADR-0071 d1, the
        // operator's decision of 2026-11-19; ADR-0082 d10).
        let author_account = self.limits_root_of(author).await?;
        let mut req = super::commit_request(event, fold, idempotency);
        req.ceiling = ceiling;
        req.written = Some(crate::ports::Written {
            author_account,
            starts_chain,
        });
        Ok(self.commit_requests(vec![req]).await?)
    }

    /// The pre-check before a write is signed: each `(quota, delta)` fits
    /// beside what the key's account holds, or `limit.quota` naming the
    /// first that does not. The commit's ceiling is the check that holds;
    /// this one spares the signature (ADR-0071 d3).
    pub(crate) async fn require_charge(
        &self,
        key: &KeyRecord,
        charges: &[(Quota, u64)],
    ) -> Result<(), AppError> {
        let ceiling = self.ceiling_for(key.tenant_id, key.user).await?;
        self.require_within(key.tenant_id, ceiling.as_ref(), charges)
            .await
    }

    /// [`Self::require_charge`] against limits already read: a write reads
    /// its account's limits once, before its head, and holds its pre-check
    /// and its commit to the same ones (ADR-0071 d3).
    pub(crate) async fn require_within(
        &self,
        tenant_id: Uuid,
        ceiling: Option<&Ceiling>,
        charges: &[(Quota, u64)],
    ) -> Result<(), AppError> {
        let Some(ceiling) = ceiling else {
            return Ok(());
        };
        let usage = self
            .journal
            .user_usage(tenant_id, ceiling.user_root, &self.clock.now())
            .await?;
        for (quota, delta) in charges {
            check_charge(
                *quota,
                ceiling.quotas.get(*quota),
                usage.get(*quota),
                *delta,
            )
            .map_err(AppError::QuotaReached)?;
        }
        Ok(())
    }

    /// The usage of `root`'s account: each meter against its limit, this
    /// month (ADR-0071 d5, d6).
    pub async fn usage_of(&self, tenant_id: Uuid, root: Uuid) -> Result<AccountUsage, AppError> {
        // The recalls handed to the meter before this read are written
        // first, so an account reads its own (ADR-0071 d2).
        if let Some(meter) = &self.recall_meter {
            meter.flush().await;
        }
        let now = self.clock.now();
        let limits = self.account_limits(tenant_id, root).await?;
        let usage = self.journal.user_usage(tenant_id, root, &now).await?;
        let user = self
            .journal
            .workspace(tenant_id, root)
            .await?
            .filter(|w| w.user_root)
            .map(|w| w.name);
        Ok(account_usage(root, user, &limits, &usage, Month::of(&now)))
    }

    /// `GET /v1/account/usage`: the caller's own account, by its key and
    /// never by a parameter, so no request names another account; a tenant
    /// key belongs to none (ADR-0071 d1, d6).
    pub async fn account_usage(
        &self,
        bearer: impl Into<Bearer<'_>>,
    ) -> Result<AccountUsage, AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        self.own_usage(&caller).await
    }

    /// The account usage of a caller already authenticated.
    async fn own_usage(&self, caller: &Caller) -> Result<AccountUsage, AppError> {
        let root = caller.key.user.ok_or(AppError::NotFound)?;
        self.usage_of(caller.key.tenant_id, root).await
    }

    /// The account `account` names, by root id or user name, in the admin's
    /// tenant: a user root, or `access.not_found`.
    async fn account_named(&self, tenant_id: Uuid, account: &str) -> Result<Uuid, AppError> {
        let id = match Uuid::parse_str(account) {
            Ok(id) => Some(id),
            Err(_) => match Name::parse(account) {
                Ok(name) => {
                    self.journal
                        .resolve_name(tenant_id, NamedKind::Workspace, &name)
                        .await?
                }
                Err(_) => None,
            },
        };
        let Some(id) = id else {
            return Err(AppError::NotFound);
        };
        self.journal
            .workspace(tenant_id, id)
            .await?
            .filter(|w| w.user_root)
            .map(|w| w.workspace_id)
            .ok_or(AppError::NotFound)
    }

    /// `GET /v2/admin/accounts/{account}/usage` (ADR-0071 d6).
    pub async fn admin_account_usage(
        &self,
        bearer: impl Into<Bearer<'_>>,
        account: &str,
    ) -> Result<AccountUsage, AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        require_role(&caller, Role::Admin, "account_usage")?;
        let root = self.account_named(caller.key.tenant_id, account).await?;
        self.usage_of(caller.key.tenant_id, root).await
    }

    /// `GET /v2/admin/usage?period=YYYY-MM`: the month's ledger rows, every
    /// account, each with its user (ADR-0071 d4, d6).
    pub async fn admin_usage_ledger(
        &self,
        bearer: impl Into<Bearer<'_>>,
        month: Month,
    ) -> Result<Vec<(LedgerRow, Option<Name>)>, AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        require_role(&caller, Role::Admin, "usage_ledger")?;
        let tenant_id = caller.key.tenant_id;
        let rows = self.journal.usage_ledger(tenant_id, month).await?;
        let mut names: std::collections::BTreeMap<Uuid, Option<Name>> = Default::default();
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let name = match names.get(&row.user_root) {
                Some(name) => name.clone(),
                None => {
                    let name = self
                        .journal
                        .workspace(tenant_id, row.user_root)
                        .await?
                        .map(|w| w.name);
                    names.insert(row.user_root, name.clone());
                    name
                }
            };
            out.push((row, name));
        }
        Ok(out)
    }

    /// `GET /v2/admin/usage/drift`: each meter whose counter differs from
    /// its rows this month, and each account on a profile the configuration
    /// does not declare (ADR-0071 d3, d5).
    pub async fn admin_usage_drift(
        &self,
        bearer: impl Into<Bearer<'_>>,
    ) -> Result<UsageDriftReport, AppError> {
        // An admin key's or a maintenance key's (ADR-0097 d18).
        let caller = self.counts_caller(bearer, "usage_drift").await?;
        let tenant_id = caller.key.tenant_id;
        let month = Month::of(&self.clock.now());
        let name_of = |root: Uuid| async move {
            Ok::<_, AppError>(
                self.journal
                    .workspace(tenant_id, root)
                    .await?
                    .map(|w| w.name),
            )
        };
        let mut report = UsageDriftReport::default();
        for drift in self.journal.usage_drift(tenant_id, month).await? {
            let name = name_of(drift.user_root).await?;
            report.drift.push((drift, name));
        }
        for row in self.journal.usage_accounts(tenant_id, month).await? {
            if let Some(profile) = row.profile.filter(|p| self.profiles.get(p).is_none()) {
                let name = name_of(row.user_root).await?;
                report.undeclared.push((row.user_root, name, profile));
            }
        }
        Ok(report)
    }

    /// `PUT /v2/admin/accounts/{account}/profile` (ADR-0071 d5): a declared
    /// profile and overrides within each quota's range, journalled as
    /// `account.profile_set`, replacing the account's; then its usage.
    pub async fn admin_set_profile(
        &self,
        bearer: impl Into<Bearer<'_>>,
        account: &str,
        assignment: &ProfileAssignment,
    ) -> Result<AccountUsage, AppError> {
        self.admin_set_profile_with_reason(bearer, account, assignment, None)
            .await
            .map(|(usage, _)| usage)
    }

    /// [`Self::admin_set_profile`] as an admin act with its reason
    /// (ADR-0097 d2, d15; re-review finding server-new-3): classed by every
    /// quota's effective limit before and after, a raise when any rises,
    /// which waits on a second admin person outside `sole_admin` and then
    /// changes nothing yet, and a lowering at once when none does. Answers
    /// the account's usage under what holds now, and the act.
    ///
    /// # Errors
    /// As [`Self::admin_set_profile`]; a change that raises one quota and
    /// lowers another, [`AppError::AdminField`] on `/`; a raise that waits
    /// sent no reason.
    pub async fn admin_set_profile_with_reason(
        &self,
        bearer: impl Into<Bearer<'_>>,
        account: &str,
        assignment: &ProfileAssignment,
        reason: Option<&str>,
    ) -> Result<(AccountUsage, AdminActRecord), AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        require_role(&caller, Role::Admin, "account_profile")?;
        if self.profiles.get(&assignment.profile).is_none() {
            return Err(AppError::WebField {
                field: "profile",
                message: "the configuration declares no profile of that name",
            });
        }
        if assignment
            .overrides
            .iter()
            .any(|(quota, limit)| *limit > quota.max_limit())
        {
            return Err(AppError::WebField {
                field: "overrides",
                message: "a limit is a whole number from 0 to its quota's maximum",
            });
        }
        let root = self.account_named(caller.key.tenant_id, account).await?;
        self.journal_profile(&caller, root, Some(assignment), reason)
            .await
    }

    /// `DELETE /v2/admin/accounts/{account}/profile` (ADR-0071 d5): the
    /// account's assigned profile and its overrides taken away, journalled
    /// as `account.profile_set` with no profile; the account is then on
    /// the deployment's default again, the sign-up profile in the sign-up
    /// tenant and no limits outside it. An account with none assigned
    /// journals the act all the same. Then its usage.
    pub async fn admin_clear_profile(
        &self,
        bearer: impl Into<Bearer<'_>>,
        account: &str,
    ) -> Result<AccountUsage, AppError> {
        self.admin_clear_profile_with_reason(bearer, account, None)
            .await
            .map(|(usage, _)| usage)
    }

    /// [`Self::admin_clear_profile`] as an admin act with its reason,
    /// classed as [`Self::admin_set_profile_with_reason`] classes a change
    /// (ADR-0097 d15).
    ///
    /// # Errors
    /// As [`Self::admin_set_profile_with_reason`].
    pub async fn admin_clear_profile_with_reason(
        &self,
        bearer: impl Into<Bearer<'_>>,
        account: &str,
        reason: Option<&str>,
    ) -> Result<(AccountUsage, AdminActRecord), AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        require_role(&caller, Role::Admin, "account_profile")?;
        let root = self.account_named(caller.key.tenant_id, account).await?;
        self.journal_profile(&caller, root, None, reason).await
    }

    /// One `account.profile_set` by `caller`, an admin key, as an admin act
    /// (ADR-0097 d15): `assignment` replaces the profile and overrides of
    /// `root`'s account, and `None` removes both. A raise outside
    /// `sole_admin` journals only the act, whose effect holds the change and
    /// the profile and overrides it replaces. Then the account's usage under
    /// what holds now, and the act.
    async fn journal_profile(
        &self,
        caller: &Caller,
        root: Uuid,
        assignment: Option<&ProfileAssignment>,
        reason: Option<&str>,
    ) -> Result<(AccountUsage, AdminActRecord), AppError> {
        let tenant_id = caller.key.tenant_id;
        let overrides = assignment.map(|a| a.overrides.clone()).unwrap_or_default();
        // The chain head before the state the change is classed against, so
        // a commit landing between the two fails the chain check rather than
        // leaving a lowering classed over a state another admin narrowed
        // since (ADR-0097 d2, d15; r4-new-1, as final-new-3).
        let prev = self.head_event(tenant_id).await?;
        let assigned = self.journal.account_profile(tenant_id, root).await?;
        let held = self.journal.user_quota_overrides(tenant_id, root).await?;
        let (raise, lower) = quota_moves(
            &self.limits_with(tenant_id, assigned.clone(), &held),
            &self.limits_with(tenant_id, assignment.map(|a| a.profile.clone()), &overrides),
        );
        if raise && lower {
            return Err(AppError::AdminField {
                field: "/",
                message: "a profile change that raises one quota and lowers another is two acts: send the lowering first, then the raise".to_owned(),
            });
        }
        let kind = if raise {
            AdminActKind::RaiseLimits
        } else {
            AdminActKind::LowerLimits
        };
        let change = profile_json(root, assignment.map(|a| a.profile.as_str()), &overrides);
        let before = profile_json(root, assigned.as_deref(), &held);
        // The same raise over the same account by the same admin person,
        // sent again while it waits, answers the pending act and journals
        // nothing, as a workspace holds one live proposal per move (ADR-0095
        // d5; fourth amendment of ADR-0097, final-new-5, r3-new-2).
        if raise {
            let person = self.counted_person_of(&caller.key).await?;
            if let Some(pending) = self
                .pending_profile_raise(tenant_id, &change, &before, person.as_ref())
                .await?
            {
                return Ok((self.usage_of(tenant_id, root).await?, pending));
            }
        }
        let act = self
            .begin_admin_act(
                &caller.key,
                kind,
                change.clone(),
                reason,
                // What a confirmation applies and what a decline of a raise
                // taken at once under `sole_admin` sets back.
                json!({
                    "profile": {
                        "change": change,
                        "before": before,
                    },
                }),
                prev.as_ref(),
            )
            .await?;
        let record = act.record.clone();
        if act.pending() {
            self.commit_with_act(Some(act), Vec::new()).await?;
            return Ok((self.usage_of(tenant_id, root).await?, record));
        }
        let link = self.profile_link(&caller.key, &act.event, &change, act.act_id())?;
        self.commit_with_act(Some(act), vec![link]).await?;
        Ok((self.usage_of(tenant_id, root).await?, record))
    }

    /// The pending profile raise `person` took whose change is `change` over
    /// the account as `before` holds it, if one waits (ADR-0097 d15; fourth
    /// amendment; final-new-5, r3-new-2). An act of a key that counts as no
    /// person is never answered again.
    async fn pending_profile_raise(
        &self,
        tenant_id: Uuid,
        change: &serde_json::Value,
        before: &serde_json::Value,
        person: Option<&Name>,
    ) -> Result<Option<AdminActRecord>, AppError> {
        let Some(person) = person else {
            return Ok(None);
        };
        let now = self.clock.now();
        Ok(self
            .journal
            .admin_acts(tenant_id, Some(AdminActState::PendingConfirmation))
            .await?
            .into_iter()
            .find(|a| {
                let profile = a.effect.get("profile");
                a.act == AdminActKind::RaiseLimits
                    && a.actor_person.as_ref() == Some(person)
                    && profile.and_then(|p| p.get("change")) == Some(change)
                    && profile.and_then(|p| p.get("before")) == Some(before)
                    && a.state_at(&now) == AdminActState::PendingConfirmation
            }))
    }

    /// What a pending profile act's confirmation applies (ADR-0097 d15;
    /// fourth amendment; final-new-4, r3-new-1): exactly the change the act
    /// showed, and only while the account's profile and every override still
    /// equal the act's recorded `before`. Any other state, a narrowing taken
    /// since included, refuses the confirmation
    /// [`AdminActRefusal::ChangedSince`].
    pub(crate) async fn confirmed_profile(
        &self,
        tenant_id: Uuid,
        act_id: Uuid,
        profile: &serde_json::Value,
    ) -> Result<serde_json::Value, AppError> {
        let bad = || AppError::StoredResponse(format!("admin act {act_id} profile {profile}"));
        let (root, to_profile, to_overrides) = profile_of(&profile["change"]).ok_or_else(bad)?;
        let (_, from_profile, from_overrides) = profile_of(&profile["before"]).ok_or_else(bad)?;
        let now_profile = self.journal.account_profile(tenant_id, root).await?;
        let now_overrides = self.journal.user_quota_overrides(tenant_id, root).await?;
        let of = |o: &[(Quota, u64)], q: Quota| o.iter().find(|(x, _)| *x == q).map(|(_, l)| *l);
        let unmoved = now_profile == from_profile
            && Quota::ALL
                .iter()
                .all(|q| of(&now_overrides, *q) == of(&from_overrides, *q));
        if !unmoved {
            return Err(AppError::AdminAct(AdminActRefusal::ChangedSince));
        }
        Ok(profile_json(root, to_profile.as_deref(), &to_overrides))
    }

    /// The `account.profile_set` a profile act's `change` holds, sealed by
    /// `admin` on `prev` naming `act_id` (ADR-0097 d15).
    pub(crate) fn profile_link(
        &self,
        admin: &KeyRecord,
        prev: &SignedEnvelope,
        change: &serde_json::Value,
        act_id: Uuid,
    ) -> Result<(SignedEnvelope, MetadataFold), AppError> {
        let (root, profile, overrides) = profile_of(change).ok_or_else(|| {
            AppError::StoredResponse(format!("admin act {act_id} profile {change}"))
        })?;
        let event = self.seal(
            Some(prev),
            admin.tenant_id,
            event_types::ACCOUNT_PROFILE_SET,
            &admin.principal,
            Some(admin.key_id),
            super::admin_acts::with_act_id(
                profile_json(root, profile.as_deref(), &overrides),
                act_id,
            ),
        )?;
        Ok((
            event,
            MetadataFold::AccountProfileSet {
                user_root: root,
                profile,
                overrides,
            },
        ))
    }
}

/// Whether moving an account's limits from `before` to `after` raises any
/// quota, and whether it lowers any (ADR-0097 d15): an account under no
/// limits is above every limit, so leaving them lowers and reaching them
/// raises.
pub(crate) fn quota_moves(before: &AccountLimits, after: &AccountLimits) -> (bool, bool) {
    let limit = |l: &AccountLimits, q: Quota| {
        l.quotas
            .map_or(oml_domain::signup::UNLIMITED, |quotas| quotas.get(q))
    };
    let mut raise = false;
    let mut lower = false;
    for q in Quota::ALL {
        let (b, a) = (limit(before, q), limit(after, q));
        raise |= a > b;
        lower |= a < b;
    }
    (raise, lower)
}

/// `account.profile_set`'s payload: the account, its profile (`None` for
/// none) and its overrides.
pub(crate) fn profile_json(
    root: Uuid,
    profile: Option<&str>,
    overrides: &[(Quota, u64)],
) -> serde_json::Value {
    json!({
        "user_root": root.to_string(),
        "profile": profile,
        "overrides": overrides
            .iter()
            .map(|(q, l)| (q.as_str().to_owned(), json!(l)))
            .collect::<serde_json::Map<String, serde_json::Value>>(),
    })
}

/// An account, its profile (`None` for none) and its overrides, as a
/// profile act's effect holds them.
pub(crate) type ProfileChange = (Uuid, Option<String>, Vec<(Quota, u64)>);

/// [`profile_json`] read back: the account, the profile and the overrides.
pub(crate) fn profile_of(value: &serde_json::Value) -> Option<ProfileChange> {
    let root = Uuid::parse_str(value.get("user_root")?.as_str()?).ok()?;
    let profile = match value.get("profile")? {
        serde_json::Value::Null => None,
        p => Some(p.as_str()?.to_owned()),
    };
    let mut overrides = Vec::new();
    for (name, limit) in value.get("overrides")?.as_object()? {
        overrides.push((Quota::parse(name)?, limit.as_u64()?));
    }
    Some((root, profile, overrides))
}

/// An account's meters against its limits, in [`Meter::ALL`]'s order.
fn account_usage(
    root: Uuid,
    user: Option<Name>,
    limits: &AccountLimits,
    usage: &UserUsage,
    month: Month,
) -> AccountUsage {
    let meters = Meter::ALL
        .into_iter()
        .map(|meter| {
            let limit = limits
                .quotas
                .zip(meter.quota())
                .map(|(q, quota)| q.get(quota))
                .filter(|l| *l != oml_domain::signup::UNLIMITED);
            let used = usage.meter(meter);
            MeterReading {
                meter,
                used,
                limit,
                percent: percent(limit, used),
                state: meter_state(limit, used),
            }
        })
        .collect();
    AccountUsage {
        user_root: root,
        user,
        profile: limits.profile.clone(),
        profile_declared: limits.declared,
        month,
        meters,
    }
}
