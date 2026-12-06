from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.listed_key_credential import ListedKeyCredential
from ..models.listed_key_used_by import ListedKeyUsedBy
from ..models.role import Role
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.key_binding import KeyBinding
    from ..models.listed_key_grants_item import ListedKeyGrantsItem


T = TypeVar("T", bound="ListedKey")


@_attrs_define
class ListedKey:
    """
    Attributes:
        id (UUID):
        name (None | str):
        role (Role):
        used_by (ListedKeyUsedBy):
        credential (ListedKeyCredential):
        user_root_id (None | UUID):
        revoked (bool):
        cut_off (bool): A denial on universe cuts the key off (ADR-0045 d9).
        without_recall (bool): Whether the key is a contributor without recall: a contributor key holding a submitter
            grant on a node that no reader grant of it reaches, before its deny masks, never a session key the server holds
            for a person; the console marks it no recall (ADR-0093 d3, as read on 2026-11-20; since v0.8.4).
        grants (list[ListedKeyGrantsItem]):
        expiry (datetime.datetime | None | Unset): The instant from which the key authenticates nothing; null for a key
            that does not expire (ADR-0079 d3; since v0.7.3).
        expired (bool | Unset): Whether the expiry has come on the server's clock (ADR-0079 d3; since v0.7.3).
        requests_per_minute (int | None | Unset): The key's own requests per UTC minute; null for none of its own
            (ADR-0079 d4; since v0.7.3).
        binding (KeyBinding | Unset): What a key reads through (ADR-0085 d6): tip, the promoted tip as before releases;
            latest, for each workspace the newest published, not withdrawn release whose subtree holds it; pin, a published
            label per release node, a workspace with no entry on itself or an ancestor read as latest. one_person marks a
            key an admin issued at tip while its tenant had one person (decision 4 of 2026-11-29), and reviewer_tip a key an
            admin or a reviewer of its workspace issued at tip (R1 of 2026-12-01): the server's marks and never a caller's.
            Since v0.9.0.
        issued_by (None | Unset | UUID): The id of the key that issued the key; null for a key the server issued itself,
            such as a session key. The Personal Keys page acts as the <user>-web session key on a key it issued, and as
            <user>-review otherwise (ADR-0085 d7, note of 2026-12-03). Since v0.9.1.
        relinked_from (None | str | Unset): For a key passed to this person from a disabled one, that person's user
            name; such keys are listed beside the person's own (ADR-0097, amendment of 2026-12-05, S8, S9). Since v0.9.2.
        paused (None | str | Unset): relink while the key authenticates nothing until its successor rotates it (S5).
            Since v0.9.2.
    """

    id: UUID
    name: None | str
    role: Role
    used_by: ListedKeyUsedBy
    credential: ListedKeyCredential
    user_root_id: None | UUID
    revoked: bool
    cut_off: bool
    without_recall: bool
    grants: list[ListedKeyGrantsItem]
    expiry: datetime.datetime | None | Unset = UNSET
    expired: bool | Unset = UNSET
    requests_per_minute: int | None | Unset = UNSET
    binding: KeyBinding | Unset = UNSET
    issued_by: None | Unset | UUID = UNSET
    relinked_from: None | str | Unset = UNSET
    paused: None | str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        id = str(self.id)

        name: None | str
        name = self.name

        role = self.role.value

        used_by = self.used_by.value

        credential = self.credential.value

        user_root_id: None | str
        if isinstance(self.user_root_id, UUID):
            user_root_id = str(self.user_root_id)
        else:
            user_root_id = self.user_root_id

        revoked = self.revoked

        cut_off = self.cut_off

        without_recall = self.without_recall

        grants = []
        for grants_item_data in self.grants:
            grants_item = grants_item_data.to_dict()
            grants.append(grants_item)

        expiry: None | str | Unset
        if isinstance(self.expiry, Unset):
            expiry = UNSET
        elif isinstance(self.expiry, datetime.datetime):
            expiry = self.expiry.isoformat()
        else:
            expiry = self.expiry

        expired = self.expired

        requests_per_minute: int | None | Unset
        if isinstance(self.requests_per_minute, Unset):
            requests_per_minute = UNSET
        else:
            requests_per_minute = self.requests_per_minute

        binding: dict[str, Any] | Unset = UNSET
        if not isinstance(self.binding, Unset):
            binding = self.binding.to_dict()

        issued_by: None | str | Unset
        if isinstance(self.issued_by, Unset):
            issued_by = UNSET
        elif isinstance(self.issued_by, UUID):
            issued_by = str(self.issued_by)
        else:
            issued_by = self.issued_by

        relinked_from: None | str | Unset
        if isinstance(self.relinked_from, Unset):
            relinked_from = UNSET
        else:
            relinked_from = self.relinked_from

        paused: None | str | Unset
        if isinstance(self.paused, Unset):
            paused = UNSET
        else:
            paused = self.paused

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "id": id,
                "name": name,
                "role": role,
                "used_by": used_by,
                "credential": credential,
                "user_root_id": user_root_id,
                "revoked": revoked,
                "cut_off": cut_off,
                "without_recall": without_recall,
                "grants": grants,
            }
        )
        if expiry is not UNSET:
            field_dict["expiry"] = expiry
        if expired is not UNSET:
            field_dict["expired"] = expired
        if requests_per_minute is not UNSET:
            field_dict["requests_per_minute"] = requests_per_minute
        if binding is not UNSET:
            field_dict["binding"] = binding
        if issued_by is not UNSET:
            field_dict["issued_by"] = issued_by
        if relinked_from is not UNSET:
            field_dict["relinked_from"] = relinked_from
        if paused is not UNSET:
            field_dict["paused"] = paused

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.key_binding import KeyBinding
        from ..models.listed_key_grants_item import ListedKeyGrantsItem

        d = dict(src_dict)
        id = UUID(d.pop("id"))

        def _parse_name(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        name = _parse_name(d.pop("name"))

        role = Role(d.pop("role"))

        used_by = ListedKeyUsedBy(d.pop("used_by"))

        credential = ListedKeyCredential(d.pop("credential"))

        def _parse_user_root_id(data: object) -> None | UUID:
            if data is None:
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                user_root_id_type_0 = UUID(data)

                return user_root_id_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | UUID, data)

        user_root_id = _parse_user_root_id(d.pop("user_root_id"))

        revoked = d.pop("revoked")

        cut_off = d.pop("cut_off")

        without_recall = d.pop("without_recall")

        grants = []
        _grants = d.pop("grants")
        for grants_item_data in _grants:
            grants_item = ListedKeyGrantsItem.from_dict(grants_item_data)

            grants.append(grants_item)

        def _parse_expiry(data: object) -> datetime.datetime | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                expiry_type_0 = datetime.datetime.fromisoformat(data)

                return expiry_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(datetime.datetime | None | Unset, data)

        expiry = _parse_expiry(d.pop("expiry", UNSET))

        expired = d.pop("expired", UNSET)

        def _parse_requests_per_minute(data: object) -> int | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(int | None | Unset, data)

        requests_per_minute = _parse_requests_per_minute(
            d.pop("requests_per_minute", UNSET)
        )

        _binding = d.pop("binding", UNSET)
        binding: KeyBinding | Unset
        if isinstance(_binding, Unset):
            binding = UNSET
        else:
            binding = KeyBinding.from_dict(_binding)

        def _parse_issued_by(data: object) -> None | Unset | UUID:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                issued_by_type_0 = UUID(data)

                return issued_by_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | UUID, data)

        issued_by = _parse_issued_by(d.pop("issued_by", UNSET))

        def _parse_relinked_from(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        relinked_from = _parse_relinked_from(d.pop("relinked_from", UNSET))

        def _parse_paused(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        paused = _parse_paused(d.pop("paused", UNSET))

        listed_key = cls(
            id=id,
            name=name,
            role=role,
            used_by=used_by,
            credential=credential,
            user_root_id=user_root_id,
            revoked=revoked,
            cut_off=cut_off,
            without_recall=without_recall,
            grants=grants,
            expiry=expiry,
            expired=expired,
            requests_per_minute=requests_per_minute,
            binding=binding,
            issued_by=issued_by,
            relinked_from=relinked_from,
            paused=paused,
        )

        return listed_key
