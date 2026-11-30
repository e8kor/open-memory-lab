from __future__ import annotations

from collections.abc import Mapping
from typing import Any, Self, TypeVar, cast

from attrs import define as _attrs_define

from ..types import UNSET, Unset

T = TypeVar("T", bound="ImportRequest")


@_attrs_define
class ImportRequest:
    """An import of a completed upload (ADR-0084 d15, I4), or a same-server copy of a workspace (d14); exactly one of
    upload_id and from.

        Attributes:
            target (str): An in-progress workspace by id or name, or a bare name the import creates in progress.
            upload_id (str | Unset): A completed upload session of purpose import holding the decrypted bundle; absent with
                from.
            from_ (str | Unset): <workspace> or <workspace>@<label>, the workspace by id or name: a same-server copy of it,
                with no file between (ADR-0084 d14; C1 of 2026-11-30); absent with upload_id. allow_older, expect_key and
                expect_tenant are refused with it. Since v0.9.0.
            dry_run (bool | Unset):  Default: False.
            allow_older (bool | Unset):  Default: False.
            expect_key (None | str | Unset): The source key's fingerprint; required on the first import from a source (R11).
            expect_tenant (None | str | Unset): The source tenant id the bundle must name (R13).
    """

    target: str
    upload_id: str | Unset = UNSET
    from_: str | Unset = UNSET
    dry_run: bool | Unset = False
    allow_older: bool | Unset = False
    expect_key: None | str | Unset = UNSET
    expect_tenant: None | str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        target = self.target

        upload_id = self.upload_id

        from_ = self.from_

        dry_run = self.dry_run

        allow_older = self.allow_older

        expect_key: None | str | Unset
        if isinstance(self.expect_key, Unset):
            expect_key = UNSET
        else:
            expect_key = self.expect_key

        expect_tenant: None | str | Unset
        if isinstance(self.expect_tenant, Unset):
            expect_tenant = UNSET
        else:
            expect_tenant = self.expect_tenant

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "target": target,
            }
        )
        if upload_id is not UNSET:
            field_dict["upload_id"] = upload_id
        if from_ is not UNSET:
            field_dict["from"] = from_
        if dry_run is not UNSET:
            field_dict["dry_run"] = dry_run
        if allow_older is not UNSET:
            field_dict["allow_older"] = allow_older
        if expect_key is not UNSET:
            field_dict["expect_key"] = expect_key
        if expect_tenant is not UNSET:
            field_dict["expect_tenant"] = expect_tenant

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        target = d.pop("target")

        upload_id = d.pop("upload_id", UNSET)

        from_ = d.pop("from", UNSET)

        dry_run = d.pop("dry_run", UNSET)

        allow_older = d.pop("allow_older", UNSET)

        def _parse_expect_key(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        expect_key = _parse_expect_key(d.pop("expect_key", UNSET))

        def _parse_expect_tenant(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        expect_tenant = _parse_expect_tenant(d.pop("expect_tenant", UNSET))

        import_request = cls(
            target=target,
            upload_id=upload_id,
            from_=from_,
            dry_run=dry_run,
            allow_older=allow_older,
            expect_key=expect_key,
            expect_tenant=expect_tenant,
        )

        return import_request
