from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..models.brief_skipped_item_reason import BriefSkippedItemReason

T = TypeVar("T", bound="BriefSkippedItem")


@_attrs_define
class BriefSkippedItem:
    """
    Attributes:
        workspace_id (str):
        workspace_path (str):
        reason (BriefSkippedItemReason):
    """

    workspace_id: str
    workspace_path: str
    reason: BriefSkippedItemReason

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

        reason = BriefSkippedItemReason(d.pop("reason"))

        brief_skipped_item = cls(
            workspace_id=workspace_id,
            workspace_path=workspace_path,
            reason=reason,
        )

        return brief_skipped_item
