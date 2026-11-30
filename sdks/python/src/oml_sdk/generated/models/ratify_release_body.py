from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

T = TypeVar("T", bound="RatifyReleaseBody")


@_attrs_define
class RatifyReleaseBody:
    """
    Attributes:
        label (str): MAJOR.MINOR.PATCH, above the latest published label of the workspace.
    """

    label: str

    def to_dict(self) -> dict[str, Any]:
        label = self.label

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "label": label,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        label = d.pop("label")

        ratify_release_body = cls(
            label=label,
        )

        return ratify_release_body
