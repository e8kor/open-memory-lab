from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field

T = TypeVar("T", bound="RotateKeyResponse200AdminAct")


@_attrs_define
class RotateKeyResponse200AdminAct:
    """The rotate_held_key act of a rotation of another admin's key or a person's key, and its state; pending_confirmation
    while it waits on a second admin person. Since v0.9.1.

        Attributes:
            act_id (str):
            state (str):
    """

    act_id: str
    state: str
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        act_id = self.act_id

        state = self.state

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "act_id": act_id,
                "state": state,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        act_id = d.pop("act_id")

        state = d.pop("state")

        rotate_key_response_200_admin_act = cls(
            act_id=act_id,
            state=state,
        )

        rotate_key_response_200_admin_act.additional_properties = d
        return rotate_key_response_200_admin_act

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
