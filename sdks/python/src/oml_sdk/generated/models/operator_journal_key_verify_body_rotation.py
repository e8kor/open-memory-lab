from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

T = TypeVar("T", bound="OperatorJournalKeyVerifyBodyRotation")


@_attrs_define
class OperatorJournalKeyVerifyBodyRotation:
    """The two settings the restart will read, and the new key they name, as oml admin journal-key rotate prints them.

    Attributes:
        new_public_key (str):
        previous_public_key (str):
        previous_key_cross_sig (str):
    """

    new_public_key: str
    previous_public_key: str
    previous_key_cross_sig: str

    def to_dict(self) -> dict[str, Any]:
        new_public_key = self.new_public_key

        previous_public_key = self.previous_public_key

        previous_key_cross_sig = self.previous_key_cross_sig

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "new_public_key": new_public_key,
                "previous_public_key": previous_public_key,
                "previous_key_cross_sig": previous_key_cross_sig,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        new_public_key = d.pop("new_public_key")

        previous_public_key = d.pop("previous_public_key")

        previous_key_cross_sig = d.pop("previous_key_cross_sig")

        operator_journal_key_verify_body_rotation = cls(
            new_public_key=new_public_key,
            previous_public_key=previous_public_key,
            previous_key_cross_sig=previous_key_cross_sig,
        )

        return operator_journal_key_verify_body_rotation
