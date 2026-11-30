from http import HTTPStatus
from typing import Any
from urllib.parse import quote
from uuid import UUID

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.notice import Notice
from ...types import UNSET, Response, Unset


def _get_kwargs(
    notice: UUID,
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
        "url": "/v2/web/notices/{notice}/dismiss".format(
            notice=quote(str(notice), safe=""),
        ),
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | Notice:
    if response.status_code == 200:
        response_200 = Notice.from_dict(response.json())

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
) -> Response[ErrorEnvelope | Notice]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    notice: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | Notice]:
    """The person dismisses a notice of their own.

     Requires: a key that counts as the notice's recipient. Journals notice.dismissed; it is the person's
    own act, not an admin act. A notice that is not the person's, or is already dismissed, answers
    access.not_found (ADR-0097 d20). An import_erasure notice is not dismissed: request.validation with
    details.field notice, since the erasure of the version it names or POST
    /v2/web/notices/{notice}/keep clears it (ADR-0084 d13; since v0.9.0). No body. Since v0.8.6.

    Args:
        notice (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | Notice]
    """

    kwargs = _get_kwargs(
        notice=notice,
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
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | Notice | None:
    """The person dismisses a notice of their own.

     Requires: a key that counts as the notice's recipient. Journals notice.dismissed; it is the person's
    own act, not an admin act. A notice that is not the person's, or is already dismissed, answers
    access.not_found (ADR-0097 d20). An import_erasure notice is not dismissed: request.validation with
    details.field notice, since the erasure of the version it names or POST
    /v2/web/notices/{notice}/keep clears it (ADR-0084 d13; since v0.9.0). No body. Since v0.8.6.

    Args:
        notice (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | Notice
    """

    return sync_detailed(
        notice=notice,
        client=client,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    notice: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | Notice]:
    """The person dismisses a notice of their own.

     Requires: a key that counts as the notice's recipient. Journals notice.dismissed; it is the person's
    own act, not an admin act. A notice that is not the person's, or is already dismissed, answers
    access.not_found (ADR-0097 d20). An import_erasure notice is not dismissed: request.validation with
    details.field notice, since the erasure of the version it names or POST
    /v2/web/notices/{notice}/keep clears it (ADR-0084 d13; since v0.9.0). No body. Since v0.8.6.

    Args:
        notice (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | Notice]
    """

    kwargs = _get_kwargs(
        notice=notice,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    notice: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | Notice | None:
    """The person dismisses a notice of their own.

     Requires: a key that counts as the notice's recipient. Journals notice.dismissed; it is the person's
    own act, not an admin act. A notice that is not the person's, or is already dismissed, answers
    access.not_found (ADR-0097 d20). An import_erasure notice is not dismissed: request.validation with
    details.field notice, since the erasure of the version it names or POST
    /v2/web/notices/{notice}/keep clears it (ADR-0084 d13; since v0.9.0). No body. Since v0.8.6.

    Args:
        notice (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | Notice
    """

    return (
        await asyncio_detailed(
            notice=notice,
            client=client,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
