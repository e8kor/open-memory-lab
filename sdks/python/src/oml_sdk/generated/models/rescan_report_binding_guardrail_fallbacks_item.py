from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

T = TypeVar("T", bound="RescanReportBindingGuardrailFallbacksItem")


@_attrs_define
class RescanReportBindingGuardrailFallbacksItem:
    """
    Attributes:
        key_id (UUID):
        workspace_id (UUID):
    """

    key_id: UUID
    workspace_id: UUID

    def to_dict(self) -> dict[str, Any]:
        key_id = str(self.key_id)

        workspace_id = str(self.workspace_id)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "key_id": key_id,
                "workspace_id": workspace_id,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        key_id = UUID(d.pop("key_id"))

        workspace_id = UUID(d.pop("workspace_id"))

        rescan_report_binding_guardrail_fallbacks_item = cls(
            key_id=key_id,
            workspace_id=workspace_id,
        )

        return rescan_report_binding_guardrail_fallbacks_item
