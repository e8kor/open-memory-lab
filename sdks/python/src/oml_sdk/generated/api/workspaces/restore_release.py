from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.restore_release_body import RestoreReleaseBody
from ...models.restore_release_response_200 import RestoreReleaseResponse200
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    *,
    body: RestoreReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}
    if not isinstance(x_request_id, Unset):
        headers["X-Request-Id"] = x_request_id

    if not isinstance(x_correlation_id, Unset):
        headers["X-Correlation-Id"] = x_correlation_id

    if not isinstance(traceparent, Unset):
        headers["traceparent"] = traceparent

    if not isinstance(idempotency_key, Unset):
        headers["Idempotency-Key"] = idempotency_key

    _kwargs: dict[str, Any] = {
        "method": "post",
        "url": "/v2/workspaces/{workspace}/restore".format(
            workspace=quote(str(workspace), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | RestoreReleaseResponse200:
    if response.status_code == 200:
        response_200 = RestoreReleaseResponse200.from_dict(response.json())

        return response_200

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | RestoreReleaseResponse200]:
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
    body: RestoreReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ErrorEnvelope | RestoreReleaseResponse200]:
    """Write, as the caller's own held writes, what returns the workspace's subtree to a published release
    (ADR-0085 d11).

     Requires: a person's key (used_by person) that is not an admin's and reads the workspace, and what a
    supersession needs for each write (a key without the reviewer role supersedes only its own claims,
    access.author_only). For the published or withdrawn release whose label is to, writes a held
    supersession back to the release's text for every member whose claim's promoted tip now differs, and
    a held retirement for every promoted claim key of the subtree the release did not have; each is
    reviewed and cut like any change, and nothing served changes. A supersession re-sends the release
    version's kind, guardrail severity and rule, kind fields, title, format, anchor and valid time with
    its text. A claim whose tip is not promoted (reason not_promoted), whose release version is erased
    (erased), and a key of a vocabulary kind, which is never retired (vocabulary), are skipped and
    named. Every write commits in one transaction after the head read that precedes its reads: one
    refused write, a frozen workspace or one the key may not write, refuses the restore and writes none
    (the reading of 2026-12-01). Each write is idempotent on the release and the version it supersedes
    (decision 13 of 2026-11-29). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):
        body (RestoreReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | RestoreReleaseResponse200]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: RestoreReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ErrorEnvelope | RestoreReleaseResponse200 | None:
    """Write, as the caller's own held writes, what returns the workspace's subtree to a published release
    (ADR-0085 d11).

     Requires: a person's key (used_by person) that is not an admin's and reads the workspace, and what a
    supersession needs for each write (a key without the reviewer role supersedes only its own claims,
    access.author_only). For the published or withdrawn release whose label is to, writes a held
    supersession back to the release's text for every member whose claim's promoted tip now differs, and
    a held retirement for every promoted claim key of the subtree the release did not have; each is
    reviewed and cut like any change, and nothing served changes. A supersession re-sends the release
    version's kind, guardrail severity and rule, kind fields, title, format, anchor and valid time with
    its text. A claim whose tip is not promoted (reason not_promoted), whose release version is erased
    (erased), and a key of a vocabulary kind, which is never retired (vocabulary), are skipped and
    named. Every write commits in one transaction after the head read that precedes its reads: one
    refused write, a frozen workspace or one the key may not write, refuses the restore and writes none
    (the reading of 2026-12-01). Each write is idempotent on the release and the version it supersedes
    (decision 13 of 2026-11-29). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):
        body (RestoreReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | RestoreReleaseResponse200
    """

    return sync_detailed(
        workspace=workspace,
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: RestoreReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ErrorEnvelope | RestoreReleaseResponse200]:
    """Write, as the caller's own held writes, what returns the workspace's subtree to a published release
    (ADR-0085 d11).

     Requires: a person's key (used_by person) that is not an admin's and reads the workspace, and what a
    supersession needs for each write (a key without the reviewer role supersedes only its own claims,
    access.author_only). For the published or withdrawn release whose label is to, writes a held
    supersession back to the release's text for every member whose claim's promoted tip now differs, and
    a held retirement for every promoted claim key of the subtree the release did not have; each is
    reviewed and cut like any change, and nothing served changes. A supersession re-sends the release
    version's kind, guardrail severity and rule, kind fields, title, format, anchor and valid time with
    its text. A claim whose tip is not promoted (reason not_promoted), whose release version is erased
    (erased), and a key of a vocabulary kind, which is never retired (vocabulary), are skipped and
    named. Every write commits in one transaction after the head read that precedes its reads: one
    refused write, a frozen workspace or one the key may not write, refuses the restore and writes none
    (the reading of 2026-12-01). Each write is idempotent on the release and the version it supersedes
    (decision 13 of 2026-11-29). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):
        body (RestoreReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | RestoreReleaseResponse200]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: RestoreReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ErrorEnvelope | RestoreReleaseResponse200 | None:
    """Write, as the caller's own held writes, what returns the workspace's subtree to a published release
    (ADR-0085 d11).

     Requires: a person's key (used_by person) that is not an admin's and reads the workspace, and what a
    supersession needs for each write (a key without the reviewer role supersedes only its own claims,
    access.author_only). For the published or withdrawn release whose label is to, writes a held
    supersession back to the release's text for every member whose claim's promoted tip now differs, and
    a held retirement for every promoted claim key of the subtree the release did not have; each is
    reviewed and cut like any change, and nothing served changes. A supersession re-sends the release
    version's kind, guardrail severity and rule, kind fields, title, format, anchor and valid time with
    its text. A claim whose tip is not promoted (reason not_promoted), whose release version is erased
    (erased), and a key of a vocabulary kind, which is never retired (vocabulary), are skipped and
    named. Every write commits in one transaction after the head read that precedes its reads: one
    refused write, a frozen workspace or one the key may not write, refuses the restore and writes none
    (the reading of 2026-12-01). Each write is idempotent on the release and the version it supersedes
    (decision 13 of 2026-11-29). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):
        body (RestoreReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | RestoreReleaseResponse200
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            idempotency_key=idempotency_key,
        )
    ).parsed
