from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define

if TYPE_CHECKING:
    from ..models.journal_key_run import JournalKeyRun
    from ..models.operator_journal_key_response_200_chains import (
        OperatorJournalKeyResponse200Chains,
    )
    from ..models.operator_journal_key_response_200_checkpoints import (
        OperatorJournalKeyResponse200Checkpoints,
    )


T = TypeVar("T", bound="OperatorJournalKeyResponse200")


@_attrs_define
class OperatorJournalKeyResponse200:
    """
    Attributes:
        key_id (str): The running key's fingerprint.
        public_key (str): The running key, 64 hex characters.
        writes_open (bool):
        chains (OperatorJournalKeyResponse200Chains):
        detail (None | str):
        checkpoints (OperatorJournalKeyResponse200Checkpoints):
        last_run (JournalKeyRun | None):
    """

    key_id: str
    public_key: str
    writes_open: bool
    chains: OperatorJournalKeyResponse200Chains
    detail: None | str
    checkpoints: OperatorJournalKeyResponse200Checkpoints
    last_run: JournalKeyRun | None

    def to_dict(self) -> dict[str, Any]:
        from ..models.journal_key_run import JournalKeyRun

        key_id = self.key_id

        public_key = self.public_key

        writes_open = self.writes_open

        chains = self.chains.to_dict()

        detail: None | str
        detail = self.detail

        checkpoints = self.checkpoints.to_dict()

        last_run: dict[str, Any] | None
        if isinstance(self.last_run, JournalKeyRun):
            last_run = self.last_run.to_dict()
        else:
            last_run = self.last_run

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "key_id": key_id,
                "public_key": public_key,
                "writes_open": writes_open,
                "chains": chains,
                "detail": detail,
                "checkpoints": checkpoints,
                "last_run": last_run,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.journal_key_run import JournalKeyRun
        from ..models.operator_journal_key_response_200_chains import (
            OperatorJournalKeyResponse200Chains,
        )
        from ..models.operator_journal_key_response_200_checkpoints import (
            OperatorJournalKeyResponse200Checkpoints,
        )

        d = dict(src_dict)
        key_id = d.pop("key_id")

        public_key = d.pop("public_key")

        writes_open = d.pop("writes_open")

        chains = OperatorJournalKeyResponse200Chains.from_dict(d.pop("chains"))

        def _parse_detail(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        detail = _parse_detail(d.pop("detail"))

        checkpoints = OperatorJournalKeyResponse200Checkpoints.from_dict(
            d.pop("checkpoints")
        )

        def _parse_last_run(data: object) -> JournalKeyRun | None:
            if data is None:
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                last_run_type_0 = JournalKeyRun.from_dict(data)

                return last_run_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(JournalKeyRun | None, data)

        last_run = _parse_last_run(d.pop("last_run"))

        operator_journal_key_response_200 = cls(
            key_id=key_id,
            public_key=public_key,
            writes_open=writes_open,
            chains=chains,
            detail=detail,
            checkpoints=checkpoints,
            last_run=last_run,
        )

        return operator_journal_key_response_200
