from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.account_usage_admin_act import AccountUsageAdminAct
    from ..models.account_usage_meters_item import AccountUsageMetersItem


T = TypeVar("T", bound="AccountUsage")


@_attrs_define
class AccountUsage:
    """An account's seven meters against its limits in one UTC month (ADR-0071 d2, d5, d6; ADR-0095 d4). Counts only.

    Attributes:
        account (str): The id of the root workspace the account is.
        user (None | str):
        profile (None | str): The quota profile the limits come from; null for an account under no limits.
        profile_declared (bool): false when the configuration no longer declares the profile: every write, key and
            connection is then refused limit.quota, and reads answer at the deployment's request rate (ADR-0071 d5, d8).
        period (str): The UTC month the flows count, YYYY-MM.
        meters (list[AccountUsageMetersItem]):
        admin_act (AccountUsageAdminAct | Unset): In the profile set's and clear's answers alone: the profile act,
            raise_limits when any quota rises, else lower_limits; pending_confirmation in a 202, whose usage is under the
            limits that still hold (ADR-0097 d15). Since v0.8.6.
    """

    account: str
    user: None | str
    profile: None | str
    profile_declared: bool
    period: str
    meters: list[AccountUsageMetersItem]
    admin_act: AccountUsageAdminAct | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        account = self.account

        user: None | str
        user = self.user

        profile: None | str
        profile = self.profile

        profile_declared = self.profile_declared

        period = self.period

        meters = []
        for meters_item_data in self.meters:
            meters_item = meters_item_data.to_dict()
            meters.append(meters_item)

        admin_act: dict[str, Any] | Unset = UNSET
        if not isinstance(self.admin_act, Unset):
            admin_act = self.admin_act.to_dict()

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "account": account,
                "user": user,
                "profile": profile,
                "profile_declared": profile_declared,
                "period": period,
                "meters": meters,
            }
        )
        if admin_act is not UNSET:
            field_dict["admin_act"] = admin_act

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.account_usage_admin_act import AccountUsageAdminAct
        from ..models.account_usage_meters_item import AccountUsageMetersItem

        d = dict(src_dict)
        account = d.pop("account")

        def _parse_user(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        user = _parse_user(d.pop("user"))

        def _parse_profile(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        profile = _parse_profile(d.pop("profile"))

        profile_declared = d.pop("profile_declared")

        period = d.pop("period")

        meters = []
        _meters = d.pop("meters")
        for meters_item_data in _meters:
            meters_item = AccountUsageMetersItem.from_dict(meters_item_data)

            meters.append(meters_item)

        _admin_act = d.pop("admin_act", UNSET)
        admin_act: AccountUsageAdminAct | Unset
        if isinstance(_admin_act, Unset):
            admin_act = UNSET
        else:
            admin_act = AccountUsageAdminAct.from_dict(_admin_act)

        account_usage = cls(
            account=account,
            user=user,
            profile=profile,
            profile_declared=profile_declared,
            period=period,
            meters=meters,
            admin_act=admin_act,
        )

        return account_usage
