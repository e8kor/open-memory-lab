from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..types import UNSET, Unset

T = TypeVar("T", bound="OverrideReleaseGateBody")


@_attrs_define
class OverrideReleaseGateBody:
    """
    Attributes:
        reason (str):
        case (str | Unset): The one test case a tests override waives.
        finding (str | Unset): The one finding an impact override waives.
    """

    reason: str
    case: str | Unset = UNSET
    finding: str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        reason = self.reason

        case = self.case

        finding = self.finding

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "reason": reason,
            }
        )
        if case is not UNSET:
            field_dict["case"] = case
        if finding is not UNSET:
            field_dict["finding"] = finding

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        reason = d.pop("reason")

        case = d.pop("case", UNSET)

        finding = d.pop("finding", UNSET)

        override_release_gate_body = cls(
            reason=reason,
            case=case,
            finding=finding,
        )

        return override_release_gate_body
