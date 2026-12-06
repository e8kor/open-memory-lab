from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar
from uuid import UUID

from attrs import define as _attrs_define

T = TypeVar("T", bound="OperatorJournalKeyVerifyResponse202")


@_attrs_define
class OperatorJournalKeyVerifyResponse202:
    """
    Attributes:
        run_id (UUID):
    """

    run_id: UUID

    def to_dict(self) -> dict[str, Any]:
        run_id = str(self.run_id)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "run_id": run_id,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        run_id = UUID(d.pop("run_id"))

        operator_journal_key_verify_response_202 = cls(
            run_id=run_id,
        )

        return operator_journal_key_verify_response_202
