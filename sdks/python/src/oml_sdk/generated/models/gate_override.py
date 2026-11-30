from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

T = TypeVar("T", bound="GateOverride")


@_attrs_define
class GateOverride:
    """
    Attributes:
        item (str): The case's claim key or the finding's id.
        reason (str):
        key_id (UUID):
        at (str):
    """

    item: str
    reason: str
    key_id: UUID
    at: str

    def to_dict(self) -> dict[str, Any]:
        item = self.item

        reason = self.reason

        key_id = str(self.key_id)

        at = self.at

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "item": item,
                "reason": reason,
                "key_id": key_id,
                "at": at,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        item = d.pop("item")

        reason = d.pop("reason")

        key_id = UUID(d.pop("key_id"))

        at = d.pop("at")

        gate_override = cls(
            item=item,
            reason=reason,
            key_id=key_id,
            at=at,
        )

        return gate_override
