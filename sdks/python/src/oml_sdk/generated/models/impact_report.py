from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.impact_report_baseline_type_0 import ImpactReportBaselineType0
    from ..models.impact_report_consumers import ImpactReportConsumers
    from ..models.impact_report_findings_item import ImpactReportFindingsItem
    from ..models.impact_report_header import ImpactReportHeader
    from ..models.impact_report_receiving_item import ImpactReportReceivingItem
    from ..models.impact_report_tests_type_0 import ImpactReportTestsType0


T = TypeVar("T", bound="ImpactReport")


@_attrs_define
class ImpactReport:
    """An impact report (ADR-0087 d1-d7) under the caller's own reads: the header with the key, the read-scope digest and
    the coverage sentence; each receiving scope's diff; the keys by binding with the public reach apart; the tests
    gate's record; the findings, each blocking or advisory, and the blocking ids an impact override names. Since v0.9.0.

        Attributes:
            release_id (UUID):
            workspace_id (UUID):
            manifest_digest (str):
            header (ImpactReportHeader):
            receiving (list[ImpactReportReceivingItem]):
            findings (list[ImpactReportFindingsItem]):
            blocking (list[str]):
            report_digest (str):
            computed_at (str):
            baseline (ImpactReportBaselineType0 | None | Unset):
            consumers (ImpactReportConsumers | Unset):
            guardrail_coverage (str | Unset):
            tests (ImpactReportTestsType0 | None | Unset):
    """

    release_id: UUID
    workspace_id: UUID
    manifest_digest: str
    header: ImpactReportHeader
    receiving: list[ImpactReportReceivingItem]
    findings: list[ImpactReportFindingsItem]
    blocking: list[str]
    report_digest: str
    computed_at: str
    baseline: ImpactReportBaselineType0 | None | Unset = UNSET
    consumers: ImpactReportConsumers | Unset = UNSET
    guardrail_coverage: str | Unset = UNSET
    tests: ImpactReportTestsType0 | None | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.impact_report_baseline_type_0 import ImpactReportBaselineType0
        from ..models.impact_report_tests_type_0 import ImpactReportTestsType0

        release_id = str(self.release_id)

        workspace_id = str(self.workspace_id)

        manifest_digest = self.manifest_digest

        header = self.header.to_dict()

        receiving = []
        for receiving_item_data in self.receiving:
            receiving_item = receiving_item_data.to_dict()
            receiving.append(receiving_item)

        findings = []
        for findings_item_data in self.findings:
            findings_item = findings_item_data.to_dict()
            findings.append(findings_item)

        blocking = self.blocking

        report_digest = self.report_digest

        computed_at = self.computed_at

        baseline: dict[str, Any] | None | Unset
        if isinstance(self.baseline, Unset):
            baseline = UNSET
        elif isinstance(self.baseline, ImpactReportBaselineType0):
            baseline = self.baseline.to_dict()
        else:
            baseline = self.baseline

        consumers: dict[str, Any] | Unset = UNSET
        if not isinstance(self.consumers, Unset):
            consumers = self.consumers.to_dict()

        guardrail_coverage = self.guardrail_coverage

        tests: dict[str, Any] | None | Unset
        if isinstance(self.tests, Unset):
            tests = UNSET
        elif isinstance(self.tests, ImpactReportTestsType0):
            tests = self.tests.to_dict()
        else:
            tests = self.tests

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "release_id": release_id,
                "workspace_id": workspace_id,
                "manifest_digest": manifest_digest,
                "header": header,
                "receiving": receiving,
                "findings": findings,
                "blocking": blocking,
                "report_digest": report_digest,
                "computed_at": computed_at,
            }
        )
        if baseline is not UNSET:
            field_dict["baseline"] = baseline
        if consumers is not UNSET:
            field_dict["consumers"] = consumers
        if guardrail_coverage is not UNSET:
            field_dict["guardrail_coverage"] = guardrail_coverage
        if tests is not UNSET:
            field_dict["tests"] = tests

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.impact_report_baseline_type_0 import ImpactReportBaselineType0
        from ..models.impact_report_consumers import ImpactReportConsumers
        from ..models.impact_report_findings_item import ImpactReportFindingsItem
        from ..models.impact_report_header import ImpactReportHeader
        from ..models.impact_report_receiving_item import ImpactReportReceivingItem
        from ..models.impact_report_tests_type_0 import ImpactReportTestsType0

        d = dict(src_dict)
        release_id = UUID(d.pop("release_id"))

        workspace_id = UUID(d.pop("workspace_id"))

        manifest_digest = d.pop("manifest_digest")

        header = ImpactReportHeader.from_dict(d.pop("header"))

        receiving = []
        _receiving = d.pop("receiving")
        for receiving_item_data in _receiving:
            receiving_item = ImpactReportReceivingItem.from_dict(receiving_item_data)

            receiving.append(receiving_item)

        findings = []
        _findings = d.pop("findings")
        for findings_item_data in _findings:
            findings_item = ImpactReportFindingsItem.from_dict(findings_item_data)

            findings.append(findings_item)

        blocking = cast(list[str], d.pop("blocking"))

        report_digest = d.pop("report_digest")

        computed_at = d.pop("computed_at")

        def _parse_baseline(data: object) -> ImpactReportBaselineType0 | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                baseline_type_0 = ImpactReportBaselineType0.from_dict(data)

                return baseline_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(ImpactReportBaselineType0 | None | Unset, data)

        baseline = _parse_baseline(d.pop("baseline", UNSET))

        _consumers = d.pop("consumers", UNSET)
        consumers: ImpactReportConsumers | Unset
        if isinstance(_consumers, Unset):
            consumers = UNSET
        else:
            consumers = ImpactReportConsumers.from_dict(_consumers)

        guardrail_coverage = d.pop("guardrail_coverage", UNSET)

        def _parse_tests(data: object) -> ImpactReportTestsType0 | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                tests_type_0 = ImpactReportTestsType0.from_dict(data)

                return tests_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(ImpactReportTestsType0 | None | Unset, data)

        tests = _parse_tests(d.pop("tests", UNSET))

        impact_report = cls(
            release_id=release_id,
            workspace_id=workspace_id,
            manifest_digest=manifest_digest,
            header=header,
            receiving=receiving,
            findings=findings,
            blocking=blocking,
            report_digest=report_digest,
            computed_at=computed_at,
            baseline=baseline,
            consumers=consumers,
            guardrail_coverage=guardrail_coverage,
            tests=tests,
        )

        impact_report.additional_properties = d
        return impact_report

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
