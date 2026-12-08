from http import HTTPStatus
from typing import Any
from urllib.parse import quote
from uuid import UUID

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.keep_relinked_key_response_200 import KeepRelinkedKeyResponse200
from ...types import UNSET, Response, Unset


def _get_kwargs(
    notice: UUID,
    key: UUID,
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
        "method": "post",
        "url": "/v2/web/notices/{notice}/keys/{key}/keep".format(
            notice=quote(str(notice), safe=""),
            key=quote(str(key), safe=""),
        ),
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | KeepRelinkedKeyResponse200:
    if response.status_code == 200:
        response_200 = KeepRelinkedKeyResponse200.from_dict(response.json())

        return response_200

    if response.status_code == 401:
        response_401 = ErrorEnvelope.from_dict(response.json())

        return response_401

    if response.status_code == 404:
        response_404 = ErrorEnvelope.from_dict(response.json())

        return response_404

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | KeepRelinkedKeyResponse200]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    notice: UUID,
    key: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | KeepRelinkedKeyResponse200]:
    """The successor keeps a key a relinked_keys notice names that is not paused.

     Requires: a key that counts as a recipient of the relinked_keys notice, the successor. Journals
    notice.key_kept; the notice leaves To do once each paused key it names is rotated or revoked and
    each other key revoked or kept (ADR-0097, amendment of 2026-12-05, S8). A paused or revoked key is
    refused request.validation, details.reason paused_or_revoked, since a paused key is rotated or
    revoked, never kept. A notice that is not the person's, or a key it does not name, answers
    access.not_found. No body. Since v0.9.2.

    Args:
        notice (UUID):
        key (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | KeepRelinkedKeyResponse200]
    """

    kwargs = _get_kwargs(
        notice=notice,
        key=key,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    notice: UUID,
    key: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | KeepRelinkedKeyResponse200 | None:
    """The successor keeps a key a relinked_keys notice names that is not paused.

     Requires: a key that counts as a recipient of the relinked_keys notice, the successor. Journals
    notice.key_kept; the notice leaves To do once each paused key it names is rotated or revoked and
    each other key revoked or kept (ADR-0097, amendment of 2026-12-05, S8). A paused or revoked key is
    refused request.validation, details.reason paused_or_revoked, since a paused key is rotated or
    revoked, never kept. A notice that is not the person's, or a key it does not name, answers
    access.not_found. No body. Since v0.9.2.

    Args:
        notice (UUID):
        key (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | KeepRelinkedKeyResponse200
    """

    return sync_detailed(
        notice=notice,
        key=key,
        client=client,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    notice: UUID,
    key: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | KeepRelinkedKeyResponse200]:
    """The successor keeps a key a relinked_keys notice names that is not paused.

     Requires: a key that counts as a recipient of the relinked_keys notice, the successor. Journals
    notice.key_kept; the notice leaves To do once each paused key it names is rotated or revoked and
    each other key revoked or kept (ADR-0097, amendment of 2026-12-05, S8). A paused or revoked key is
    refused request.validation, details.reason paused_or_revoked, since a paused key is rotated or
    revoked, never kept. A notice that is not the person's, or a key it does not name, answers
    access.not_found. No body. Since v0.9.2.

    Args:
        notice (UUID):
        key (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | KeepRelinkedKeyResponse200]
    """

    kwargs = _get_kwargs(
        notice=notice,
        key=key,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    notice: UUID,
    key: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | KeepRelinkedKeyResponse200 | None:
    """The successor keeps a key a relinked_keys notice names that is not paused.

     Requires: a key that counts as a recipient of the relinked_keys notice, the successor. Journals
    notice.key_kept; the notice leaves To do once each paused key it names is rotated or revoked and
    each other key revoked or kept (ADR-0097, amendment of 2026-12-05, S8). A paused or revoked key is
    refused request.validation, details.reason paused_or_revoked, since a paused key is rotated or
    revoked, never kept. A notice that is not the person's, or a key it does not name, answers
    access.not_found. No body. Since v0.9.2.

    Args:
        notice (UUID):
        key (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | KeepRelinkedKeyResponse200
    """

    return (
        await asyncio_detailed(
            notice=notice,
            key=key,
            client=client,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
