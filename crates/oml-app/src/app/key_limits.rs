//! A key's limits (ADR-0079): the instant it stops authenticating and the
//! requests it may make in a minute. Both are set at issuance and changed
//! only by an admin key that is not the key itself, and an admin key
//! carries neither; the expiry is read against the clock on every request,
//! and the rate is counted in this process's memory.

use serde_json::json;
use uuid::Uuid;

use oml_domain::admin_act::AdminActKind;
use oml_domain::name::{NamedKind, Reference};
use oml_domain::{EventTime, Role, event_types};

use super::{App, require_role};
use crate::ports::{Clock, IdGen, JournalStore, MetadataFold, Scanner, Signer};
use crate::types::{
    AppError, Bearer, Credential, IssueKeyRequest, KEY_REQUESTS_PER_MINUTE_MAX, KeyLimitsChange,
    KeyLimitsRefusal, KeyRecord,
};

/// Whether `count` requests already admitted this minute leave room for one
/// more under `limit` (ADR-0079 d4).
fn admits(count: u64, limit: u32) -> bool {
    count < u64::from(limit)
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The key, unless its expiry has come: then
    /// [`AppError::KeyExpired`], which only a caller that presented the
    /// key's own credential is answered (ADR-0079 d2).
    pub fn require_unexpired(&self, key: &KeyRecord) -> Result<(), AppError> {
        self.check_key(key, false)
    }

    /// [`Self::require_unexpired`], admitting with `unlinked` an admin key
    /// suspended as unlinked at the upgrade, or waiting on its person's
    /// acceptance of its link (ADR-0097 d21, d22).
    pub(crate) fn check_key(&self, key: &KeyRecord, unlinked: bool) -> Result<(), AppError> {
        // A key whose widening act waits on a second admin person
        // authenticates nothing on any path, read from the row the lookup
        // already read (ADR-0097 d23).
        if key.pending_act.is_some() {
            return Err(AppError::KeyPendingConfirmation);
        }
        // A suspended key authenticates nothing; one suspended as unlinked
        // at the upgrade still reaches its one route (d8, d21).
        // The unlinked key's one route lasts the upgrade window's thirty
        // days, read off the row (the production migration).
        if let Some(suspension) = &key.suspended
            && !(unlinked
                && suspension.cause == crate::types::SuspensionCause::Unlinked
                && self.clock.now().unix_micros() - suspension.at.unix_micros()
                    < crate::types::UNLINKED_ADMIN_KEY_WINDOW_SECS * 1_000_000)
        {
            return Err(AppError::KeySuspended);
        }
        // An admin key authenticates nothing until its person accepts its
        // link (d21, d7).
        if key.role == Role::Admin
            && key.credential == crate::types::Credential::Bearer
            && key.link_pending.is_some()
            && !unlinked
        {
            return Err(AppError::KeyLinkPending);
        }
        match &key.expiry {
            Some(expiry) if key.expired_at(&self.clock.now()) => Err(AppError::KeyExpired {
                expiry: expiry.clone(),
            }),
            _ => Ok(()),
        }
    }

    /// Whether `key` passes [`Self::check_key`] only through its `unlinked`
    /// admission: a suspended key, or a bearer admin key whose link waits
    /// on its person (ADR-0097 d21, d22, the production migration).
    pub(crate) fn admitted_by_the_upgrade_window_alone(key: &KeyRecord) -> bool {
        key.suspended.is_some()
            || (key.role == Role::Admin
                && key.credential == crate::types::Credential::Bearer
                && key.link_pending.is_some())
    }

    /// Whether `key`'s expiry has come on this lead's clock, as a key read
    /// serves it (ADR-0079 d3).
    #[must_use]
    pub fn key_expired(&self, key: &KeyRecord) -> bool {
        key.expired_at(&self.clock.now())
    }

    /// The limits an issuance asks for: none for an admin key, which is
    /// refused by the member it sent, since the keys that change limits
    /// carry none; for any other role, what [`Self::check_key_limits`]
    /// admits (ADR-0079 d1, d4).
    pub(super) fn check_issued_limits(&self, req: &IssueKeyRequest) -> Result<(), AppError> {
        if req.role == Role::Admin {
            if req.expiry.is_some() {
                return Err(AppError::KeyLimits(KeyLimitsRefusal::AdminKeyExpiry));
            }
            if req.requests_per_minute.is_some() {
                return Err(AppError::KeyLimits(KeyLimitsRefusal::AdminKeyRate));
            }
        }
        self.check_key_limits(req.expiry.as_ref(), req.requests_per_minute)
    }

    /// An `expiry` a request names is later than the lead's clock, and a
    /// `requests_per_minute` is from 1 to [`KEY_REQUESTS_PER_MINUTE_MAX`];
    /// anything else is refused by the field it names (ADR-0079 d1, d4).
    pub(super) fn check_key_limits(
        &self,
        expiry: Option<&EventTime>,
        requests_per_minute: Option<u32>,
    ) -> Result<(), AppError> {
        if expiry.is_some_and(|e| e.unix_micros() <= self.clock.now().unix_micros()) {
            return Err(AppError::KeyLimits(KeyLimitsRefusal::ExpiryNotLater));
        }
        if requests_per_minute.is_some_and(|n| !(1..=KEY_REQUESTS_PER_MINUTE_MAX).contains(&n)) {
            return Err(AppError::KeyLimits(KeyLimitsRefusal::RateOutOfRange));
        }
        Ok(())
    }

    /// One more request of `key` in its UTC minute under the key's own
    /// rate: past it, `limit.rate` with the seconds left in the minute, and
    /// the refused request is not counted. A key with no rate of its own
    /// passes and is not recorded. The rate is the row's, read with the key
    /// on this request, so a change holds from the next one; the count is
    /// this process's alone (ADR-0079 d4, d5, d6).
    pub(super) fn admit_under_key_rate(&self, key: &KeyRecord) -> Result<(), AppError> {
        let Some(limit) = key.requests_per_minute else {
            return Ok(());
        };
        let now = self.clock.now().unix_micros().div_euclid(1_000_000);
        let minute = now.div_euclid(60);
        let mut windows = self.key_windows.lock().expect("key rate lock");
        let slot = windows.entry(key.key_id).or_insert((minute, 0));
        if slot.0 != minute {
            *slot = (minute, 0);
        }
        if !admits(slot.1, limit) {
            return Err(AppError::KeyRateLimited {
                limit: u64::from(limit),
                retry_after_secs: u64::try_from(60 - now.rem_euclid(60)).unwrap_or(60),
            });
        }
        slot.1 += 1;
        Ok(())
    }

    /// `POST /v2/keys/{key}/limits` (ADR-0079 d5): the key's expiry, its
    /// requests per minute or both, replaced or cleared, journalled as
    /// `key.limits_set` with both values as they stand after the change.
    /// Admin key role only, in the key's own tenant; a key the tenant does
    /// not hold is absent. The calling key itself, a session key, a revoked
    /// key and an admin key are refused by reason: no key that can change a
    /// limit carries one, so none moves its own date or raises its own
    /// rate, alone or through a second admin key, and no admin key ends
    /// another by a date (R1). A change that names neither member is
    /// refused, as is an expiry that is not later than now.
    pub async fn set_key_limits(
        &self,
        bearer: impl Into<Bearer<'_>>,
        key: Reference,
        change: KeyLimitsChange,
    ) -> Result<KeyRecord, AppError> {
        Ok(self
            .set_key_limits_with_reason(bearer, key, change, None)
            .await?
            .0)
    }

    /// [`Self::set_key_limits`] as an admin act with its reason (ADR-0097
    /// d15): a raise, a cleared limit or a later expiry is widening, which
    /// waits on a second admin person outside `sole_admin` and then changes
    /// nothing yet; a lower rate or an earlier expiry is narrowing, at once.
    /// The answer is the key as it stands and the act.
    ///
    /// # Errors
    /// As [`Self::set_key_limits`], and a widening change sent no reason.
    pub async fn set_key_limits_with_reason(
        &self,
        bearer: impl Into<Bearer<'_>>,
        key: Reference,
        change: KeyLimitsChange,
        reason: Option<&str>,
    ) -> Result<(KeyRecord, crate::types::AdminActRecord), AppError> {
        let admin = self.key_act_caller(bearer.into(), "set_key_limits").await?;
        require_role(&admin, Role::Admin, "set_key_limits")?;
        let admin = admin.key;
        if change.expiry.is_none() && change.requests_per_minute.is_none() {
            return Err(AppError::KeyLimits(KeyLimitsRefusal::Empty));
        }
        self.check_key_limits(
            change.expiry.as_ref().and_then(Option::as_ref),
            change.requests_per_minute.flatten(),
        )?;
        let tenant_id = admin.tenant_id;
        let key_id = self.resolve(&admin, NamedKind::Key, &key).await?;
        // The chain head before the key the change is classed against, so a
        // commit between the two fails the chain check (ADR-0097 d2, d15;
        // r4-new-1, as final-new-3).
        let prev = self.head_event(tenant_id).await?;
        let Some(mut target) = self.journal.key(tenant_id, key_id).await? else {
            return Err(AppError::NotFound);
        };
        if target.key_id == admin.key_id {
            return Err(AppError::KeyLimits(KeyLimitsRefusal::OwnKey));
        }
        if target.credential == Credential::Session {
            return Err(AppError::KeyLimits(KeyLimitsRefusal::SessionKey));
        }
        if target.revoked_at.is_some() {
            return Err(AppError::KeyLimits(KeyLimitsRefusal::Revoked));
        }
        if target.role == Role::Admin {
            return Err(AppError::KeyLimits(KeyLimitsRefusal::AdminKey));
        }
        // A pending key takes no limit change (ADR-0097 d23; review finding
        // core-13).
        if target.pending_act.is_some() {
            return Err(AppError::AdminAct(
                crate::types::AdminActRefusal::KeyPending,
            ));
        }
        let before = target.clone();
        let (sent_expiry, sent_rate) = (
            change.expiry.is_some(),
            change.requests_per_minute.is_some(),
        );
        if let Some(expiry) = change.expiry {
            target.expiry = expiry;
        }
        if let Some(rate) = change.requests_per_minute {
            target.requests_per_minute = rate;
        }
        // The strictest part decides: any raise makes the change widening
        // (ADR-0097 d15).
        let later = |a: &Option<EventTime>, b: &Option<EventTime>| match (a, b) {
            (Some(_), None) => true,
            (Some(a), Some(b)) => b.unix_micros() > a.unix_micros(),
            _ => false,
        };
        let raised = |a: Option<u32>, b: Option<u32>| match (a, b) {
            (Some(_), None) => true,
            (Some(a), Some(b)) => b > a,
            _ => false,
        };
        let raise = later(&before.expiry, &target.expiry)
            || raised(before.requests_per_minute, target.requests_per_minute);
        // A change that raises one limit and lowers the other is two acts
        // of two classes, refused as a federation policy change that both
        // widens and narrows is (ADR-0097 d15; amendment of 2026-11-27,
        // answer 19; review finding core-7).
        let lower = later(&target.expiry, &before.expiry)
            || raised(target.requests_per_minute, before.requests_per_minute);
        if raise && lower {
            return Err(AppError::AdminField {
                field: "/",
                message: "a change that raises one limit and lowers the other is two acts: send the lowering first, then the raise".to_owned(),
            });
        }
        // The members the change sent, and the values they replace: a
        // confirmation applies only these over the key as it stands then,
        // and a decline sets back only these, where the key still holds the
        // act's value (review finding core-7).
        let mut sent = serde_json::Map::new();
        let mut found = serde_json::Map::new();
        if sent_expiry {
            sent.insert(
                "expiry".to_owned(),
                json!(target.expiry.as_ref().map(EventTime::as_str)),
            );
            found.insert(
                "expiry".to_owned(),
                json!(before.expiry.as_ref().map(EventTime::as_str)),
            );
        }
        if sent_rate {
            sent.insert(
                "requests_per_minute".to_owned(),
                json!(target.requests_per_minute),
            );
            found.insert(
                "requests_per_minute".to_owned(),
                json!(before.requests_per_minute),
            );
        }
        let kind = if raise {
            AdminActKind::RaiseLimits
        } else {
            AdminActKind::LowerLimits
        };
        let act = self
            .begin_admin_act(
                &admin,
                kind,
                json!({
                    "key_id": key_id.to_string(),
                    "name": target.name.as_ref().map(|n| n.as_str()),
                    "expiry": target.expiry.as_ref().map(EventTime::as_str),
                    "requests_per_minute": target.requests_per_minute,
                }),
                reason,
                // The members the change sent and the limits they replace,
                // which a confirmation applies and a decline of a raise
                // taken at once under `sole_admin` sets back (ADR-0097 d10,
                // the operator's decision of 2026-11-27).
                json!({
                    "key_id": key_id.to_string(),
                    "change": sent,
                    "before": found,
                }),
                prev.as_ref(),
            )
            .await?;
        if act.pending() {
            let record = act.record.clone();
            self.commit_with_act(Some(act), Vec::new()).await?;
            return Ok((before, record));
        }
        let event = self.seal(
            Some(&act.event),
            tenant_id,
            event_types::KEY_LIMITS_SET,
            &admin.principal,
            Some(admin.key_id),
            super::admin_acts::with_act_id(limits_set_payload(&target, admin.key_id), act.act_id()),
        )?;
        let record = act.record.clone();
        self.commit_with_act(
            Some(act),
            vec![(
                event,
                MetadataFold::KeyLimitsSet {
                    key_id,
                    expiry: target.expiry.clone(),
                    requests_per_minute: target.requests_per_minute,
                },
            )],
        )
        .await?;
        Ok((target, record))
    }
}

/// The catalog payload of `key.limits_set` (event-catalog.md): the key,
/// the admin key that set them, and both limits after the change.
fn limits_set_payload(key: &KeyRecord, set_by: Uuid) -> serde_json::Value {
    json!({
        "key_id": key.key_id.to_string(),
        "set_by_key_id": set_by.to_string(),
        "expiry": key.expiry.as_ref().map(EventTime::as_str),
        "requests_per_minute": key.requests_per_minute,
    })
}

#[cfg(test)]
mod tests {
    use super::admits;

    /// The request that would be one past the limit is the first refused
    /// (ADR-0079 d4).
    #[test]
    fn a_key_is_admitted_until_it_has_made_its_limit_of_requests_this_minute() {
        assert!(admits(0, 1));
        assert!(!admits(1, 1));
        assert!(admits(59, 60));
        assert!(!admits(60, 60));
        assert!(!admits(61, 60));
    }
}
