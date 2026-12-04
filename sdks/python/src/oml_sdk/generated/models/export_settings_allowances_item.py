from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

T = TypeVar("T", bound="ExportSettingsAllowancesItem")


@_attrs_define
class ExportSettingsAllowancesItem:
    """
    Attributes:
        workspace_id (UUID):
        in_force (bool): Whether the allowance allows an export at the server's instant of the read.
        until (datetime.datetime | None): The allowance ends here; null for none. One already past allows nothing.
        set_by_key_id (UUID): The admin key whose act set it.
    """

    workspace_id: UUID
    in_force: bool
    until: datetime.datetime | None
    set_by_key_id: UUID

    def to_dict(self) -> dict[str, Any]:
        workspace_id = str(self.workspace_id)

        in_force = self.in_force

        until: None | str
        if isinstance(self.until, datetime.datetime):
            until = self.until.isoformat()
        else:
            until = self.until

        set_by_key_id = str(self.set_by_key_id)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "workspace_id": workspace_id,
                "in_force": in_force,
                "until": until,
                "set_by_key_id": set_by_key_id,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        workspace_id = UUID(d.pop("workspace_id"))

        in_force = d.pop("in_force")

        def _parse_until(data: object) -> datetime.datetime | None:
            if data is None:
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                until_type_0 = datetime.datetime.fromisoformat(data)

                return until_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(datetime.datetime | None, data)

        until = _parse_until(d.pop("until"))

        set_by_key_id = UUID(d.pop("set_by_key_id"))

        export_settings_allowances_item = cls(
            workspace_id=workspace_id,
            in_force=in_force,
            until=until,
            set_by_key_id=set_by_key_id,
        )

        return export_settings_allowances_item
