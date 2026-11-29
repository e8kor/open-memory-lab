from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.account_usage import AccountUsage
from ...models.error_envelope import ErrorEnvelope
from ...types import UNSET, Response, Unset


def _get_kwargs(
    account: str,
    *,
    reason: str | Unset = UNSET,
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

    params = {k: v for k, v in params.items() if v is not UNSET and v is not None}

    _kwargs: dict[str, Any] = {
        "method": "delete",
        "url": "/v2/admin/accounts/{account}/profile".format(
            account=quote(str(account), safe=""),
        ),
        "params": params,
    }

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
    reason: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AccountUsage | ErrorEnvelope]:
    """Take an account's quota profile and its overrides away, so it is on the deployment's default again.

     Requires: admin key role (ADR-0071 d5); every other role answers access.verb_ceiling. Removes the
    profile an admin assigned and every override of the account. The account is then on the deployment's
    default: the sign-up profile in the sign-up tenant, and no limits outside it. An admin act classed
    as the set is (ADR-0097 d15): no limits are above every limit, so leaving a profile outside the
    sign-up tenant is raise_limits and waits on a second admin person outside sole_admin, with the
    reason the reason parameter carries. Journalled as account.profile_set with a null profile and no
    overrides, also for an account that had none assigned; the limits hold from the next write. Answers
    the account's usage under what holds, with admin_act. Deletes no memory, key or count. No
    Idempotency-Key: a clear that takes effect at once is idempotent by its replace semantics, and the
    same clear sent again while it waits answers the pending admin_act (202) and journals nothing.

    Args:
        account (str):
        reason (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AccountUsage | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        account=account,
        reason=reason,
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
    reason: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AccountUsage | ErrorEnvelope | None:
    """Take an account's quota profile and its overrides away, so it is on the deployment's default again.

     Requires: admin key role (ADR-0071 d5); every other role answers access.verb_ceiling. Removes the
    profile an admin assigned and every override of the account. The account is then on the deployment's
    default: the sign-up profile in the sign-up tenant, and no limits outside it. An admin act classed
    as the set is (ADR-0097 d15): no limits are above every limit, so leaving a profile outside the
    sign-up tenant is raise_limits and waits on a second admin person outside sole_admin, with the
    reason the reason parameter carries. Journalled as account.profile_set with a null profile and no
    overrides, also for an account that had none assigned; the limits hold from the next write. Answers
    the account's usage under what holds, with admin_act. Deletes no memory, key or count. No
    Idempotency-Key: a clear that takes effect at once is idempotent by its replace semantics, and the
    same clear sent again while it waits answers the pending admin_act (202) and journals nothing.

    Args:
        account (str):
        reason (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AccountUsage | ErrorEnvelope
    """

    return sync_detailed(
        account=account,
        client=client,
        reason=reason,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    account: str,
    *,
    client: AuthenticatedClient | Client,
    reason: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AccountUsage | ErrorEnvelope]:
    """Take an account's quota profile and its overrides away, so it is on the deployment's default again.

     Requires: admin key role (ADR-0071 d5); every other role answers access.verb_ceiling. Removes the
    profile an admin assigned and every override of the account. The account is then on the deployment's
    default: the sign-up profile in the sign-up tenant, and no limits outside it. An admin act classed
    as the set is (ADR-0097 d15): no limits are above every limit, so leaving a profile outside the
    sign-up tenant is raise_limits and waits on a second admin person outside sole_admin, with the
    reason the reason parameter carries. Journalled as account.profile_set with a null profile and no
    overrides, also for an account that had none assigned; the limits hold from the next write. Answers
    the account's usage under what holds, with admin_act. Deletes no memory, key or count. No
    Idempotency-Key: a clear that takes effect at once is idempotent by its replace semantics, and the
    same clear sent again while it waits answers the pending admin_act (202) and journals nothing.

    Args:
        account (str):
        reason (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AccountUsage | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        account=account,
        reason=reason,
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
    reason: str | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AccountUsage | ErrorEnvelope | None:
    """Take an account's quota profile and its overrides away, so it is on the deployment's default again.

     Requires: admin key role (ADR-0071 d5); every other role answers access.verb_ceiling. Removes the
    profile an admin assigned and every override of the account. The account is then on the deployment's
    default: the sign-up profile in the sign-up tenant, and no limits outside it. An admin act classed
    as the set is (ADR-0097 d15): no limits are above every limit, so leaving a profile outside the
    sign-up tenant is raise_limits and waits on a second admin person outside sole_admin, with the
    reason the reason parameter carries. Journalled as account.profile_set with a null profile and no
    overrides, also for an account that had none assigned; the limits hold from the next write. Answers
    the account's usage under what holds, with admin_act. Deletes no memory, key or count. No
    Idempotency-Key: a clear that takes effect at once is idempotent by its replace semantics, and the
    same clear sent again while it waits answers the pending admin_act (202) and journals nothing.

    Args:
        account (str):
        reason (str | Unset):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):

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
            reason=reason,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
