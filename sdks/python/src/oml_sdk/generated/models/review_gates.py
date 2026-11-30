from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define

if TYPE_CHECKING:
    from ..models.gate_list_proposal import GateListProposal
    from ..models.review_gates_items_item import ReviewGatesItemsItem


T = TypeVar("T", bound="ReviewGates")


@_attrs_define
class ReviewGates:
    """
    Attributes:
        items (list[ReviewGatesItemsItem]):
        proposals (list[GateListProposal]):
    """

    items: list[ReviewGatesItemsItem]
    proposals: list[GateListProposal]

    def to_dict(self) -> dict[str, Any]:
        items = []
        for items_item_data in self.items:
            items_item = items_item_data.to_dict()
            items.append(items_item)

        proposals = []
        for proposals_item_data in self.proposals:
            proposals_item = proposals_item_data.to_dict()
            proposals.append(proposals_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "items": items,
                "proposals": proposals,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.gate_list_proposal import GateListProposal
        from ..models.review_gates_items_item import ReviewGatesItemsItem

        d = dict(src_dict)
        items = []
        _items = d.pop("items")
        for items_item_data in _items:
            items_item = ReviewGatesItemsItem.from_dict(items_item_data)

            items.append(items_item)

        proposals = []
        _proposals = d.pop("proposals")
        for proposals_item_data in _proposals:
            proposals_item = GateListProposal.from_dict(proposals_item_data)

            proposals.append(proposals_item)

        review_gates = cls(
            items=items,
            proposals=proposals,
        )

        return review_gates
