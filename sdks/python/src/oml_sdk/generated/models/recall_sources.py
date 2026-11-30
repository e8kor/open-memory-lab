from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define

from ..models.recall_sources_mode import RecallSourcesMode
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.recall_sources_cut import RecallSourcesCut
    from ..models.recall_sources_searched_item import RecallSourcesSearchedItem
    from ..models.recall_sources_skipped_item import RecallSourcesSkippedItem


T = TypeVar("T", bound="RecallSources")


@_attrs_define
class RecallSources:
    """Under sources wide or a list: what was searched and why (ADR-0072 d8); under scope, served only where the recall
    also searched a public workspace outside the scope, which it then lists (ADR-0098 d3). Every name and number is of a
    workspace the key reads (d6).

        Attributes:
            mode (RecallSourcesMode):
            considered (int): Under wide, the trusted workspaces the key reads outside the scope that accept federated
                reads; for a list, the names listed.
            searched (list[RecallSourcesSearchedItem]): The scope's nodes first, then the federated sources in selection
                order; for a list, the listed nodes in the order sent.
            cut (RecallSourcesCut): The workspaces holding a query word that wide did not search because max_sources was
                reached; their statistics still scored every hit.
            skipped (list[RecallSourcesSkippedItem] | Unset): Workspaces left out of the read: a federated source, or for a
                latest or pinned key a public node outside its scope, with no published release, reason none_published (ADR-0085
                O3; decision 2 of 2026-11-29). Since v0.9.0.
    """

    mode: RecallSourcesMode
    considered: int
    searched: list[RecallSourcesSearchedItem]
    cut: RecallSourcesCut
    skipped: list[RecallSourcesSkippedItem] | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        mode = self.mode.value

        considered = self.considered

        searched = []
        for searched_item_data in self.searched:
            searched_item = searched_item_data.to_dict()
            searched.append(searched_item)

        cut = self.cut.to_dict()

        skipped: list[dict[str, Any]] | Unset = UNSET
        if not isinstance(self.skipped, Unset):
            skipped = []
            for skipped_item_data in self.skipped:
                skipped_item = skipped_item_data.to_dict()
                skipped.append(skipped_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "mode": mode,
                "considered": considered,
                "searched": searched,
                "cut": cut,
            }
        )
        if skipped is not UNSET:
            field_dict["skipped"] = skipped

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.recall_sources_cut import RecallSourcesCut
        from ..models.recall_sources_searched_item import RecallSourcesSearchedItem
        from ..models.recall_sources_skipped_item import RecallSourcesSkippedItem

        d = dict(src_dict)
        mode = RecallSourcesMode(d.pop("mode"))

        considered = d.pop("considered")

        searched = []
        _searched = d.pop("searched")
        for searched_item_data in _searched:
            searched_item = RecallSourcesSearchedItem.from_dict(searched_item_data)

            searched.append(searched_item)

        cut = RecallSourcesCut.from_dict(d.pop("cut"))

        _skipped = d.pop("skipped", UNSET)
        skipped: list[RecallSourcesSkippedItem] | Unset = UNSET
        if _skipped is not UNSET:
            skipped = []
            for skipped_item_data in _skipped:
                skipped_item = RecallSourcesSkippedItem.from_dict(skipped_item_data)

                skipped.append(skipped_item)

        recall_sources = cls(
            mode=mode,
            considered=considered,
            searched=searched,
            cut=cut,
            skipped=skipped,
        )

        return recall_sources
