from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

if TYPE_CHECKING:
    from ..models.relink_type_0 import RelinkType0


T = TypeVar("T", bound="CloseWebDeletionResponse200")


@_attrs_define
class CloseWebDeletionResponse200:
    """
    Attributes:
        journal_seq (int): The seq of web.deletion_closed.
        relink (None | RelinkType0): The relink_keys act a disable or a standalone re-link took; null where no key was
            covered (ADR-0097, amendment of 2026-12-05, S9). Since v0.9.2.
    """

    journal_seq: int
    relink: None | RelinkType0
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.relink_type_0 import RelinkType0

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
                "journal_seq": journal_seq,
                "relink": relink,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.relink_type_0 import RelinkType0

        d = dict(src_dict)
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

        close_web_deletion_response_200 = cls(
            journal_seq=journal_seq,
            relink=relink,
        )

        close_web_deletion_response_200.additional_properties = d
        return close_web_deletion_response_200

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
