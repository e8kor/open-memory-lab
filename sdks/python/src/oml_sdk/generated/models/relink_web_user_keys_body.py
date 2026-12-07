from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..types import UNSET, Unset

T = TypeVar("T", bound="RelinkWebUserKeysBody")


@_attrs_define
class RelinkWebUserKeysBody:
    """
    Attributes:
        successor (str | Unset):
        reason (str | Unset):
    """

    successor: str | Unset = UNSET
    reason: str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        successor = self.successor

        reason = self.reason

        field_dict: dict[str, Any] = {}

        field_dict.update({})
        if successor is not UNSET:
            field_dict["successor"] = successor
        if reason is not UNSET:
            field_dict["reason"] = reason

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        successor = d.pop("successor", UNSET)

        reason = d.pop("reason", UNSET)

        relink_web_user_keys_body = cls(
            successor=successor,
            reason=reason,
        )

        return relink_web_user_keys_body
