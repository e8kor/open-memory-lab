from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..types import UNSET, Unset

T = TypeVar("T", bound="EnableWebUserBody")


@_attrs_define
class EnableWebUserBody:
    """
    Attributes:
        reason (str | Unset):
        relink_back (bool | Unset): Pass back the keys an earlier re-link passed from this person, each holder's by a
            relink_keys act the person accepts. Default: False.
    """

    reason: str | Unset = UNSET
    relink_back: bool | Unset = False

    def to_dict(self) -> dict[str, Any]:
        reason = self.reason

        relink_back = self.relink_back

        field_dict: dict[str, Any] = {}

        field_dict.update({})
        if reason is not UNSET:
            field_dict["reason"] = reason
        if relink_back is not UNSET:
            field_dict["relink_back"] = relink_back

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        reason = d.pop("reason", UNSET)

        relink_back = d.pop("relink_back", UNSET)

        enable_web_user_body = cls(
            reason=reason,
            relink_back=relink_back,
        )

        return enable_web_user_body
