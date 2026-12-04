from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define

from ..models.export_settings_policy import ExportSettingsPolicy

if TYPE_CHECKING:
    from ..models.export_settings_allowances_item import ExportSettingsAllowancesItem


T = TypeVar("T", bound="ExportSettings")


@_attrs_define
class ExportSettings:
    """The tenant's export policy and its allowances (ADR-0084 d10). Since v0.9.1.

    Attributes:
        policy (ExportSettingsPolicy):
        allowances (list[ExportSettingsAllowancesItem]):
    """

    policy: ExportSettingsPolicy
    allowances: list[ExportSettingsAllowancesItem]

    def to_dict(self) -> dict[str, Any]:
        policy = self.policy.value

        allowances = []
        for allowances_item_data in self.allowances:
            allowances_item = allowances_item_data.to_dict()
            allowances.append(allowances_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "policy": policy,
                "allowances": allowances,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.export_settings_allowances_item import (
            ExportSettingsAllowancesItem,
        )

        d = dict(src_dict)
        policy = ExportSettingsPolicy(d.pop("policy"))

        allowances = []
        _allowances = d.pop("allowances")
        for allowances_item_data in _allowances:
            allowances_item = ExportSettingsAllowancesItem.from_dict(
                allowances_item_data
            )

            allowances.append(allowances_item)

        export_settings = cls(
            policy=policy,
            allowances=allowances,
        )

        return export_settings
