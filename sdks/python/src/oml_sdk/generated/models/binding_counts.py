from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

T = TypeVar("T", bound="BindingCounts")


@_attrs_define
class BindingCounts:
    """
    Attributes:
        tip (int):
        latest (int):
        pin (int):
    """

    tip: int
    latest: int
    pin: int

    def to_dict(self) -> dict[str, Any]:
        tip = self.tip

        latest = self.latest

        pin = self.pin

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "tip": tip,
                "latest": latest,
                "pin": pin,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        tip = d.pop("tip")

        latest = d.pop("latest")

        pin = d.pop("pin")

        binding_counts = cls(
            tip=tip,
            latest=latest,
            pin=pin,
        )

        return binding_counts
