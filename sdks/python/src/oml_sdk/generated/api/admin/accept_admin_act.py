from http import HTTPStatus
from typing import Any
from urllib.parse import quote
from uuid import UUID

import httpx

from ...client import AuthenticatedClient, Client
from ...models.admin_act import AdminAct
from ...models.error_envelope import ErrorEnvelope
from ...types import UNSET, Response, Unset


def _get_kwargs(
    act: UUID,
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
        "url": "/v2/admin/acts/{act}/accept".format(
            act=quote(str(act), safe=""),
        ),
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> AdminAct | ErrorEnvelope:
    if response.status_code == 200:
        response_200 = AdminAct.from_dict(response.json())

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
) -> Response[AdminAct | ErrorEnvelope]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    act: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminAct | ErrorEnvelope]:
    """The named successor accepts a pending re-link of a disabled person's keys.

     Requires: the console session of the person a pending relink_keys act names as successor (ADR-0097,
    amendment of 2026-12-05, S4). A bearer key or an OAuth connection is refused access.verb_ceiling,
    details.reason session_only; any other person's session, the actor's and the confirming admin's
    included, details.reason not_successor. The acceptance records the provider subject and the
    session's age (d7). Read after the chain head, a person enabled since, a successor disabled since or
    covered keys that changed answer request.validation, details.reason changed_since with
    details.detail target_enabled, successor_disabled or keys_changed, and the act waits. The act takes
    effect here when a second admin person confirmed it already, or the tenant is sole_admin; otherwise
    the acceptance is kept in the act's confirmations, journalled as admin.act with the state unchanged.
    Decline at POST /v2/admin/acts/{act}/decline, the successor's own session included. No body. Since
    v0.9.2.

    Args:
        act (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminAct | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        act=act,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    act: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminAct | ErrorEnvelope | None:
    """The named successor accepts a pending re-link of a disabled person's keys.

     Requires: the console session of the person a pending relink_keys act names as successor (ADR-0097,
    amendment of 2026-12-05, S4). A bearer key or an OAuth connection is refused access.verb_ceiling,
    details.reason session_only; any other person's session, the actor's and the confirming admin's
    included, details.reason not_successor. The acceptance records the provider subject and the
    session's age (d7). Read after the chain head, a person enabled since, a successor disabled since or
    covered keys that changed answer request.validation, details.reason changed_since with
    details.detail target_enabled, successor_disabled or keys_changed, and the act waits. The act takes
    effect here when a second admin person confirmed it already, or the tenant is sole_admin; otherwise
    the acceptance is kept in the act's confirmations, journalled as admin.act with the state unchanged.
    Decline at POST /v2/admin/acts/{act}/decline, the successor's own session included. No body. Since
    v0.9.2.

    Args:
        act (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminAct | ErrorEnvelope
    """

    return sync_detailed(
        act=act,
        client=client,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    act: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminAct | ErrorEnvelope]:
    """The named successor accepts a pending re-link of a disabled person's keys.

     Requires: the console session of the person a pending relink_keys act names as successor (ADR-0097,
    amendment of 2026-12-05, S4). A bearer key or an OAuth connection is refused access.verb_ceiling,
    details.reason session_only; any other person's session, the actor's and the confirming admin's
    included, details.reason not_successor. The acceptance records the provider subject and the
    session's age (d7). Read after the chain head, a person enabled since, a successor disabled since or
    covered keys that changed answer request.validation, details.reason changed_since with
    details.detail target_enabled, successor_disabled or keys_changed, and the act waits. The act takes
    effect here when a second admin person confirmed it already, or the tenant is sole_admin; otherwise
    the acceptance is kept in the act's confirmations, journalled as admin.act with the state unchanged.
    Decline at POST /v2/admin/acts/{act}/decline, the successor's own session included. No body. Since
    v0.9.2.

    Args:
        act (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminAct | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        act=act,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    act: UUID,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminAct | ErrorEnvelope | None:
    """The named successor accepts a pending re-link of a disabled person's keys.

     Requires: the console session of the person a pending relink_keys act names as successor (ADR-0097,
    amendment of 2026-12-05, S4). A bearer key or an OAuth connection is refused access.verb_ceiling,
    details.reason session_only; any other person's session, the actor's and the confirming admin's
    included, details.reason not_successor. The acceptance records the provider subject and the
    session's age (d7). Read after the chain head, a person enabled since, a successor disabled since or
    covered keys that changed answer request.validation, details.reason changed_since with
    details.detail target_enabled, successor_disabled or keys_changed, and the act waits. The act takes
    effect here when a second admin person confirmed it already, or the tenant is sole_admin; otherwise
    the acceptance is kept in the act's confirmations, journalled as admin.act with the state unchanged.
    Decline at POST /v2/admin/acts/{act}/decline, the successor's own session included. No body. Since
    v0.9.2.

    Args:
        act (UUID):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminAct | ErrorEnvelope
    """

    return (
        await asyncio_detailed(
            act=act,
            client=client,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
