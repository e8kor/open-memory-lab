from http import HTTPStatus
from typing import Any

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.operator_journal_key_response_200 import OperatorJournalKeyResponse200
from ...types import UNSET, Response, Unset


def _get_kwargs(
    *,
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
        "method": "get",
        "url": "/v2/operator/journal-key",
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | OperatorJournalKeyResponse200:
    if response.status_code == 200:
        response_200 = OperatorJournalKeyResponse200.from_dict(response.json())

        return response_200

    if response.status_code == 401:
        response_401 = ErrorEnvelope.from_dict(response.json())

        return response_401

    if response.status_code == 403:
        response_403 = ErrorEnvelope.from_dict(response.json())

        return response_403

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | OperatorJournalKeyResponse200]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> Response[ErrorEnvelope | OperatorJournalKeyResponse200]:
    """The journal key in force, whether writes are open, and what the start found of each chain.

     Authenticated as operatorJournalKeyVerify is, by the deployment token alone (ADR-0002 d7i). chains
    counts the tenants whose chain head was the lead's key's at the start (current), those rotated at it
    (rotated_at_start), and those it refused (refused). detail names why writes are closed:
    chain_unverified (a run found an event that does not verify, d7j) or the start's journal key
    refusal, or null. checkpoints are the start's: rows ignored by reason, the most events any chain
    held past its checkpoint (behind), rows that could not be written (write_failed), and rows above a
    break that could not be deleted (invalidate_failed); markers counts the chain-unverified markers in
    operator.token_dir now, markers_unknown those naming no tenant the server holds, markers_unread
    whether they could be read, and marker_unwritten those this process could not write (the note of
    2026-12-08, J6); last_run is the latest run. oml doctor --journal-key prints journal.verify,
    journal.chain_unverified, journal.checkpoint_invalidate_failed, journal.unverified_marker,
    journal.unverified_marker_unknown, journal.unverified_marker_unread,
    journal.unverified_marker_unwritten, journal.checkpoint_ignored, journal.checkpoint_behind and
    journal.checkpoint_write_failed from it. Since v0.9.2.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | OperatorJournalKeyResponse200]
    """

    kwargs = _get_kwargs(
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
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> ErrorEnvelope | OperatorJournalKeyResponse200 | None:
    """The journal key in force, whether writes are open, and what the start found of each chain.

     Authenticated as operatorJournalKeyVerify is, by the deployment token alone (ADR-0002 d7i). chains
    counts the tenants whose chain head was the lead's key's at the start (current), those rotated at it
    (rotated_at_start), and those it refused (refused). detail names why writes are closed:
    chain_unverified (a run found an event that does not verify, d7j) or the start's journal key
    refusal, or null. checkpoints are the start's: rows ignored by reason, the most events any chain
    held past its checkpoint (behind), rows that could not be written (write_failed), and rows above a
    break that could not be deleted (invalidate_failed); markers counts the chain-unverified markers in
    operator.token_dir now, markers_unknown those naming no tenant the server holds, markers_unread
    whether they could be read, and marker_unwritten those this process could not write (the note of
    2026-12-08, J6); last_run is the latest run. oml doctor --journal-key prints journal.verify,
    journal.chain_unverified, journal.checkpoint_invalidate_failed, journal.unverified_marker,
    journal.unverified_marker_unknown, journal.unverified_marker_unread,
    journal.unverified_marker_unwritten, journal.checkpoint_ignored, journal.checkpoint_behind and
    journal.checkpoint_write_failed from it. Since v0.9.2.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | OperatorJournalKeyResponse200
    """

    return sync_detailed(
        client=client,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        oml_operator_token=oml_operator_token,
    ).parsed


async def asyncio_detailed(
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> Response[ErrorEnvelope | OperatorJournalKeyResponse200]:
    """The journal key in force, whether writes are open, and what the start found of each chain.

     Authenticated as operatorJournalKeyVerify is, by the deployment token alone (ADR-0002 d7i). chains
    counts the tenants whose chain head was the lead's key's at the start (current), those rotated at it
    (rotated_at_start), and those it refused (refused). detail names why writes are closed:
    chain_unverified (a run found an event that does not verify, d7j) or the start's journal key
    refusal, or null. checkpoints are the start's: rows ignored by reason, the most events any chain
    held past its checkpoint (behind), rows that could not be written (write_failed), and rows above a
    break that could not be deleted (invalidate_failed); markers counts the chain-unverified markers in
    operator.token_dir now, markers_unknown those naming no tenant the server holds, markers_unread
    whether they could be read, and marker_unwritten those this process could not write (the note of
    2026-12-08, J6); last_run is the latest run. oml doctor --journal-key prints journal.verify,
    journal.chain_unverified, journal.checkpoint_invalidate_failed, journal.unverified_marker,
    journal.unverified_marker_unknown, journal.unverified_marker_unread,
    journal.unverified_marker_unwritten, journal.checkpoint_ignored, journal.checkpoint_behind and
    journal.checkpoint_write_failed from it. Since v0.9.2.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | OperatorJournalKeyResponse200]
    """

    kwargs = _get_kwargs(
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
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    oml_operator_token: str,
) -> ErrorEnvelope | OperatorJournalKeyResponse200 | None:
    """The journal key in force, whether writes are open, and what the start found of each chain.

     Authenticated as operatorJournalKeyVerify is, by the deployment token alone (ADR-0002 d7i). chains
    counts the tenants whose chain head was the lead's key's at the start (current), those rotated at it
    (rotated_at_start), and those it refused (refused). detail names why writes are closed:
    chain_unverified (a run found an event that does not verify, d7j) or the start's journal key
    refusal, or null. checkpoints are the start's: rows ignored by reason, the most events any chain
    held past its checkpoint (behind), rows that could not be written (write_failed), and rows above a
    break that could not be deleted (invalidate_failed); markers counts the chain-unverified markers in
    operator.token_dir now, markers_unknown those naming no tenant the server holds, markers_unread
    whether they could be read, and marker_unwritten those this process could not write (the note of
    2026-12-08, J6); last_run is the latest run. oml doctor --journal-key prints journal.verify,
    journal.chain_unverified, journal.checkpoint_invalidate_failed, journal.unverified_marker,
    journal.unverified_marker_unknown, journal.unverified_marker_unread,
    journal.unverified_marker_unwritten, journal.checkpoint_ignored, journal.checkpoint_behind and
    journal.checkpoint_write_failed from it. Since v0.9.2.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        oml_operator_token (str):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | OperatorJournalKeyResponse200
    """

    return (
        await asyncio_detailed(
            client=client,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            oml_operator_token=oml_operator_token,
        )
    ).parsed
