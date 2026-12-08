from http import HTTPStatus
from typing import Any

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.operator_journal_key_verify_body import OperatorJournalKeyVerifyBody
from ...models.operator_journal_key_verify_response_202 import (
    OperatorJournalKeyVerifyResponse202,
)
from ...types import UNSET, Response, Unset


def _get_kwargs(
    *,
    body: OperatorJournalKeyVerifyBody | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}
    if not isinstance(x_request_id, Unset):
        headers["X-Request-Id"] = x_request_id

    if not isinstance(x_correlation_id, Unset):
        headers["X-Correlation-Id"] = x_correlation_id

    if not isinstance(traceparent, Unset):
        headers["traceparent"] = traceparent

    headers["OML-Operator-Token"] = oml_operator_token

    _kwargs: dict[str, Any] = {
        "method": "post",
        "url": "/v2/operator/journal-key/verify",
    }

    if not isinstance(body, Unset):
        _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | OperatorJournalKeyVerifyResponse202:
    if response.status_code == 202:
        response_202 = OperatorJournalKeyVerifyResponse202.from_dict(response.json())

        return response_202

    if response.status_code == 401:
        response_401 = ErrorEnvelope.from_dict(response.json())

        return response_401

    if response.status_code == 403:
        response_403 = ErrorEnvelope.from_dict(response.json())

        return response_403

    if response.status_code == 409:
        response_409 = ErrorEnvelope.from_dict(response.json())

        return response_409

    if response.status_code == 429:
        response_429 = ErrorEnvelope.from_dict(response.json())

        return response_429

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | OperatorJournalKeyVerifyResponse202]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    *,
    client: AuthenticatedClient | Client,
    body: OperatorJournalKeyVerifyBody | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> Response[ErrorEnvelope | OperatorJournalKeyVerifyResponse202]:
    """The operator, from the host, starts a check of every tenant's chain under the journal key in force,
    the pre-flight of a key rotation.

     Authenticated by the deployment token of this start alone, sent as OML-Operator-Token: at each start
    the server writes it to <operator.token_dir>/deployment.token, mode 0600, beside the tenants'
    operator tokens, and oml doctor --journal-key, run as root on the host, reads it (ADR-0002 d7i; the
    note of 2026-12-06 on ADR-0097 answer 13). Every bearer key, maintenance and admin keys included,
    and every tenant's operator token are refused access.verb_ceiling with details.reason
    deployment_token_only; no token, auth.missing; a start that wrote no deployment token admits no
    caller, auth.invalid with details.reason deployment_token_unwritten. Not an admin act: it seals
    nothing on any chain, journals nothing, and runs while writes are closed. The run verifies every
    tenant's chain from its verification checkpoint to its head under the key in force at each seq, and
    writes each verified tenant's checkpoint, signed by the running key (d7j); full ignores every
    checkpoint and verifies each chain from seq 1. With rotation, the running lead first checks what the
    restart will: previous_public_key is its own key, else the run fails previous_key_mismatch; the
    cross-signature verifies under it over the new key's rotation message, else cross_sig_invalid; the
    new key is not its own, else same_key; a chain that does not verify fails it
    previous_chain_unverified. A run that finds an event that does not verify closes writes at once
    through the one writes-open state, detail chain_unverified, until a start whose check passes, before
    it checks the next tenant, and deletes that tenant's checkpoint at or above it; a delete that fails
    three times is counted in checkpoint_invalidate_failed; and every break it finds leaves a chain-
    unverified marker in operator.token_dir, which keeps writes closed at every start until a passing
    full run removes it (the note of 2026-12-08, J2, J3, J6). One run at a time per deployment: a second
    is refused journal.verify_running (409, retryable). A full run starts at most once an hour per
    process, a placeholder: an earlier one is refused journal.verify_rate_limited (429, Retry-After).
    Since v0.9.2.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):
        body (OperatorJournalKeyVerifyBody | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | OperatorJournalKeyVerifyResponse202]
    """

    kwargs = _get_kwargs(
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        oml_operator_token=oml_operator_token,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    *,
    client: AuthenticatedClient | Client,
    body: OperatorJournalKeyVerifyBody | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> ErrorEnvelope | OperatorJournalKeyVerifyResponse202 | None:
    """The operator, from the host, starts a check of every tenant's chain under the journal key in force,
    the pre-flight of a key rotation.

     Authenticated by the deployment token of this start alone, sent as OML-Operator-Token: at each start
    the server writes it to <operator.token_dir>/deployment.token, mode 0600, beside the tenants'
    operator tokens, and oml doctor --journal-key, run as root on the host, reads it (ADR-0002 d7i; the
    note of 2026-12-06 on ADR-0097 answer 13). Every bearer key, maintenance and admin keys included,
    and every tenant's operator token are refused access.verb_ceiling with details.reason
    deployment_token_only; no token, auth.missing; a start that wrote no deployment token admits no
    caller, auth.invalid with details.reason deployment_token_unwritten. Not an admin act: it seals
    nothing on any chain, journals nothing, and runs while writes are closed. The run verifies every
    tenant's chain from its verification checkpoint to its head under the key in force at each seq, and
    writes each verified tenant's checkpoint, signed by the running key (d7j); full ignores every
    checkpoint and verifies each chain from seq 1. With rotation, the running lead first checks what the
    restart will: previous_public_key is its own key, else the run fails previous_key_mismatch; the
    cross-signature verifies under it over the new key's rotation message, else cross_sig_invalid; the
    new key is not its own, else same_key; a chain that does not verify fails it
    previous_chain_unverified. A run that finds an event that does not verify closes writes at once
    through the one writes-open state, detail chain_unverified, until a start whose check passes, before
    it checks the next tenant, and deletes that tenant's checkpoint at or above it; a delete that fails
    three times is counted in checkpoint_invalidate_failed; and every break it finds leaves a chain-
    unverified marker in operator.token_dir, which keeps writes closed at every start until a passing
    full run removes it (the note of 2026-12-08, J2, J3, J6). One run at a time per deployment: a second
    is refused journal.verify_running (409, retryable). A full run starts at most once an hour per
    process, a placeholder: an earlier one is refused journal.verify_rate_limited (429, Retry-After).
    Since v0.9.2.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):
        body (OperatorJournalKeyVerifyBody | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | OperatorJournalKeyVerifyResponse202
    """

    return sync_detailed(
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        oml_operator_token=oml_operator_token,
    ).parsed


async def asyncio_detailed(
    *,
    client: AuthenticatedClient | Client,
    body: OperatorJournalKeyVerifyBody | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> Response[ErrorEnvelope | OperatorJournalKeyVerifyResponse202]:
    """The operator, from the host, starts a check of every tenant's chain under the journal key in force,
    the pre-flight of a key rotation.

     Authenticated by the deployment token of this start alone, sent as OML-Operator-Token: at each start
    the server writes it to <operator.token_dir>/deployment.token, mode 0600, beside the tenants'
    operator tokens, and oml doctor --journal-key, run as root on the host, reads it (ADR-0002 d7i; the
    note of 2026-12-06 on ADR-0097 answer 13). Every bearer key, maintenance and admin keys included,
    and every tenant's operator token are refused access.verb_ceiling with details.reason
    deployment_token_only; no token, auth.missing; a start that wrote no deployment token admits no
    caller, auth.invalid with details.reason deployment_token_unwritten. Not an admin act: it seals
    nothing on any chain, journals nothing, and runs while writes are closed. The run verifies every
    tenant's chain from its verification checkpoint to its head under the key in force at each seq, and
    writes each verified tenant's checkpoint, signed by the running key (d7j); full ignores every
    checkpoint and verifies each chain from seq 1. With rotation, the running lead first checks what the
    restart will: previous_public_key is its own key, else the run fails previous_key_mismatch; the
    cross-signature verifies under it over the new key's rotation message, else cross_sig_invalid; the
    new key is not its own, else same_key; a chain that does not verify fails it
    previous_chain_unverified. A run that finds an event that does not verify closes writes at once
    through the one writes-open state, detail chain_unverified, until a start whose check passes, before
    it checks the next tenant, and deletes that tenant's checkpoint at or above it; a delete that fails
    three times is counted in checkpoint_invalidate_failed; and every break it finds leaves a chain-
    unverified marker in operator.token_dir, which keeps writes closed at every start until a passing
    full run removes it (the note of 2026-12-08, J2, J3, J6). One run at a time per deployment: a second
    is refused journal.verify_running (409, retryable). A full run starts at most once an hour per
    process, a placeholder: an earlier one is refused journal.verify_rate_limited (429, Retry-After).
    Since v0.9.2.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):
        body (OperatorJournalKeyVerifyBody | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | OperatorJournalKeyVerifyResponse202]
    """

    kwargs = _get_kwargs(
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        oml_operator_token=oml_operator_token,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    *,
    client: AuthenticatedClient | Client,
    body: OperatorJournalKeyVerifyBody | Unset = UNSET,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> ErrorEnvelope | OperatorJournalKeyVerifyResponse202 | None:
    """The operator, from the host, starts a check of every tenant's chain under the journal key in force,
    the pre-flight of a key rotation.

     Authenticated by the deployment token of this start alone, sent as OML-Operator-Token: at each start
    the server writes it to <operator.token_dir>/deployment.token, mode 0600, beside the tenants'
    operator tokens, and oml doctor --journal-key, run as root on the host, reads it (ADR-0002 d7i; the
    note of 2026-12-06 on ADR-0097 answer 13). Every bearer key, maintenance and admin keys included,
    and every tenant's operator token are refused access.verb_ceiling with details.reason
    deployment_token_only; no token, auth.missing; a start that wrote no deployment token admits no
    caller, auth.invalid with details.reason deployment_token_unwritten. Not an admin act: it seals
    nothing on any chain, journals nothing, and runs while writes are closed. The run verifies every
    tenant's chain from its verification checkpoint to its head under the key in force at each seq, and
    writes each verified tenant's checkpoint, signed by the running key (d7j); full ignores every
    checkpoint and verifies each chain from seq 1. With rotation, the running lead first checks what the
    restart will: previous_public_key is its own key, else the run fails previous_key_mismatch; the
    cross-signature verifies under it over the new key's rotation message, else cross_sig_invalid; the
    new key is not its own, else same_key; a chain that does not verify fails it
    previous_chain_unverified. A run that finds an event that does not verify closes writes at once
    through the one writes-open state, detail chain_unverified, until a start whose check passes, before
    it checks the next tenant, and deletes that tenant's checkpoint at or above it; a delete that fails
    three times is counted in checkpoint_invalidate_failed; and every break it finds leaves a chain-
    unverified marker in operator.token_dir, which keeps writes closed at every start until a passing
    full run removes it (the note of 2026-12-08, J2, J3, J6). One run at a time per deployment: a second
    is refused journal.verify_running (409, retryable). A full run starts at most once an hour per
    process, a placeholder: an earlier one is refused journal.verify_rate_limited (429, Retry-After).
    Since v0.9.2.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):
        body (OperatorJournalKeyVerifyBody | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | OperatorJournalKeyVerifyResponse202
    """

    return (
        await asyncio_detailed(
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            oml_operator_token=oml_operator_token,
        )
    ).parsed
