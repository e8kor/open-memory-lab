from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.operator_journal_key_verify_body_rotation import (
        OperatorJournalKeyVerifyBodyRotation,
    )


T = TypeVar("T", bound="OperatorJournalKeyVerifyBody")


@_attrs_define
class OperatorJournalKeyVerifyBody:
    """
    Attributes:
        full (bool | Unset): Ignore every checkpoint and verify each chain from seq 1. Default: False.
        rotation (OperatorJournalKeyVerifyBodyRotation | Unset): The two settings the restart will read, and the new key
            they name, as oml admin journal-key rotate prints them.
    """

    full: bool | Unset = False
    rotation: OperatorJournalKeyVerifyBodyRotation | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        full = self.full

        rotation: dict[str, Any] | Unset = UNSET
        if not isinstance(self.rotation, Unset):
            rotation = self.rotation.to_dict()

        field_dict: dict[str, Any] = {}

        field_dict.update({})
        if full is not UNSET:
            field_dict["full"] = full
        if rotation is not UNSET:
            field_dict["rotation"] = rotation

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.operator_journal_key_verify_body_rotation import (
            OperatorJournalKeyVerifyBodyRotation,
        )

        d = dict(src_dict)
        full = d.pop("full", UNSET)

        _rotation = d.pop("rotation", UNSET)
        rotation: OperatorJournalKeyVerifyBodyRotation | Unset
        if isinstance(_rotation, Unset):
            rotation = UNSET
        else:
            rotation = OperatorJournalKeyVerifyBodyRotation.from_dict(_rotation)

        operator_journal_key_verify_body = cls(
            full=full,
            rotation=rotation,
        )

        return operator_journal_key_verify_body
