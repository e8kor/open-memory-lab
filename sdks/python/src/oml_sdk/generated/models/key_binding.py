from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define

from ..models.key_binding_kind import KeyBindingKind
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.key_binding_pins import KeyBindingPins


T = TypeVar("T", bound="KeyBinding")


@_attrs_define
class KeyBinding:
    """What a key reads through (ADR-0085 d6): tip, the promoted tip as before releases; latest, for each workspace the
    newest published, not withdrawn release whose subtree holds it; pin, a published label per release node, a workspace
    with no entry on itself or an ancestor read as latest. one_person marks a key an admin issued at tip while its
    tenant had one person (decision 4 of 2026-11-29), and reviewer_tip a key an admin or a reviewer of its workspace
    issued at tip (R1 of 2026-12-01): the server's marks and never a caller's. Since v0.9.0.

        Attributes:
            kind (KeyBindingKind):
            pins (KeyBindingPins | Unset): With pin: workspace id to published label.
            one_person (bool | Unset):
            reviewer_tip (bool | Unset):
    """

    kind: KeyBindingKind
    pins: KeyBindingPins | Unset = UNSET
    one_person: bool | Unset = UNSET
    reviewer_tip: bool | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        kind = self.kind.value

        pins: dict[str, Any] | Unset = UNSET
        if not isinstance(self.pins, Unset):
            pins = self.pins.to_dict()

        one_person = self.one_person

        reviewer_tip = self.reviewer_tip

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "kind": kind,
            }
        )
        if pins is not UNSET:
            field_dict["pins"] = pins
        if one_person is not UNSET:
            field_dict["one_person"] = one_person
        if reviewer_tip is not UNSET:
            field_dict["reviewer_tip"] = reviewer_tip

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.key_binding_pins import KeyBindingPins

        d = dict(src_dict)
        kind = KeyBindingKind(d.pop("kind"))

        _pins = d.pop("pins", UNSET)
        pins: KeyBindingPins | Unset
        if isinstance(_pins, Unset):
            pins = UNSET
        else:
            pins = KeyBindingPins.from_dict(_pins)

        one_person = d.pop("one_person", UNSET)

        reviewer_tip = d.pop("reviewer_tip", UNSET)

        key_binding = cls(
            kind=kind,
            pins=pins,
            one_person=one_person,
            reviewer_tip=reviewer_tip,
        )

        return key_binding
