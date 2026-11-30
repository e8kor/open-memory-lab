from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field

T = TypeVar("T", bound="TodoCountsResponse200")


@_attrs_define
class TodoCountsResponse200:
    """
    Attributes:
        review (int): The To review group's length: the held rows the person's reviewer key may judge.
        briefs (int): The Brief proposals group's length: the pending brief edges GET /v2/review/briefs would list the
            person's reviewer key, at workspace and below or everywhere, never one it or its principal proposed; counted up
            to 1,000 and sharing truncated (ADR-0096 d7). Since v0.8.5.
        notices (int): The Notices group's length: the person's notices not dismissed, as GET /v2/web/notices lists
            them, whatever the workspace (ADR-0097 d20). Since v0.8.6.
        imports (int): The Imported versions to review group's length: the rows review counts that an import wrote
            (ADR-0083 d11; ADR-0084 d4). Since v0.9.0.
        ratify (int): The Releases to ratify group's length: the items GET /v2/review/releases would list the person's
            reviewer key (ADR-0083 d11; ADR-0085 d4). Since v0.9.0.
        withdrawals (int): The Withdrawal alerts group's length: the items GET /v2/review/withdrawals would list the
            person's reviewer key (ADR-0085 d9). Since v0.9.0.
        unreleased (int): Approved, not in a release: the sum of approved_not_released over the unreleased workspaces
            GET /v2/review/releases lists (ADR-0083 d11; decision 14 of 2026-11-29). Since v0.9.0.
        truncated (bool): Whether a count passed 1,000 and answers 1,000, or stopped after reading 2,000 held rows and
            answers what it counted.
    """

    review: int
    briefs: int
    notices: int
    imports: int
    ratify: int
    withdrawals: int
    unreleased: int
    truncated: bool
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        review = self.review

        briefs = self.briefs

        notices = self.notices

        imports = self.imports

        ratify = self.ratify

        withdrawals = self.withdrawals

        unreleased = self.unreleased

        truncated = self.truncated

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "review": review,
                "briefs": briefs,
                "notices": notices,
                "imports": imports,
                "ratify": ratify,
                "withdrawals": withdrawals,
                "unreleased": unreleased,
                "truncated": truncated,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        review = d.pop("review")

        briefs = d.pop("briefs")

        notices = d.pop("notices")

        imports = d.pop("imports")

        ratify = d.pop("ratify")

        withdrawals = d.pop("withdrawals")

        unreleased = d.pop("unreleased")

        truncated = d.pop("truncated")

        todo_counts_response_200 = cls(
            review=review,
            briefs=briefs,
            notices=notices,
            imports=imports,
            ratify=ratify,
            withdrawals=withdrawals,
            unreleased=unreleased,
            truncated=truncated,
        )

        todo_counts_response_200.additional_properties = d
        return todo_counts_response_200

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
