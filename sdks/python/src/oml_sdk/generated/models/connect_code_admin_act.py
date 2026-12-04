from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

from ..models.connect_code_admin_act_state import ConnectCodeAdminActState

T = TypeVar("T", bound="ConnectCodeAdminAct")


@_attrs_define
class ConnectCodeAdminAct:
    """In the 201 of POST /v2/keys/{key}/connect-codes for an admin key's mint alone, a widening admin act (ADR-0097 d5,
    d6). state pending_confirmation: the code opens no connection and the key's earlier codes still work until a second
    admin person confirms the act with POST /v2/admin/acts/{act}/confirm; the code's lifetime runs from the
    confirmation, so expires_at is not yet in force. state effective: the tenant has never had two live admin persons,
    and the mint took effect at once, marked sole_admin (ADR-0097 d10). Absent for a person's own mint and inside an
    issued key, whose own admin_act names the act. Since v0.9.1 (#576).

        Attributes:
            act_id (UUID):
            state (ConnectCodeAdminActState):
    """

    act_id: UUID
    state: ConnectCodeAdminActState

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

        state = ConnectCodeAdminActState(d.pop("state"))

        connect_code_admin_act = cls(
            act_id=act_id,
            state=state,
        )

        return connect_code_admin_act
