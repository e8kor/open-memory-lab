from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.gate_list_proposal_gates_item import GateListProposalGatesItem
from ..models.gate_list_proposal_state import GateListProposalState

T = TypeVar("T", bound="GateListProposal")


@_attrs_define
class GateListProposal:
    """
    Attributes:
        proposal_id (UUID):
        workspace_id (UUID):
        gates (list[GateListProposalGatesItem]):
        state (GateListProposalState): withdrawn and rejected since v0.9.0 (ADR-0086 F1-1).
        proposed_at (str):
        ratified_at (None | str):
    """

    proposal_id: UUID
    workspace_id: UUID
    gates: list[GateListProposalGatesItem]
    state: GateListProposalState
    proposed_at: str
    ratified_at: None | str

    def to_dict(self) -> dict[str, Any]:
        proposal_id = str(self.proposal_id)

        workspace_id = str(self.workspace_id)

        gates = []
        for gates_item_data in self.gates:
            gates_item = gates_item_data.value
            gates.append(gates_item)

        state = self.state.value

        proposed_at = self.proposed_at

        ratified_at: None | str
        ratified_at = self.ratified_at

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "proposal_id": proposal_id,
                "workspace_id": workspace_id,
                "gates": gates,
                "state": state,
                "proposed_at": proposed_at,
                "ratified_at": ratified_at,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        proposal_id = UUID(d.pop("proposal_id"))

        workspace_id = UUID(d.pop("workspace_id"))

        gates = []
        _gates = d.pop("gates")
        for gates_item_data in _gates:
            gates_item = GateListProposalGatesItem(gates_item_data)

            gates.append(gates_item)

        state = GateListProposalState(d.pop("state"))

        proposed_at = d.pop("proposed_at")

        def _parse_ratified_at(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        ratified_at = _parse_ratified_at(d.pop("ratified_at"))

        gate_list_proposal = cls(
            proposal_id=proposal_id,
            workspace_id=workspace_id,
            gates=gates,
            state=state,
            proposed_at=proposed_at,
            ratified_at=ratified_at,
        )

        return gate_list_proposal
