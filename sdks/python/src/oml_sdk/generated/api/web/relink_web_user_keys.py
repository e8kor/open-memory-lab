from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.relink_web_user_keys_body import RelinkWebUserKeysBody
from ...models.relink_web_user_keys_response_200 import RelinkWebUserKeysResponse200
from ...models.relink_web_user_keys_response_202 import RelinkWebUserKeysResponse202
from ...types import UNSET, Response, Unset


def _get_kwargs(
    user: str,
    *,
    body: RelinkWebUserKeysBody,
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
        "url": "/v2/web/users/{user}/relink-keys".format(
            user=quote(str(user), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202:
    if response.status_code == 200:
        response_200 = RelinkWebUserKeysResponse200.from_dict(response.json())

        return response_200

    if response.status_code == 202:
        response_202 = RelinkWebUserKeysResponse202.from_dict(response.json())

        return response_202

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
) -> Response[
    ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202
]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    user: str,
    *,
    client: AuthenticatedClient | Client,
    body: RelinkWebUserKeysBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[
    ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202
]:
    """Pass a disabled person's linked keys, and the agent and service keys they issued, to a successor.

     Requires: admin key role (ADR-0097, amendment of 2026-12-05, S2, S9). The standalone relink_keys act
    for a person already disabled: one disabled before v0.9.2, one who deactivated their own account, or
    one whose earlier act was declined or expired. successor is the acting admin person when absent:
    then the act is consent and takes effect at once (200); to another person it is widening and waits
    (202) on a second admin person and the successor's acceptance from their own console session.
    Refused, journalling nothing, with request.validation: a person who is not disabled (details.reason
    person_not_disabled), one with no covered key (no_linked_keys), a re-link of them pending already
    (relink_pending), and a successor that is unknown, disabled or the person (details.field successor).
    reason is required, scanned and journalled with the act. Idempotency-Key as POST
    /v2/web/users/{user}/disable. Since v0.9.2.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (RelinkWebUserKeysBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202]
    """

    kwargs = _get_kwargs(
        user=user,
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
    user: str,
    *,
    client: AuthenticatedClient | Client,
    body: RelinkWebUserKeysBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202 | None:
    """Pass a disabled person's linked keys, and the agent and service keys they issued, to a successor.

     Requires: admin key role (ADR-0097, amendment of 2026-12-05, S2, S9). The standalone relink_keys act
    for a person already disabled: one disabled before v0.9.2, one who deactivated their own account, or
    one whose earlier act was declined or expired. successor is the acting admin person when absent:
    then the act is consent and takes effect at once (200); to another person it is widening and waits
    (202) on a second admin person and the successor's acceptance from their own console session.
    Refused, journalling nothing, with request.validation: a person who is not disabled (details.reason
    person_not_disabled), one with no covered key (no_linked_keys), a re-link of them pending already
    (relink_pending), and a successor that is unknown, disabled or the person (details.field successor).
    reason is required, scanned and journalled with the act. Idempotency-Key as POST
    /v2/web/users/{user}/disable. Since v0.9.2.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (RelinkWebUserKeysBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202
    """

    return sync_detailed(
        user=user,
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    user: str,
    *,
    client: AuthenticatedClient | Client,
    body: RelinkWebUserKeysBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[
    ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202
]:
    """Pass a disabled person's linked keys, and the agent and service keys they issued, to a successor.

     Requires: admin key role (ADR-0097, amendment of 2026-12-05, S2, S9). The standalone relink_keys act
    for a person already disabled: one disabled before v0.9.2, one who deactivated their own account, or
    one whose earlier act was declined or expired. successor is the acting admin person when absent:
    then the act is consent and takes effect at once (200); to another person it is widening and waits
    (202) on a second admin person and the successor's acceptance from their own console session.
    Refused, journalling nothing, with request.validation: a person who is not disabled (details.reason
    person_not_disabled), one with no covered key (no_linked_keys), a re-link of them pending already
    (relink_pending), and a successor that is unknown, disabled or the person (details.field successor).
    reason is required, scanned and journalled with the act. Idempotency-Key as POST
    /v2/web/users/{user}/disable. Since v0.9.2.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (RelinkWebUserKeysBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202]
    """

    kwargs = _get_kwargs(
        user=user,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    user: str,
    *,
    client: AuthenticatedClient | Client,
    body: RelinkWebUserKeysBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202 | None:
    """Pass a disabled person's linked keys, and the agent and service keys they issued, to a successor.

     Requires: admin key role (ADR-0097, amendment of 2026-12-05, S2, S9). The standalone relink_keys act
    for a person already disabled: one disabled before v0.9.2, one who deactivated their own account, or
    one whose earlier act was declined or expired. successor is the acting admin person when absent:
    then the act is consent and takes effect at once (200); to another person it is widening and waits
    (202) on a second admin person and the successor's acceptance from their own console session.
    Refused, journalling nothing, with request.validation: a person who is not disabled (details.reason
    person_not_disabled), one with no covered key (no_linked_keys), a re-link of them pending already
    (relink_pending), and a successor that is unknown, disabled or the person (details.field successor).
    reason is required, scanned and journalled with the act. Idempotency-Key as POST
    /v2/web/users/{user}/disable. Since v0.9.2.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (RelinkWebUserKeysBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | RelinkWebUserKeysResponse200 | RelinkWebUserKeysResponse202
    """

    return (
        await asyncio_detailed(
            user=user,
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            idempotency_key=idempotency_key,
        )
    ).parsed
