from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..models.recall_sources_skipped_item_reason import RecallSourcesSkippedItemReason

T = TypeVar("T", bound="RecallSourcesSkippedItem")


@_attrs_define
class RecallSourcesSkippedItem:
    """
    Attributes:
        workspace_id (str):
        workspace_path (str):
        reason (RecallSourcesSkippedItemReason):
    """

    workspace_id: str
    workspace_path: str
    reason: RecallSourcesSkippedItemReason

    def to_dict(self) -> dict[str, Any]:
        workspace_id = self.workspace_id

        workspace_path = self.workspace_path

        reason = self.reason.value

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "workspace_id": workspace_id,
                "workspace_path": workspace_path,
                "reason": reason,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        workspace_id = d.pop("workspace_id")

        workspace_path = d.pop("workspace_path")

        reason = RecallSourcesSkippedItemReason(d.pop("reason"))

        recall_sources_skipped_item = cls(
            workspace_id=workspace_id,
            workspace_path=workspace_path,
            reason=reason,
        )

        return recall_sources_skipped_item
