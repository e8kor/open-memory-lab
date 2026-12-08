from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.journal_key_run_state import JournalKeyRunState

if TYPE_CHECKING:
    from ..models.journal_key_run_chains import JournalKeyRunChains


T = TypeVar("T", bound="JournalKeyRun")


@_attrs_define
class JournalKeyRun:
    """One journal check (ADR-0002 d7i): its state, whether it ignored every checkpoint (full) and checked a rotation, the
    chains it will verify and has, the events verified, and the checkpoints at or above a break it found that it could
    not delete (checkpoint_invalidate_failed, the note of 2026-12-08, J3), which the next start would trust. detail
    names why a failed run failed: previous_key_mismatch, cross_sig_invalid, same_key, previous_chain_unverified,
    chain_unverified or journal_unread. Since v0.9.2.

        Attributes:
            run_id (UUID):
            state (JournalKeyRunState):
            full (bool):
            rotation (bool):
            chains (JournalKeyRunChains):
            events_verified (int):
            checkpoint_invalidate_failed (int):
            detail (None | str):
    """

    run_id: UUID
    state: JournalKeyRunState
    full: bool
    rotation: bool
    chains: JournalKeyRunChains
    events_verified: int
    checkpoint_invalidate_failed: int
    detail: None | str

    def to_dict(self) -> dict[str, Any]:
        run_id = str(self.run_id)

        state = self.state.value

        full = self.full

        rotation = self.rotation

        chains = self.chains.to_dict()

        events_verified = self.events_verified

        checkpoint_invalidate_failed = self.checkpoint_invalidate_failed

        detail: None | str
        detail = self.detail

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "run_id": run_id,
                "state": state,
                "full": full,
                "rotation": rotation,
                "chains": chains,
                "events_verified": events_verified,
                "checkpoint_invalidate_failed": checkpoint_invalidate_failed,
                "detail": detail,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.journal_key_run_chains import JournalKeyRunChains

        d = dict(src_dict)
        run_id = UUID(d.pop("run_id"))

        state = JournalKeyRunState(d.pop("state"))

        full = d.pop("full")

        rotation = d.pop("rotation")

        chains = JournalKeyRunChains.from_dict(d.pop("chains"))

        events_verified = d.pop("events_verified")

        checkpoint_invalidate_failed = d.pop("checkpoint_invalidate_failed")

        def _parse_detail(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        detail = _parse_detail(d.pop("detail"))

        journal_key_run = cls(
            run_id=run_id,
            state=state,
            full=full,
            rotation=rotation,
            chains=chains,
            events_verified=events_verified,
            checkpoint_invalidate_failed=checkpoint_invalidate_failed,
            detail=detail,
        )

        return journal_key_run
