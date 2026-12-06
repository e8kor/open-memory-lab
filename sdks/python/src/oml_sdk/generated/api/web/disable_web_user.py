from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.disable_web_user_body import DisableWebUserBody
from ...models.disable_web_user_response_200 import DisableWebUserResponse200
from ...models.error_envelope import ErrorEnvelope
from ...types import UNSET, Response, Unset


def _get_kwargs(
    user: str,
    *,
    body: DisableWebUserBody | Unset = UNSET,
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
        "url": "/v2/web/users/{user}/disable".format(
            user=quote(str(user), safe=""),
        ),
    }

    if not isinstance(body, Unset):
        _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> DisableWebUserResponse200 | ErrorEnvelope:
    if response.status_code == 200:
        response_200 = DisableWebUserResponse200.from_dict(response.json())

        return response_200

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
) -> Response[DisableWebUserResponse200 | ErrorEnvelope]:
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
    body: DisableWebUserBody | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[DisableWebUserResponse200 | ErrorEnvelope]:
    """Disable a person, ending their sessions and cutting off their agent keys.

     Requires: admin key role (ADR-0068 d8; ADR-0070 d5). For a person the tenant holds who is not an
    admin: web.user_disabled, which disables every entry of the user and ends their sessions, then one
    key.denied on universe for each live bearer and connector key of their root. A user no entry holds,
    or an admin's, answers access.not_found and journals nothing. A live admin key whose row names the
    person's root, which no verb makes and no denial cuts off, answers 409
    workspace.admin_key_under_root naming it and journals nothing (since v0.7.1). A key gone between the
    listing and its denial is skipped and left out of keys_cut_off. In the same commit, after
    web.user_disabled, the person's linked keys and the agent and service keys they issued pass to
    successor, the acting admin person when absent, in one admin.act relink_keys: to the acting admin
    person it is consent and takes effect at once, each linked key key.relinked and key.suspended cause
    relink (paused until rotated) and each issued key key.issuer_relinked, with a relinked_keys notice
    to the successor; to another person it is widening and waits, pending_confirmation, on a second
    admin person (POST /v2/admin/acts/{act}/confirm) and the successor's acceptance (POST
    /v2/admin/acts/{act}/accept). relink is null when no key is covered (ADR-0097, amendment of
    2026-12-05, S2 to S9; since v0.9.2). A resubmission under the same Idempotency-Key answers the
    recorded response with Idempotency-Replay: true and acts nothing again, the key claimed before the
    act and its outcome recorded after the act's last commit, so a resubmission while the first attempt
    holds the key waits up to 5 s for its answer, then is idempotency.in_progress; the same key on
    another request is idempotency.digest_mismatch (ADR-0070 d3 layer 4). Since v0.6.4.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (DisableWebUserBody | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[DisableWebUserResponse200 | ErrorEnvelope]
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
    body: DisableWebUserBody | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> DisableWebUserResponse200 | ErrorEnvelope | None:
    """Disable a person, ending their sessions and cutting off their agent keys.

     Requires: admin key role (ADR-0068 d8; ADR-0070 d5). For a person the tenant holds who is not an
    admin: web.user_disabled, which disables every entry of the user and ends their sessions, then one
    key.denied on universe for each live bearer and connector key of their root. A user no entry holds,
    or an admin's, answers access.not_found and journals nothing. A live admin key whose row names the
    person's root, which no verb makes and no denial cuts off, answers 409
    workspace.admin_key_under_root naming it and journals nothing (since v0.7.1). A key gone between the
    listing and its denial is skipped and left out of keys_cut_off. In the same commit, after
    web.user_disabled, the person's linked keys and the agent and service keys they issued pass to
    successor, the acting admin person when absent, in one admin.act relink_keys: to the acting admin
    person it is consent and takes effect at once, each linked key key.relinked and key.suspended cause
    relink (paused until rotated) and each issued key key.issuer_relinked, with a relinked_keys notice
    to the successor; to another person it is widening and waits, pending_confirmation, on a second
    admin person (POST /v2/admin/acts/{act}/confirm) and the successor's acceptance (POST
    /v2/admin/acts/{act}/accept). relink is null when no key is covered (ADR-0097, amendment of
    2026-12-05, S2 to S9; since v0.9.2). A resubmission under the same Idempotency-Key answers the
    recorded response with Idempotency-Replay: true and acts nothing again, the key claimed before the
    act and its outcome recorded after the act's last commit, so a resubmission while the first attempt
    holds the key waits up to 5 s for its answer, then is idempotency.in_progress; the same key on
    another request is idempotency.digest_mismatch (ADR-0070 d3 layer 4). Since v0.6.4.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (DisableWebUserBody | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        DisableWebUserResponse200 | ErrorEnvelope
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
    body: DisableWebUserBody | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[DisableWebUserResponse200 | ErrorEnvelope]:
    """Disable a person, ending their sessions and cutting off their agent keys.

     Requires: admin key role (ADR-0068 d8; ADR-0070 d5). For a person the tenant holds who is not an
    admin: web.user_disabled, which disables every entry of the user and ends their sessions, then one
    key.denied on universe for each live bearer and connector key of their root. A user no entry holds,
    or an admin's, answers access.not_found and journals nothing. A live admin key whose row names the
    person's root, which no verb makes and no denial cuts off, answers 409
    workspace.admin_key_under_root naming it and journals nothing (since v0.7.1). A key gone between the
    listing and its denial is skipped and left out of keys_cut_off. In the same commit, after
    web.user_disabled, the person's linked keys and the agent and service keys they issued pass to
    successor, the acting admin person when absent, in one admin.act relink_keys: to the acting admin
    person it is consent and takes effect at once, each linked key key.relinked and key.suspended cause
    relink (paused until rotated) and each issued key key.issuer_relinked, with a relinked_keys notice
    to the successor; to another person it is widening and waits, pending_confirmation, on a second
    admin person (POST /v2/admin/acts/{act}/confirm) and the successor's acceptance (POST
    /v2/admin/acts/{act}/accept). relink is null when no key is covered (ADR-0097, amendment of
    2026-12-05, S2 to S9; since v0.9.2). A resubmission under the same Idempotency-Key answers the
    recorded response with Idempotency-Replay: true and acts nothing again, the key claimed before the
    act and its outcome recorded after the act's last commit, so a resubmission while the first attempt
    holds the key waits up to 5 s for its answer, then is idempotency.in_progress; the same key on
    another request is idempotency.digest_mismatch (ADR-0070 d3 layer 4). Since v0.6.4.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (DisableWebUserBody | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[DisableWebUserResponse200 | ErrorEnvelope]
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
    body: DisableWebUserBody | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> DisableWebUserResponse200 | ErrorEnvelope | None:
    """Disable a person, ending their sessions and cutting off their agent keys.

     Requires: admin key role (ADR-0068 d8; ADR-0070 d5). For a person the tenant holds who is not an
    admin: web.user_disabled, which disables every entry of the user and ends their sessions, then one
    key.denied on universe for each live bearer and connector key of their root. A user no entry holds,
    or an admin's, answers access.not_found and journals nothing. A live admin key whose row names the
    person's root, which no verb makes and no denial cuts off, answers 409
    workspace.admin_key_under_root naming it and journals nothing (since v0.7.1). A key gone between the
    listing and its denial is skipped and left out of keys_cut_off. In the same commit, after
    web.user_disabled, the person's linked keys and the agent and service keys they issued pass to
    successor, the acting admin person when absent, in one admin.act relink_keys: to the acting admin
    person it is consent and takes effect at once, each linked key key.relinked and key.suspended cause
    relink (paused until rotated) and each issued key key.issuer_relinked, with a relinked_keys notice
    to the successor; to another person it is widening and waits, pending_confirmation, on a second
    admin person (POST /v2/admin/acts/{act}/confirm) and the successor's acceptance (POST
    /v2/admin/acts/{act}/accept). relink is null when no key is covered (ADR-0097, amendment of
    2026-12-05, S2 to S9; since v0.9.2). A resubmission under the same Idempotency-Key answers the
    recorded response with Idempotency-Replay: true and acts nothing again, the key claimed before the
    act and its outcome recorded after the act's last commit, so a resubmission while the first attempt
    holds the key waits up to 5 s for its answer, then is idempotency.in_progress; the same key on
    another request is idempotency.digest_mismatch (ADR-0070 d3 layer 4). Since v0.6.4.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (DisableWebUserBody | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        DisableWebUserResponse200 | ErrorEnvelope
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
