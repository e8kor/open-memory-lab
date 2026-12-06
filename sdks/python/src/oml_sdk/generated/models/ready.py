from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.ready_deployment_token import ReadyDeploymentToken
from ..models.ready_operator_tokens import ReadyOperatorTokens
from ..models.ready_status import ReadyStatus
from ..models.ready_web_client import ReadyWebClient
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.build import Build
    from ..models.ready_checks import ReadyChecks
    from ..models.ready_scan_type_0 import ReadyScanType0


T = TypeVar("T", bound="Ready")


@_attrs_define
class Ready:
    """
    Attributes:
        status (ReadyStatus):
        checks (ReadyChecks): Per-check detail, e.g. postgres, fork_check.
        oauth_issuer (None | str): The lead's oauth.issuer, or null where connections are off; doctor reads whether
            connections are on here, not from the discovery paths it checks (ADR-0031 d14).
        build (Build): The build that answered (http-api.md "Health"). Times are UTC, YYYY-MM-DDTHH:MM:SSZ; a field
            nothing could supply is the string unknown.
        operator_tokens (ReadyOperatorTokens | Unset): Whether this start wrote the tenants' operator tokens to
            operator.token_dir: written, none (no tenant yet, or a composition that writes none), or failed, which doctor
            names operator.token_unwritten (ADR-0097 d19). No count: the probe answers anyone. Since v0.8.6.
        deployment_token (ReadyDeploymentToken | Unset): Whether this start wrote the deployment token to
            operator.token_dir: written, none (a composition that writes none), or failed, which doctor names
            operator.deployment_token_unwritten (the note of 2026-12-06 on ADR-0097 answer 13). Since v0.9.2.
        web_client (ReadyWebClient | Unset): The client identity oml-web proves when it presents a capacity credential
            (web.client_secret), or none; with none every capacity credential is refused and doctor warns (ADR-0070 d2).
        scan (None | ReadyScanType0 | Unset): The scanner's rule set, how many rules it loaded and whether the personal-
            data rules are on, or null for a server that pins none; doctor's scan line reads it (ADR-0065 d11). Its findings
            are counted on the metrics listener, never here.
    """

    status: ReadyStatus
    checks: ReadyChecks
    oauth_issuer: None | str
    build: Build
    operator_tokens: ReadyOperatorTokens | Unset = UNSET
    deployment_token: ReadyDeploymentToken | Unset = UNSET
    web_client: ReadyWebClient | Unset = UNSET
    scan: None | ReadyScanType0 | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.ready_scan_type_0 import ReadyScanType0

        status = self.status.value

        checks = self.checks.to_dict()

        oauth_issuer: None | str
        oauth_issuer = self.oauth_issuer

        build = self.build.to_dict()

        operator_tokens: str | Unset = UNSET
        if not isinstance(self.operator_tokens, Unset):
            operator_tokens = self.operator_tokens.value

        deployment_token: str | Unset = UNSET
        if not isinstance(self.deployment_token, Unset):
            deployment_token = self.deployment_token.value

        web_client: str | Unset = UNSET
        if not isinstance(self.web_client, Unset):
            web_client = self.web_client.value

        scan: dict[str, Any] | None | Unset
        if isinstance(self.scan, Unset):
            scan = UNSET
        elif isinstance(self.scan, ReadyScanType0):
            scan = self.scan.to_dict()
        else:
            scan = self.scan

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "status": status,
                "checks": checks,
                "oauth_issuer": oauth_issuer,
                "build": build,
            }
        )
        if operator_tokens is not UNSET:
            field_dict["operator_tokens"] = operator_tokens
        if deployment_token is not UNSET:
            field_dict["deployment_token"] = deployment_token
        if web_client is not UNSET:
            field_dict["web_client"] = web_client
        if scan is not UNSET:
            field_dict["scan"] = scan

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.build import Build
        from ..models.ready_checks import ReadyChecks
        from ..models.ready_scan_type_0 import ReadyScanType0

        d = dict(src_dict)
        status = ReadyStatus(d.pop("status"))

        checks = ReadyChecks.from_dict(d.pop("checks"))

        def _parse_oauth_issuer(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        oauth_issuer = _parse_oauth_issuer(d.pop("oauth_issuer"))

        build = Build.from_dict(d.pop("build"))

        _operator_tokens = d.pop("operator_tokens", UNSET)
        operator_tokens: ReadyOperatorTokens | Unset
        if isinstance(_operator_tokens, Unset):
            operator_tokens = UNSET
        else:
            operator_tokens = ReadyOperatorTokens(_operator_tokens)

        _deployment_token = d.pop("deployment_token", UNSET)
        deployment_token: ReadyDeploymentToken | Unset
        if isinstance(_deployment_token, Unset):
            deployment_token = UNSET
        else:
            deployment_token = ReadyDeploymentToken(_deployment_token)

        _web_client = d.pop("web_client", UNSET)
        web_client: ReadyWebClient | Unset
        if isinstance(_web_client, Unset):
            web_client = UNSET
        else:
            web_client = ReadyWebClient(_web_client)

        def _parse_scan(data: object) -> None | ReadyScanType0 | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                scan_type_0 = ReadyScanType0.from_dict(data)

                return scan_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | ReadyScanType0 | Unset, data)

        scan = _parse_scan(d.pop("scan", UNSET))

        ready = cls(
            status=status,
            checks=checks,
            oauth_issuer=oauth_issuer,
            build=build,
            operator_tokens=operator_tokens,
            deployment_token=deployment_token,
            web_client=web_client,
            scan=scan,
        )

        ready.additional_properties = d
        return ready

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
