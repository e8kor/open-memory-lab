from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..types import UNSET, Unset

T = TypeVar("T", bound="RunTestsBody")


@_attrs_define
class RunTestsBody:
    """
    Attributes:
        against (str | Unset): tip, release:<label> or candidate:<id>; tip when absent.
    """

    against: str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        against = self.against

        field_dict: dict[str, Any] = {}

        field_dict.update({})
        if against is not UNSET:
            field_dict["against"] = against

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        against = d.pop("against", UNSET)

        run_tests_body = cls(
            against=against,
        )

        return run_tests_body
