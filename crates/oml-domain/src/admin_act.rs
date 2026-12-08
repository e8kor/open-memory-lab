//! The admin act (ADR-0097 d1, d2): every act an admin takes outside content
//! review is one record under one fail-closed rule, and the act decides its
//! class. Narrowing and neutral acts take effect at once; widening waits on a
//! second admin person who counts (d5, d11), except in a `sole_admin` tenant
//! (d10); an act against another admin takes effect at once and is
//! contestable (d8). The class is fixed per act here and never sent by a
//! caller, and no act sits in two classes: where the class depends on the
//! target, the act has two names (`revoke_key`, `revoke_admin_key`).

/// The six classes of ADR-0097 d2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdminActClass {
    /// Takes effect at once and never reverts by itself (d3).
    Narrowing,
    /// Demotes at once; the shred waits on a second admin person (d4).
    Erase,
    /// Takes effect only after a second admin person confirms it (d5).
    Widening,
    /// Binds a key or an address to a person, pending until that person
    /// accepts (d7).
    Consent,
    /// An act against another admin person: at once, contestable, and the
    /// target's admin keys suspended (d8).
    AgainstAdmin,
    /// At once with nothing to settle (d9).
    Neutral,
}

impl AdminActClass {
    /// The spelling of `admin.act.class` and of the column.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            AdminActClass::Narrowing => "narrowing",
            AdminActClass::Erase => "erase",
            AdminActClass::Widening => "widening",
            AdminActClass::Consent => "consent",
            AdminActClass::AgainstAdmin => "against_admin",
            AdminActClass::Neutral => "neutral",
        }
    }

    /// The class a spelling names; `None` for any other string.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "narrowing" => AdminActClass::Narrowing,
            "erase" => AdminActClass::Erase,
            "widening" => AdminActClass::Widening,
            "consent" => AdminActClass::Consent,
            "against_admin" => AdminActClass::AgainstAdmin,
            "neutral" => AdminActClass::Neutral,
            _ => return None,
        })
    }
}

/// The states of ADR-0097 d2. `declined` and `expired` are terminal
/// (d23), and so is `settled`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdminActState {
    /// Took effect at once: narrowing, neutral, an act against an admin,
    /// and widening under `sole_admin` (marked).
    Effective,
    /// Widening that waits on a second admin person (d5, d23).
    PendingConfirmation,
    /// A second admin person confirmed it; it took effect then.
    Confirmed,
    /// Declined: a pending act never takes effect, and a `sole_admin` act
    /// is revoked (d10, d23).
    Declined,
    /// Unconfirmed past [`PENDING_LIFE_SECS`]: declined by expiry (d23).
    Expired,
    /// An act against an admin its target contested (d8).
    Contested,
    /// An act against an admin, settled by a third admin person or the
    /// operator (d8, d19).
    Settled,
}

impl AdminActState {
    /// The spelling of `admin.act.state` and of the column.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            AdminActState::Effective => "effective",
            AdminActState::PendingConfirmation => "pending_confirmation",
            AdminActState::Confirmed => "confirmed",
            AdminActState::Declined => "declined",
            AdminActState::Expired => "expired",
            AdminActState::Contested => "contested",
            AdminActState::Settled => "settled",
        }
    }

    /// The state a spelling names; `None` for any other string.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "effective" => AdminActState::Effective,
            "pending_confirmation" => AdminActState::PendingConfirmation,
            "confirmed" => AdminActState::Confirmed,
            "declined" => AdminActState::Declined,
            "expired" => AdminActState::Expired,
            "contested" => AdminActState::Contested,
            "settled" => AdminActState::Settled,
            _ => return None,
        })
    }

    /// Whether nothing moves the act on: declined, expired, settled.
    #[must_use]
    pub fn terminal(self) -> bool {
        matches!(
            self,
            AdminActState::Declined | AdminActState::Expired | AdminActState::Settled
        )
    }
}

