from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.import_provenance_author_type_0 import ImportProvenanceAuthorType0


T = TypeVar("T", bound="ImportProvenance")


@_attrs_define
class ImportProvenance:
    """Where an imported version came from, as its row keeps it (ADR-0084 d4): never the source's text. Since v0.9.0.

    Attributes:
        import_id (None | str | Unset):
        source_server_id (None | str | Unset):
        source_tenant_id (None | str | Unset):
        workspace (None | str | Unset): The source workspace's path.
        artifact_id (None | str | Unset): The source version's artifact id.
        version (int | None | Unset):
        state (None | str | Unset): The source's state of the version: promoted where the source approved it.
        promoted_at (None | str | Unset): When the source promoted it.
        author (ImportProvenanceAuthorType0 | None | Unset): The source author by pseudonym, never by name.
        conflict (bool | None | Unset): The version is a conflict of the import plan (ADR-0084 d8).
    """

    import_id: None | str | Unset = UNSET
    source_server_id: None | str | Unset = UNSET
    source_tenant_id: None | str | Unset = UNSET
    workspace: None | str | Unset = UNSET
    artifact_id: None | str | Unset = UNSET
    version: int | None | Unset = UNSET
    state: None | str | Unset = UNSET
    promoted_at: None | str | Unset = UNSET
    author: ImportProvenanceAuthorType0 | None | Unset = UNSET
    conflict: bool | None | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.import_provenance_author_type_0 import ImportProvenanceAuthorType0

        import_id: None | str | Unset
        if isinstance(self.import_id, Unset):
            import_id = UNSET
        else:
            import_id = self.import_id

        source_server_id: None | str | Unset
        if isinstance(self.source_server_id, Unset):
            source_server_id = UNSET
        else:
            source_server_id = self.source_server_id

        source_tenant_id: None | str | Unset
        if isinstance(self.source_tenant_id, Unset):
            source_tenant_id = UNSET
        else:
            source_tenant_id = self.source_tenant_id

        workspace: None | str | Unset
        if isinstance(self.workspace, Unset):
            workspace = UNSET
        else:
            workspace = self.workspace

        artifact_id: None | str | Unset
        if isinstance(self.artifact_id, Unset):
            artifact_id = UNSET
        else:
            artifact_id = self.artifact_id

        version: int | None | Unset
        if isinstance(self.version, Unset):
            version = UNSET
        else:
            version = self.version

        state: None | str | Unset
        if isinstance(self.state, Unset):
            state = UNSET
        else:
            state = self.state

        promoted_at: None | str | Unset
        if isinstance(self.promoted_at, Unset):
            promoted_at = UNSET
        else:
            promoted_at = self.promoted_at

        author: dict[str, Any] | None | Unset
        if isinstance(self.author, Unset):
            author = UNSET
        elif isinstance(self.author, ImportProvenanceAuthorType0):
            author = self.author.to_dict()
        else:
            author = self.author

        conflict: bool | None | Unset
        if isinstance(self.conflict, Unset):
            conflict = UNSET
        else:
            conflict = self.conflict

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update({})
        if import_id is not UNSET:
            field_dict["import_id"] = import_id
        if source_server_id is not UNSET:
            field_dict["source_server_id"] = source_server_id
        if source_tenant_id is not UNSET:
            field_dict["source_tenant_id"] = source_tenant_id
        if workspace is not UNSET:
            field_dict["workspace"] = workspace
        if artifact_id is not UNSET:
            field_dict["artifact_id"] = artifact_id
        if version is not UNSET:
            field_dict["version"] = version
        if state is not UNSET:
            field_dict["state"] = state
        if promoted_at is not UNSET:
            field_dict["promoted_at"] = promoted_at
        if author is not UNSET:
            field_dict["author"] = author
        if conflict is not UNSET:
            field_dict["conflict"] = conflict

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.import_provenance_author_type_0 import ImportProvenanceAuthorType0

        d = dict(src_dict)

        def _parse_import_id(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        import_id = _parse_import_id(d.pop("import_id", UNSET))

        def _parse_source_server_id(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        source_server_id = _parse_source_server_id(d.pop("source_server_id", UNSET))

        def _parse_source_tenant_id(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        source_tenant_id = _parse_source_tenant_id(d.pop("source_tenant_id", UNSET))

        def _parse_workspace(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        workspace = _parse_workspace(d.pop("workspace", UNSET))

        def _parse_artifact_id(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        artifact_id = _parse_artifact_id(d.pop("artifact_id", UNSET))

        def _parse_version(data: object) -> int | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(int | None | Unset, data)

        version = _parse_version(d.pop("version", UNSET))

        def _parse_state(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        state = _parse_state(d.pop("state", UNSET))

        def _parse_promoted_at(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        promoted_at = _parse_promoted_at(d.pop("promoted_at", UNSET))

        def _parse_author(data: object) -> ImportProvenanceAuthorType0 | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                author_type_0 = ImportProvenanceAuthorType0.from_dict(data)

                return author_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(ImportProvenanceAuthorType0 | None | Unset, data)

        author = _parse_author(d.pop("author", UNSET))

        def _parse_conflict(data: object) -> bool | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(bool | None | Unset, data)

        conflict = _parse_conflict(d.pop("conflict", UNSET))

        import_provenance = cls(
            import_id=import_id,
            source_server_id=source_server_id,
            source_tenant_id=source_tenant_id,
            workspace=workspace,
            artifact_id=artifact_id,
            version=version,
            state=state,
            promoted_at=promoted_at,
            author=author,
            conflict=conflict,
        )

        import_provenance.additional_properties = d
        return import_provenance

    @property
    def additional_keys(self) -> list[str]:
        return list(self.additional_properties.keys())

    def __getitem__(self, key: str) -> Any:
        return self.additional_properties[key]

    def __setitem__(self, key: str, value: Any) -> None:
        self.additional_properties[key] = value

    def __delitem__(self, key: str) -> None:
        del self.additional_properties[key]

    def __contains__(self, key: str) -> bool:
        return key in self.additional_properties
