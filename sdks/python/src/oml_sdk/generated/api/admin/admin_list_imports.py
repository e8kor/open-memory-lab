from http import HTTPStatus
from typing import Any

import httpx

from ...client import AuthenticatedClient, Client
from ...models.admin_list_imports_response_200 import AdminListImportsResponse200
from ...models.error_envelope import ErrorEnvelope
from ...types import UNSET, Response, Unset


def _get_kwargs(
    *,
    reason: str,
    workspace: str | Unset = UNSET,
    limit: int | Unset = UNSET,
    cursor: str | Unset = UNSET,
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

    params["limit"] = limit

    params["cursor"] = cursor

    params = {k: v for k, v in params.items() if v is not UNSET and v is not None}

    _kwargs: dict[str, Any] = {
        "method": "get",
        "url": "/v2/admin/imports",
        "params": params,
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> AdminListImportsResponse200 | ErrorEnvelope:
    if response.status_code == 200:
        response_200 = AdminListImportsResponse200.from_dict(response.json())

        return response_200

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[AdminListImportsResponse200 | ErrorEnvelope]:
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
    limit: int | Unset = UNSET,
    cursor: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminListImportsResponse200 | ErrorEnvelope]:
    """The tenant's ended imports, newest first, read with a reason (ADR-0089, note of 2026-12-04).

     Requires: admin key role, counting as a person (a person-linked admin key or an admin session;
    admin.read_requires_person otherwise, ADR-0097 d16). reason is 1 to 1,024 bytes, stored in clear and
    scanned; a missing one is request.validation, details.field reason. Lists the imports that have
    ended, done or failed, of every key of the tenant; a running import is not listed, since
    import_rollback refuses it. workspace names the node the imports landed in. Newest first, at most 50
    a page (limit from 1 to 50). Each item is the Import GET /v2/imports/{id} serves, with key, the
    importing key's id. No investigation is needed, since an import's row holds no claim text (A2 of
    2026-11-30). Journals one memory.admin_read naming import_ids and the reason, an empty page
    included. Since v0.9.1.

    Args:
        reason (str):
        workspace (str | Unset):
        limit (int | Unset):
        cursor (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminListImportsResponse200 | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        reason=reason,
        workspace=workspace,
        limit=limit,
        cursor=cursor,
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
    limit: int | Unset = UNSET,
    cursor: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminListImportsResponse200 | ErrorEnvelope | None:
    """The tenant's ended imports, newest first, read with a reason (ADR-0089, note of 2026-12-04).

     Requires: admin key role, counting as a person (a person-linked admin key or an admin session;
    admin.read_requires_person otherwise, ADR-0097 d16). reason is 1 to 1,024 bytes, stored in clear and
    scanned; a missing one is request.validation, details.field reason. Lists the imports that have
    ended, done or failed, of every key of the tenant; a running import is not listed, since
    import_rollback refuses it. workspace names the node the imports landed in. Newest first, at most 50
    a page (limit from 1 to 50). Each item is the Import GET /v2/imports/{id} serves, with key, the
    importing key's id. No investigation is needed, since an import's row holds no claim text (A2 of
    2026-11-30). Journals one memory.admin_read naming import_ids and the reason, an empty page
    included. Since v0.9.1.

    Args:
        reason (str):
        workspace (str | Unset):
        limit (int | Unset):
        cursor (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminListImportsResponse200 | ErrorEnvelope
    """

    return sync_detailed(
        client=client,
        reason=reason,
        workspace=workspace,
        limit=limit,
        cursor=cursor,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    *,
    client: AuthenticatedClient | Client,
    reason: str,
    workspace: str | Unset = UNSET,
    limit: int | Unset = UNSET,
    cursor: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminListImportsResponse200 | ErrorEnvelope]:
    """The tenant's ended imports, newest first, read with a reason (ADR-0089, note of 2026-12-04).

     Requires: admin key role, counting as a person (a person-linked admin key or an admin session;
    admin.read_requires_person otherwise, ADR-0097 d16). reason is 1 to 1,024 bytes, stored in clear and
    scanned; a missing one is request.validation, details.field reason. Lists the imports that have
    ended, done or failed, of every key of the tenant; a running import is not listed, since
    import_rollback refuses it. workspace names the node the imports landed in. Newest first, at most 50
    a page (limit from 1 to 50). Each item is the Import GET /v2/imports/{id} serves, with key, the
    importing key's id. No investigation is needed, since an import's row holds no claim text (A2 of
    2026-11-30). Journals one memory.admin_read naming import_ids and the reason, an empty page
    included. Since v0.9.1.

    Args:
        reason (str):
        workspace (str | Unset):
        limit (int | Unset):
        cursor (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminListImportsResponse200 | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        reason=reason,
        workspace=workspace,
        limit=limit,
        cursor=cursor,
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
    limit: int | Unset = UNSET,
    cursor: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminListImportsResponse200 | ErrorEnvelope | None:
    """The tenant's ended imports, newest first, read with a reason (ADR-0089, note of 2026-12-04).

     Requires: admin key role, counting as a person (a person-linked admin key or an admin session;
    admin.read_requires_person otherwise, ADR-0097 d16). reason is 1 to 1,024 bytes, stored in clear and
    scanned; a missing one is request.validation, details.field reason. Lists the imports that have
    ended, done or failed, of every key of the tenant; a running import is not listed, since
    import_rollback refuses it. workspace names the node the imports landed in. Newest first, at most 50
    a page (limit from 1 to 50). Each item is the Import GET /v2/imports/{id} serves, with key, the
    importing key's id. No investigation is needed, since an import's row holds no claim text (A2 of
    2026-11-30). Journals one memory.admin_read naming import_ids and the reason, an empty page
    included. Since v0.9.1.

    Args:
        reason (str):
        workspace (str | Unset):
        limit (int | Unset):
        cursor (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminListImportsResponse200 | ErrorEnvelope
    """

    return (
        await asyncio_detailed(
            client=client,
            reason=reason,
            workspace=workspace,
            limit=limit,
            cursor=cursor,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
