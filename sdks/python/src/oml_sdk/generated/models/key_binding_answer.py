from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define

if TYPE_CHECKING:
    from ..models.key_binding import KeyBinding


T = TypeVar("T", bound="KeyBindingAnswer")


@_attrs_define
class KeyBindingAnswer:
    """
    Attributes:
        key_id (str):
        name (None | str):
        binding (KeyBinding): What a key reads through (ADR-0085 d6): tip, the promoted tip as before releases; latest,
            for each workspace the newest published, not withdrawn release whose subtree holds it; pin, a published label
            per release node, a workspace with no entry on itself or an ancestor read as latest. one_person marks a key an
            admin issued at tip while its tenant had one person (decision 4 of 2026-11-29), and reviewer_tip a key an admin
            or a reviewer of its workspace issued at tip (R1 of 2026-12-01): the server's marks and never a caller's. Since
            v0.9.0.
    """

    key_id: str
    name: None | str
    binding: KeyBinding

    def to_dict(self) -> dict[str, Any]:
        key_id = self.key_id

        name: None | str
        name = self.name

        binding = self.binding.to_dict()

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "key_id": key_id,
                "name": name,
                "binding": binding,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.key_binding import KeyBinding

        d = dict(src_dict)
        key_id = d.pop("key_id")

        def _parse_name(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        name = _parse_name(d.pop("name"))

        binding = KeyBinding.from_dict(d.pop("binding"))

        key_binding_answer = cls(
            key_id=key_id,
            name=name,
            binding=binding,
        )

        return key_binding_answer
