from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

from ..models.web_user_admin_act_state import WebUserAdminActState

T = TypeVar("T", bound="WebUserAdminAct")


@_attrs_define
class WebUserAdminAct:
    """In the quota update's 202 alone: the raise that waits on a second admin person, which leaves the row's quotas
    unchanged until POST /v2/admin/acts/{act}/confirm (ADR-0097 d15, d23). Since v0.8.6.

        Attributes:
            act_id (UUID):
            state (WebUserAdminActState):
    """

    act_id: UUID
    state: WebUserAdminActState

    def to_dict(self) -> dict[str, Any]:
        act_id = str(self.act_id)

        state = self.state.value

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "act_id": act_id,
                "state": state,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        act_id = UUID(d.pop("act_id"))

        state = WebUserAdminActState(d.pop("state"))

        web_user_admin_act = cls(
            act_id=act_id,
            state=state,
        )

        return web_user_admin_act
