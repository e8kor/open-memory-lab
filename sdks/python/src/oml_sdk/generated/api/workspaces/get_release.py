from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.release_view import ReleaseView
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    release: str,
    *,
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
        "method": "get",
        "url": "/v2/workspaces/{workspace}/releases/{release}".format(
            workspace=quote(str(workspace), safe=""),
            release=quote(str(release), safe=""),
        ),
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | ReleaseView:
    if response.status_code == 200:
        response_200 = ReleaseView.from_dict(response.json())

        return response_200

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | ReleaseView]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    workspace: str,
    release: str,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ReleaseView]:
    """One release by its candidate id or its published label, with its manifest, the members that dropped
    out since the cut and its gate records (ADR-0085 d12, D3).

     Requires: reader effective access on the workspace; a candidate is absent to an agent key, and to a
    key linked to a disabled person it is request.validation, details.field release, naming
    person_disabled (ADR-0085 R7, N14; since v0.9.1). degraded names the members demoted, erased, or
    retired or edited by an admin fix since the cut (ADR-0085 d1, O4; B10 of 2026-11-30). gates records
    ADR-0086 d6's five gates: tests and impact are recorded by a gate run and a ratifier's impact report
    against the candidate's digest, and read not_built on a release published before they were built
    (decision 1 of 2026-11-29; A7 of 2026-11-30). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ReleaseView]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        release=release,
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
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | ReleaseView | None:
    """One release by its candidate id or its published label, with its manifest, the members that dropped
    out since the cut and its gate records (ADR-0085 d12, D3).

     Requires: reader effective access on the workspace; a candidate is absent to an agent key, and to a
    key linked to a disabled person it is request.validation, details.field release, naming
    person_disabled (ADR-0085 R7, N14; since v0.9.1). degraded names the members demoted, erased, or
    retired or edited by an admin fix since the cut (ADR-0085 d1, O4; B10 of 2026-11-30). gates records
    ADR-0086 d6's five gates: tests and impact are recorded by a gate run and a ratifier's impact report
    against the candidate's digest, and read not_built on a release published before they were built
    (decision 1 of 2026-11-29; A7 of 2026-11-30). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ReleaseView
    """

    return sync_detailed(
        workspace=workspace,
        release=release,
        client=client,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    release: str,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ReleaseView]:
    """One release by its candidate id or its published label, with its manifest, the members that dropped
    out since the cut and its gate records (ADR-0085 d12, D3).

     Requires: reader effective access on the workspace; a candidate is absent to an agent key, and to a
    key linked to a disabled person it is request.validation, details.field release, naming
    person_disabled (ADR-0085 R7, N14; since v0.9.1). degraded names the members demoted, erased, or
    retired or edited by an admin fix since the cut (ADR-0085 d1, O4; B10 of 2026-11-30). gates records
    ADR-0086 d6's five gates: tests and impact are recorded by a gate run and a ratifier's impact report
    against the candidate's digest, and read not_built on a release published before they were built
    (decision 1 of 2026-11-29; A7 of 2026-11-30). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ReleaseView]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        release=release,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    workspace: str,
    release: str,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | ReleaseView | None:
    """One release by its candidate id or its published label, with its manifest, the members that dropped
    out since the cut and its gate records (ADR-0085 d12, D3).

     Requires: reader effective access on the workspace; a candidate is absent to an agent key, and to a
    key linked to a disabled person it is request.validation, details.field release, naming
    person_disabled (ADR-0085 R7, N14; since v0.9.1). degraded names the members demoted, erased, or
    retired or edited by an admin fix since the cut (ADR-0085 d1, O4; B10 of 2026-11-30). gates records
    ADR-0086 d6's five gates: tests and impact are recorded by a gate run and a ratifier's impact report
    against the candidate's digest, and read not_built on a release published before they were built
    (decision 1 of 2026-11-29; A7 of 2026-11-30). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ReleaseView
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            release=release,
            client=client,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
