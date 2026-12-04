//! A key's binding: what it reads through, `tip`, `latest` or a pin, and how
//! one workspace of a read resolves under it (ADR-0085 d5, d6, d7; the
//! amendments D2 of 2026-11-18, O2, O3 and O7 of 2026-11-19, and decisions 2,
//! 3 and 4 of 2026-11-29).
//!
//! Everything here is pure. The application reads a workspace's status, its
//! place in the read, whether it holds an approved claim and which release
//! the binding names there, and hands them to [`resolve`]; it reads who is
//! changing a binding and hands that to [`change_check`].

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::ladder::WorkspaceStatus;
use crate::model::UsedBy;
use crate::release::Label;

/// What a key reads through (ADR-0085 d6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binding {
    /// The promoted tip, today's behaviour, held items inside an in-progress
    /// subtree included where ADR-0030 d3 and ADR-0080 d16 serve them.
    Tip,
    /// For each workspace of the read, the newest published, not withdrawn
    /// release whose subtree holds it.
    Latest,
    /// A published label per release node; a workspace with no entry on
    /// itself or an ancestor resolves as [`Binding::Latest`].
    Pin(BTreeMap<Uuid, String>),
}

impl Binding {
    /// The binding's kind as the API and the metrics spell it.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Binding::Tip => "tip",
            Binding::Latest => "latest",
            Binding::Pin(_) => "pin",
        }
    }

    /// Whether the key reads releases: `latest` or a pin.
    #[must_use]
    pub fn release_bound(&self) -> bool {
        !matches!(self, Binding::Tip)
    }

    /// The pinned label for `workspace`, given its ancestry from the node
    /// up to the root: the entry on the nearest node that has one. `None`
    /// means the workspace resolves as `latest`.
    #[must_use]
    pub fn pin_for<'a>(&'a self, ancestry_node_first: &[Uuid]) -> Option<(Uuid, &'a str)> {
        let Binding::Pin(pins) = self else {
            return None;
        };
        ancestry_node_first
            .iter()
            .find_map(|node| pins.get(node).map(|label| (*node, label.as_str())))
    }
}

/// A key's stored binding with its mark (`api_keys.binding`, migration
/// 0081).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBinding {
    pub binding: Binding,
    /// Issued at `tip` by an admin while the tenant had one person
    /// (decision 4 of 2026-11-29). The mark stays on the key for its life.
    pub one_person: bool,
    /// Issued at `tip` outside every in-progress audience by an admin, or
    /// by a person who reviews the key's workspace, whatever the person
    /// count (R1(b) of 2026-12-01). The mark stays on the key for its life.
    pub reviewer_tip: bool,
}

impl Default for KeyBinding {
    /// `tip`, the binding of every key issued before migration 0081 (d7).
    fn default() -> Self {
        KeyBinding {
            binding: Binding::Tip,
            one_person: false,
            reviewer_tip: false,
        }
    }
}

impl From<Binding> for KeyBinding {
    fn from(binding: Binding) -> Self {
        KeyBinding {
            binding,
            one_person: false,
            reviewer_tip: false,
        }
    }
}

/// Why a stored or requested binding is not one: the `details.reason` of
/// the refusal (`request.validation`, `details.field: binding`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BindingParseError {
    #[error("binding is not an object with a kind of tip, latest or pin")]
    UnknownKind,
    #[error("a pin names at least one workspace, each by id, with a label")]
    MalformedPin,
}

impl BindingParseError {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            BindingParseError::UnknownKind => "unknown_kind",
            BindingParseError::MalformedPin => "malformed_pin",
        }
    }
}

