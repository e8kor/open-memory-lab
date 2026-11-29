from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.account_profile_request import AccountProfileRequest
from ...models.account_usage import AccountUsage
from ...models.error_envelope import ErrorEnvelope
from ...types import UNSET, Response, Unset


def _get_kwargs(
    account: str,
    *,
    body: AccountProfileRequest,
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
        "url": "/v2/admin/accounts/{account}/profile".format(
            account=quote(str(account), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> AccountUsage | ErrorEnvelope:
    if response.status_code == 200:
        response_200 = AccountUsage.from_dict(response.json())

        return response_200

    if response.status_code == 202:
        response_202 = AccountUsage.from_dict(response.json())

        return response_202

    if response.status_code == 400:
        response_400 = ErrorEnvelope.from_dict(response.json())

        return response_400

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
) -> Response[AccountUsage | ErrorEnvelope]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    account: str,
    *,
    client: AuthenticatedClient | Client,
    body: AccountProfileRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AccountUsage | ErrorEnvelope]:
    """Set an account's quota profile and its overrides, replacing the ones it had.

     Requires: admin key role (ADR-0071 d5, d6). profile names a profile the configuration declares, or
    request.validation with details.field profile; overrides maps a quota to its limit, each from 0 to
    that quota's maximum (1,000,000, or 1,000,000,000,000 for text_bytes), and an unknown quota is
    request.validation with details.field overrides. Omitted overrides clear the account's. An admin act
    (ADR-0097 d2, d15): raise_limits when any quota's effective limit rises, which waits on a second
    admin person outside sole_admin, requires a reason and journals only admin.act until confirmed
    (202); lower_limits when none rises, at once; a change that raises one quota and lowers another is
    request.validation with details.field /, sent as two acts. Journalled as account.profile_set naming
    the act; the new limits hold from the next write. Answers the account's usage under what holds, with
    admin_act. No Idempotency-Key: a change that takes effect at once is idempotent by its replace
    semantics, and the same raise sent again by the same admin person over the account as the act found
    it answers the pending admin_act (202) and journals nothing. Its confirmation applies exactly the
    change the act shows, and only while the account's profile and every override equal what they were
    when the act was taken; any move since, a lowering included, is request.validation with
    details.field act and details.reason changed_since.

    Args:
        account (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (AccountProfileRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AccountUsage | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        account=account,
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
    account: str,
    *,
    client: AuthenticatedClient | Client,
    body: AccountProfileRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AccountUsage | ErrorEnvelope | None:
    """Set an account's quota profile and its overrides, replacing the ones it had.

     Requires: admin key role (ADR-0071 d5, d6). profile names a profile the configuration declares, or
    request.validation with details.field profile; overrides maps a quota to its limit, each from 0 to
    that quota's maximum (1,000,000, or 1,000,000,000,000 for text_bytes), and an unknown quota is
    request.validation with details.field overrides. Omitted overrides clear the account's. An admin act
    (ADR-0097 d2, d15): raise_limits when any quota's effective limit rises, which waits on a second
    admin person outside sole_admin, requires a reason and journals only admin.act until confirmed
    (202); lower_limits when none rises, at once; a change that raises one quota and lowers another is
    request.validation with details.field /, sent as two acts. Journalled as account.profile_set naming
    the act; the new limits hold from the next write. Answers the account's usage under what holds, with
    admin_act. No Idempotency-Key: a change that takes effect at once is idempotent by its replace
    semantics, and the same raise sent again by the same admin person over the account as the act found
    it answers the pending admin_act (202) and journals nothing. Its confirmation applies exactly the
    change the act shows, and only while the account's profile and every override equal what they were
    when the act was taken; any move since, a lowering included, is request.validation with
    details.field act and details.reason changed_since.

    Args:
        account (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (AccountProfileRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AccountUsage | ErrorEnvelope
    """

    return sync_detailed(
        account=account,
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    account: str,
    *,
    client: AuthenticatedClient | Client,
    body: AccountProfileRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AccountUsage | ErrorEnvelope]:
    """Set an account's quota profile and its overrides, replacing the ones it had.

     Requires: admin key role (ADR-0071 d5, d6). profile names a profile the configuration declares, or
    request.validation with details.field profile; overrides maps a quota to its limit, each from 0 to
    that quota's maximum (1,000,000, or 1,000,000,000,000 for text_bytes), and an unknown quota is
    request.validation with details.field overrides. Omitted overrides clear the account's. An admin act
    (ADR-0097 d2, d15): raise_limits when any quota's effective limit rises, which waits on a second
    admin person outside sole_admin, requires a reason and journals only admin.act until confirmed
    (202); lower_limits when none rises, at once; a change that raises one quota and lowers another is
    request.validation with details.field /, sent as two acts. Journalled as account.profile_set naming
    the act; the new limits hold from the next write. Answers the account's usage under what holds, with
    admin_act. No Idempotency-Key: a change that takes effect at once is idempotent by its replace
    semantics, and the same raise sent again by the same admin person over the account as the act found
    it answers the pending admin_act (202) and journals nothing. Its confirmation applies exactly the
    change the act shows, and only while the account's profile and every override equal what they were
    when the act was taken; any move since, a lowering included, is request.validation with
    details.field act and details.reason changed_since.

    Args:
        account (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (AccountProfileRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AccountUsage | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        account=account,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    account: str,
    *,
    client: AuthenticatedClient | Client,
    body: AccountProfileRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AccountUsage | ErrorEnvelope | None:
    """Set an account's quota profile and its overrides, replacing the ones it had.

     Requires: admin key role (ADR-0071 d5, d6). profile names a profile the configuration declares, or
    request.validation with details.field profile; overrides maps a quota to its limit, each from 0 to
    that quota's maximum (1,000,000, or 1,000,000,000,000 for text_bytes), and an unknown quota is
    request.validation with details.field overrides. Omitted overrides clear the account's. An admin act
    (ADR-0097 d2, d15): raise_limits when any quota's effective limit rises, which waits on a second
    admin person outside sole_admin, requires a reason and journals only admin.act until confirmed
    (202); lower_limits when none rises, at once; a change that raises one quota and lowers another is
    request.validation with details.field /, sent as two acts. Journalled as account.profile_set naming
    the act; the new limits hold from the next write. Answers the account's usage under what holds, with
    admin_act. No Idempotency-Key: a change that takes effect at once is idempotent by its replace
    semantics, and the same raise sent again by the same admin person over the account as the act found
    it answers the pending admin_act (202) and journals nothing. Its confirmation applies exactly the
    change the act shows, and only while the account's profile and every override equal what they were
    when the act was taken; any move since, a lowering included, is request.validation with
    details.field act and details.reason changed_since.

    Args:
        account (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (AccountProfileRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AccountUsage | ErrorEnvelope
    """

    return (
        await asyncio_detailed(
            account=account,
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
