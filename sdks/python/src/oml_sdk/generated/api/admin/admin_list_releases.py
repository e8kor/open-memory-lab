from http import HTTPStatus
from typing import Any

import httpx

from ...client import AuthenticatedClient, Client
from ...models.admin_list_releases_response_200 import AdminListReleasesResponse200
from ...models.admin_list_releases_state import AdminListReleasesState
from ...models.error_envelope import ErrorEnvelope
from ...types import UNSET, Response, Unset


def _get_kwargs(
    *,
    reason: str,
    workspace: str | Unset = UNSET,
    state: AdminListReleasesState | Unset = UNSET,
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

    params["workspace"] = workspace

    json_state: str | Unset = UNSET
    if not isinstance(state, Unset):
        json_state = state.value

    params["state"] = json_state

    params = {k: v for k, v in params.items() if v is not UNSET and v is not None}

    _kwargs: dict[str, Any] = {
        "method": "get",
        "url": "/v2/admin/releases",
        "params": params,
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> AdminListReleasesResponse200 | ErrorEnvelope:
    if response.status_code == 200:
        response_200 = AdminListReleasesResponse200.from_dict(response.json())

        return response_200

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[AdminListReleasesResponse200 | ErrorEnvelope]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    *,
    client: AuthenticatedClient | Client,
    reason: str,
    workspace: str | Unset = UNSET,
    state: AdminListReleasesState | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminListReleasesResponse200 | ErrorEnvelope]:
    """Every release of the tenant, candidates included, read with a reason (ADR-0085 d13).

     Requires: admin key role, counting as a person (a person-linked admin key or an admin session;
    admin.read_requires_person otherwise, ADR-0097 d16). reason is 1 to 1,024 bytes, stored in clear and
    scanned; a missing one is request.validation, details.field reason. No investigation is needed,
    since a release read serves manifests and never claim text (A2 of 2026-11-30). Journals one
    memory.admin_read naming release_ids and the reason. Since v0.9.0.

    Args:
        reason (str):
        workspace (str | Unset):
        state (AdminListReleasesState | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminListReleasesResponse200 | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        reason=reason,
        workspace=workspace,
        state=state,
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
    reason: str,
    workspace: str | Unset = UNSET,
    state: AdminListReleasesState | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminListReleasesResponse200 | ErrorEnvelope | None:
    """Every release of the tenant, candidates included, read with a reason (ADR-0085 d13).

     Requires: admin key role, counting as a person (a person-linked admin key or an admin session;
    admin.read_requires_person otherwise, ADR-0097 d16). reason is 1 to 1,024 bytes, stored in clear and
    scanned; a missing one is request.validation, details.field reason. No investigation is needed,
    since a release read serves manifests and never claim text (A2 of 2026-11-30). Journals one
    memory.admin_read naming release_ids and the reason. Since v0.9.0.

    Args:
        reason (str):
        workspace (str | Unset):
        state (AdminListReleasesState | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminListReleasesResponse200 | ErrorEnvelope
    """

    return sync_detailed(
        client=client,
        reason=reason,
        workspace=workspace,
        state=state,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    *,
    client: AuthenticatedClient | Client,
    reason: str,
    workspace: str | Unset = UNSET,
    state: AdminListReleasesState | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminListReleasesResponse200 | ErrorEnvelope]:
    """Every release of the tenant, candidates included, read with a reason (ADR-0085 d13).

     Requires: admin key role, counting as a person (a person-linked admin key or an admin session;
    admin.read_requires_person otherwise, ADR-0097 d16). reason is 1 to 1,024 bytes, stored in clear and
    scanned; a missing one is request.validation, details.field reason. No investigation is needed,
    since a release read serves manifests and never claim text (A2 of 2026-11-30). Journals one
    memory.admin_read naming release_ids and the reason. Since v0.9.0.

    Args:
        reason (str):
        workspace (str | Unset):
        state (AdminListReleasesState | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminListReleasesResponse200 | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        reason=reason,
        workspace=workspace,
        state=state,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    *,
    client: AuthenticatedClient | Client,
    reason: str,
    workspace: str | Unset = UNSET,
    state: AdminListReleasesState | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminListReleasesResponse200 | ErrorEnvelope | None:
    """Every release of the tenant, candidates included, read with a reason (ADR-0085 d13).

     Requires: admin key role, counting as a person (a person-linked admin key or an admin session;
    admin.read_requires_person otherwise, ADR-0097 d16). reason is 1 to 1,024 bytes, stored in clear and
    scanned; a missing one is request.validation, details.field reason. No investigation is needed,
    since a release read serves manifests and never claim text (A2 of 2026-11-30). Journals one
    memory.admin_read naming release_ids and the reason. Since v0.9.0.

    Args:
        reason (str):
        workspace (str | Unset):
        state (AdminListReleasesState | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminListReleasesResponse200 | ErrorEnvelope
    """

    return (
        await asyncio_detailed(
            client=client,
            reason=reason,
            workspace=workspace,
            state=state,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
