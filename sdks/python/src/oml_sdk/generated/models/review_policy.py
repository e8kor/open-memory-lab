from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.review_policy_gates_item import ReviewPolicyGatesItem
from ..types import UNSET, Unset

T = TypeVar("T", bound="ReviewPolicy")


@_attrs_define
class ReviewPolicy:
    """The review policy in force, the one a transition's policy_snapshot records (ADR-0009 d3).

    Attributes:
        k (int | Unset):
        required_roles (list[str] | Unset):
        gates (list[ReviewPolicyGatesItem] | Unset): The release gates the workspace applies beside review and publish
            (ADR-0086 d6), on a workspace read. Since v0.9.0.
        gates_default (bool | Unset): True until a ratified proposal sets the list. Since v0.9.0.
    """

    k: int | Unset = UNSET
    required_roles: list[str] | Unset = UNSET
    gates: list[ReviewPolicyGatesItem] | Unset = UNSET
    gates_default: bool | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        k = self.k

        required_roles: list[str] | Unset = UNSET
        if not isinstance(self.required_roles, Unset):
            required_roles = self.required_roles

        gates: list[str] | Unset = UNSET
        if not isinstance(self.gates, Unset):
            gates = []
            for gates_item_data in self.gates:
                gates_item = gates_item_data.value
                gates.append(gates_item)

        gates_default = self.gates_default

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update({})
        if k is not UNSET:
            field_dict["k"] = k
        if required_roles is not UNSET:
            field_dict["required_roles"] = required_roles
        if gates is not UNSET:
            field_dict["gates"] = gates
        if gates_default is not UNSET:
            field_dict["gates_default"] = gates_default

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        k = d.pop("k", UNSET)

        required_roles = cast(list[str], d.pop("required_roles", UNSET))

        _gates = d.pop("gates", UNSET)
        gates: list[ReviewPolicyGatesItem] | Unset = UNSET
        if _gates is not UNSET:
            gates = []
            for gates_item_data in _gates:
                gates_item = ReviewPolicyGatesItem(gates_item_data)

                gates.append(gates_item)

        gates_default = d.pop("gates_default", UNSET)

        review_policy = cls(
            k=k,
            required_roles=required_roles,
            gates=gates,
            gates_default=gates_default,
        )

        review_policy.additional_properties = d
        return review_policy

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
