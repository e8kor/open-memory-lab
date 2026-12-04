from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.rotate_key_response_200_admin_act import RotateKeyResponse200AdminAct


T = TypeVar("T", bound="RotateKeyResponse200")


@_attrs_define
class RotateKeyResponse200:
    """
    Attributes:
        key_id (str):
        name (None | str):
        rotated_at (datetime.datetime):
        previous_valid_until (datetime.datetime | None): When the previous value stops authenticating; null where it
            stopped at once, or where the rotation waits on a second admin person.
        journal_seq (int):
        value (str | Unset): The new value, shown once; absent from a replayed answer.
        admin_act (RotateKeyResponse200AdminAct | Unset): The rotate_held_key act of a rotation of another admin's key
            or a person's key, and its state; pending_confirmation while it waits on a second admin person. Since v0.9.1.
    """

    key_id: str
    name: None | str
    rotated_at: datetime.datetime
    previous_valid_until: datetime.datetime | None
    journal_seq: int
    value: str | Unset = UNSET
    admin_act: RotateKeyResponse200AdminAct | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        key_id = self.key_id

        name: None | str
        name = self.name

        rotated_at = self.rotated_at.isoformat()

        previous_valid_until: None | str
        if isinstance(self.previous_valid_until, datetime.datetime):
            previous_valid_until = self.previous_valid_until.isoformat()
        else:
            previous_valid_until = self.previous_valid_until

        journal_seq = self.journal_seq

        value = self.value

        admin_act: dict[str, Any] | Unset = UNSET
        if not isinstance(self.admin_act, Unset):
            admin_act = self.admin_act.to_dict()

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "key_id": key_id,
                "name": name,
                "rotated_at": rotated_at,
                "previous_valid_until": previous_valid_until,
                "journal_seq": journal_seq,
            }
        )
        if value is not UNSET:
            field_dict["value"] = value
        if admin_act is not UNSET:
            field_dict["admin_act"] = admin_act

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.rotate_key_response_200_admin_act import (
            RotateKeyResponse200AdminAct,
        )

        d = dict(src_dict)
        key_id = d.pop("key_id")

        def _parse_name(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        name = _parse_name(d.pop("name"))

        rotated_at = datetime.datetime.fromisoformat(d.pop("rotated_at"))

        def _parse_previous_valid_until(data: object) -> datetime.datetime | None:
            if data is None:
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                previous_valid_until_type_0 = datetime.datetime.fromisoformat(data)

                return previous_valid_until_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(datetime.datetime | None, data)

        previous_valid_until = _parse_previous_valid_until(
            d.pop("previous_valid_until")
        )

        journal_seq = d.pop("journal_seq")

        value = d.pop("value", UNSET)

        _admin_act = d.pop("admin_act", UNSET)
        admin_act: RotateKeyResponse200AdminAct | Unset
        if isinstance(_admin_act, Unset):
            admin_act = UNSET
        else:
            admin_act = RotateKeyResponse200AdminAct.from_dict(_admin_act)

        rotate_key_response_200 = cls(
            key_id=key_id,
            name=name,
            rotated_at=rotated_at,
            previous_valid_until=previous_valid_until,
            journal_seq=journal_seq,
            value=value,
            admin_act=admin_act,
        )

        return rotate_key_response_200