impl KeyBinding {
    /// The stored and journalled JSON form: `{"kind":"tip"}`,
    /// `{"kind":"latest"}` or `{"kind":"pin","pins":{"<id>":"<label>"}}`,
    /// with `"one_person":true` or `"reviewer_tip":true` when marked.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("kind".into(), json!(self.binding.kind()));
        if let Binding::Pin(pins) = &self.binding {
            let pins: Map<String, Value> = pins
                .iter()
                .map(|(ws, label)| (ws.to_string(), json!(label)))
                .collect();
            out.insert("pins".into(), Value::Object(pins));
        }
        if self.one_person {
            out.insert("one_person".into(), json!(true));
        }
        if self.reviewer_tip {
            out.insert("reviewer_tip".into(), json!(true));
        }
        Value::Object(out)
    }

    /// Parses the JSON form [`Self::to_json`] writes. A request never sets
    /// `one_person` or `reviewer_tip`: the application marks them, so a
    /// caller's value is ignored there.
    ///
    /// # Errors
    /// [`BindingParseError`] when the value is not a binding.
    pub fn from_json(value: &Value) -> Result<Self, BindingParseError> {
        let obj = value.as_object().ok_or(BindingParseError::UnknownKind)?;
        let binding = match obj.get("kind").and_then(Value::as_str) {
            Some("tip") => Binding::Tip,
            Some("latest") => Binding::Latest,
            Some("pin") => {
                let pins = obj
                    .get("pins")
                    .and_then(Value::as_object)
                    .ok_or(BindingParseError::MalformedPin)?;
                let mut out = BTreeMap::new();
                for (ws, label) in pins {
                    let ws = Uuid::parse_str(ws).map_err(|_| BindingParseError::MalformedPin)?;
                    let label = label
                        .as_str()
                        .filter(|l| !l.is_empty())
                        .ok_or(BindingParseError::MalformedPin)?;
                    out.insert(ws, label.to_owned());
                }
                if out.is_empty() {
                    return Err(BindingParseError::MalformedPin);
                }
                Binding::Pin(out)
            }
            _ => return Err(BindingParseError::UnknownKind),
        };
        let one_person = obj
            .get("one_person")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let reviewer_tip = obj
            .get("reviewer_tip")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(KeyBinding {
            binding,
            one_person,
            reviewer_tip,
        })
    }
}

/// The binding a key gets when its issuance names none (d7): `tip` for a
/// key used by a person and for a key whose scope lies in a user root,
/// `latest` for every other agent or service key.
#[must_use]
pub fn default_binding(used_by: UsedBy, in_user_root: bool) -> Binding {
    if in_user_root || used_by == UsedBy::Person {
        Binding::Tip
    } else {
        Binding::Latest
    }
}

/// The order of two published labels by [`crate::release::Label`]; `None`
/// when either does not parse, which a change check reads as a widening, the
/// stricter of the two.
#[must_use]
pub fn label_order(a: &str, b: &str) -> Option<Ordering> {
    let (a, b) = (Label::parse(a).ok()?, Label::parse(b).ok()?);
    Some(a.cmp(&b))
}

/// Which way a change moves a binding (d7): widening is toward newer
/// content, `latest` or a pin to `tip`, a pin to `latest` or to a newer
/// label; narrowing is the reverse. A change that widens anything is a
/// widening, whatever else it narrows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Same,
    Widen,
    Narrow,
}

/// The direction of `from` → `to`.
#[must_use]
pub fn direction(from: &Binding, to: &Binding) -> Direction {
    direction_over(from, to, &std::collections::BTreeSet::new())
}

/// The direction of `from` → `to`, with `widening_adds` naming the added
/// pin entries the application found to serve newer content than the node
/// read before: under B3's nearest-ancestor pin an entry added on a child
/// replaces the ancestor's pin there, so it is classed by what is served
/// before and after, per node, never by the entry count (ADR-0085 d7, B3).
#[must_use]
pub fn direction_over(
    from: &Binding,
    to: &Binding,
    widening_adds: &std::collections::BTreeSet<Uuid>,
) -> Direction {
    if let Binding::Pin(new) = to
        && from != to
        && !matches!(from, Binding::Tip)
        && new
            .keys()
            .any(|ws| widening_adds.contains(ws) && !from_pins(from).contains_key(ws))
    {
        return Direction::Widen;
    }
    // Rank: a pin entry < latest < tip; per workspace for two pins.
    match (from, to) {
        (a, b) if a == b => Direction::Same,
        (Binding::Tip, _) => Direction::Narrow,
        (_, Binding::Tip) => Direction::Widen,
        (Binding::Pin(_), Binding::Latest) => Direction::Widen,
        (Binding::Latest, Binding::Pin(_)) => Direction::Narrow,
        (Binding::Pin(old), Binding::Pin(new)) => {
            let mut widens = false;
            let mut narrows = false;
            for (ws, label) in old {
                match new.get(ws) {
                    // An entry removed reads `latest` there.
                    None => widens = true,
                    Some(next) => match label_order(next, label) {
                        Some(Ordering::Greater) | None => widens = true,
                        Some(Ordering::Less) => narrows = true,
                        Some(Ordering::Equal) => {}
                    },
                }
            }
            // An entry added pins what read `latest`.
            if new.keys().any(|ws| !old.contains_key(ws)) {
                narrows = true;
            }
            if widens {
                Direction::Widen
            } else if narrows {
                Direction::Narrow
            } else {
                Direction::Same
            }
        }
        (Binding::Latest, Binding::Latest) => Direction::Same,
    }
}

