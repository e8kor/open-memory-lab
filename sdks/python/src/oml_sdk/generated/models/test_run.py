from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

if TYPE_CHECKING:
    from ..models.test_run_cases_item import TestRunCasesItem


T = TypeVar("T", bound="TestRun")


@_attrs_define
class TestRun:
    """A test run with its full result (ADR-0086 d2, d3, d5). Since v0.9.0.

    Attributes:
        run_id (UUID):
        workspace_id (UUID):
        against (str):
        release_id (None | UUID):
        target_digest (str):
        scope_digest (str):
        server_version (str):
        gate (bool):
        advisory (bool):
        created_at (str):
        passed (int):
        failed (int):
        cases (list[TestRunCasesItem]):
    """

    run_id: UUID
    workspace_id: UUID
    against: str
    release_id: None | UUID
    target_digest: str
    scope_digest: str
    server_version: str
    gate: bool
    advisory: bool
    created_at: str
    passed: int
    failed: int
    cases: list[TestRunCasesItem]

    def to_dict(self) -> dict[str, Any]:
        run_id = str(self.run_id)

        workspace_id = str(self.workspace_id)

        against = self.against

        release_id: None | str
        if isinstance(self.release_id, UUID):
            release_id = str(self.release_id)
        else:
            release_id = self.release_id

        target_digest = self.target_digest

        scope_digest = self.scope_digest

        server_version = self.server_version

        gate = self.gate

        advisory = self.advisory

        created_at = self.created_at

        passed = self.passed

        failed = self.failed

        cases = []
        for cases_item_data in self.cases:
            cases_item = cases_item_data.to_dict()
            cases.append(cases_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "run_id": run_id,
                "workspace_id": workspace_id,
                "against": against,
                "release_id": release_id,
                "target_digest": target_digest,
                "scope_digest": scope_digest,
                "server_version": server_version,
                "gate": gate,
                "advisory": advisory,
                "created_at": created_at,
                "passed": passed,
                "failed": failed,
                "cases": cases,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.test_run_cases_item import TestRunCasesItem

        d = dict(src_dict)
        run_id = UUID(d.pop("run_id"))

        workspace_id = UUID(d.pop("workspace_id"))

        against = d.pop("against")

        def _parse_release_id(data: object) -> None | UUID:
            if data is None:
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                release_id_type_0 = UUID(data)

                return release_id_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | UUID, data)

        release_id = _parse_release_id(d.pop("release_id"))

        target_digest = d.pop("target_digest")

        scope_digest = d.pop("scope_digest")

        server_version = d.pop("server_version")

        gate = d.pop("gate")

        advisory = d.pop("advisory")

        created_at = d.pop("created_at")

        passed = d.pop("passed")

        failed = d.pop("failed")

        cases = []
        _cases = d.pop("cases")
        for cases_item_data in _cases:
            cases_item = TestRunCasesItem.from_dict(cases_item_data)

            cases.append(cases_item)

        test_run = cls(
            run_id=run_id,
            workspace_id=workspace_id,
            against=against,
            release_id=release_id,
            target_digest=target_digest,
            scope_digest=scope_digest,
            server_version=server_version,
            gate=gate,
            advisory=advisory,
            created_at=created_at,
            passed=passed,
            failed=failed,
            cases=cases,
        )

        return test_run
