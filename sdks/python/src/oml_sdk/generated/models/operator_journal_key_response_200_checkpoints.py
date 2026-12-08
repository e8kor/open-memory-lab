from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define

if TYPE_CHECKING:
    from ..models.operator_journal_key_response_200_checkpoints_ignored import (
        OperatorJournalKeyResponse200CheckpointsIgnored,
    )


T = TypeVar("T", bound="OperatorJournalKeyResponse200Checkpoints")


@_attrs_define
class OperatorJournalKeyResponse200Checkpoints:
    """
    Attributes:
        ignored (OperatorJournalKeyResponse200CheckpointsIgnored): By reason: signature_unknown, retired_key,
            beyond_head, hash_mismatch.
        behind (int):
        write_failed (int):
        invalidate_failed (int): Rows at or above a break the start found that it could not delete (the note of
            2026-12-08 on ADR-0002, J3).
        markers (int): Chain-unverified markers in operator.token_dir now, one per tenant whose chain a check found
            broken: each keeps writes closed at every start until a passing full run removes it (the note of 2026-12-08 on
            ADR-0002, J6).
        markers_unknown (int): Of those, the markers naming no tenant this server holds, which no run removes (J6).
        markers_unread (bool): The markers could not be read, so writes stay closed (J6).
        marker_unwritten (int): Markers this process could not write: a restart would forget their break (J6).
    """

    ignored: OperatorJournalKeyResponse200CheckpointsIgnored
    behind: int
    write_failed: int
    invalidate_failed: int
    markers: int
    markers_unknown: int
    markers_unread: bool
    marker_unwritten: int

    def to_dict(self) -> dict[str, Any]:
        ignored = self.ignored.to_dict()

        behind = self.behind

        write_failed = self.write_failed

        invalidate_failed = self.invalidate_failed

        markers = self.markers

        markers_unknown = self.markers_unknown

        markers_unread = self.markers_unread

        marker_unwritten = self.marker_unwritten

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "ignored": ignored,
                "behind": behind,
                "write_failed": write_failed,
                "invalidate_failed": invalidate_failed,
                "markers": markers,
                "markers_unknown": markers_unknown,
                "markers_unread": markers_unread,
                "marker_unwritten": marker_unwritten,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.operator_journal_key_response_200_checkpoints_ignored import (
            OperatorJournalKeyResponse200CheckpointsIgnored,
        )

        d = dict(src_dict)
        ignored = OperatorJournalKeyResponse200CheckpointsIgnored.from_dict(
            d.pop("ignored")
        )

        behind = d.pop("behind")

        write_failed = d.pop("write_failed")

        invalidate_failed = d.pop("invalidate_failed")

        markers = d.pop("markers")

        markers_unknown = d.pop("markers_unknown")

        markers_unread = d.pop("markers_unread")

        marker_unwritten = d.pop("marker_unwritten")

        operator_journal_key_response_200_checkpoints = cls(
            ignored=ignored,
            behind=behind,
            write_failed=write_failed,
            invalidate_failed=invalidate_failed,
            markers=markers,
            markers_unknown=markers_unknown,
            markers_unread=markers_unread,
            marker_unwritten=marker_unwritten,
        )

        return operator_journal_key_response_200_checkpoints
