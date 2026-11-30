from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..types import UNSET, Unset

T = TypeVar("T", bound="ReviewListReleasesResponse200UnreleasedItem")


@_attrs_define
class ReviewListReleasesResponse200UnreleasedItem:
    """
    Attributes:
        workspace_id (UUID):
        approved_not_released (int):
        published (bool): Whether the workspace has a published release; false for a protected or frozen one with none.
        workspace_path (None | str | Unset): The workspace's path as the key reads it.
    """

    workspace_id: UUID
    approved_not_released: int
    published: bool
    workspace_path: None | str | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        workspace_id = str(self.workspace_id)

        approved_not_released = self.approved_not_released

        published = self.published

        workspace_path: None | str | Unset
        if isinstance(self.workspace_path, Unset):
            workspace_path = UNSET
        else:
            workspace_path = self.workspace_path

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "workspace_id": workspace_id,
                "approved_not_released": approved_not_released,
                "published": published,
            }
        )
        if workspace_path is not UNSET:
            field_dict["workspace_path"] = workspace_path

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        workspace_id = UUID(d.pop("workspace_id"))

        approved_not_released = d.pop("approved_not_released")

        published = d.pop("published")

        def _parse_workspace_path(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        workspace_path = _parse_workspace_path(d.pop("workspace_path", UNSET))

        review_list_releases_response_200_unreleased_item = cls(
            workspace_id=workspace_id,
            approved_not_released=approved_not_released,
            published=published,
            workspace_path=workspace_path,
        )

        review_list_releases_response_200_unreleased_item.additional_properties = d
        return review_list_releases_response_200_unreleased_item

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
