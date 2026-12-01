from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.release import Release
from ...models.withdraw_release_body import WithdrawReleaseBody
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    release: str,
    *,
    body: WithdrawReleaseBody,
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
        "url": "/v2/workspaces/{workspace}/releases/{release}/withdraw".format(
            workspace=quote(str(workspace), safe=""),
            release=quote(str(release), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | Release:
    if response.status_code == 200:
        response_200 = Release.from_dict(response.json())

        return response_200

    if response.status_code == 415:
        response_415 = ErrorEnvelope.from_dict(response.json())

        return response_415

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | Release]:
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
    body: WithdrawReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ErrorEnvelope | Release]:
    """One person withdraws a published release; latest readers read the previous one on their next request
    (ADR-0085 d9).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The release keeps its label and stays listed. loosens_guardrail is true when the
    previous release lacks a guardrail or a skill this one holds or holds a guardrail at a lower
    severity; the doctor then alerts until another person acknowledges it. A release that is not
    published is workspace.release_refused, details.reason state. Journals workspace.release_withdrawn.
    Since v0.9.0.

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
        idempotency_key (str | Unset):
        body (WithdrawReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | Release]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        release=release,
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
    release: str,
    *,
    client: AuthenticatedClient | Client,
    body: WithdrawReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ErrorEnvelope | Release | None:
    """One person withdraws a published release; latest readers read the previous one on their next request
    (ADR-0085 d9).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The release keeps its label and stays listed. loosens_guardrail is true when the
    previous release lacks a guardrail or a skill this one holds or holds a guardrail at a lower
    severity; the doctor then alerts until another person acknowledges it. A release that is not
    published is workspace.release_refused, details.reason state. Journals workspace.release_withdrawn.
    Since v0.9.0.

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
        idempotency_key (str | Unset):
        body (WithdrawReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | Release
    """

    return sync_detailed(
        workspace=workspace,
        release=release,
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    release: str,
    *,
    client: AuthenticatedClient | Client,
    body: WithdrawReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ErrorEnvelope | Release]:
    """One person withdraws a published release; latest readers read the previous one on their next request
    (ADR-0085 d9).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The release keeps its label and stays listed. loosens_guardrail is true when the
    previous release lacks a guardrail or a skill this one holds or holds a guardrail at a lower
    severity; the doctor then alerts until another person acknowledges it. A release that is not
    published is workspace.release_refused, details.reason state. Journals workspace.release_withdrawn.
    Since v0.9.0.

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
        idempotency_key (str | Unset):
        body (WithdrawReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | Release]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        release=release,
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
    release: str,
    *,
    client: AuthenticatedClient | Client,
    body: WithdrawReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ErrorEnvelope | Release | None:
    """One person withdraws a published release; latest readers read the previous one on their next request
    (ADR-0085 d9).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The release keeps its label and stays listed. loosens_guardrail is true when the
    previous release lacks a guardrail or a skill this one holds or holds a guardrail at a lower
    severity; the doctor then alerts until another person acknowledges it. A release that is not
    published is workspace.release_refused, details.reason state. Journals workspace.release_withdrawn.
    Since v0.9.0.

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
        idempotency_key (str | Unset):
        body (WithdrawReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | Release
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            release=release,
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            idempotency_key=idempotency_key,
        )
    ).parsed
