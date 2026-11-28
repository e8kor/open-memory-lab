from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

from ..models.web_user_admin_acts_item_state import WebUserAdminActsItemState

T = TypeVar("T", bound="WebUserAdminActsItem")


@_attrs_define
class WebUserAdminActsItem:
    """
    Attributes:
        quota (str):
        act_id (UUID):
        state (WebUserAdminActsItemState):
    """

    quota: str
    act_id: UUID
    state: WebUserAdminActsItemState

    def to_dict(self) -> dict[str, Any]:
        quota = self.quota

        act_id = str(self.act_id)

        state = self.state.value

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "quota": quota,
                "act_id": act_id,
                "state": state,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        quota = d.pop("quota")

        act_id = UUID(d.pop("act_id"))

        state = WebUserAdminActsItemState(d.pop("state"))

        web_user_admin_acts_item = cls(
            quota=quota,
            act_id=act_id,
            state=state,
        )

        return web_user_admin_acts_item
