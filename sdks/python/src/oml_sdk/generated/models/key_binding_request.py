from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.key_binding import KeyBinding


T = TypeVar("T", bound="KeyBindingRequest")


@_attrs_define
class KeyBindingRequest:
    """
    Attributes:
        binding (KeyBinding): What a key reads through (ADR-0085 d6): tip, the promoted tip as before releases; latest,
            for each workspace the newest published, not withdrawn release whose subtree holds it; pin, a published label
            per release node, a workspace with no entry on itself or an ancestor read as latest. one_person marks a key an
            admin issued at tip while its tenant had one person (decision 4 of 2026-11-29), and reviewer_tip a key an admin
            or a reviewer of its workspace issued at tip (R1 of 2026-12-01): the server's marks and never a caller's. Since
            v0.9.0.
        reason (str | Unset): The admin's reason, journalled in a narrowing's admin.act.
    """

    binding: KeyBinding
    reason: str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        binding = self.binding.to_dict()

        reason = self.reason

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "binding": binding,
            }
        )
        if reason is not UNSET:
            field_dict["reason"] = reason

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.key_binding import KeyBinding

        d = dict(src_dict)
        binding = KeyBinding.from_dict(d.pop("binding"))

        reason = d.pop("reason", UNSET)

        key_binding_request = cls(
            binding=binding,
            reason=reason,
        )

        return key_binding_request