/// A non-interactive origin of an act (ADR-0097 d2); `None` on the record
/// for an act an admin took.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdminActCause {
    Upgrade,
    Deactivation,
    Settlement,
    Recovery,
}

impl AdminActCause {
    /// The spelling of `admin.act.cause` and of the column.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            AdminActCause::Upgrade => "upgrade",
            AdminActCause::Deactivation => "deactivation",
            AdminActCause::Settlement => "settlement",
            AdminActCause::Recovery => "recovery",
        }
    }

    /// The cause a spelling names; `None` for any other string.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "upgrade" => AdminActCause::Upgrade,
            "deactivation" => AdminActCause::Deactivation,
            "settlement" => AdminActCause::Settlement,
            "recovery" => AdminActCause::Recovery,
            _ => return None,
        })
    }
}

/// Every admin act the server journals, each with its one class
/// (ADR-0097 d3, d4, d5, d7, d8, d9, d14, d15). The spelling is
/// `admin.act.act`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdminActKind {
    // Narrowing (d3).
    /// A per-key denial on any workspace (ADR-0096 d4).
    DenyKey,
    /// Revoking a key of no admin person (d14).
    RevokeKey,
    /// Revoking a connection.
    RevokeConnection,
    /// Disabling a person who holds no admin flag.
    DisableUser,
    /// Removing an entry that holds no admin flag.
    RemovePerson,
    /// Closing a deletion request; the person's request is the consent.
    CloseDeletion,
    /// A lower rate, an earlier expiry or a tighter quota (d15).
    LowerLimits,
    /// Declining a pending or `sole_admin` act (d3, d10).
    DeclineAct,
    /// Lifting a denial (d3; the operator's decision of 2026-11-27).
    LiftDenial,
    /// An admin person taking their own admin flag off: their admin keys
    /// are revoked at once (d21).
    UnflagOwn,
    /// An admin person removing their own entry: their admin keys are
    /// revoked at once (d21).
    RemoveOwn,
    /// A content fix: a demotion, an edit or a retirement (ADR-0089), which
    /// keeps its settlement by another person (d3).
    Fix,
    /// Clearing a workspace's `public` flag (ADR-0098 d6).
    WorkspacePublicClear,
    /// Turning a workspace's `accept_federated` off (d3; ADR-0072 d5).
    DeclineFederation,
    /// A tenant federation policy that searches less: federation off, a
    /// narrower default or fewer sources (d3).
    NarrowFederationPolicy,
    /// A tenant export policy that lets less leave: `allowed` to
    /// `own_root` or `off`, `own_root` to `off` (ADR-0084 I9, the note of
    /// 2026-12-03).
    NarrowExportPolicy,
    /// Narrowing a key's binding toward older content: `tip` to `latest`
    /// or a pin, `latest` to a pin, a pin to an older label (ADR-0085 d7).
    NarrowBinding,
    // Erase (d4).
    /// Erasing a claim: the demotion at once, the shred after a second
    /// admin person.
    Erase,
    // Widening (d5).
    /// Issuing a key that can read, write, approve or ratify, admin and
    /// `maintenance` keys included.
    IssueKey,
    /// Adding a grant or a capacity, a person's root included (d6).
    AddGrant,
    /// A new admin person, or an admin flag on an existing person.
    AllowAdmin,
    /// Minting a connect code for any connector key (d6).
    MintConnectCode,
    /// A raise, a cleared limit, a later expiry or a looser quota (d15).
    RaiseLimits,
    /// Setting a workspace's `public` flag (ADR-0098 d6).
    WorkspacePublicSet,
    /// Accepting federation for a workspace (d5; ADR-0072 d5).
    AcceptFederation,
    /// An admin's rotation of another admin person's key or of a key in a
    /// person's root, whose new value the rotating admin would hold
    /// (d14's note; amendment of 2026-12-03, answer 32).
    RotateHeldKey,
    /// A tenant federation policy that searches more: federation on, the
    /// `wide` default or more sources (d5).
    WidenFederationPolicy,
    /// A tenant export policy that lets more leave: `off` to `own_root` or
    /// `allowed`, `own_root` to `allowed` (d5; ADR-0084 I9, the note of
    /// 2026-12-03).
    WidenExportPolicy,
    /// An admin's allowance of one shared workspace's export under
    /// `own_root`, whatever its `until` (d5; ADR-0084 d10).
    AllowExport,
    /// Enabling a disabled person who holds no admin flag: their entries
    /// sign in again (the note of 2026-12-08, E1, a reading: it restores
    /// reach the disable cut).
    EnableUser,
    // Consent (d7).
    /// Linking a key to a person, pending until that person accepts.
    LinkKey,
    /// Passing a disabled person's linked keys, and the agent and service
    /// keys they issued, to a successor person (amendment of 2026-12-05,
    /// S2, S4). Consent when the successor is the acting admin person, the
    /// act being that consent; widening, then the successor's acceptance,
    /// when it is another person. [`AdminActKind::class`] answers the
    /// consent case; the record's class reads its successor.
    RelinkKeys,
    // Against an admin (d8).
    /// Revoking a key of another admin person (d14).
    RevokeAdminKey,
    /// Un-flagging another admin person.
    UnflagAdmin,
    /// Removing another admin person's entry.
    RemoveAdmin,
    /// Disabling another admin person.
    DisableAdmin,
    /// Changing the user of another admin person's entry.
    ChangeAdmin,
    // Neutral (d9).
    /// Creating a shared workspace (d9, d29).
    CreateWorkspace,
    /// Creating a crew.
    CreateCrew,
    /// Changing a crew's metadata.
    UpdateCrew,
    /// Setting a workspace's crew.
    SetWorkspaceCrew,
    /// An allowlist entry for a new person with no admin flag.
    AllowPerson,
    /// Changing the user of an entry that holds no admin flag.
    ChangePerson,
    /// A rescan of the tenant's held writes.
    Rescan,
    /// A key's new value, keeping exactly its access (d14's note).
    RotateKey,
}

