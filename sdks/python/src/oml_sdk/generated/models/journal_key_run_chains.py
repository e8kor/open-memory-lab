from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

T = TypeVar("T", bound="JournalKeyRunChains")


@_attrs_define
class JournalKeyRunChains:
    """
    Attributes:
        total (int):
        verified (int):
    """

    total: int
    verified: int

    def to_dict(self) -> dict[str, Any]:
        total = self.total

        verified = self.verified

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "total": total,
                "verified": verified,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        total = d.pop("total")

        verified = d.pop("verified")

        journal_key_run_chains = cls(
            total=total,
            verified=verified,
        )

        return journal_key_run_chains
