from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.binding_counts import BindingCounts
    from ..models.consumers_keys_item import ConsumersKeysItem
    from ..models.consumers_scopes_item import ConsumersScopesItem


T = TypeVar("T", bound="Consumers")


@_attrs_define
class Consumers:
    """Who a release of the workspace reaches (ADR-0085 d8; decision 5 of 2026-11-29). Since v0.9.0.

    Attributes:
        workspace_id (UUID):
        by_binding (BindingCounts):
        via_public (BindingCounts):
        scopes (list[ConsumersScopesItem]):
        keys (list[ConsumersKeysItem] | Unset): Served to an admin key alone.
    """

    workspace_id: UUID
    by_binding: BindingCounts
    via_public: BindingCounts
    scopes: list[ConsumersScopesItem]
    keys: list[ConsumersKeysItem] | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        workspace_id = str(self.workspace_id)

        by_binding = self.by_binding.to_dict()

        via_public = self.via_public.to_dict()

        scopes = []
        for scopes_item_data in self.scopes:
            scopes_item = scopes_item_data.to_dict()
            scopes.append(scopes_item)

        keys: list[dict[str, Any]] | Unset = UNSET
        if not isinstance(self.keys, Unset):
            keys = []
            for keys_item_data in self.keys:
                keys_item = keys_item_data.to_dict()
                keys.append(keys_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "workspace_id": workspace_id,
                "by_binding": by_binding,
                "via_public": via_public,
                "scopes": scopes,
            }
        )
        if keys is not UNSET:
            field_dict["keys"] = keys

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.binding_counts import BindingCounts
        from ..models.consumers_keys_item import ConsumersKeysItem
        from ..models.consumers_scopes_item import ConsumersScopesItem

        d = dict(src_dict)
        workspace_id = UUID(d.pop("workspace_id"))

        by_binding = BindingCounts.from_dict(d.pop("by_binding"))

        via_public = BindingCounts.from_dict(d.pop("via_public"))

        scopes = []
        _scopes = d.pop("scopes")
        for scopes_item_data in _scopes:
            scopes_item = ConsumersScopesItem.from_dict(scopes_item_data)

            scopes.append(scopes_item)

        _keys = d.pop("keys", UNSET)
        keys: list[ConsumersKeysItem] | Unset = UNSET
        if _keys is not UNSET:
            keys = []
            for keys_item_data in _keys:
                keys_item = ConsumersKeysItem.from_dict(keys_item_data)

                keys.append(keys_item)

        consumers = cls(
            workspace_id=workspace_id,
            by_binding=by_binding,
            via_public=via_public,
            scopes=scopes,
            keys=keys,
        )

        return consumers
