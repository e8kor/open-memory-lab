from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.brief_skipped_item import BriefSkippedItem
    from ..models.memory import Memory
    from ..models.recall_budget import RecallBudget


T = TypeVar("T", bound="Brief")


@_attrs_define
class Brief:
    """The workspace's ratified brief as this key reads it, in ratification order, cut by brief.max_tokens; empty for an
    admin key (ADR-0046 d8, d9). A latest or pinned key reads each member through its binding, as recall does: from a
    released workspace the version of the member's claim its release serves, an admin fix overlaid, and nothing where
    the release holds none; from an open workspace with no published release the promoted tip, each item marked
    binding_fallback: tip (ADR-0085 d6, D2). Since v0.9.0.

        Attributes:
            items (list[Memory]):
            budget (RecallBudget): How the max_tokens cut was applied (docs/architecture/retrieval.md, Token budgets). The
                example is steering [120] and hits [300, 250, 90] under max_tokens 500: one hit is served, and the 90-token hit
                is not, because the cut is a strict rank prefix. Example: {'max_tokens': 500, 'counter': 'oml-tc/1',
                'steering_tokens': 120, 'used_tokens': 420, 'truncated': True, 'hits_omitted': 2, 'next_hit_tokens': 250}.
            skipped (list[BriefSkippedItem] | Unset): For a latest or pinned key, the public nodes outside its scope whose
                members it was not served because they have no published release, reason none_published, as recall names them;
                absent when none is (ADR-0085 d6; decision 2 of 2026-11-29). Since v0.9.0.
    """

    items: list[Memory]
    budget: RecallBudget
    skipped: list[BriefSkippedItem] | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        items = []
        for items_item_data in self.items:
            items_item = items_item_data.to_dict()
            items.append(items_item)

        budget = self.budget.to_dict()

        skipped: list[dict[str, Any]] | Unset = UNSET
        if not isinstance(self.skipped, Unset):
            skipped = []
            for skipped_item_data in self.skipped:
                skipped_item = skipped_item_data.to_dict()
                skipped.append(skipped_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "items": items,
                "budget": budget,
            }
        )
        if skipped is not UNSET:
            field_dict["skipped"] = skipped

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.brief_skipped_item import BriefSkippedItem
        from ..models.memory import Memory
        from ..models.recall_budget import RecallBudget

        d = dict(src_dict)
        items = []
        _items = d.pop("items")
        for items_item_data in _items:
            items_item = Memory.from_dict(items_item_data)

            items.append(items_item)

        budget = RecallBudget.from_dict(d.pop("budget"))

        _skipped = d.pop("skipped", UNSET)
        skipped: list[BriefSkippedItem] | Unset = UNSET
        if _skipped is not UNSET:
            skipped = []
            for skipped_item_data in _skipped:
                skipped_item = BriefSkippedItem.from_dict(skipped_item_data)

                skipped.append(skipped_item)

        brief = cls(
            items=items,
            budget=budget,
            skipped=skipped,
        )

        return brief
