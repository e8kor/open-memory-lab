from http import HTTPStatus
from typing import Any

import httpx

from ...client import AuthenticatedClient, Client
from ...models.admin_act import AdminAct
from ...models.error_envelope import ErrorEnvelope
from ...models.export_policy_request import ExportPolicyRequest
from ...models.export_settings import ExportSettings
from ...types import UNSET, Response, Unset


def _get_kwargs(
    *,
    body: ExportPolicyRequest,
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
        "method": "put",
        "url": "/v2/tenant/export-policy",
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
    *,
    client: AuthenticatedClient | Client,
    body: ExportPolicyRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminAct | ErrorEnvelope | ExportSettings]:
    """Set the tenant's export policy.

     Requires: admin key role (ADR-0084 d10). A policy other than off, own_root or allowed is
    request.validation at /policy. The change is an admin act (ADR-0097 d3, d5; ADR-0084 I9's note of
    2026-12-03): tightening (allowed to own_root or off, own_root to off) is narrowing,
    narrow_export_policy, and takes effect at once; loosening (off to own_root or allowed, own_root to
    allowed) is widening, widen_export_policy, at once marked sole_admin in a tenant that has only ever
    had one admin person, and otherwise answers 202 with the pending act and requires a reason.
    Journalled as tenant.export_policy_set with the policy, the previous one as from, the admin key and
    the act_id; the policy the tenant holds already journals nothing. No Idempotency-Key: a PUT replaces
    the policy. Since v0.9.1.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (ExportPolicyRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminAct | ErrorEnvelope | ExportSettings]
    """

    kwargs = _get_kwargs(
        body=body,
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
    body: ExportPolicyRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminAct | ErrorEnvelope | ExportSettings | None:
    """Set the tenant's export policy.

     Requires: admin key role (ADR-0084 d10). A policy other than off, own_root or allowed is
    request.validation at /policy. The change is an admin act (ADR-0097 d3, d5; ADR-0084 I9's note of
    2026-12-03): tightening (allowed to own_root or off, own_root to off) is narrowing,
    narrow_export_policy, and takes effect at once; loosening (off to own_root or allowed, own_root to
    allowed) is widening, widen_export_policy, at once marked sole_admin in a tenant that has only ever
    had one admin person, and otherwise answers 202 with the pending act and requires a reason.
    Journalled as tenant.export_policy_set with the policy, the previous one as from, the admin key and
    the act_id; the policy the tenant holds already journals nothing. No Idempotency-Key: a PUT replaces
    the policy. Since v0.9.1.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (ExportPolicyRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminAct | ErrorEnvelope | ExportSettings
    """

    return sync_detailed(
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    *,
    client: AuthenticatedClient | Client,
    body: ExportPolicyRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminAct | ErrorEnvelope | ExportSettings]:
    """Set the tenant's export policy.

     Requires: admin key role (ADR-0084 d10). A policy other than off, own_root or allowed is
    request.validation at /policy. The change is an admin act (ADR-0097 d3, d5; ADR-0084 I9's note of
    2026-12-03): tightening (allowed to own_root or off, own_root to off) is narrowing,
    narrow_export_policy, and takes effect at once; loosening (off to own_root or allowed, own_root to
    allowed) is widening, widen_export_policy, at once marked sole_admin in a tenant that has only ever
    had one admin person, and otherwise answers 202 with the pending act and requires a reason.
    Journalled as tenant.export_policy_set with the policy, the previous one as from, the admin key and
    the act_id; the policy the tenant holds already journals nothing. No Idempotency-Key: a PUT replaces
    the policy. Since v0.9.1.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (ExportPolicyRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminAct | ErrorEnvelope | ExportSettings]
    """

    kwargs = _get_kwargs(
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    *,
    client: AuthenticatedClient | Client,
    body: ExportPolicyRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminAct | ErrorEnvelope | ExportSettings | None:
    """Set the tenant's export policy.

     Requires: admin key role (ADR-0084 d10). A policy other than off, own_root or allowed is
    request.validation at /policy. The change is an admin act (ADR-0097 d3, d5; ADR-0084 I9's note of
    2026-12-03): tightening (allowed to own_root or off, own_root to off) is narrowing,
    narrow_export_policy, and takes effect at once; loosening (off to own_root or allowed, own_root to
    allowed) is widening, widen_export_policy, at once marked sole_admin in a tenant that has only ever
    had one admin person, and otherwise answers 202 with the pending act and requires a reason.
    Journalled as tenant.export_policy_set with the policy, the previous one as from, the admin key and
    the act_id; the policy the tenant holds already journals nothing. No Idempotency-Key: a PUT replaces
    the policy. Since v0.9.1.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (ExportPolicyRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminAct | ErrorEnvelope | ExportSettings
    """

    return (
        await asyncio_detailed(
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