/// Every kind, for the round-trip and coverage checks.
pub const ADMIN_ACT_KINDS: &[AdminActKind] = &[
    AdminActKind::DenyKey,
    AdminActKind::RevokeKey,
    AdminActKind::RevokeConnection,
    AdminActKind::DisableUser,
    AdminActKind::RemovePerson,
    AdminActKind::CloseDeletion,
    AdminActKind::LowerLimits,
    AdminActKind::DeclineAct,
    AdminActKind::LiftDenial,
    AdminActKind::UnflagOwn,
    AdminActKind::RemoveOwn,
    AdminActKind::Fix,
    AdminActKind::WorkspacePublicClear,
    AdminActKind::DeclineFederation,
    AdminActKind::NarrowFederationPolicy,
    AdminActKind::NarrowExportPolicy,
    AdminActKind::NarrowBinding,
    AdminActKind::Erase,
    AdminActKind::IssueKey,
    AdminActKind::AddGrant,
    AdminActKind::AllowAdmin,
    AdminActKind::MintConnectCode,
    AdminActKind::RaiseLimits,
    AdminActKind::WorkspacePublicSet,
    AdminActKind::AcceptFederation,
    AdminActKind::RotateHeldKey,
    AdminActKind::WidenFederationPolicy,
    AdminActKind::WidenExportPolicy,
    AdminActKind::AllowExport,
    AdminActKind::EnableUser,
    AdminActKind::LinkKey,
    AdminActKind::RelinkKeys,
    AdminActKind::RevokeAdminKey,
    AdminActKind::UnflagAdmin,
    AdminActKind::RemoveAdmin,
    AdminActKind::DisableAdmin,
    AdminActKind::ChangeAdmin,
    AdminActKind::CreateWorkspace,
    AdminActKind::CreateCrew,
    AdminActKind::UpdateCrew,
    AdminActKind::SetWorkspaceCrew,
    AdminActKind::AllowPerson,
    AdminActKind::ChangePerson,
    AdminActKind::Rescan,
    AdminActKind::RotateKey,
];

