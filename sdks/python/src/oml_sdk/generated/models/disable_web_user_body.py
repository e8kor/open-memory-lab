from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..types import UNSET, Unset

T = TypeVar("T", bound="DisableWebUserBody")


@_attrs_define
class DisableWebUserBody:
    """
    Attributes:
        reason (str | Unset): The admin's reason, scanned and journalled with the act; required when the person is an
            admin person (ADR-0097 d8, d26) or has a key the re-link covers, which is consent or widening.
        successor (str | Unset): The person the disabled person's linked keys, and the agent and service keys they
            issued, pass to; the acting admin person when absent. Refused request.validation, details.field successor,
            details.reason successor_unknown, successor_disabled or successor_is_target, journalling neither act (ADR-0097,
            amendment of 2026-12-05, S3, S10). Since v0.9.2.
    """

    reason: str | Unset = UNSET
    successor: str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        reason = self.reason

        successor = self.successor

        field_dict: dict[str, Any] = {}

        field_dict.update({})
        if reason is not UNSET:
            field_dict["reason"] = reason
        if successor is not UNSET:
            field_dict["successor"] = successor

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        reason = d.pop("reason", UNSET)

        successor = d.pop("successor", UNSET)

        disable_web_user_body = cls(
            reason=reason,
            successor=successor,
        )

        return disable_web_user_body
