from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define

from ..models.gate_override_result_gate import GateOverrideResultGate
from ..models.gate_override_result_outcome import GateOverrideResultOutcome

if TYPE_CHECKING:
    from ..models.gate_override import GateOverride


T = TypeVar("T", bound="GateOverrideResult")


@_attrs_define
class GateOverrideResult:
    """
    Attributes:
        release_id (UUID):
        gate (GateOverrideResultGate):
        outcome (GateOverrideResultOutcome):
        manifest_digest (str):
        open_ (list[str]):
        overrides (list[GateOverride]):
    """

    release_id: UUID
    gate: GateOverrideResultGate
    outcome: GateOverrideResultOutcome
    manifest_digest: str
    open_: list[str]
    overrides: list[GateOverride]

    def to_dict(self) -> dict[str, Any]:
        release_id = str(self.release_id)

        gate = self.gate.value

        outcome = self.outcome.value

        manifest_digest = self.manifest_digest

        open_ = self.open_

        overrides = []
        for overrides_item_data in self.overrides:
            overrides_item = overrides_item_data.to_dict()
            overrides.append(overrides_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "release_id": release_id,
                "gate": gate,
                "outcome": outcome,
                "manifest_digest": manifest_digest,
                "open": open_,
                "overrides": overrides,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.gate_override import GateOverride

        d = dict(src_dict)
        release_id = UUID(d.pop("release_id"))

        gate = GateOverrideResultGate(d.pop("gate"))

        outcome = GateOverrideResultOutcome(d.pop("outcome"))

        manifest_digest = d.pop("manifest_digest")

        open_ = cast(list[str], d.pop("open"))

        overrides = []
        _overrides = d.pop("overrides")
        for overrides_item_data in _overrides:
            overrides_item = GateOverride.from_dict(overrides_item_data)

            overrides.append(overrides_item)

        gate_override_result = cls(
            release_id=release_id,
            gate=gate,
            outcome=outcome,
            manifest_digest=manifest_digest,
            open_=open_,
            overrides=overrides,
        )

        return gate_override_result
