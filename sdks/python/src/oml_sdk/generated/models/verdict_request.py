from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.verdict_request_verdict import VerdictRequestVerdict
from ..types import UNSET, Unset

T = TypeVar("T", bound="VerdictRequest")


@_attrs_define
class VerdictRequest:
    """
    Attributes:
        verdict (VerdictRequestVerdict):
        serve_id (str | Unset): The serve review next answered. Omitted, the one item this key has claimed; refused
            naming serve_id when it holds none or several (ADR-0039 d10).
        reason (str | Unset): Required to reject.
        attests_not_source_author (bool | Unset): The reviewer attests not to be the source author of the imported
            version it approves: required true on an approval of a version an import wrote, else request.validation with
            details.field attests_not_source_author, nothing journalled; journalled with the verdict and the key's used_by
            (ADR-0084 d4; decision 9 of 2026-11-29). Since v0.9.0. Default: False.
    """

    verdict: VerdictRequestVerdict
    serve_id: str | Unset = UNSET
    reason: str | Unset = UNSET
    attests_not_source_author: bool | Unset = False
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        verdict = self.verdict.value

        serve_id = self.serve_id

        reason = self.reason

        attests_not_source_author = self.attests_not_source_author

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "verdict": verdict,
            }
        )
        if serve_id is not UNSET:
            field_dict["serve_id"] = serve_id
        if reason is not UNSET:
            field_dict["reason"] = reason
        if attests_not_source_author is not UNSET:
            field_dict["attests_not_source_author"] = attests_not_source_author

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        verdict = VerdictRequestVerdict(d.pop("verdict"))

        serve_id = d.pop("serve_id", UNSET)

        reason = d.pop("reason", UNSET)

        attests_not_source_author = d.pop("attests_not_source_author", UNSET)

        verdict_request = cls(
            verdict=verdict,
            serve_id=serve_id,
            reason=reason,
            attests_not_source_author=attests_not_source_author,
        )

        verdict_request.additional_properties = d
        return verdict_request

    @property
    def additional_keys(self) -> list[str]:
        return list(self.additional_properties.keys())

    def __getitem__(self, key: str) -> Any:
        return self.additional_properties[key]

    def __setitem__(self, key: str, value: Any) -> None:
        self.additional_properties[key] = value

    def __delitem__(self, key: str) -> None:
        del self.additional_properties[key]

    def __contains__(self, key: str) -> bool:
        return key in self.additional_properties
