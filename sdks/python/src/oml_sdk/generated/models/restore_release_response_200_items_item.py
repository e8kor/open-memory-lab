from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.restore_release_response_200_items_item_action import (
    RestoreReleaseResponse200ItemsItemAction,
)

T = TypeVar("T", bound="RestoreReleaseResponse200ItemsItem")


@_attrs_define
class RestoreReleaseResponse200ItemsItem:
    """
    Attributes:
        workspace_id (UUID):
        claim_key (str):
        action (RestoreReleaseResponse200ItemsItemAction):
        artifact_id (None | UUID): The held write; null when skipped.
        reason (None | str): Why a key was skipped, not_promoted, erased, vocabulary or release_notes (a release's notes
            document the server wrote, never retired; a person's version at its key is retired like any claim; since
            v0.9.1); null for a write.
    """

    workspace_id: UUID
    claim_key: str
    action: RestoreReleaseResponse200ItemsItemAction
    artifact_id: None | UUID
    reason: None | str

    def to_dict(self) -> dict[str, Any]:
        workspace_id = str(self.workspace_id)

        claim_key = self.claim_key

        action = self.action.value

        artifact_id: None | str
        if isinstance(self.artifact_id, UUID):
            artifact_id = str(self.artifact_id)
        else:
            artifact_id = self.artifact_id

        reason: None | str
        reason = self.reason

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "workspace_id": workspace_id,
                "claim_key": claim_key,
                "action": action,
                "artifact_id": artifact_id,
                "reason": reason,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        workspace_id = UUID(d.pop("workspace_id"))

        claim_key = d.pop("claim_key")

        action = RestoreReleaseResponse200ItemsItemAction(d.pop("action"))

        def _parse_artifact_id(data: object) -> None | UUID:
            if data is None:
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                artifact_id_type_0 = UUID(data)

                return artifact_id_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | UUID, data)

        artifact_id = _parse_artifact_id(d.pop("artifact_id"))

        def _parse_reason(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        reason = _parse_reason(d.pop("reason"))

        restore_release_response_200_items_item = cls(
            workspace_id=workspace_id,
            claim_key=claim_key,
            action=action,
            artifact_id=artifact_id,
            reason=reason,
        )

        return restore_release_response_200_items_item
