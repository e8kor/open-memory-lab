from http import HTTPStatus
from typing import Any
from urllib.parse import quote
from uuid import UUID

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.gate_list_proposal import GateListProposal
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    proposal: UUID,
    *,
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
        "url": "/v2/workspaces/{workspace}/gates/{proposal}/reject".format(
            workspace=quote(str(workspace), safe=""),
            proposal=quote(str(proposal), safe=""),
        ),
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | GateListProposal:
    if response.status_code == 200:
        response_200 = GateListProposal.from_dict(response.json())

        return response_200

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | GateListProposal]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    workspace: str,
    proposal: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ErrorEnvelope | GateListProposal]:
    """Reject another person's pending gate-list proposal; the list in force is unchanged (ADR-0086 F1-1).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person other than the proposer's (review.ratifier_is_proposer otherwise); an admin,
    agent or service key is access.verb_ceiling. A proposal no longer pending, or one the workspace does
    not hold, is access.not_found. The chain head is read first. Journals workspace.gates_rejected. A
    resend under the same Idempotency-Key answers the recorded rejection with Idempotency-Replay: true
    (ADR-0070 d5; since the fix round of 2026-12-01). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        proposal (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | GateListProposal]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        proposal=proposal,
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
    proposal: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ErrorEnvelope | GateListProposal | None:
    """Reject another person's pending gate-list proposal; the list in force is unchanged (ADR-0086 F1-1).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person other than the proposer's (review.ratifier_is_proposer otherwise); an admin,
    agent or service key is access.verb_ceiling. A proposal no longer pending, or one the workspace does
    not hold, is access.not_found. The chain head is read first. Journals workspace.gates_rejected. A
    resend under the same Idempotency-Key answers the recorded rejection with Idempotency-Replay: true
    (ADR-0070 d5; since the fix round of 2026-12-01). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        proposal (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | GateListProposal
    """

    return sync_detailed(
        workspace=workspace,
        proposal=proposal,
        client=client,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    proposal: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ErrorEnvelope | GateListProposal]:
    """Reject another person's pending gate-list proposal; the list in force is unchanged (ADR-0086 F1-1).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person other than the proposer's (review.ratifier_is_proposer otherwise); an admin,
    agent or service key is access.verb_ceiling. A proposal no longer pending, or one the workspace does
    not hold, is access.not_found. The chain head is read first. Journals workspace.gates_rejected. A
    resend under the same Idempotency-Key answers the recorded rejection with Idempotency-Replay: true
    (ADR-0070 d5; since the fix round of 2026-12-01). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        proposal (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | GateListProposal]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        proposal=proposal,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    workspace: str,
    proposal: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ErrorEnvelope | GateListProposal | None:
    """Reject another person's pending gate-list proposal; the list in force is unchanged (ADR-0086 F1-1).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person other than the proposer's (review.ratifier_is_proposer otherwise); an admin,
    agent or service key is access.verb_ceiling. A proposal no longer pending, or one the workspace does
    not hold, is access.not_found. The chain head is read first. Journals workspace.gates_rejected. A
    resend under the same Idempotency-Key answers the recorded rejection with Idempotency-Replay: true
    (ADR-0070 d5; since the fix round of 2026-12-01). Since v0.9.0.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        proposal (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | GateListProposal
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            proposal=proposal,
            client=client,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            idempotency_key=idempotency_key,
        )
    ).parsed
