from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.import_state import ImportState

if TYPE_CHECKING:
    from ..models.admin_list_imports_response_200_items_item_key import (
        AdminListImportsResponse200ItemsItemKey,
    )
    from ..models.import_counts import ImportCounts
    from ..models.import_refusals_item import ImportRefusalsItem
    from ..models.import_source import ImportSource


T = TypeVar("T", bound="AdminListImportsResponse200ItemsItem")


@_attrs_define
class AdminListImportsResponse200ItemsItem:
    """
    Attributes:
        import_id (str):
        state (ImportState):
        target_workspace_id (str):
        upload_id (None | str): The bound upload; null for a same-server copy, which stages nothing (ADR-0084 d14; C1 of
            2026-11-30).
        copy (bool): Whether this import is a same-server copy, whose source is this server and tenant. Since v0.9.0.
        source (ImportSource):
        manifest_digest (str):
        signer_fingerprint (str):
        authenticated (bool):
        allow_older (bool):
        position (int): The versions the import recorded.
        counts (ImportCounts): By outcome (new, changed, removed, unchanged, equivalent, conflict, refused), and
            edges_proposed, edges_reported and erasure_markers.
        refusals (list[ImportRefusalsItem]):
        created_at (str):
        ended_at (None | str):
        key (AdminListImportsResponse200ItemsItemKey):
    """

    import_id: str
    state: ImportState
    target_workspace_id: str
    upload_id: None | str
    copy: bool
    source: ImportSource
    manifest_digest: str
    signer_fingerprint: str
    authenticated: bool
    allow_older: bool
    position: int
    counts: ImportCounts
    refusals: list[ImportRefusalsItem]
    created_at: str
    ended_at: None | str
    key: AdminListImportsResponse200ItemsItemKey
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        import_id = self.import_id

        state = self.state.value

        target_workspace_id = self.target_workspace_id

        upload_id: None | str
        upload_id = self.upload_id

        copy = self.copy

        source = self.source.to_dict()

        manifest_digest = self.manifest_digest

        signer_fingerprint = self.signer_fingerprint

        authenticated = self.authenticated

        allow_older = self.allow_older

        position = self.position

        counts = self.counts.to_dict()

        refusals = []
        for refusals_item_data in self.refusals:
            refusals_item = refusals_item_data.to_dict()
            refusals.append(refusals_item)

        created_at = self.created_at

        ended_at: None | str
        ended_at = self.ended_at

        key = self.key.to_dict()

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "import_id": import_id,
                "state": state,
                "target_workspace_id": target_workspace_id,
                "upload_id": upload_id,
                "copy": copy,
                "source": source,
                "manifest_digest": manifest_digest,
                "signer_fingerprint": signer_fingerprint,
                "authenticated": authenticated,
                "allow_older": allow_older,
                "position": position,
                "counts": counts,
                "refusals": refusals,
                "created_at": created_at,
                "ended_at": ended_at,
                "key": key,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.admin_list_imports_response_200_items_item_key import (
            AdminListImportsResponse200ItemsItemKey,
        )
        from ..models.import_counts import ImportCounts
        from ..models.import_refusals_item import ImportRefusalsItem
        from ..models.import_source import ImportSource

        d = dict(src_dict)
        import_id = d.pop("import_id")

        state = ImportState(d.pop("state"))

        target_workspace_id = d.pop("target_workspace_id")

        def _parse_upload_id(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        upload_id = _parse_upload_id(d.pop("upload_id"))

        copy = d.pop("copy")

        source = ImportSource.from_dict(d.pop("source"))

        manifest_digest = d.pop("manifest_digest")

        signer_fingerprint = d.pop("signer_fingerprint")

        authenticated = d.pop("authenticated")

        allow_older = d.pop("allow_older")

        position = d.pop("position")

        counts = ImportCounts.from_dict(d.pop("counts"))

        refusals = []
        _refusals = d.pop("refusals")
        for refusals_item_data in _refusals:
            refusals_item = ImportRefusalsItem.from_dict(refusals_item_data)

            refusals.append(refusals_item)

        created_at = d.pop("created_at")

        def _parse_ended_at(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        ended_at = _parse_ended_at(d.pop("ended_at"))

        key = AdminListImportsResponse200ItemsItemKey.from_dict(d.pop("key"))

        admin_list_imports_response_200_items_item = cls(
            import_id=import_id,
            state=state,
            target_workspace_id=target_workspace_id,
            upload_id=upload_id,
            copy=copy,
            source=source,
            manifest_digest=manifest_digest,
            signer_fingerprint=signer_fingerprint,
            authenticated=authenticated,
            allow_older=allow_older,
            position=position,
            counts=counts,
            refusals=refusals,
            created_at=created_at,
            ended_at=ended_at,
            key=key,
        )

        admin_list_imports_response_200_items_item.additional_properties = d
        return admin_list_imports_response_200_items_item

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
