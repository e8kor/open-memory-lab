from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..types import UNSET, Unset

T = TypeVar("T", bound="WhoamiPersonUsageType0")


@_attrs_define
class WhoamiPersonUsageType0:
    """
    Attributes:
        memories (int | Unset):
        text_bytes (int | Unset): UTF-8 bytes of every version the account wrote (ADR-0071 d2). Since v0.7.3.
        writes (int | Unset): Versions submitted this UTC month (ADR-0071 d2). Since v0.7.3.
        recalls (int | Unset): Recalls this UTC month, a count with no limit (ADR-0096 d9). Since v0.8.5.
        keys (int | Unset):
        connections (int | Unset):
        workspaces (int | Unset): Live workspaces under the account's root, the root excluded (ADR-0095 d4). Since
            v0.8.5.
        test_runs (int | Unset): Test runs this UTC month by the account's keys, a count with no limit (ADR-0086 d5).
            Since v0.9.1.
    """

    memories: int | Unset = UNSET
    text_bytes: int | Unset = UNSET
    writes: int | Unset = UNSET
    recalls: int | Unset = UNSET
    keys: int | Unset = UNSET
    connections: int | Unset = UNSET
    workspaces: int | Unset = UNSET
    test_runs: int | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        memories = self.memories

        text_bytes = self.text_bytes

        writes = self.writes

        recalls = self.recalls

        keys = self.keys

        connections = self.connections

        workspaces = self.workspaces

        test_runs = self.test_runs

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update({})
        if memories is not UNSET:
            field_dict["memories"] = memories
        if text_bytes is not UNSET:
            field_dict["text_bytes"] = text_bytes
        if writes is not UNSET:
            field_dict["writes"] = writes
        if recalls is not UNSET:
            field_dict["recalls"] = recalls
        if keys is not UNSET:
            field_dict["keys"] = keys
        if connections is not UNSET:
            field_dict["connections"] = connections
        if workspaces is not UNSET:
            field_dict["workspaces"] = workspaces
        if test_runs is not UNSET:
            field_dict["test_runs"] = test_runs

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        memories = d.pop("memories", UNSET)

        text_bytes = d.pop("text_bytes", UNSET)

        writes = d.pop("writes", UNSET)

        recalls = d.pop("recalls", UNSET)

        keys = d.pop("keys", UNSET)

        connections = d.pop("connections", UNSET)

        workspaces = d.pop("workspaces", UNSET)

        test_runs = d.pop("test_runs", UNSET)

        whoami_person_usage_type_0 = cls(
            memories=memories,
            text_bytes=text_bytes,
            writes=writes,
            recalls=recalls,
            keys=keys,
            connections=connections,
            workspaces=workspaces,
            test_runs=test_runs,
        )

        whoami_person_usage_type_0.additional_properties = d
        return whoami_person_usage_type_0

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
