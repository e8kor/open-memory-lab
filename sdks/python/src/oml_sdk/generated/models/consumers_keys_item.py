from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.consumers_keys_item_binding import ConsumersKeysItemBinding

T = TypeVar("T", bound="ConsumersKeysItem")


@_attrs_define
class ConsumersKeysItem:
    """
    Attributes:
        key_id (UUID):
        name (None | str):
        binding (ConsumersKeysItemBinding):
        via_public (bool):
    """

    key_id: UUID
    name: None | str
    binding: ConsumersKeysItemBinding
    via_public: bool

    def to_dict(self) -> dict[str, Any]:
        key_id = str(self.key_id)

        name: None | str
        name = self.name

        binding = self.binding.value

        via_public = self.via_public

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "key_id": key_id,
                "name": name,
                "binding": binding,
                "via_public": via_public,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        key_id = UUID(d.pop("key_id"))

        def _parse_name(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        name = _parse_name(d.pop("name"))

        binding = ConsumersKeysItemBinding(d.pop("binding"))

        via_public = d.pop("via_public")

        consumers_keys_item = cls(
            key_id=key_id,
            name=name,
            binding=binding,
            via_public=via_public,
        )

        return consumers_keys_item
