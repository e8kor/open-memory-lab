from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar

from attrs import define as _attrs_define

if TYPE_CHECKING:
    from ..models.gate_record import GateRecord


T = TypeVar("T", bound="ReleaseViewGates")


@_attrs_define
class ReleaseViewGates:
    """ADR-0086 d6's gates, each passed, failed, overridden, off, not_built (a release published before the gates were
    built, decision 1 of 2026-11-29) or pending; records holds each recorded gate with what it rests on, its open items
    and its overrides.

        Attributes:
            scan (str):
            review (str):
            tests (str):
            impact (str):
            publish (str):
            server_version (str):
            records (list[GateRecord]):
    """

    scan: str
    review: str
    tests: str
    impact: str
    publish: str
    server_version: str
    records: list[GateRecord]

    def to_dict(self) -> dict[str, Any]:
        scan = self.scan

        review = self.review

        tests = self.tests

        impact = self.impact

        publish = self.publish

        server_version = self.server_version

        records = []
        for records_item_data in self.records:
            records_item = records_item_data.to_dict()
            records.append(records_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "scan": scan,
                "review": review,
                "tests": tests,
                "impact": impact,
                "publish": publish,
                "server_version": server_version,
                "records": records,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.gate_record import GateRecord

        d = dict(src_dict)
        scan = d.pop("scan")

        review = d.pop("review")

        tests = d.pop("tests")

        impact = d.pop("impact")

        publish = d.pop("publish")

        server_version = d.pop("server_version")

        records = []
        _records = d.pop("records")
        for records_item_data in _records:
            records_item = GateRecord.from_dict(records_item_data)

            records.append(records_item)

        release_view_gates = cls(
            scan=scan,
            review=review,
            tests=tests,
            impact=impact,
            publish=publish,
            server_version=server_version,
            records=records,
        )

        return release_view_gates
