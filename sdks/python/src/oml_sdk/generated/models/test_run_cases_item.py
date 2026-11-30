from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.test_run_cases_item_outcome import TestRunCasesItemOutcome
from ..models.test_run_cases_item_shape_type_1 import TestRunCasesItemShapeType1
from ..models.test_run_cases_item_shape_type_2_type_1 import (
    TestRunCasesItemShapeType2Type1,
)
from ..models.test_run_cases_item_shape_type_3_type_1 import (
    TestRunCasesItemShapeType3Type1,
)

T = TypeVar("T", bound="TestRunCasesItem")


@_attrs_define
class TestRunCasesItem:
    """
    Attributes:
        claim_key (str):
        artifact_id (UUID):
        version (int):
        workspace_id (UUID):
        shape (None | TestRunCasesItemShapeType1 | TestRunCasesItemShapeType2Type1 | TestRunCasesItemShapeType3Type1):
        outcome (TestRunCasesItemOutcome):
        detail (Any): What the case saw: the claim keys served, the decision, the shadows, the unresolved links, or why
            it failed.
    """

    claim_key: str
    artifact_id: UUID
    version: int
    workspace_id: UUID
    shape: (
        None
        | TestRunCasesItemShapeType1
        | TestRunCasesItemShapeType2Type1
        | TestRunCasesItemShapeType3Type1
    )
    outcome: TestRunCasesItemOutcome
    detail: Any

    def to_dict(self) -> dict[str, Any]:
        claim_key = self.claim_key

        artifact_id = str(self.artifact_id)

        version = self.version

        workspace_id = str(self.workspace_id)

        shape: None | str
        if (
            isinstance(self.shape, TestRunCasesItemShapeType1)
            or isinstance(self.shape, TestRunCasesItemShapeType2Type1)
            or isinstance(self.shape, TestRunCasesItemShapeType3Type1)
        ):
            shape = self.shape.value
        else:
            shape = self.shape

        outcome = self.outcome.value

        detail = self.detail

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "claim_key": claim_key,
                "artifact_id": artifact_id,
                "version": version,
                "workspace_id": workspace_id,
                "shape": shape,
                "outcome": outcome,
                "detail": detail,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        claim_key = d.pop("claim_key")

        artifact_id = UUID(d.pop("artifact_id"))

        version = d.pop("version")

        workspace_id = UUID(d.pop("workspace_id"))

        def _parse_shape(
            data: object,
        ) -> (
            None
            | TestRunCasesItemShapeType1
            | TestRunCasesItemShapeType2Type1
            | TestRunCasesItemShapeType3Type1
        ):
            if data is None:
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                shape_type_1 = TestRunCasesItemShapeType1(data)

                return shape_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            try:
                if not isinstance(data, str):
                    raise TypeError()
                shape_type_2_type_1 = TestRunCasesItemShapeType2Type1(data)

                return shape_type_2_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            try:
                if not isinstance(data, str):
                    raise TypeError()
                shape_type_3_type_1 = TestRunCasesItemShapeType3Type1(data)

                return shape_type_3_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(
                None
                | TestRunCasesItemShapeType1
                | TestRunCasesItemShapeType2Type1
                | TestRunCasesItemShapeType3Type1,
                data,
            )

        shape = _parse_shape(d.pop("shape"))

        outcome = TestRunCasesItemOutcome(d.pop("outcome"))

        detail = d.pop("detail")

        test_run_cases_item = cls(
            claim_key=claim_key,
            artifact_id=artifact_id,
            version=version,
            workspace_id=workspace_id,
            shape=shape,
            outcome=outcome,
            detail=detail,
        )

        return test_run_cases_item
