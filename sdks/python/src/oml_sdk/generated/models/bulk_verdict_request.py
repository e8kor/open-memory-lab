from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

from ..models.bulk_verdict_request_verdict import BulkVerdictRequestVerdict
from ..types import UNSET, Unset

T = TypeVar("T", bound="BulkVerdictRequest")


@_attrs_define
class BulkVerdictRequest:
    """
    Attributes:
        verdict (BulkVerdictRequestVerdict):
        artifact_ids (list[UUID]): The ids the reviewer was listed, never a filter (ADR-0055 d3).
        reason (str | Unset): Required to reject; journalled on each item.
        attests_not_source_author (bool | Unset): As on POST /v2/review/verdicts, for each approved item an import
            wrote; an item approved without it is skipped request.validation (ADR-0084 d4). Since v0.9.0. Default: False.
    """

    verdict: BulkVerdictRequestVerdict
    artifact_ids: list[UUID]
    reason: str | Unset = UNSET
    attests_not_source_author: bool | Unset = False

    def to_dict(self) -> dict[str, Any]:
        verdict = self.verdict.value

        artifact_ids = []
        for artifact_ids_item_data in self.artifact_ids:
            artifact_ids_item = str(artifact_ids_item_data)
            artifact_ids.append(artifact_ids_item)

        reason = self.reason

        attests_not_source_author = self.attests_not_source_author

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "verdict": verdict,
                "artifact_ids": artifact_ids,
            }
        )
        if reason is not UNSET:
            field_dict["reason"] = reason
        if attests_not_source_author is not UNSET:
            field_dict["attests_not_source_author"] = attests_not_source_author

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        verdict = BulkVerdictRequestVerdict(d.pop("verdict"))

        artifact_ids = []
        _artifact_ids = d.pop("artifact_ids")
        for artifact_ids_item_data in _artifact_ids:
            artifact_ids_item = UUID(artifact_ids_item_data)

            artifact_ids.append(artifact_ids_item)

        reason = d.pop("reason", UNSET)

        attests_not_source_author = d.pop("attests_not_source_author", UNSET)

        bulk_verdict_request = cls(
            verdict=verdict,
            artifact_ids=artifact_ids,
            reason=reason,
            attests_not_source_author=attests_not_source_author,
        )

        return bulk_verdict_request
