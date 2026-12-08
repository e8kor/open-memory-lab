from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.enable_web_user_body import EnableWebUserBody
from ...models.error_envelope import ErrorEnvelope
from ...models.user_enabled import UserEnabled
from ...types import UNSET, Response, Unset


def _get_kwargs(
    user: str,
    *,
    body: EnableWebUserBody,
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
        "url": "/v2/web/users/{user}/enable".format(
            user=quote(str(user), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | UserEnabled:
    if response.status_code == 200:
        response_200 = UserEnabled.from_dict(response.json())

        return response_200

    if response.status_code == 202:
        response_202 = UserEnabled.from_dict(response.json())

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
) -> Response[ErrorEnvelope | UserEnabled]:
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
    body: EnableWebUserBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[ErrorEnvelope | UserEnabled]:
    """Enable a disabled person who is not an admin, so they sign in again.

     Requires: admin key role (ADR-0097, note of 2026-12-08, E1 to E5). One enable_user act, widening: it
    takes effect at once under sole_admin, marked (200), and otherwise waits (202) on a second admin
    person, who confirms it at POST /v2/admin/acts/{act}/confirm. In the commit it takes effect the
    person's entries sign in again (web.user_enabled) and a pending re-link of them is declined. A re-
    link in force stays: the keys stay with their successor. With relink_back true, the same commit
    begins, for each person who holds keys an earlier re-link passed from this person, a relink_keys act
    passing them back, widening, which a second admin person confirms (marked under sole_admin) and the
    enabled person accepts from their own console session; relink_back lists those acts, empty while the
    enable waits; a holder whose own re-link is pending is skipped, begins no act, and is listed in
    relink_back_skipped. The keys the disable cut off on universe stay cut off: each is lifted by its
    own act. Refused, journalling nothing, with request.validation: a person who is not disabled
    (details.reason person_not_disabled), an admin person (admin_person), a person whose own deletion
    request closed their account (deletion_closed), and an enable of them pending already
    (enable_pending); a name no entry holds is access.not_found. reason is required outside sole_admin,
    scanned and journalled with the act. Idempotency-Key as POST /v2/web/users/{user}/disable. Since
    v0.9.2.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (EnableWebUserBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | UserEnabled]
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
    body: EnableWebUserBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | UserEnabled | None:
    """Enable a disabled person who is not an admin, so they sign in again.

     Requires: admin key role (ADR-0097, note of 2026-12-08, E1 to E5). One enable_user act, widening: it
    takes effect at once under sole_admin, marked (200), and otherwise waits (202) on a second admin
    person, who confirms it at POST /v2/admin/acts/{act}/confirm. In the commit it takes effect the
    person's entries sign in again (web.user_enabled) and a pending re-link of them is declined. A re-
    link in force stays: the keys stay with their successor. With relink_back true, the same commit
    begins, for each person who holds keys an earlier re-link passed from this person, a relink_keys act
    passing them back, widening, which a second admin person confirms (marked under sole_admin) and the
    enabled person accepts from their own console session; relink_back lists those acts, empty while the
    enable waits; a holder whose own re-link is pending is skipped, begins no act, and is listed in
    relink_back_skipped. The keys the disable cut off on universe stay cut off: each is lifted by its
    own act. Refused, journalling nothing, with request.validation: a person who is not disabled
    (details.reason person_not_disabled), an admin person (admin_person), a person whose own deletion
    request closed their account (deletion_closed), and an enable of them pending already
    (enable_pending); a name no entry holds is access.not_found. reason is required outside sole_admin,
    scanned and journalled with the act. Idempotency-Key as POST /v2/web/users/{user}/disable. Since
    v0.9.2.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (EnableWebUserBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | UserEnabled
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
    body: EnableWebUserBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[ErrorEnvelope | UserEnabled]:
    """Enable a disabled person who is not an admin, so they sign in again.

     Requires: admin key role (ADR-0097, note of 2026-12-08, E1 to E5). One enable_user act, widening: it
    takes effect at once under sole_admin, marked (200), and otherwise waits (202) on a second admin
    person, who confirms it at POST /v2/admin/acts/{act}/confirm. In the commit it takes effect the
    person's entries sign in again (web.user_enabled) and a pending re-link of them is declined. A re-
    link in force stays: the keys stay with their successor. With relink_back true, the same commit
    begins, for each person who holds keys an earlier re-link passed from this person, a relink_keys act
    passing them back, widening, which a second admin person confirms (marked under sole_admin) and the
    enabled person accepts from their own console session; relink_back lists those acts, empty while the
    enable waits; a holder whose own re-link is pending is skipped, begins no act, and is listed in
    relink_back_skipped. The keys the disable cut off on universe stay cut off: each is lifted by its
    own act. Refused, journalling nothing, with request.validation: a person who is not disabled
    (details.reason person_not_disabled), an admin person (admin_person), a person whose own deletion
    request closed their account (deletion_closed), and an enable of them pending already
    (enable_pending); a name no entry holds is access.not_found. reason is required outside sole_admin,
    scanned and journalled with the act. Idempotency-Key as POST /v2/web/users/{user}/disable. Since
    v0.9.2.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (EnableWebUserBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | UserEnabled]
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
    body: EnableWebUserBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | UserEnabled | None:
    """Enable a disabled person who is not an admin, so they sign in again.

     Requires: admin key role (ADR-0097, note of 2026-12-08, E1 to E5). One enable_user act, widening: it
    takes effect at once under sole_admin, marked (200), and otherwise waits (202) on a second admin
    person, who confirms it at POST /v2/admin/acts/{act}/confirm. In the commit it takes effect the
    person's entries sign in again (web.user_enabled) and a pending re-link of them is declined. A re-
    link in force stays: the keys stay with their successor. With relink_back true, the same commit
    begins, for each person who holds keys an earlier re-link passed from this person, a relink_keys act
    passing them back, widening, which a second admin person confirms (marked under sole_admin) and the
    enabled person accepts from their own console session; relink_back lists those acts, empty while the
    enable waits; a holder whose own re-link is pending is skipped, begins no act, and is listed in
    relink_back_skipped. The keys the disable cut off on universe stay cut off: each is lifted by its
    own act. Refused, journalling nothing, with request.validation: a person who is not disabled
    (details.reason person_not_disabled), an admin person (admin_person), a person whose own deletion
    request closed their account (deletion_closed), and an enable of them pending already
    (enable_pending); a name no entry holds is access.not_found. reason is required outside sole_admin,
    scanned and journalled with the act. Idempotency-Key as POST /v2/web/users/{user}/disable. Since
    v0.9.2.

    Args:
        user (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (EnableWebUserBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | UserEnabled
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