fn from_pins(from: &Binding) -> BTreeMap<Uuid, String> {
    match from {
        Binding::Pin(pins) => pins.clone(),
        _ => BTreeMap::new(),
    }
}

/// Who asks to change a key's binding, as the application classes the
/// caller against the target key (d7, O7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingActor {
    /// The key itself.
    Itself,
    /// An admin key.
    Admin,
    /// The person's key that issued the target key.
    Issuer,
    /// A key of the person the target key belongs to, holding reviewer on
    /// every workspace the change affects.
    OwnPerson,
    /// A person's reviewer key with reviewer on every pinned workspace the
    /// change moves, moving pins to newer published labels only (O7).
    PinReviewer,
    /// Any other key.
    Other,
}

/// Why a binding change is refused: the `details.reason` of
/// `request.validation` with `details.field: binding`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BindingRefusal {
    #[error("a key never changes its own binding")]
    OwnBinding,
    #[error("an admin only narrows a binding after issuance")]
    AdminWidens,
    #[error("only the key's issuer or its own person widens a binding")]
    NotWidener,
    #[error("only a pin to a newer published label moves under a reviewer key")]
    NotPinMove,
    #[error("the binding is unchanged")]
    Unchanged,
}

impl BindingRefusal {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            BindingRefusal::OwnBinding => "own_binding",
            BindingRefusal::AdminWidens => "admin_widens",
            BindingRefusal::NotWidener => "not_widener",
            BindingRefusal::NotPinMove => "not_pin_move",
            BindingRefusal::Unchanged => "unchanged",
        }
    }
}

/// Whether `actor` may move a binding `from` → `to` (d7, O7).
///
/// # Errors
/// [`BindingRefusal`] naming the rule the change breaks.
pub fn change_check(
    from: &Binding,
    to: &Binding,
    actor: BindingActor,
) -> Result<Direction, BindingRefusal> {
    change_check_over(from, to, actor, &std::collections::BTreeSet::new())
}

/// [`change_check`] with the added pin entries that serve newer content,
/// as [`direction_over`] reads them.
///
/// # Errors
/// [`BindingRefusal`] naming the rule the change breaks.
pub fn change_check_over(
    from: &Binding,
    to: &Binding,
    actor: BindingActor,
    widening_adds: &std::collections::BTreeSet<Uuid>,
) -> Result<Direction, BindingRefusal> {
    if actor == BindingActor::Itself {
        return Err(BindingRefusal::OwnBinding);
    }
    let dir = direction_over(from, to, widening_adds);
    match (dir, actor) {
        (Direction::Same, _) => Err(BindingRefusal::Unchanged),
        (Direction::Narrow, BindingActor::Admin) => Ok(dir),
        (Direction::Widen, BindingActor::Admin) => Err(BindingRefusal::AdminWidens),
        (_, BindingActor::Issuer | BindingActor::OwnPerson) => Ok(dir),
        (_, BindingActor::PinReviewer) => {
            if pin_moves_forward_only(from, to) {
                Ok(dir)
            } else {
                Err(BindingRefusal::NotPinMove)
            }
        }
        (Direction::Narrow, _) => Err(BindingRefusal::NotWidener),
        (Direction::Widen, _) => Err(BindingRefusal::NotWidener),
    }
}

/// A change that only moves existing pin entries to newer labels, the one
/// change O7 admits for a person's reviewer key.
#[must_use]
pub fn pin_moves_forward_only(from: &Binding, to: &Binding) -> bool {
    let (Binding::Pin(old), Binding::Pin(new)) = (from, to) else {
        return false;
    };
    old.len() == new.len()
        && old.iter().all(|(ws, label)| {
            new.get(ws).is_some_and(|next| {
                matches!(
                    label_order(next, label),
                    Some(Ordering::Greater | Ordering::Equal)
                )
            })
        })
        && old != new
}

/// The workspaces whose pin entry a change moves: what an O7 reviewer key
/// must hold reviewer on.
#[must_use]
pub fn moved_pins(from: &Binding, to: &Binding) -> Vec<Uuid> {
    match (from, to) {
        (Binding::Pin(old), Binding::Pin(new)) => old
            .iter()
            .filter(|(ws, label)| new.get(*ws) != Some(*label))
            .map(|(ws, _)| *ws)
            .chain(new.keys().filter(|ws| !old.contains_key(*ws)).copied())
            .collect(),
        _ => Vec::new(),
    }
}

