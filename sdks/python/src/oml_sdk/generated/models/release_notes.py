from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

if TYPE_CHECKING:
    from ..models.release_notes_baseline_type_0 import ReleaseNotesBaselineType0
    from ..models.release_notes_items_item import ReleaseNotesItemsItem


T = TypeVar("T", bound="ReleaseNotes")


@_attrs_define
class ReleaseNotes:
    """A release's notes, generated on read against the newest release of its node published before it, each item with its
    line diff against that baseline, which is the change set (ADR-0085 d10, d11, O6). Never names a reviewer (ADR-0077
    d2). Served by the release reads. Since v0.9.0.

        Attributes:
            baseline (None | ReleaseNotesBaselineType0):
            last_cut (None | UUID): The last cut before this one, whatever its state.
            tests (str): The tests gate's outcome for this release (ADR-0086 d6).
            impact (str): The impact gate's outcome for this release (ADR-0086 d6).
            items (list[ReleaseNotesItemsItem]):
    """

    baseline: None | ReleaseNotesBaselineType0
    last_cut: None | UUID
    tests: str
    impact: str
    items: list[ReleaseNotesItemsItem]

    def to_dict(self) -> dict[str, Any]:
        from ..models.release_notes_baseline_type_0 import ReleaseNotesBaselineType0

        baseline: dict[str, Any] | None
        if isinstance(self.baseline, ReleaseNotesBaselineType0):
            baseline = self.baseline.to_dict()
        else:
            baseline = self.baseline

        last_cut: None | str
        if isinstance(self.last_cut, UUID):
            last_cut = str(self.last_cut)
        else:
            last_cut = self.last_cut

        tests = self.tests

        impact = self.impact

        items = []
        for items_item_data in self.items:
            items_item = items_item_data.to_dict()
            items.append(items_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "baseline": baseline,
                "last_cut": last_cut,
                "tests": tests,
                "impact": impact,
                "items": items,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.release_notes_baseline_type_0 import ReleaseNotesBaselineType0
        from ..models.release_notes_items_item import ReleaseNotesItemsItem

        d = dict(src_dict)

        def _parse_baseline(data: object) -> None | ReleaseNotesBaselineType0:
            if data is None:
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                baseline_type_0 = ReleaseNotesBaselineType0.from_dict(data)

                return baseline_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | ReleaseNotesBaselineType0, data)

        baseline = _parse_baseline(d.pop("baseline"))

        def _parse_last_cut(data: object) -> None | UUID:
            if data is None:
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                last_cut_type_0 = UUID(data)

                return last_cut_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | UUID, data)

        last_cut = _parse_last_cut(d.pop("last_cut"))

        tests = d.pop("tests")

        impact = d.pop("impact")

        items = []
        _items = d.pop("items")
        for items_item_data in _items:
            items_item = ReleaseNotesItemsItem.from_dict(items_item_data)

            items.append(items_item)

        release_notes = cls(
            baseline=baseline,
            last_cut=last_cut,
            tests=tests,
            impact=impact,
            items=items,
        )

        return release_notes
