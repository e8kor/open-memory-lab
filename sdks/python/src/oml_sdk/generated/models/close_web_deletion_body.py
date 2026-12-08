from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..models.close_web_deletion_body_outcome import CloseWebDeletionBodyOutcome
from ..types import UNSET, Unset

T = TypeVar("T", bound="CloseWebDeletionBody")


@_attrs_define
class CloseWebDeletionBody:
    """
    Attributes:
        outcome (CloseWebDeletionBodyOutcome):
        reason (str | Unset): The admin's reason, required when the person has a key the re-link covers. Since v0.9.2.
        successor (str | Unset): As POST /v2/web/users/{user}/disable's successor. Since v0.9.2.
    """

    outcome: CloseWebDeletionBodyOutcome
    reason: str | Unset = UNSET
    successor: str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        outcome = self.outcome.value

        reason = self.reason

        successor = self.successor

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "outcome": outcome,
            }
        )
        if reason is not UNSET:
            field_dict["reason"] = reason
        if successor is not UNSET:
            field_dict["successor"] = successor

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        outcome = CloseWebDeletionBodyOutcome(d.pop("outcome"))

        reason = d.pop("reason", UNSET)

        successor = d.pop("successor", UNSET)

        close_web_deletion_body = cls(
            outcome=outcome,
            reason=reason,
            successor=successor,
        )

        return close_web_deletion_body
