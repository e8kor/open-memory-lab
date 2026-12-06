from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

T = TypeVar("T", bound="OperatorJournalKeyResponse200Chains")


@_attrs_define
class OperatorJournalKeyResponse200Chains:
    """
    Attributes:
        current (int):
        rotated_at_start (int):
        refused (int):
    """

    current: int
    rotated_at_start: int
    refused: int

    def to_dict(self) -> dict[str, Any]:
        current = self.current

        rotated_at_start = self.rotated_at_start

        refused = self.refused

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "current": current,
                "rotated_at_start": rotated_at_start,
                "refused": refused,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        current = d.pop("current")

        rotated_at_start = d.pop("rotated_at_start")

        refused = d.pop("refused")

        operator_journal_key_response_200_chains = cls(
            current=current,
            rotated_at_start=rotated_at_start,
            refused=refused,
        )

        return operator_journal_key_response_200_chains
