from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar

from attrs import define as _attrs_define

T = TypeVar("T", bound="ReleaseViewGates")


@_attrs_define
class ReleaseViewGates:
    """ADR-0086 d6's gates; tests and impact read not_built until they are built (decision 1 of 2026-11-29).

    Attributes:
        scan (str):
        review (str):
        tests (str):
        impact (str):
        publish (str):
        server_version (str):
    """

    scan: str
    review: str
    tests: str
    impact: str
    publish: str
    server_version: str

    def to_dict(self) -> dict[str, Any]:
        scan = self.scan

        review = self.review

        tests = self.tests

        impact = self.impact

        publish = self.publish

        server_version = self.server_version

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "scan": scan,
                "review": review,
                "tests": tests,
                "impact": impact,
                "publish": publish,
                "server_version": server_version,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        scan = d.pop("scan")

        review = d.pop("review")

        tests = d.pop("tests")

        impact = d.pop("impact")

        publish = d.pop("publish")

        server_version = d.pop("server_version")

        release_view_gates = cls(
            scan=scan,
            review=review,
            tests=tests,
            impact=impact,
            publish=publish,
            server_version=server_version,
        )

        return release_view_gates
