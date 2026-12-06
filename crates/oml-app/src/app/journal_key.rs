//! The journal key's rotation at the lead's start (ADR-0002, the amendment
//! of 2026-12-03, d7b to d7d; #466): a chain whose head the old key signed
//! gets `system.signing_key_rotated`, signed by the new key and
//! cross-signed by the old one, before anything else is written on it.

use ed25519_dalek::{Signature, Verifier as _, VerifyingKey};
use oml_domain::{ChainHead, KeySet, event_types};
use uuid::Uuid;

use super::{App, commit_request};
use crate::ports::{Clock, IdGen, JournalStore, MetadataFold, Scanner, Signer};
use crate::types::AppError;

/// The previous journal key, as `journal.previous_public_key` and
/// `journal.previous_key_cross_sig` name it (d7c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviousJournalKey {
    pub public_key: VerifyingKey,
    /// The old key's signature over the rotation message naming the
    /// lead's key; `None` when the setting is unset.
    pub cross_sig: Option<Signature>,
}

/// What the start found on one chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalKeyOutcome {
    /// No chain yet, or its head is the lead's key's.
    Current,
    /// The head was the previous key's: the rotation is journalled.
    Rotated,
}

/// Why the start journals no rotation on a chain whose head the lead's key
/// did not sign (d7d): the fork check then fails `journal_key_changed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JournalKeyRefusal {
    /// No `journal.previous_public_key` is set.
    #[error("no_previous_key")]
    NoPreviousKey,
    /// The head verifies under neither the lead's key nor the previous key.
    #[error("previous_key_mismatch")]
    PreviousKeyMismatch,
    /// `journal.previous_key_cross_sig` is unset or does not verify under
    /// the previous key over the rotation message naming the lead's key.
    #[error("cross_sig_invalid")]
    CrossSigInvalid,
    /// The head verifies under the previous key, but the stored chain does
    /// not verify against its stored head under the previous key and the
    /// rotations already in it: the new key never endorses a forked or
    /// tampered head (d7, d7g).
    #[error("previous_chain_unverified")]
    PreviousChainUnverified,
}

impl JournalKeyRefusal {
    /// The detail `/readyz` and the start log name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            JournalKeyRefusal::NoPreviousKey => "no_previous_key",
            JournalKeyRefusal::PreviousKeyMismatch => "previous_key_mismatch",
            JournalKeyRefusal::CrossSigInvalid => "cross_sig_invalid",
            JournalKeyRefusal::PreviousChainUnverified => "previous_chain_unverified",
        }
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
    /// At the lead's start, `tenant_id`'s chain under this signer's key
    /// (d7b to d7d): read the head first; a head this key signed, or no
    /// chain, is [`JournalKeyOutcome::Current`]; a head `previous` signed,
    /// with its cross-signature verifying and the whole stored chain
    /// verifying against its stored head under `previous` (d7g), gets the
    /// rotation event, sealed on it and committed alone; anything else
    /// journals nothing and is the refusal that names why.
    ///
    /// # Errors
    /// The store's; a refusal is the inner `Err`.
    pub async fn journal_key_at_start(
        &self,
        tenant_id: Uuid,
        previous: Option<&PreviousJournalKey>,
    ) -> Result<Result<JournalKeyOutcome, JournalKeyRefusal>, AppError> {
        self.journal_key_at_start_verified(tenant_id, previous, None)
            .await
    }

    /// [`Self::journal_key_at_start`], where `verified` is the head a
    /// checkpointed check already verified the whole chain to under the
    /// previous key and the rotations in it (ADR-0002 d7j): when it is the
    /// head read here, the chain is not read again; otherwise the whole
    /// chain is verified as d7g has it.
    ///
    /// # Errors
    /// As [`Self::journal_key_at_start`].
    pub async fn journal_key_at_start_verified(
        &self,
        tenant_id: Uuid,
        previous: Option<&PreviousJournalKey>,
        verified: Option<ChainHead>,
    ) -> Result<Result<JournalKeyOutcome, JournalKeyRefusal>, AppError> {
        let Some(head) = self.head_event(tenant_id).await? else {
            return Ok(Ok(JournalKeyOutcome::Current));
        };
        let current = self.signer.verifying_key();
        if current.verify(&head.signed_bytes, &head.sig).is_ok() {
            return Ok(Ok(JournalKeyOutcome::Current));
        }
        let Some(previous) = previous else {
            return Ok(Err(JournalKeyRefusal::NoPreviousKey));
        };
        if previous
            .public_key
            .verify(&head.signed_bytes, &head.sig)
            .is_err()
        {
            return Ok(Err(JournalKeyRefusal::PreviousKeyMismatch));
        }
        let Some(cross_sig) = previous.cross_sig.filter(|sig| {
            oml_domain::keys::verify_rotation_cross_sig(&previous.public_key, &current, sig).is_ok()
        }) else {
            return Ok(Err(JournalKeyRefusal::CrossSigInvalid));
        };
        // The new key signs on nothing it has not verified: the whole chain,
        // under the previous key and the rotations already in it, ending at
        // the head read above (d7, d7g), from its checkpoint where one was
        // trusted (d7j).
        let stated = ChainHead {
            tenant_id,
            seq: head.envelope.seq,
            hash: head.hash,
        };
        if verified != Some(stated) {
            let events = self.whole_chain(tenant_id).await?;
            if oml_domain::verify_chain(
                &events,
                &KeySet::new(vec![previous.public_key]),
                Some(&stated),
            )
            .is_err()
            {
                return Ok(Err(JournalKeyRefusal::PreviousChainUnverified));
            }
        }
        let event = self.seal(
            Some(&head),
            tenant_id,
            event_types::SYSTEM_SIGNING_KEY_ROTATED,
            "oml-server",
            None,
            oml_domain::rotation_payload(&previous.public_key, &current, &cross_sig),
        )?;
        self.commit_requests(vec![commit_request(
            event,
            MetadataFold::SigningKeyRotated,
            None,
        )])
        .await?;
        Ok(Ok(JournalKeyOutcome::Rotated))
    }
}
