from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.gate_list_gates_item import GateListGatesItem

if TYPE_CHECKING:
    from ..models.gate_list_proposal import GateListProposal


T = TypeVar("T", bound="GateList")


@_attrs_define
class GateList:
    """
    Attributes:
        workspace_id (UUID):
        gates (list[GateListGatesItem]):
        default (bool):
        pending (GateListProposal | None):
    """

    workspace_id: UUID
    gates: list[GateListGatesItem]
    default: bool
    pending: GateListProposal | None

    def to_dict(self) -> dict[str, Any]:
        from ..models.gate_list_proposal import GateListProposal

        workspace_id = str(self.workspace_id)

        gates = []
        for gates_item_data in self.gates:
            gates_item = gates_item_data.value
            gates.append(gates_item)

        default = self.default

        pending: dict[str, Any] | None
        if isinstance(self.pending, GateListProposal):
            pending = self.pending.to_dict()
        else:
            pending = self.pending

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "workspace_id": workspace_id,
                "gates": gates,
                "default": default,
                "pending": pending,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.gate_list_proposal import GateListProposal

        d = dict(src_dict)
        workspace_id = UUID(d.pop("workspace_id"))

        gates = []
        _gates = d.pop("gates")
        for gates_item_data in _gates:
            gates_item = GateListGatesItem(gates_item_data)

            gates.append(gates_item)

        default = d.pop("default")

        def _parse_pending(data: object) -> GateListProposal | None:
            if data is None:
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                pending_type_1 = GateListProposal.from_dict(data)

                return pending_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(GateListProposal | None, data)

        pending = _parse_pending(d.pop("pending"))

        gate_list = cls(
            workspace_id=workspace_id,
            gates=gates,
            default=default,
            pending=pending,
        )

        return gate_list
