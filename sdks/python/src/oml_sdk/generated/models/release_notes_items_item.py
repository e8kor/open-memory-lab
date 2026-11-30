from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.release_notes_items_item_change import ReleaseNotesItemsItemChange

T = TypeVar("T", bound="ReleaseNotesItemsItem")


@_attrs_define
class ReleaseNotesItemsItem:
    """
    Attributes:
        workspace_id (UUID):
        claim_key (str):
        kind (str):
        change (ReleaseNotesItemsItemChange):
        artifact_id (None | UUID):
        version (int | None):
        from_version (int | None):
        breaking (bool):
        reviewer (None | str): The approving reviewer's kind (used_by).
        same_user (bool | None):
        diff (list[str]): Lines prefixed ' ' kept, '-' removed, '+' added.
    """

    workspace_id: UUID
    claim_key: str
    kind: str
    change: ReleaseNotesItemsItemChange
    artifact_id: None | UUID
    version: int | None
    from_version: int | None
    breaking: bool
    reviewer: None | str
    same_user: bool | None
    diff: list[str]

    def to_dict(self) -> dict[str, Any]:
        workspace_id = str(self.workspace_id)

        claim_key = self.claim_key

        kind = self.kind

        change = self.change.value

        artifact_id: None | str
        if isinstance(self.artifact_id, UUID):
            artifact_id = str(self.artifact_id)
        else:
            artifact_id = self.artifact_id

        version: int | None
        version = self.version

        from_version: int | None
        from_version = self.from_version

        breaking = self.breaking

        reviewer: None | str
        reviewer = self.reviewer

        same_user: bool | None
        same_user = self.same_user

        diff = self.diff

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "workspace_id": workspace_id,
                "claim_key": claim_key,
                "kind": kind,
                "change": change,
                "artifact_id": artifact_id,
                "version": version,
                "from_version": from_version,
                "breaking": breaking,
                "reviewer": reviewer,
                "same_user": same_user,
                "diff": diff,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        workspace_id = UUID(d.pop("workspace_id"))

        claim_key = d.pop("claim_key")

        kind = d.pop("kind")

        change = ReleaseNotesItemsItemChange(d.pop("change"))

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

        def _parse_version(data: object) -> int | None:
            if data is None:
                return data
            return cast(int | None, data)

        version = _parse_version(d.pop("version"))

        def _parse_from_version(data: object) -> int | None:
            if data is None:
                return data
            return cast(int | None, data)

        from_version = _parse_from_version(d.pop("from_version"))

        breaking = d.pop("breaking")

        def _parse_reviewer(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        reviewer = _parse_reviewer(d.pop("reviewer"))

        def _parse_same_user(data: object) -> bool | None:
            if data is None:
                return data
            return cast(bool | None, data)

        same_user = _parse_same_user(d.pop("same_user"))

        diff = cast(list[str], d.pop("diff"))

        release_notes_items_item = cls(
            workspace_id=workspace_id,
            claim_key=claim_key,
            kind=kind,
            change=change,
            artifact_id=artifact_id,
            version=version,
            from_version=from_version,
            breaking=breaking,
            reviewer=reviewer,
            same_user=same_user,
            diff=diff,
        )

        return release_notes_items_item
