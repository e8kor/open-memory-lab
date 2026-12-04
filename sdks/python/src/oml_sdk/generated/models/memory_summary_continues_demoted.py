from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

T = TypeVar("T", bound="MemorySummaryContinuesDemoted")


@_attrs_define
class MemorySummaryContinuesDemoted:
    """On a held version that replaces nothing yet continues a claim whose earlier versions an admin fix demoted, on the
    review serve, the held listing and the named read alone: those versions and the fixes that demoted them, so the
    reviewer judges it as the claim's return to service (ADR-0089 O8; #503). Absent elsewhere. Since v0.9.1.

        Attributes:
            versions (list[int]): The claim's demoted versions below this one, ascending.
            fix_ids (list[UUID]): Every admin fix on the claim in its workspace, whichever version it names, and an import
                rollback by its own id when one of its members is a version of the claim, oldest first.
    """

    versions: list[int]
    fix_ids: list[UUID]
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        versions = self.versions

        fix_ids = []
        for fix_ids_item_data in self.fix_ids:
            fix_ids_item = str(fix_ids_item_data)
            fix_ids.append(fix_ids_item)

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "versions": versions,
                "fix_ids": fix_ids,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        versions = cast(list[int], d.pop("versions"))

        fix_ids = []
        _fix_ids = d.pop("fix_ids")
        for fix_ids_item_data in _fix_ids:
            fix_ids_item = UUID(fix_ids_item_data)

            fix_ids.append(fix_ids_item)

        memory_summary_continues_demoted = cls(
            versions=versions,
            fix_ids=fix_ids,
        )

        memory_summary_continues_demoted.additional_properties = d
        return memory_summary_continues_demoted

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
