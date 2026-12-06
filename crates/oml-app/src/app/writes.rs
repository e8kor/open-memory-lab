//! The one writes-open state (ADR-0002 d7f) and why it is closed (d7k):
//! every seal reads it, and while it is closed every answer the lead serves
//! names its cause and detail, and every refused write carries both.

use std::sync::RwLock;

/// Why writes are closed (ADR-0002 d7k's `details.cause`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritesClosedCause {
    /// The stored journal does not verify against its last signed head, at
    /// the start's fork check (d7) or at a run that found a failing event
    /// (d7j, detail `chain_unverified`).
    ForkCheckFailed,
    /// The journal key changed with no rotation the start could journal
    /// (d7d, d7g).
    JournalKeyChanged,
}

impl WritesClosedCause {
    /// The cause as the header and `details.cause` name it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ForkCheckFailed => "fork_check_failed",
            Self::JournalKeyChanged => "journal_key_changed",
        }
    }
}

/// Why the lead's writes are closed: the cause and the detail of d7d, d7g
/// or d7j, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WritesClosed {
    pub cause: WritesClosedCause,
    pub detail: Option<&'static str>,
}

impl WritesClosed {
    /// A start whose fork check failed with no detail (d7).
    pub const FORK_CHECK_FAILED: Self = Self {
        cause: WritesClosedCause::ForkCheckFailed,
        detail: None,
    };
}

/// The state itself: open, or closed with its reason. Shared by the app,
/// which refuses every seal while it is closed, and the transport, which
/// reads it for readiness, its write refusals and the header, so none of
/// them can disagree (d7f, d7k).
#[derive(Debug, Default)]
pub struct WritesGate(RwLock<Option<WritesClosed>>);

impl WritesGate {
    /// Why writes are closed; `None` while they are open.
    #[must_use]
    pub fn closed(&self) -> Option<WritesClosed> {
        *self
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether the lead may seal an event.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.closed().is_none()
    }

    /// Closes writes for `why`, replacing any earlier reason.
    pub fn close(&self, why: WritesClosed) {
        *self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(why);
    }

    /// Closes writes as a failed fork check unless they are closed already,
    /// which keeps the reason already named.
    pub fn close_unnamed(&self) {
        let mut state = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.is_none() {
            *state = Some(WritesClosed::FORK_CHECK_FAILED);
        }
    }

    /// Opens writes.
    pub fn open(&self) {
        *self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}
