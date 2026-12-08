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
    """

    ignored: OperatorJournalKeyResponse200CheckpointsIgnored
    behind: int
    write_failed: int
    invalidate_failed: int

    def to_dict(self) -> dict[str, Any]:
        ignored = self.ignored.to_dict()

        behind = self.behind

        write_failed = self.write_failed

        invalidate_failed = self.invalidate_failed

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "ignored": ignored,
                "behind": behind,
                "write_failed": write_failed,
                "invalidate_failed": invalidate_failed,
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

        operator_journal_key_response_200_checkpoints = cls(
            ignored=ignored,
            behind=behind,
            write_failed=write_failed,
            invalidate_failed=invalidate_failed,
        )

        return operator_journal_key_response_200_checkpoints
