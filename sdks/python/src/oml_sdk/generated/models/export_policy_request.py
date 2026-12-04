from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..models.export_policy_request_policy import ExportPolicyRequestPolicy
from ..types import UNSET, Unset

T = TypeVar("T", bound="ExportPolicyRequest")


@_attrs_define
class ExportPolicyRequest:
    """
    Attributes:
        policy (ExportPolicyRequestPolicy):
        reason (str | Unset): The admin act's reason, scanned as a verdict's; a loosening that waits requires one
            (ADR-0097 d26).
    """

    policy: ExportPolicyRequestPolicy
    reason: str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        policy = self.policy.value

        reason = self.reason

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "policy": policy,
            }
        )
        if reason is not UNSET:
            field_dict["reason"] = reason

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        policy = ExportPolicyRequestPolicy(d.pop("policy"))

        reason = d.pop("reason", UNSET)

        export_policy_request = cls(
            policy=policy,
            reason=reason,
        )

        return export_policy_request
