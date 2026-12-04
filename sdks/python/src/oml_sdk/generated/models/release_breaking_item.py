from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

from ..models.release_breaking_item_change import ReleaseBreakingItemChange

T = TypeVar("T", bound="ReleaseBreakingItem")


@_attrs_define
class ReleaseBreakingItem:
    """
    Attributes:
        workspace_id (UUID):
        claim_key (str):
        kind (str):
        change (ReleaseBreakingItemChange):
    """

    workspace_id: UUID
    claim_key: str
    kind: str
    change: ReleaseBreakingItemChange

    def to_dict(self) -> dict[str, Any]:
        workspace_id = str(self.workspace_id)

        claim_key = self.claim_key

        kind = self.kind

        change = self.change.value

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "workspace_id": workspace_id,
                "claim_key": claim_key,
                "kind": kind,
                "change": change,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        workspace_id = UUID(d.pop("workspace_id"))

        claim_key = d.pop("claim_key")

        kind = d.pop("kind")

        change = ReleaseBreakingItemChange(d.pop("change"))

        release_breaking_item = cls(
            workspace_id=workspace_id,
            claim_key=claim_key,
            kind=kind,
            change=change,
        )

        return release_breaking_item
