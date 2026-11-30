from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.review_gates_items_item_gate import ReviewGatesItemsItemGate
from ..models.review_gates_items_item_state import ReviewGatesItemsItemState

T = TypeVar("T", bound="ReviewGatesItemsItem")


@_attrs_define
class ReviewGatesItemsItem:
    """
    Attributes:
        release_id (UUID):
        workspace_id (UUID):
        manifest_digest (str):
        gate (ReviewGatesItemsItemGate):
        state (ReviewGatesItemsItemState):
        open_ (list[str]):
    """

    release_id: UUID
    workspace_id: UUID
    manifest_digest: str
    gate: ReviewGatesItemsItemGate
    state: ReviewGatesItemsItemState
    open_: list[str]

    def to_dict(self) -> dict[str, Any]:
        release_id = str(self.release_id)

        workspace_id = str(self.workspace_id)

        manifest_digest = self.manifest_digest

        gate = self.gate.value

        state = self.state.value

        open_ = self.open_

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "release_id": release_id,
                "workspace_id": workspace_id,
                "manifest_digest": manifest_digest,
                "gate": gate,
                "state": state,
                "open": open_,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        release_id = UUID(d.pop("release_id"))

        workspace_id = UUID(d.pop("workspace_id"))

        manifest_digest = d.pop("manifest_digest")

        gate = ReviewGatesItemsItemGate(d.pop("gate"))

        state = ReviewGatesItemsItemState(d.pop("state"))

        open_ = cast(list[str], d.pop("open"))

        review_gates_items_item = cls(
            release_id=release_id,
            workspace_id=workspace_id,
            manifest_digest=manifest_digest,
            gate=gate,
            state=state,
            open_=open_,
        )

        return review_gates_items_item
