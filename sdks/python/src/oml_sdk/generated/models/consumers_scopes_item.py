from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

T = TypeVar("T", bound="ConsumersScopesItem")


@_attrs_define
class ConsumersScopesItem:
    """
    Attributes:
        workspace_id (UUID):
        keys (int):
    """

    workspace_id: UUID
    keys: int

    def to_dict(self) -> dict[str, Any]:
        workspace_id = str(self.workspace_id)

        keys = self.keys

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "workspace_id": workspace_id,
                "keys": keys,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        workspace_id = UUID(d.pop("workspace_id"))

        keys = d.pop("keys")

        consumers_scopes_item = cls(
            workspace_id=workspace_id,
            keys=keys,
        )

        return consumers_scopes_item
