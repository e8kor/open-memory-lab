from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.impact_report_findings_item_kind import ImpactReportFindingsItemKind

T = TypeVar("T", bound="ImpactReportFindingsItem")


@_attrs_define
class ImpactReportFindingsItem:
    """
    Attributes:
        id (str):
        kind (ImpactReportFindingsItemKind):
        workspace_id (UUID):
        blocking (bool):
        detail (Any):
    """

    id: str
    kind: ImpactReportFindingsItemKind
    workspace_id: UUID
    blocking: bool
    detail: Any
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        id = self.id

        kind = self.kind.value

        workspace_id = str(self.workspace_id)

        blocking = self.blocking

        detail = self.detail

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "id": id,
                "kind": kind,
                "workspace_id": workspace_id,
                "blocking": blocking,
                "detail": detail,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        id = d.pop("id")

        kind = ImpactReportFindingsItemKind(d.pop("kind"))

        workspace_id = UUID(d.pop("workspace_id"))

        blocking = d.pop("blocking")

        detail = d.pop("detail")

        impact_report_findings_item = cls(
            id=id,
            kind=kind,
            workspace_id=workspace_id,
            blocking=blocking,
            detail=detail,
        )

        impact_report_findings_item.additional_properties = d
        return impact_report_findings_item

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
