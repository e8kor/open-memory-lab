from http import HTTPStatus
from typing import Any
from urllib.parse import quote
from uuid import UUID

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.release_view import ReleaseView
from ...types import UNSET, Response, Unset


def _get_kwargs(
    release: UUID,
    *,
    reason: str,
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

    params["reason"] = reason

    params = {k: v for k, v in params.items() if v is not UNSET and v is not None}

    _kwargs: dict[str, Any] = {
        "method": "get",
        "url": "/v2/admin/releases/{release}".format(
            release=quote(str(release), safe=""),
        ),
        "params": params,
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
    release: UUID,
    *,
    client: AuthenticatedClient | Client,
    reason: str,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ReleaseView]:
    """One release of the tenant by its id, with its manifest, overlays and gate records, read with a
    reason (ADR-0085 d13).

     Requires: as adminListReleases. Journals one memory.admin_read naming the release and the reason.
    Since v0.9.0.

    Args:
        release (UUID):
        reason (str):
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
        release=release,
        reason=reason,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    release: UUID,
    *,
    client: AuthenticatedClient | Client,
    reason: str,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | ReleaseView | None:
    """One release of the tenant by its id, with its manifest, overlays and gate records, read with a
    reason (ADR-0085 d13).

     Requires: as adminListReleases. Journals one memory.admin_read naming the release and the reason.
    Since v0.9.0.

    Args:
        release (UUID):
        reason (str):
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
        release=release,
        client=client,
        reason=reason,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    release: UUID,
    *,
    client: AuthenticatedClient | Client,
    reason: str,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ReleaseView]:
    """One release of the tenant by its id, with its manifest, overlays and gate records, read with a
    reason (ADR-0085 d13).

     Requires: as adminListReleases. Journals one memory.admin_read naming the release and the reason.
    Since v0.9.0.

    Args:
        release (UUID):
        reason (str):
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
        release=release,
        reason=reason,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    release: UUID,
    *,
    client: AuthenticatedClient | Client,
    reason: str,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | ReleaseView | None:
    """One release of the tenant by its id, with its manifest, overlays and gate records, read with a
    reason (ADR-0085 d13).

     Requires: as adminListReleases. Journals one memory.admin_read naming the release and the reason.
    Since v0.9.0.

    Args:
        release (UUID):
        reason (str):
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
            release=release,
            client=client,
            reason=reason,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
