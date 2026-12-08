from http import HTTPStatus
from typing import Any
from urllib.parse import quote
from uuid import UUID

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.journal_key_run import JournalKeyRun
from ...types import UNSET, Response, Unset


def _get_kwargs(
    run_id: UUID,
    *,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}
    if not isinstance(x_request_id, Unset):
        headers["X-Request-Id"] = x_request_id

    if not isinstance(x_correlation_id, Unset):
        headers["X-Correlation-Id"] = x_correlation_id

    if not isinstance(traceparent, Unset):
        headers["traceparent"] = traceparent

    headers["OML-Operator-Token"] = oml_operator_token

    _kwargs: dict[str, Any] = {
        "method": "get",
        "url": "/v2/operator/journal-key/verify/{run_id}".format(
            run_id=quote(str(run_id), safe=""),
        ),
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | JournalKeyRun:
    if response.status_code == 200:
        response_200 = JournalKeyRun.from_dict(response.json())

        return response_200

    if response.status_code == 401:
        response_401 = ErrorEnvelope.from_dict(response.json())

        return response_401

    if response.status_code == 403:
        response_403 = ErrorEnvelope.from_dict(response.json())

        return response_403

    if response.status_code == 404:
        response_404 = ErrorEnvelope.from_dict(response.json())

        return response_404

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | JournalKeyRun]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    run_id: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> Response[ErrorEnvelope | JournalKeyRun]:
    """One journal check's state and counts.

     Authenticated as operatorJournalKeyVerify is, by the deployment token alone (ADR-0002 d7i). Counts
    only: tenant ids go to the lead's log alone. The lead answers its last 16 runs since it started; any
    other run_id is not_found. Since v0.9.2.

    Args:
        run_id (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | JournalKeyRun]
    """

    kwargs = _get_kwargs(
        run_id=run_id,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        oml_operator_token=oml_operator_token,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    run_id: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> ErrorEnvelope | JournalKeyRun | None:
    """One journal check's state and counts.

     Authenticated as operatorJournalKeyVerify is, by the deployment token alone (ADR-0002 d7i). Counts
    only: tenant ids go to the lead's log alone. The lead answers its last 16 runs since it started; any
    other run_id is not_found. Since v0.9.2.

    Args:
        run_id (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | JournalKeyRun
    """

    return sync_detailed(
        run_id=run_id,
        client=client,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        oml_operator_token=oml_operator_token,
    ).parsed


async def asyncio_detailed(
    run_id: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> Response[ErrorEnvelope | JournalKeyRun]:
    """One journal check's state and counts.

     Authenticated as operatorJournalKeyVerify is, by the deployment token alone (ADR-0002 d7i). Counts
    only: tenant ids go to the lead's log alone. The lead answers its last 16 runs since it started; any
    other run_id is not_found. Since v0.9.2.

    Args:
        run_id (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | JournalKeyRun]
    """

    kwargs = _get_kwargs(
        run_id=run_id,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        oml_operator_token=oml_operator_token,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    run_id: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> ErrorEnvelope | JournalKeyRun | None:
    """One journal check's state and counts.

     Authenticated as operatorJournalKeyVerify is, by the deployment token alone (ADR-0002 d7i). Counts
    only: tenant ids go to the lead's log alone. The lead answers its last 16 runs since it started; any
    other run_id is not_found. Since v0.9.2.

    Args:
        run_id (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | JournalKeyRun
    """

    return (
        await asyncio_detailed(
            run_id=run_id,
            client=client,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            oml_operator_token=oml_operator_token,
        )
    ).parsed