impl AdminActKind {
    /// The act's one class, fixed here (ADR-0097 d2).
    #[must_use]
    pub fn class(self) -> AdminActClass {
        use AdminActKind as K;
        match self {
            K::DenyKey
            | K::RevokeKey
            | K::RevokeConnection
            | K::DisableUser
            | K::RemovePerson
            | K::CloseDeletion
            | K::LowerLimits
            | K::DeclineAct
            | K::LiftDenial
            | K::UnflagOwn
            | K::RemoveOwn
            | K::Fix
            | K::WorkspacePublicClear
            | K::DeclineFederation
            | K::NarrowFederationPolicy
            | K::NarrowExportPolicy
            | K::NarrowBinding => AdminActClass::Narrowing,
            K::Erase => AdminActClass::Erase,
            K::IssueKey
            | K::AddGrant
            | K::AllowAdmin
            | K::MintConnectCode
            | K::RaiseLimits
            | K::WorkspacePublicSet
            | K::AcceptFederation
            | K::RotateHeldKey
            | K::WidenFederationPolicy
            | K::WidenExportPolicy
            | K::AllowExport
            | K::EnableUser => AdminActClass::Widening,
            K::LinkKey | K::RelinkKeys => AdminActClass::Consent,
            K::RevokeAdminKey
            | K::UnflagAdmin
            | K::RemoveAdmin
            | K::DisableAdmin
            | K::ChangeAdmin => AdminActClass::AgainstAdmin,
            K::CreateWorkspace
            | K::CreateCrew
            | K::UpdateCrew
            | K::SetWorkspaceCrew
            | K::AllowPerson
            | K::ChangePerson
            | K::Rescan
            | K::RotateKey => AdminActClass::Neutral,
        }
    }

