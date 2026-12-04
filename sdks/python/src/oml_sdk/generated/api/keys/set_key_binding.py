from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.key_binding_answer import KeyBindingAnswer
from ...models.key_binding_request import KeyBindingRequest
from ...types import UNSET, Response, Unset


def _get_kwargs(
    key: str,
    *,
    body: KeyBindingRequest,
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
        "url": "/v2/keys/{key}/binding".format(
            key=quote(str(key), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | KeyBindingAnswer:
    if response.status_code == 200:
        response_200 = KeyBindingAnswer.from_dict(response.json())

        return response_200

    if response.status_code == 403:
        response_403 = ErrorEnvelope.from_dict(response.json())

        return response_403

    if response.status_code == 404:
        response_404 = ErrorEnvelope.from_dict(response.json())

        return response_404

    if response.status_code == 415:
        response_415 = ErrorEnvelope.from_dict(response.json())

        return response_415

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | KeyBindingAnswer]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    key: str,
    *,
    client: AuthenticatedClient | Client,
    body: KeyBindingRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[ErrorEnvelope | KeyBindingAnswer]:
    """Set what a key reads through, tip, latest or a pin per workspace.

     Requires: a key that is not the key itself. The key's issuer, when it is a person's key, or a key of
    the person the key belongs to with reviewer on every workspace the change affects, widens or narrows
    it; a person's reviewer key with reviewer on a pinned workspace moves that pin to a newer published
    label (O7); an admin key narrows only, as an admin.act narrow_binding of class narrowing, at once
    (ADR-0097 d3). Widening is toward newer content: latest or a pin to tip, a pin to latest or to a
    newer label. Refusals are request.validation with details.field binding and details.reason
    own_binding (the key itself), admin_widens, not_widener, not_pin_move, unchanged, pin_unpublished (a
    pin names a label no published release of that workspace holds; a candidate never has one), revoked
    or session_key; a binding that is not one is unknown_kind or malformed_pin; an expected binding the
    key no longer holds is changed_since (since v0.9.1). Journalled as key.binding_set {key_id, from,
    to, by_kind}. The binding holds from the key's next request (ADR-0085 d7, d12; since v0.9.0).

    Args:
        key (str): A key, by its id or its name, resolved server-side like every reference; a
            revoked or expired key's name still resolves (ADR-0026 d4, d10).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (KeyBindingRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | KeyBindingAnswer]
    """

    kwargs = _get_kwargs(
        key=key,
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
    key: str,
    *,
    client: AuthenticatedClient | Client,
    body: KeyBindingRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | KeyBindingAnswer | None:
    """Set what a key reads through, tip, latest or a pin per workspace.

     Requires: a key that is not the key itself. The key's issuer, when it is a person's key, or a key of
    the person the key belongs to with reviewer on every workspace the change affects, widens or narrows
    it; a person's reviewer key with reviewer on a pinned workspace moves that pin to a newer published
    label (O7); an admin key narrows only, as an admin.act narrow_binding of class narrowing, at once
    (ADR-0097 d3). Widening is toward newer content: latest or a pin to tip, a pin to latest or to a
    newer label. Refusals are request.validation with details.field binding and details.reason
    own_binding (the key itself), admin_widens, not_widener, not_pin_move, unchanged, pin_unpublished (a
    pin names a label no published release of that workspace holds; a candidate never has one), revoked
    or session_key; a binding that is not one is unknown_kind or malformed_pin; an expected binding the
    key no longer holds is changed_since (since v0.9.1). Journalled as key.binding_set {key_id, from,
    to, by_kind}. The binding holds from the key's next request (ADR-0085 d7, d12; since v0.9.0).

    Args:
        key (str): A key, by its id or its name, resolved server-side like every reference; a
            revoked or expired key's name still resolves (ADR-0026 d4, d10).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (KeyBindingRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | KeyBindingAnswer
    """

    return sync_detailed(
        key=key,
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    key: str,
    *,
    client: AuthenticatedClient | Client,
    body: KeyBindingRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[ErrorEnvelope | KeyBindingAnswer]:
    """Set what a key reads through, tip, latest or a pin per workspace.

     Requires: a key that is not the key itself. The key's issuer, when it is a person's key, or a key of
    the person the key belongs to with reviewer on every workspace the change affects, widens or narrows
    it; a person's reviewer key with reviewer on a pinned workspace moves that pin to a newer published
    label (O7); an admin key narrows only, as an admin.act narrow_binding of class narrowing, at once
    (ADR-0097 d3). Widening is toward newer content: latest or a pin to tip, a pin to latest or to a
    newer label. Refusals are request.validation with details.field binding and details.reason
    own_binding (the key itself), admin_widens, not_widener, not_pin_move, unchanged, pin_unpublished (a
    pin names a label no published release of that workspace holds; a candidate never has one), revoked
    or session_key; a binding that is not one is unknown_kind or malformed_pin; an expected binding the
    key no longer holds is changed_since (since v0.9.1). Journalled as key.binding_set {key_id, from,
    to, by_kind}. The binding holds from the key's next request (ADR-0085 d7, d12; since v0.9.0).

    Args:
        key (str): A key, by its id or its name, resolved server-side like every reference; a
            revoked or expired key's name still resolves (ADR-0026 d4, d10).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (KeyBindingRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | KeyBindingAnswer]
    """

    kwargs = _get_kwargs(
        key=key,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    key: str,
    *,
    client: AuthenticatedClient | Client,
    body: KeyBindingRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | KeyBindingAnswer | None:
    """Set what a key reads through, tip, latest or a pin per workspace.

     Requires: a key that is not the key itself. The key's issuer, when it is a person's key, or a key of
    the person the key belongs to with reviewer on every workspace the change affects, widens or narrows
    it; a person's reviewer key with reviewer on a pinned workspace moves that pin to a newer published
    label (O7); an admin key narrows only, as an admin.act narrow_binding of class narrowing, at once
    (ADR-0097 d3). Widening is toward newer content: latest or a pin to tip, a pin to latest or to a
    newer label. Refusals are request.validation with details.field binding and details.reason
    own_binding (the key itself), admin_widens, not_widener, not_pin_move, unchanged, pin_unpublished (a
    pin names a label no published release of that workspace holds; a candidate never has one), revoked
    or session_key; a binding that is not one is unknown_kind or malformed_pin; an expected binding the
    key no longer holds is changed_since (since v0.9.1). Journalled as key.binding_set {key_id, from,
    to, by_kind}. The binding holds from the key's next request (ADR-0085 d7, d12; since v0.9.0).

    Args:
        key (str): A key, by its id or its name, resolved server-side like every reference; a
            revoked or expired key's name still resolves (ADR-0026 d4, d10).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (KeyBindingRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | KeyBindingAnswer
    """

    return (
        await asyncio_detailed(
            key=key,
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            idempotency_key=idempotency_key,
        )
    ).parsed
