from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field

if TYPE_CHECKING:
    from ..models.release import Release
    from ..models.review_list_releases_response_200_unreleased_item import (
        ReviewListReleasesResponse200UnreleasedItem,
    )


T = TypeVar("T", bound="ReviewListReleasesResponse200")


@_attrs_define
class ReviewListReleasesResponse200:
    """
    Attributes:
        items (list[Release]):
        unreleased (list[ReviewListReleasesResponse200UnreleasedItem]):
        truncated (bool):
    """

    items: list[Release]
    unreleased: list[ReviewListReleasesResponse200UnreleasedItem]
    truncated: bool
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        items = []
        for items_item_data in self.items:
            items_item = items_item_data.to_dict()
            items.append(items_item)

        unreleased = []
        for unreleased_item_data in self.unreleased:
            unreleased_item = unreleased_item_data.to_dict()
            unreleased.append(unreleased_item)

        truncated = self.truncated

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "items": items,
                "unreleased": unreleased,
                "truncated": truncated,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.release import Release
        from ..models.review_list_releases_response_200_unreleased_item import (
            ReviewListReleasesResponse200UnreleasedItem,
        )

        d = dict(src_dict)
        items = []
        _items = d.pop("items")
        for items_item_data in _items:
            items_item = Release.from_dict(items_item_data)

            items.append(items_item)

        unreleased = []
        _unreleased = d.pop("unreleased")
        for unreleased_item_data in _unreleased:
            unreleased_item = ReviewListReleasesResponse200UnreleasedItem.from_dict(
                unreleased_item_data
            )

            unreleased.append(unreleased_item)

        truncated = d.pop("truncated")

        review_list_releases_response_200 = cls(
            items=items,
            unreleased=unreleased,
            truncated=truncated,
        )

        review_list_releases_response_200.additional_properties = d
        return review_list_releases_response_200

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