    /// The spelling of `admin.act.act` and of the column.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        use AdminActKind as K;
        match self {
            K::DenyKey => "deny_key",
            K::RevokeKey => "revoke_key",
            K::RevokeConnection => "revoke_connection",
            K::DisableUser => "disable_user",
            K::RemovePerson => "remove_person",
            K::CloseDeletion => "close_deletion",
            K::LowerLimits => "lower_limits",
            K::DeclineAct => "decline_act",
            K::LiftDenial => "lift_denial",
            K::UnflagOwn => "unflag_own",
            K::RemoveOwn => "remove_own",
            K::Fix => "fix",
            K::WorkspacePublicClear => "workspace_public_clear",
            K::DeclineFederation => "decline_federation",
            K::NarrowFederationPolicy => "narrow_federation_policy",
            K::NarrowExportPolicy => "narrow_export_policy",
            K::NarrowBinding => "narrow_binding",
            K::Erase => "erase",
            K::IssueKey => "issue_key",
            K::AddGrant => "add_grant",
            K::AllowAdmin => "allow_admin",
            K::MintConnectCode => "mint_connect_code",
            K::RaiseLimits => "raise_limits",
            K::WorkspacePublicSet => "workspace_public_set",
            K::AcceptFederation => "accept_federation",
            K::RotateHeldKey => "rotate_held_key",
            K::WidenFederationPolicy => "widen_federation_policy",
            K::WidenExportPolicy => "widen_export_policy",
            K::AllowExport => "allow_export",
            K::EnableUser => "enable_user",
            K::LinkKey => "link_key",
            K::RelinkKeys => "relink_keys",
            K::RevokeAdminKey => "revoke_admin_key",
            K::UnflagAdmin => "unflag_admin",
            K::RemoveAdmin => "remove_admin",
            K::DisableAdmin => "disable_admin",
            K::ChangeAdmin => "change_admin",
            K::CreateWorkspace => "create_workspace",
            K::CreateCrew => "create_crew",
            K::UpdateCrew => "update_crew",
            K::SetWorkspaceCrew => "set_workspace_crew",
            K::AllowPerson => "allow_person",
            K::ChangePerson => "change_person",
            K::Rescan => "rescan",
            K::RotateKey => "rotate_key",
        }
    }

    /// The act a spelling names; `None` for any other string.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        ADMIN_ACT_KINDS.iter().copied().find(|k| k.as_str() == s)
    }

    /// Whether the act is contestable (d8): an un-flag, removal, disable or
    /// change of another admin person's entry. Revoking another admin
    /// person's key is final, so it is not.
    #[must_use]
    pub fn contestable(self) -> bool {
        matches!(
            self,
            AdminActKind::UnflagAdmin
                | AdminActKind::RemoveAdmin
                | AdminActKind::DisableAdmin
                | AdminActKind::ChangeAdmin
        )
    }

    /// The class of an act of this kind whose successor is `successor` and
    /// whose actor counts as `actor`: `relink_keys` to another person than
    /// its actor is widening (amendment of 2026-12-05, S4), and every other
    /// act keeps [`AdminActKind::class`].
    #[must_use]
    pub fn class_for(self, successor: Option<&str>, actor: Option<&str>) -> AdminActClass {
        match self {
            AdminActKind::RelinkKeys if successor.is_none() || successor != actor => {
                AdminActClass::Widening
            }
            _ => self.class(),
        }
    }

    /// Whether the act requires a reason on the wire (ADR-0097 d26):
    /// widening, consent and against-an-admin acts do; narrowing, erase and
    /// neutral acts take a missing one as `null`.
    #[must_use]
    pub fn requires_reason(self) -> bool {
        matches!(
            self.class(),
            AdminActClass::Widening | AdminActClass::Consent | AdminActClass::AgainstAdmin
        )
    }
}

/// The age an admin person's entry must reach, from the acceptance of its
/// admin flag, before that person counts as a second admin person: seven
/// days, a placeholder, chosen, not measured (ADR-0097 d11).
pub const SECOND_ADMIN_AGE_SECS: i64 = 7 * 86_400;

/// The longest a time box runs: 24 hours, a placeholder (ADR-0097 d13).
/// Its key's expiry is the box's `until`, so anything issued under its
/// grants ends with it.
pub const TIMEBOX_MAX_SECS: i64 = 86_400;

/// How long a pending widening act waits before it expires as declined:
/// seven days, a placeholder that must exceed the notice escalation hours
/// (ADR-0097 d23).
pub const PENDING_LIFE_SECS: i64 = 7 * 86_400;

