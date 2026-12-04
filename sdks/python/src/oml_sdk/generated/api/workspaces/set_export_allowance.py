from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.admin_act import AdminAct
from ...models.error_envelope import ErrorEnvelope
from ...models.export_allowance_request import ExportAllowanceRequest
from ...models.export_settings import ExportSettings
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    *,
    body: ExportAllowanceRequest,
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
        "url": "/v2/workspaces/{workspace}/export-allowance".format(
            workspace=quote(str(workspace), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> AdminAct | ErrorEnvelope | ExportSettings:
    if response.status_code == 200:
        response_200 = ExportSettings.from_dict(response.json())

        return response_200

    if response.status_code == 202:
        response_202 = AdminAct.from_dict(response.json())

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
) -> Response[AdminAct | ErrorEnvelope | ExportSettings]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: ExportAllowanceRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[AdminAct | ErrorEnvelope | ExportSettings]:
    """An admin allows one workspace's export under the own_root policy (ADR-0084 d10).

     Requires: admin key role. Allows a person who reads the workspace's whole subtree to export it under
    own_root until until, or without an end, replacing any allowance it had; an until already past
    allows nothing. It reads no content. An allowance is a widening admin act whatever its until
    (ADR-0097 d5; ADR-0084 I9's note of 2026-12-03): at once marked sole_admin in a tenant that has only
    ever had one admin person, and otherwise it answers 202 with the pending act and requires a reason.
    Journalled as export.allowance_set with the workspace, until, the allowance it replaced as from, the
    admin key and the act_id; the allowance the workspace holds already journals nothing. An until that
    is no RFC 3339 instant is request.validation at /until. Since v0.9.1.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (ExportAllowanceRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminAct | ErrorEnvelope | ExportSettings]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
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
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: ExportAllowanceRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> AdminAct | ErrorEnvelope | ExportSettings | None:
    """An admin allows one workspace's export under the own_root policy (ADR-0084 d10).

     Requires: admin key role. Allows a person who reads the workspace's whole subtree to export it under
    own_root until until, or without an end, replacing any allowance it had; an until already past
    allows nothing. It reads no content. An allowance is a widening admin act whatever its until
    (ADR-0097 d5; ADR-0084 I9's note of 2026-12-03): at once marked sole_admin in a tenant that has only
    ever had one admin person, and otherwise it answers 202 with the pending act and requires a reason.
    Journalled as export.allowance_set with the workspace, until, the allowance it replaced as from, the
    admin key and the act_id; the allowance the workspace holds already journals nothing. An until that
    is no RFC 3339 instant is request.validation at /until. Since v0.9.1.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (ExportAllowanceRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminAct | ErrorEnvelope | ExportSettings
    """

    return sync_detailed(
        workspace=workspace,
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: ExportAllowanceRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[AdminAct | ErrorEnvelope | ExportSettings]:
    """An admin allows one workspace's export under the own_root policy (ADR-0084 d10).

     Requires: admin key role. Allows a person who reads the workspace's whole subtree to export it under
    own_root until until, or without an end, replacing any allowance it had; an until already past
    allows nothing. It reads no content. An allowance is a widening admin act whatever its until
    (ADR-0097 d5; ADR-0084 I9's note of 2026-12-03): at once marked sole_admin in a tenant that has only
    ever had one admin person, and otherwise it answers 202 with the pending act and requires a reason.
    Journalled as export.allowance_set with the workspace, until, the allowance it replaced as from, the
    admin key and the act_id; the allowance the workspace holds already journals nothing. An until that
    is no RFC 3339 instant is request.validation at /until. Since v0.9.1.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (ExportAllowanceRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminAct | ErrorEnvelope | ExportSettings]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: ExportAllowanceRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> AdminAct | ErrorEnvelope | ExportSettings | None:
    """An admin allows one workspace's export under the own_root policy (ADR-0084 d10).

     Requires: admin key role. Allows a person who reads the workspace's whole subtree to export it under
    own_root until until, or without an end, replacing any allowance it had; an until already past
    allows nothing. It reads no content. An allowance is a widening admin act whatever its until
    (ADR-0097 d5; ADR-0084 I9's note of 2026-12-03): at once marked sole_admin in a tenant that has only
    ever had one admin person, and otherwise it answers 202 with the pending act and requires a reason.
    Journalled as export.allowance_set with the workspace, until, the allowance it replaced as from, the
    admin key and the act_id; the allowance the workspace holds already journals nothing. An until that
    is no RFC 3339 instant is request.validation at /until. Since v0.9.1.

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (ExportAllowanceRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminAct | ErrorEnvelope | ExportSettings
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            idempotency_key=idempotency_key,
        )
    ).parsed
