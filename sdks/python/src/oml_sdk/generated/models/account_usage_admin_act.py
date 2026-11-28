from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

from ..models.account_usage_admin_act_state import AccountUsageAdminActState

T = TypeVar("T", bound="AccountUsageAdminAct")


@_attrs_define
class AccountUsageAdminAct:
    """In the profile set's and clear's answers alone: the profile act, raise_limits when any quota rises, else
    lower_limits; pending_confirmation in a 202, whose usage is under the limits that still hold (ADR-0097 d15). Since
    v0.8.6.

        Attributes:
            act_id (UUID):
            state (AccountUsageAdminActState):
    """

    act_id: UUID
    state: AccountUsageAdminActState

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

        state = AccountUsageAdminActState(d.pop("state"))

        account_usage_admin_act = cls(
            act_id=act_id,
            state=state,
        )

        return account_usage_admin_act
