from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

from ..models.propose_gates_body_gates_item import ProposeGatesBodyGatesItem

T = TypeVar("T", bound="ProposeGatesBody")


@_attrs_define
class ProposeGatesBody:
    """
    Attributes:
        gates (list[ProposeGatesBodyGatesItem]):
    """

    gates: list[ProposeGatesBodyGatesItem]

    def to_dict(self) -> dict[str, Any]:
        gates = []
        for gates_item_data in self.gates:
            gates_item = gates_item_data.value
            gates.append(gates_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "gates": gates,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        gates = []
        _gates = d.pop("gates")
        for gates_item_data in _gates:
            gates_item = ProposeGatesBodyGatesItem(gates_item_data)

            gates.append(gates_item)

        propose_gates_body = cls(
            gates=gates,
        )

        return propose_gates_body
