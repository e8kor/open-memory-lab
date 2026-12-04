from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

T = TypeVar("T", bound="RescanReportBindingWithdrawnPinsItem")


@_attrs_define
class RescanReportBindingWithdrawnPinsItem:
    """
    Attributes:
        key_id (UUID):
        workspace_id (UUID):
        label (str):
    """

    key_id: UUID
    workspace_id: UUID
    label: str

    def to_dict(self) -> dict[str, Any]:
        key_id = str(self.key_id)

        workspace_id = str(self.workspace_id)

        label = self.label

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "key_id": key_id,
                "workspace_id": workspace_id,
                "label": label,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        key_id = UUID(d.pop("key_id"))

        workspace_id = UUID(d.pop("workspace_id"))

        label = d.pop("label")

        rescan_report_binding_withdrawn_pins_item = cls(
            key_id=key_id,
            workspace_id=workspace_id,
            label=label,
        )

        return rescan_report_binding_withdrawn_pins_item
