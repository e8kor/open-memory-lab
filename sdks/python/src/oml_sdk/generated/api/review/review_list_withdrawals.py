from http import HTTPStatus
from typing import Any

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.review_list_withdrawals_response_200 import (
    ReviewListWithdrawalsResponse200,
)
from ...types import UNSET, Response, Unset


def _get_kwargs(
    *,
    workspace: str | Unset = UNSET,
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

    params["workspace"] = workspace

    params = {k: v for k, v in params.items() if v is not UNSET and v is not None}

    _kwargs: dict[str, Any] = {
        "method": "get",
        "url": "/v2/review/withdrawals",
        "params": params,
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | ReviewListWithdrawalsResponse200:
    if response.status_code == 200:
        response_200 = ReviewListWithdrawalsResponse200.from_dict(response.json())

        return response_200

    if response.status_code == 403:
        response_403 = ErrorEnvelope.from_dict(response.json())

        return response_403

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | ReviewListWithdrawalsResponse200]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    *,
    client: AuthenticatedClient | Client,
    workspace: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ReviewListWithdrawalsResponse200]:
    """The withdrawals that loosened a guardrail and wait for this person to acknowledge them.

     Requires: a person's reviewer key, as GET /v2/review/releases. items are the withdrawn releases on
    workspaces where the key holds reviewer whose withdrawal loosened a guardrail and is not
    acknowledged, and whose withdrawer counts as a person other than this key's, oldest proposal first:
    the Withdrawal alerts group (ADR-0083 d11; ADR-0085 d9). workspace narrows them to that workspace's
    subtree. At most 1,000, with truncated past it. No person is named. Journals nothing. Since v0.9.0.

    Args:
        workspace (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ReviewListWithdrawalsResponse200]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    *,
    client: AuthenticatedClient | Client,
    workspace: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | ReviewListWithdrawalsResponse200 | None:
    """The withdrawals that loosened a guardrail and wait for this person to acknowledge them.

     Requires: a person's reviewer key, as GET /v2/review/releases. items are the withdrawn releases on
    workspaces where the key holds reviewer whose withdrawal loosened a guardrail and is not
    acknowledged, and whose withdrawer counts as a person other than this key's, oldest proposal first:
    the Withdrawal alerts group (ADR-0083 d11; ADR-0085 d9). workspace narrows them to that workspace's
    subtree. At most 1,000, with truncated past it. No person is named. Journals nothing. Since v0.9.0.

    Args:
        workspace (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ReviewListWithdrawalsResponse200
    """

    return sync_detailed(
        client=client,
        workspace=workspace,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    *,
    client: AuthenticatedClient | Client,
    workspace: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ReviewListWithdrawalsResponse200]:
    """The withdrawals that loosened a guardrail and wait for this person to acknowledge them.

     Requires: a person's reviewer key, as GET /v2/review/releases. items are the withdrawn releases on
    workspaces where the key holds reviewer whose withdrawal loosened a guardrail and is not
    acknowledged, and whose withdrawer counts as a person other than this key's, oldest proposal first:
    the Withdrawal alerts group (ADR-0083 d11; ADR-0085 d9). workspace narrows them to that workspace's
    subtree. At most 1,000, with truncated past it. No person is named. Journals nothing. Since v0.9.0.

    Args:
        workspace (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ReviewListWithdrawalsResponse200]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    *,
    client: AuthenticatedClient | Client,
    workspace: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | ReviewListWithdrawalsResponse200 | None:
    """The withdrawals that loosened a guardrail and wait for this person to acknowledge them.

     Requires: a person's reviewer key, as GET /v2/review/releases. items are the withdrawn releases on
    workspaces where the key holds reviewer whose withdrawal loosened a guardrail and is not
    acknowledged, and whose withdrawer counts as a person other than this key's, oldest proposal first:
    the Withdrawal alerts group (ADR-0083 d11; ADR-0085 d9). workspace narrows them to that workspace's
    subtree. At most 1,000, with truncated past it. No person is named. Journals nothing. Since v0.9.0.

    Args:
        workspace (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ReviewListWithdrawalsResponse200
    """

    return (
        await asyncio_detailed(
            client=client,
            workspace=workspace,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
