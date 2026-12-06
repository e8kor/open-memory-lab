from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

if TYPE_CHECKING:
    from ..models.relink_type_0 import RelinkType0


T = TypeVar("T", bound="DisableWebUserResponse200")


@_attrs_define
class DisableWebUserResponse200:
    """
    Attributes:
        keys_cut_off (int): The agent keys denied on universe.
        journal_seq (int): The seq of web.user_disabled.
        relink (None | RelinkType0): The relink_keys act a disable or a standalone re-link took; null where no key was
            covered (ADR-0097, amendment of 2026-12-05, S9). Since v0.9.2.
    """

    keys_cut_off: int
    journal_seq: int
    relink: None | RelinkType0
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.relink_type_0 import RelinkType0

        keys_cut_off = self.keys_cut_off

        journal_seq = self.journal_seq

        relink: dict[str, Any] | None
        if isinstance(self.relink, RelinkType0):
            relink = self.relink.to_dict()
        else:
            relink = self.relink

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "keys_cut_off": keys_cut_off,
                "journal_seq": journal_seq,
                "relink": relink,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.relink_type_0 import RelinkType0

        d = dict(src_dict)
        keys_cut_off = d.pop("keys_cut_off")

        journal_seq = d.pop("journal_seq")

        def _parse_relink(data: object) -> None | RelinkType0:
            if data is None:
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                componentsschemas_relink_type_0 = RelinkType0.from_dict(data)

                return componentsschemas_relink_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | RelinkType0, data)

        relink = _parse_relink(d.pop("relink"))

        disable_web_user_response_200 = cls(
            keys_cut_off=keys_cut_off,
            journal_seq=journal_seq,
            relink=relink,
        )

        disable_web_user_response_200.additional_properties = d
        return disable_web_user_response_200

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
