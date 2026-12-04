from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

T = TypeVar("T", bound="ReleaseViewMembersItem")


@_attrs_define
class ReleaseViewMembersItem:
    """
    Attributes:
        artifact_id (UUID):
        workspace_id (UUID):
        claim_key (str):
        version (int):
        kind (str):
        digest (str):
        severity (None | str):
    """

    artifact_id: UUID
    workspace_id: UUID
    claim_key: str
    version: int
    kind: str
    digest: str
    severity: None | str

    def to_dict(self) -> dict[str, Any]:
        artifact_id = str(self.artifact_id)

        workspace_id = str(self.workspace_id)

        claim_key = self.claim_key

        version = self.version

        kind = self.kind

        digest = self.digest

        severity: None | str
        severity = self.severity

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "artifact_id": artifact_id,
                "workspace_id": workspace_id,
                "claim_key": claim_key,
                "version": version,
                "kind": kind,
                "digest": digest,
                "severity": severity,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        artifact_id = UUID(d.pop("artifact_id"))

        workspace_id = UUID(d.pop("workspace_id"))

        claim_key = d.pop("claim_key")

        version = d.pop("version")

        kind = d.pop("kind")

        digest = d.pop("digest")

        def _parse_severity(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        severity = _parse_severity(d.pop("severity"))

        release_view_members_item = cls(
            artifact_id=artifact_id,
            workspace_id=workspace_id,
            claim_key=claim_key,
            version=version,
            kind=kind,
            digest=digest,
            severity=severity,
        )

        return release_view_members_item
