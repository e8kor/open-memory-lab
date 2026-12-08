from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.user_enabled_state import UserEnabledState

if TYPE_CHECKING:
    from ..models.relink_type_0 import RelinkType0


T = TypeVar("T", bound="UserEnabled")


@_attrs_define
class UserEnabled:
    """What POST /v2/web/users/{user}/enable did (ADR-0097, note of 2026-12-08, E1, E5): the enable_user act, its state,
    the seq of its last event, the re-links back it began, and the holders it skipped, both empty while it waits. Since
    v0.9.2.

        Attributes:
            act_id (UUID):
            state (UserEnabledState):
            journal_seq (int):
            relink_back (list[None | RelinkType0]): The relink_keys acts passing keys back to the person, one for each
                person who holds keys an earlier re-link passed from them; each waits on the person's acceptance.
            relink_back_skipped (list[str]): The holders of such keys the enable began no re-link back for, because a re-
                link of their own keys was pending; the keys stay with them, and oml doctor names them under
                keys.relink_back_skipped.
    """

    act_id: UUID
    state: UserEnabledState
    journal_seq: int
    relink_back: list[None | RelinkType0]
    relink_back_skipped: list[str]
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.relink_type_0 import RelinkType0

        act_id = str(self.act_id)

        state = self.state.value

        journal_seq = self.journal_seq

        relink_back = []
        for relink_back_item_data in self.relink_back:
            relink_back_item: dict[str, Any] | None
            if isinstance(relink_back_item_data, RelinkType0):
                relink_back_item = relink_back_item_data.to_dict()
            else:
                relink_back_item = relink_back_item_data
            relink_back.append(relink_back_item)

        relink_back_skipped = self.relink_back_skipped

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "act_id": act_id,
                "state": state,
                "journal_seq": journal_seq,
                "relink_back": relink_back,
                "relink_back_skipped": relink_back_skipped,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.relink_type_0 import RelinkType0

        d = dict(src_dict)
        act_id = UUID(d.pop("act_id"))

        state = UserEnabledState(d.pop("state"))

        journal_seq = d.pop("journal_seq")

        relink_back = []
        _relink_back = d.pop("relink_back")
        for relink_back_item_data in _relink_back:

            def _parse_relink_back_item(data: object) -> None | RelinkType0:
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

            relink_back_item = _parse_relink_back_item(relink_back_item_data)

            relink_back.append(relink_back_item)

        relink_back_skipped = cast(list[str], d.pop("relink_back_skipped"))

        user_enabled = cls(
            act_id=act_id,
            state=state,
            journal_seq=journal_seq,
            relink_back=relink_back,
            relink_back_skipped=relink_back_skipped,
        )

        user_enabled.additional_properties = d
        return user_enabled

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
