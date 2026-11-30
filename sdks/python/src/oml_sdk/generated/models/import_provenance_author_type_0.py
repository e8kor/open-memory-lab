from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..types import UNSET, Unset

T = TypeVar("T", bound="ImportProvenanceAuthorType0")


@_attrs_define
class ImportProvenanceAuthorType0:
    """The source author by pseudonym, never by name.

    Attributes:
        used_by (None | str | Unset):
        same_user (bool | None | Unset):
        pseudonym (None | str | Unset):
    """

    used_by: None | str | Unset = UNSET
    same_user: bool | None | Unset = UNSET
    pseudonym: None | str | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        used_by: None | str | Unset
        if isinstance(self.used_by, Unset):
            used_by = UNSET
        else:
            used_by = self.used_by

        same_user: bool | None | Unset
        if isinstance(self.same_user, Unset):
            same_user = UNSET
        else:
            same_user = self.same_user

        pseudonym: None | str | Unset
        if isinstance(self.pseudonym, Unset):
            pseudonym = UNSET
        else:
            pseudonym = self.pseudonym

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update({})
        if used_by is not UNSET:
            field_dict["used_by"] = used_by
        if same_user is not UNSET:
            field_dict["same_user"] = same_user
        if pseudonym is not UNSET:
            field_dict["pseudonym"] = pseudonym

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)

        def _parse_used_by(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        used_by = _parse_used_by(d.pop("used_by", UNSET))

        def _parse_same_user(data: object) -> bool | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(bool | None | Unset, data)

        same_user = _parse_same_user(d.pop("same_user", UNSET))

        def _parse_pseudonym(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        pseudonym = _parse_pseudonym(d.pop("pseudonym", UNSET))

        import_provenance_author_type_0 = cls(
            used_by=used_by,
            same_user=same_user,
            pseudonym=pseudonym,
        )

        import_provenance_author_type_0.additional_properties = d
        return import_provenance_author_type_0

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