/// Whether an admin person whose admin flag was accepted at
/// `admin_since_micros` counts as a second admin person for an act taken at
/// `act_at_micros` (ADR-0097 d11): accepted at least
/// [`SECOND_ADMIN_AGE_SECS`] before the act.
#[must_use]
pub fn counts_for_act(admin_since_micros: i64, act_at_micros: i64) -> bool {
    act_at_micros - admin_since_micros >= SECOND_ADMIN_AGE_SECS * 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_round_trips_its_spelling_and_sits_in_one_class() {
        for kind in ADMIN_ACT_KINDS {
            assert_eq!(AdminActKind::parse(kind.as_str()), Some(*kind));
            let class = kind.class();
            assert_eq!(AdminActClass::parse(class.as_str()), Some(class));
        }
        let mut spellings: Vec<&str> = ADMIN_ACT_KINDS.iter().map(|k| k.as_str()).collect();
        spellings.sort_unstable();
        spellings.dedup();
        assert_eq!(spellings.len(), ADMIN_ACT_KINDS.len());
    }

    #[test]
    fn every_state_round_trips_and_only_declined_expired_and_settled_are_terminal() {
        for state in [
            AdminActState::Effective,
            AdminActState::PendingConfirmation,
            AdminActState::Confirmed,
            AdminActState::Declined,
            AdminActState::Expired,
            AdminActState::Contested,
            AdminActState::Settled,
        ] {
            assert_eq!(AdminActState::parse(state.as_str()), Some(state));
            assert_eq!(
                state.terminal(),
                matches!(
                    state,
                    AdminActState::Declined | AdminActState::Expired | AdminActState::Settled
                )
            );
        }
    }

    #[test]
    fn an_admin_person_accepted_less_than_seven_days_before_the_act_does_not_count() {
        let day = 86_400 * 1_000_000_i64;
        assert!(!counts_for_act(0, 7 * day - 1));
        assert!(counts_for_act(0, 7 * day));
    }

    #[test]
    fn a_revocation_of_an_admin_persons_key_is_against_an_admin_and_any_other_narrowing() {
        assert_eq!(AdminActKind::RevokeKey.class(), AdminActClass::Narrowing);
        assert_eq!(
            AdminActKind::RevokeAdminKey.class(),
            AdminActClass::AgainstAdmin
        );
        assert_eq!(AdminActKind::RaiseLimits.class(), AdminActClass::Widening);
        assert_eq!(AdminActKind::LowerLimits.class(), AdminActClass::Narrowing);
    }

    #[test]
    fn accepting_federation_and_widening_its_policy_are_widening_and_the_reverse_narrowing() {
        use AdminActKind as K;
        assert_eq!(K::AcceptFederation.class(), AdminActClass::Widening);
        assert_eq!(K::WidenFederationPolicy.class(), AdminActClass::Widening);
        assert_eq!(K::DeclineFederation.class(), AdminActClass::Narrowing);
        assert_eq!(K::NarrowFederationPolicy.class(), AdminActClass::Narrowing);
        assert_eq!(K::WidenExportPolicy.class(), AdminActClass::Widening);
        assert_eq!(K::AllowExport.class(), AdminActClass::Widening);
        assert_eq!(K::NarrowExportPolicy.class(), AdminActClass::Narrowing);
    }

    #[test]
    fn an_enable_is_widening_and_requires_a_reason() {
        let k = AdminActKind::EnableUser;
        assert_eq!(k.as_str(), "enable_user");
        assert_eq!(k.class(), AdminActClass::Widening);
        assert_eq!(k.class_for(None, Some("ana")), AdminActClass::Widening);
        assert!(k.requires_reason());
    }

    #[test]
    fn a_relink_to_its_actor_is_consent_and_to_another_person_widening() {
        let k = AdminActKind::RelinkKeys;
        assert_eq!(k.as_str(), "relink_keys");
        assert_eq!(
            k.class_for(Some("ana"), Some("ana")),
            AdminActClass::Consent
        );
        assert_eq!(
            k.class_for(Some("bo"), Some("ana")),
            AdminActClass::Widening
        );
        assert_eq!(k.class_for(Some("bo"), None), AdminActClass::Widening);
        assert_eq!(
            AdminActKind::LinkKey.class_for(Some("bo"), Some("ana")),
            AdminActClass::Consent
        );
    }

    #[test]
    fn setting_a_workspace_public_is_widening_and_clearing_it_is_narrowing() {
        assert_eq!(
            AdminActKind::WorkspacePublicSet.class(),
            AdminActClass::Widening
        );
        assert_eq!(
            AdminActKind::WorkspacePublicSet.as_str(),
            "workspace_public_set"
        );
        assert_eq!(
            AdminActKind::WorkspacePublicClear.class(),
            AdminActClass::Narrowing
        );
        assert_eq!(
            AdminActKind::WorkspacePublicClear.as_str(),
            "workspace_public_clear"
        );
    }
}
