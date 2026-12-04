from http import HTTPStatus
from typing import Any
from urllib.parse import quote
from uuid import UUID

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.get_impact_report_baseline import GetImpactReportBaseline
from ...models.impact_report import ImpactReport
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    *,
    candidate: UUID,
    baseline: GetImpactReportBaseline | Unset = UNSET,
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

    params: dict[str, Any] = {}

    json_candidate = str(candidate)
    params["candidate"] = json_candidate

    json_baseline: str | Unset = UNSET
    if not isinstance(baseline, Unset):
        json_baseline = baseline.value

    params["baseline"] = json_baseline

    params = {k: v for k, v in params.items() if v is not UNSET and v is not None}

    _kwargs: dict[str, Any] = {
        "method": "get",
        "url": "/v2/workspaces/{workspace}/impact".format(
            workspace=quote(str(workspace), safe=""),
        ),
        "params": params,
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | ImpactReport:
    if response.status_code == 200:
        response_200 = ImpactReport.from_dict(response.json())

        return response_200

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | ImpactReport]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    candidate: UUID,
    baseline: GetImpactReportBaseline | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ImpactReport]:
    """What a candidate release changes for the workspaces that receive it, under the caller's own reads
    (ADR-0087).

     Requires: a person's or a service key that reads the workspace; an agent key never reads a candidate
    (access.not_found), and a key linked to a disabled person is request.validation, details.field
    candidate, naming person_disabled (ADR-0085 R7, N14; since v0.9.1). The report covers only the
    workspaces this key reads and never mentions others, not even as a count (d1). It is cached per
    candidate digest and read scope; computed afresh, it is journalled workspace.impact_report with its
    digests and no claim text, and computed under a key that may publish the candidate it records gate 4
    for the digest, keeping every finding still open on the recorded gate when computed under another
    read scope. A cached report's header names the reading key. While the fork check has failed it is
    system.unavailable, as a write is. A candidate no longer proposed is workspace.release_refused,
    details.reason state. Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        candidate (UUID):
        baseline (GetImpactReportBaseline | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ImpactReport]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        candidate=candidate,
        baseline=baseline,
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
    *,
    client: AuthenticatedClient | Client,
    candidate: UUID,
    baseline: GetImpactReportBaseline | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | ImpactReport | None:
    """What a candidate release changes for the workspaces that receive it, under the caller's own reads
    (ADR-0087).

     Requires: a person's or a service key that reads the workspace; an agent key never reads a candidate
    (access.not_found), and a key linked to a disabled person is request.validation, details.field
    candidate, naming person_disabled (ADR-0085 R7, N14; since v0.9.1). The report covers only the
    workspaces this key reads and never mentions others, not even as a count (d1). It is cached per
    candidate digest and read scope; computed afresh, it is journalled workspace.impact_report with its
    digests and no claim text, and computed under a key that may publish the candidate it records gate 4
    for the digest, keeping every finding still open on the recorded gate when computed under another
    read scope. A cached report's header names the reading key. While the fork check has failed it is
    system.unavailable, as a write is. A candidate no longer proposed is workspace.release_refused,
    details.reason state. Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        candidate (UUID):
        baseline (GetImpactReportBaseline | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ImpactReport
    """

    return sync_detailed(
        workspace=workspace,
        client=client,
        candidate=candidate,
        baseline=baseline,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    candidate: UUID,
    baseline: GetImpactReportBaseline | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ImpactReport]:
    """What a candidate release changes for the workspaces that receive it, under the caller's own reads
    (ADR-0087).

     Requires: a person's or a service key that reads the workspace; an agent key never reads a candidate
    (access.not_found), and a key linked to a disabled person is request.validation, details.field
    candidate, naming person_disabled (ADR-0085 R7, N14; since v0.9.1). The report covers only the
    workspaces this key reads and never mentions others, not even as a count (d1). It is cached per
    candidate digest and read scope; computed afresh, it is journalled workspace.impact_report with its
    digests and no claim text, and computed under a key that may publish the candidate it records gate 4
    for the digest, keeping every finding still open on the recorded gate when computed under another
    read scope. A cached report's header names the reading key. While the fork check has failed it is
    system.unavailable, as a write is. A candidate no longer proposed is workspace.release_refused,
    details.reason state. Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        candidate (UUID):
        baseline (GetImpactReportBaseline | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ImpactReport]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        candidate=candidate,
        baseline=baseline,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    candidate: UUID,
    baseline: GetImpactReportBaseline | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | ImpactReport | None:
    """What a candidate release changes for the workspaces that receive it, under the caller's own reads
    (ADR-0087).

     Requires: a person's or a service key that reads the workspace; an agent key never reads a candidate
    (access.not_found), and a key linked to a disabled person is request.validation, details.field
    candidate, naming person_disabled (ADR-0085 R7, N14; since v0.9.1). The report covers only the
    workspaces this key reads and never mentions others, not even as a count (d1). It is cached per
    candidate digest and read scope; computed afresh, it is journalled workspace.impact_report with its
    digests and no claim text, and computed under a key that may publish the candidate it records gate 4
    for the digest, keeping every finding still open on the recorded gate when computed under another
    read scope. A cached report's header names the reading key. While the fork check has failed it is
    system.unavailable, as a write is. A candidate no longer proposed is workspace.release_refused,
    details.reason state. Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        candidate (UUID):
        baseline (GetImpactReportBaseline | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ImpactReport
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            client=client,
            candidate=candidate,
            baseline=baseline,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
