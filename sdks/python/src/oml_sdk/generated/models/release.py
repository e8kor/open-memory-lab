from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.release_state import ReleaseState
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.release_breaking_item import ReleaseBreakingItem


T = TypeVar("T", bound="Release")


@_attrs_define
class Release:
    """One workspace release (ADR-0085 d1-d4, d9; D3). No person is named.

    Attributes:
        release_id (UUID): The candidate id the server assigned at the cut.
        workspace_id (UUID):
        state (ReleaseState):
        label (None | str): Bound at publish; null for a candidate.
        manifest_digest (str):
        member_count (int):
        breaking (list[ReleaseBreakingItem]): The breaking items against the latest published release at the cut
            (ADR-0085 d10).
        proposed_at (str):
        published_at (None | str):
        withdrawn_at (None | str):
        withdraw_reason (None | str):
        loosens_guardrail (bool):
        acknowledged_at (None | str):
        awaits_acknowledgement (bool): A loosening withdrawal no other person has acknowledged yet.
        workspace_path (None | str | Unset): On GET /v2/review/releases and /v2/review/withdrawals alone: the
            workspace's path as the key reads it. Since v0.9.0.
    """

    release_id: UUID
    workspace_id: UUID
    state: ReleaseState
    label: None | str
    manifest_digest: str
    member_count: int
    breaking: list[ReleaseBreakingItem]
    proposed_at: str
    published_at: None | str
    withdrawn_at: None | str
    withdraw_reason: None | str
    loosens_guardrail: bool
    acknowledged_at: None | str
    awaits_acknowledgement: bool
    workspace_path: None | str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        release_id = str(self.release_id)

        workspace_id = str(self.workspace_id)

        state = self.state.value

        label: None | str
        label = self.label

        manifest_digest = self.manifest_digest

        member_count = self.member_count

        breaking = []
        for breaking_item_data in self.breaking:
            breaking_item = breaking_item_data.to_dict()
            breaking.append(breaking_item)

        proposed_at = self.proposed_at

        published_at: None | str
        published_at = self.published_at

        withdrawn_at: None | str
        withdrawn_at = self.withdrawn_at

        withdraw_reason: None | str
        withdraw_reason = self.withdraw_reason

        loosens_guardrail = self.loosens_guardrail

        acknowledged_at: None | str
        acknowledged_at = self.acknowledged_at

        awaits_acknowledgement = self.awaits_acknowledgement

        workspace_path: None | str | Unset
        if isinstance(self.workspace_path, Unset):
            workspace_path = UNSET
        else:
            workspace_path = self.workspace_path

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "release_id": release_id,
                "workspace_id": workspace_id,
                "state": state,
                "label": label,
                "manifest_digest": manifest_digest,
                "member_count": member_count,
                "breaking": breaking,
                "proposed_at": proposed_at,
                "published_at": published_at,
                "withdrawn_at": withdrawn_at,
                "withdraw_reason": withdraw_reason,
                "loosens_guardrail": loosens_guardrail,
                "acknowledged_at": acknowledged_at,
                "awaits_acknowledgement": awaits_acknowledgement,
            }
        )
        if workspace_path is not UNSET:
            field_dict["workspace_path"] = workspace_path

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.release_breaking_item import ReleaseBreakingItem

        d = dict(src_dict)
        release_id = UUID(d.pop("release_id"))

        workspace_id = UUID(d.pop("workspace_id"))

        state = ReleaseState(d.pop("state"))

        def _parse_label(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        label = _parse_label(d.pop("label"))

        manifest_digest = d.pop("manifest_digest")

        member_count = d.pop("member_count")

        breaking = []
        _breaking = d.pop("breaking")
        for breaking_item_data in _breaking:
            breaking_item = ReleaseBreakingItem.from_dict(breaking_item_data)

            breaking.append(breaking_item)

        proposed_at = d.pop("proposed_at")

        def _parse_published_at(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        published_at = _parse_published_at(d.pop("published_at"))

        def _parse_withdrawn_at(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        withdrawn_at = _parse_withdrawn_at(d.pop("withdrawn_at"))

        def _parse_withdraw_reason(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        withdraw_reason = _parse_withdraw_reason(d.pop("withdraw_reason"))

        loosens_guardrail = d.pop("loosens_guardrail")

        def _parse_acknowledged_at(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        acknowledged_at = _parse_acknowledged_at(d.pop("acknowledged_at"))

        awaits_acknowledgement = d.pop("awaits_acknowledgement")

        def _parse_workspace_path(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        workspace_path = _parse_workspace_path(d.pop("workspace_path", UNSET))

        release = cls(
            release_id=release_id,
            workspace_id=workspace_id,
            state=state,
            label=label,
            manifest_digest=manifest_digest,
            member_count=member_count,
            breaking=breaking,
            proposed_at=proposed_at,
            published_at=published_at,
            withdrawn_at=withdrawn_at,
            withdraw_reason=withdraw_reason,
            loosens_guardrail=loosens_guardrail,
            acknowledged_at=acknowledged_at,
            awaits_acknowledgement=awaits_acknowledgement,
            workspace_path=workspace_path,
        )

        return release