/// How a workspace enters a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// The key's own scope serves it: its scope node, an ancestor it reads,
    /// or a node a grant reaches.
    Scope,
    /// Only the node's public flag reaches it (ADR-0098 d3).
    Public,
    /// The server chose it as a federated source (ADR-0072 d1).
    Federated,
}

/// The release a binding names in one workspace: the latest published,
/// not withdrawn release whose subtree holds it, or the pinned one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedRelease {
    pub release_id: Uuid,
    /// A pinned release since withdrawn keeps being served, marked (d6).
    pub withdrawn: bool,
}

/// What the application read about one workspace of a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceFacts {
    pub status: WorkspaceStatus,
    /// `universe`, which no release governs (O2).
    pub universe: bool,
    /// Whether the workspace's own promoted versions, of any kind, hold at
    /// least one claim (O2).
    pub holds_approved: bool,
    pub reach: Reach,
    /// The release the binding names there, for a release-bound key; for a
    /// federated source, its latest published one, whatever the binding.
    pub release: Option<NamedRelease>,
}

/// Which read asks: the guardrail-set read is exempt from D2's refusal
/// (decision 3 of 2026-11-29).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadKind {
    Ordinary,
    GuardrailSet,
}

/// How one workspace of a read is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// The promoted tip as today, held items where today's rules serve them.
    Tip,
    /// The release's members.
    Release(NamedRelease),
    /// The promoted tip, never another key's held item, every hit marked
    /// `binding_fallback: tip` (D2's open workspace; decision 3).
    Fallback,
    /// Left out of the read and named in `search.sources` with
    /// `none_published` (O3; decision 2).
    Skip,
    /// The whole read is refused `release.none_published` (D2).
    Refuse,
}

/// How `facts`' workspace is served to a key bound `binding` (d6, D2, O2,
/// O3; decisions 2 and 3).
#[must_use]
pub fn resolve(binding: &Binding, facts: &WorkspaceFacts, read: ReadKind) -> Resolution {
    // `universe` is read at its promoted rows by every key, as a source too
    // (O2, O3).
    if facts.universe {
        return Resolution::Tip;
    }
    match facts.reach {
        // A federated source is read at its latest release for every key,
        // `tip` keys included; one with none is skipped and named (O3).
        Reach::Federated => match facts.release {
            Some(r) => Resolution::Release(r),
            None => Resolution::Skip,
        },
        _ if !binding.release_bound() => Resolution::Tip,
        // A public node outside the key's scope, for a release-bound key:
        // its release, or skipped and named (decision 2).
        Reach::Public => match facts.release {
            Some(r) => Resolution::Release(r),
            None => Resolution::Skip,
        },
        Reach::Scope => match facts.release {
            Some(r) => Resolution::Release(r),
            None => {
                let production = matches!(
                    facts.status,
                    WorkspaceStatus::Protected | WorkspaceStatus::Frozen
                );
                if production && facts.holds_approved && read == ReadKind::Ordinary {
                    Resolution::Refuse
                } else {
                    Resolution::Fallback
                }
            }
        },
    }
}

/// The mark an agent or service key issued at `tip` outside a user root
/// carries (d7; decision 4; R1(b) of 2026-12-01).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipMark {
    /// Inside or above an in-progress root, d7's audience.
    Unmarked,
    /// While the tenant has exactly one person (decision 4).
    OnePerson,
    /// By an admin, or a person who reviews the key's workspace (R1(b)).
    ReviewerTip,
}

/// Whether issuing an agent or service key at `tip` outside a user root is
/// admitted, and its mark (d7; decision 4; R1(b) of 2026-12-01): inside or
/// above an in-progress root, unmarked; else while the tenant has exactly
/// one person, `one_person`; else when the issuer's person is an admin
/// person or reviews the key's workspace, `reviewer_tip` (R6 of 2026-12-01:
/// an admin key that counts as no person does not qualify). `None` refuses
/// it.
#[must_use]
pub fn tip_issuance(
    in_progress_audience: bool,
    tenant_persons: u64,
    issuer_reviews: bool,
) -> Option<TipMark> {
    if in_progress_audience {
        Some(TipMark::Unmarked)
    } else if tenant_persons == 1 {
        Some(TipMark::OnePerson)
    } else if issuer_reviews {
        Some(TipMark::ReviewerTip)
    } else {
        None
    }
}

impl KeyBinding {
    /// `binding` with the issuance's `mark`.
    #[must_use]
    pub fn marked(binding: Binding, mark: TipMark) -> Self {
        KeyBinding {
            binding,
            one_person: mark == TipMark::OnePerson,
            reviewer_tip: mark == TipMark::ReviewerTip,
        }
    }
}
