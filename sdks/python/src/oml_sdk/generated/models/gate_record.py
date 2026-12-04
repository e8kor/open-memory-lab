from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define

from ..models.gate_record_gate import GateRecordGate
from ..models.gate_record_outcome import GateRecordOutcome

if TYPE_CHECKING:
    from ..models.gate_override import GateOverride


T = TypeVar("T", bound="GateRecord")


@_attrs_define
class GateRecord:
    """
    Attributes:
        gate (GateRecordGate):
        outcome (GateRecordOutcome):
        manifest_digest (str):
        detail (Any): Ids and digests only: the run, the report, the failing cases or blocking findings, or why the gate
            is off.
        open_ (list[str]):
        overrides (list[GateOverride]):
    """

    gate: GateRecordGate
    outcome: GateRecordOutcome
    manifest_digest: str
    detail: Any
    open_: list[str]
    overrides: list[GateOverride]

    def to_dict(self) -> dict[str, Any]:
        gate = self.gate.value

        outcome = self.outcome.value

        manifest_digest = self.manifest_digest

        detail = self.detail

        open_ = self.open_

        overrides = []
        for overrides_item_data in self.overrides:
            overrides_item = overrides_item_data.to_dict()
            overrides.append(overrides_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "gate": gate,
                "outcome": outcome,
                "manifest_digest": manifest_digest,
                "detail": detail,
                "open": open_,
                "overrides": overrides,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.gate_override import GateOverride

        d = dict(src_dict)
        gate = GateRecordGate(d.pop("gate"))

        outcome = GateRecordOutcome(d.pop("outcome"))

        manifest_digest = d.pop("manifest_digest")

        detail = d.pop("detail")

        open_ = cast(list[str], d.pop("open"))

        overrides = []
        _overrides = d.pop("overrides")
        for overrides_item_data in _overrides:
            overrides_item = GateOverride.from_dict(overrides_item_data)

            overrides.append(overrides_item)

        gate_record = cls(
            gate=gate,
            outcome=outcome,
            manifest_digest=manifest_digest,
            detail=detail,
            open_=open_,
            overrides=overrides,
        )

        return gate_record
