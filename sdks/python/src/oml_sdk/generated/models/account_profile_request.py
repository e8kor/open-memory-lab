from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.account_profile_request_overrides import (
        AccountProfileRequestOverrides,
    )


T = TypeVar("T", bound="AccountProfileRequest")


@_attrs_define
class AccountProfileRequest:
    """
    Attributes:
        profile (str):
        overrides (AccountProfileRequestOverrides | Unset): A quota's limit for this account alone: memories,
            text_bytes, writes_per_month, keys, connections, requests_per_minute or workspaces.
        reason (None | str | Unset): The admin's reason, which a raise that waits on a second admin person requires,
            else request.validation with details.field /reason (ADR-0097 d15, d26).
    """

    profile: str
    overrides: AccountProfileRequestOverrides | Unset = UNSET
    reason: None | str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        profile = self.profile

        overrides: dict[str, Any] | Unset = UNSET
        if not isinstance(self.overrides, Unset):
            overrides = self.overrides.to_dict()

        reason: None | str | Unset
        if isinstance(self.reason, Unset):
            reason = UNSET
        else:
            reason = self.reason

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "profile": profile,
            }
        )
        if overrides is not UNSET:
            field_dict["overrides"] = overrides
        if reason is not UNSET:
            field_dict["reason"] = reason

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.account_profile_request_overrides import (
            AccountProfileRequestOverrides,
        )

        d = dict(src_dict)
        profile = d.pop("profile")

        _overrides = d.pop("overrides", UNSET)
        overrides: AccountProfileRequestOverrides | Unset
        if isinstance(_overrides, Unset):
            overrides = UNSET
        else:
            overrides = AccountProfileRequestOverrides.from_dict(_overrides)

        def _parse_reason(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        reason = _parse_reason(d.pop("reason", UNSET))

        account_profile_request = cls(
            profile=profile,
            overrides=overrides,
            reason=reason,
        )

        return account_profile_request
