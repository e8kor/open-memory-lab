from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.gate_override_result import GateOverrideResult
from ...models.override_release_gate_body import OverrideReleaseGateBody
from ...models.override_release_gate_gate import OverrideReleaseGateGate
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    release: str,
    gate: OverrideReleaseGateGate,
    *,
    body: OverrideReleaseGateBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}
    if not isinstance(x_request_id, Unset):
        headers["X-Request-Id"] = x_request_id

    if not isinstance(x_correlation_id, Unset):
        headers["X-Correlation-Id"] = x_correlation_id

    if not isinstance(traceparent, Unset):
        headers["traceparent"] = traceparent

    _kwargs: dict[str, Any] = {
        "method": "post",
        "url": "/v2/workspaces/{workspace}/releases/{release}/gates/{gate}/override".format(
            workspace=quote(str(workspace), safe=""),
            release=quote(str(release), safe=""),
            gate=quote(str(gate), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | GateOverrideResult:
    if response.status_code == 200:
        response_200 = GateOverrideResult.from_dict(response.json())

        return response_200

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | GateOverrideResult]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    workspace: str,
    release: str,
    gate: OverrideReleaseGateGate,
    *,
    client: AuthenticatedClient | Client,
    body: OverrideReleaseGateBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | GateOverrideResult]:
    """A ratifier waives one case or finding of gate 3 or 4 (ADR-0086 d6).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that may
    publish the release; the proposer's own key, a key of the proposer's person, and agent, admin and
    service keys are gate.override_not_ratifier. scan and review have no override and publish is the
    person's act: request.validation, details.field gate. tests takes case, the claim key of one failing
    case of the gate run recorded for the candidate's digest; impact takes finding, the id of one
    blocking finding of the report recorded under a ratifier's key; anything else, a gate not recorded,
    recorded not_built or off, and an item that is not open are request.validation naming the field. The
    reason is required, stored in clear and scanned. A candidate no longer proposed is
    workspace.release_refused, details.reason state. Journals workspace.gate_override. Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        gate (OverrideReleaseGateGate):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (OverrideReleaseGateBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | GateOverrideResult]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        release=release,
        gate=gate,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    workspace: str,
    release: str,
    gate: OverrideReleaseGateGate,
    *,
    client: AuthenticatedClient | Client,
    body: OverrideReleaseGateBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | GateOverrideResult | None:
    """A ratifier waives one case or finding of gate 3 or 4 (ADR-0086 d6).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that may
    publish the release; the proposer's own key, a key of the proposer's person, and agent, admin and
    service keys are gate.override_not_ratifier. scan and review have no override and publish is the
    person's act: request.validation, details.field gate. tests takes case, the claim key of one failing
    case of the gate run recorded for the candidate's digest; impact takes finding, the id of one
    blocking finding of the report recorded under a ratifier's key; anything else, a gate not recorded,
    recorded not_built or off, and an item that is not open are request.validation naming the field. The
    reason is required, stored in clear and scanned. A candidate no longer proposed is
    workspace.release_refused, details.reason state. Journals workspace.gate_override. Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        gate (OverrideReleaseGateGate):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (OverrideReleaseGateBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | GateOverrideResult
    """

    return sync_detailed(
        workspace=workspace,
        release=release,
        gate=gate,
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    release: str,
    gate: OverrideReleaseGateGate,
    *,
    client: AuthenticatedClient | Client,
    body: OverrideReleaseGateBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | GateOverrideResult]:
    """A ratifier waives one case or finding of gate 3 or 4 (ADR-0086 d6).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that may
    publish the release; the proposer's own key, a key of the proposer's person, and agent, admin and
    service keys are gate.override_not_ratifier. scan and review have no override and publish is the
    person's act: request.validation, details.field gate. tests takes case, the claim key of one failing
    case of the gate run recorded for the candidate's digest; impact takes finding, the id of one
    blocking finding of the report recorded under a ratifier's key; anything else, a gate not recorded,
    recorded not_built or off, and an item that is not open are request.validation naming the field. The
    reason is required, stored in clear and scanned. A candidate no longer proposed is
    workspace.release_refused, details.reason state. Journals workspace.gate_override. Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        gate (OverrideReleaseGateGate):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (OverrideReleaseGateBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | GateOverrideResult]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        release=release,
        gate=gate,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    workspace: str,
    release: str,
    gate: OverrideReleaseGateGate,
    *,
    client: AuthenticatedClient | Client,
    body: OverrideReleaseGateBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | GateOverrideResult | None:
    """A ratifier waives one case or finding of gate 3 or 4 (ADR-0086 d6).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that may
    publish the release; the proposer's own key, a key of the proposer's person, and agent, admin and
    service keys are gate.override_not_ratifier. scan and review have no override and publish is the
    person's act: request.validation, details.field gate. tests takes case, the claim key of one failing
    case of the gate run recorded for the candidate's digest; impact takes finding, the id of one
    blocking finding of the report recorded under a ratifier's key; anything else, a gate not recorded,
    recorded not_built or off, and an item that is not open are request.validation naming the field. The
    reason is required, stored in clear and scanned. A candidate no longer proposed is
    workspace.release_refused, details.reason state. Journals workspace.gate_override. Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        gate (OverrideReleaseGateGate):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (OverrideReleaseGateBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | GateOverrideResult
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            release=release,
            gate=gate,
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
