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
    *,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}
    if not isinstance(x_request_id, Unset):
        headers["X-Request-Id"] = x_request_id

    if not isinstance(x_correlation_id, Unset):
        headers["X-Correlation-Id"] = x_correlation_id

    if not isinstance(traceparent, Unset):
        headers["traceparent"] = traceparent

    headers["Idempotency-Key"] = idempotency_key

    _kwargs: dict[str, Any] = {
        "method": "post",
        "url": "/v2/workspaces/{workspace}/releases".format(
            workspace=quote(str(workspace), safe=""),
        ),
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | ReleaseView:
    if response.status_code == 201:
        response_201 = ReleaseView.from_dict(response.json())

        return response_201

    if response.status_code == 415:
        response_415 = ErrorEnvelope.from_dict(response.json())

        return response_415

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
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[ErrorEnvelope | ReleaseView]:
    """One person cuts a release candidate of the workspace's subtree, named by an id, with no label
    (ADR-0085 d1, d3, D3).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The manifest is every claim key's promoted tip in the subtree, retirements left
    out, fixed at the cut; its digest and the breaking items against the latest published release are
    signed in workspace.release_proposed. Refused workspace.release_refused with details.reason
    user_root, crosses_in_progress, unconfirmed_fix, same_user_only or scan (a member draws a veto or a
    hold on its re-scan, gate 1 of ADR-0086 d6), details.members naming each member it refuses for.
    Since v0.9.0.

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
        idempotency_key (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ReleaseView]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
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
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | ReleaseView | None:
    """One person cuts a release candidate of the workspace's subtree, named by an id, with no label
    (ADR-0085 d1, d3, D3).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The manifest is every claim key's promoted tip in the subtree, retirements left
    out, fixed at the cut; its digest and the breaking items against the latest published release are
    signed in workspace.release_proposed. Refused workspace.release_refused with details.reason
    user_root, crosses_in_progress, unconfirmed_fix, same_user_only or scan (a member draws a veto or a
    hold on its re-scan, gate 1 of ADR-0086 d6), details.members naming each member it refuses for.
    Since v0.9.0.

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
        idempotency_key (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ReleaseView
    """

    return sync_detailed(
        workspace=workspace,
        client=client,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[ErrorEnvelope | ReleaseView]:
    """One person cuts a release candidate of the workspace's subtree, named by an id, with no label
    (ADR-0085 d1, d3, D3).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The manifest is every claim key's promoted tip in the subtree, retirements left
    out, fixed at the cut; its digest and the breaking items against the latest published release are
    signed in workspace.release_proposed. Refused workspace.release_refused with details.reason
    user_root, crosses_in_progress, unconfirmed_fix, same_user_only or scan (a member draws a veto or a
    hold on its re-scan, gate 1 of ADR-0086 d6), details.members naming each member it refuses for.
    Since v0.9.0.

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
        idempotency_key (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ReleaseView]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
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
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | ReleaseView | None:
    """One person cuts a release candidate of the workspace's subtree, named by an id, with no label
    (ADR-0085 d1, d3, D3).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The manifest is every claim key's promoted tip in the subtree, retirements left
    out, fixed at the cut; its digest and the breaking items against the latest published release are
    signed in workspace.release_proposed. Refused workspace.release_refused with details.reason
    user_root, crosses_in_progress, unconfirmed_fix, same_user_only or scan (a member draws a veto or a
    hold on its re-scan, gate 1 of ADR-0086 d6), details.members naming each member it refuses for.
    Since v0.9.0.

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
        idempotency_key (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ReleaseView
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            client=client,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            idempotency_key=idempotency_key,
        )
    ).parsed
