from http import HTTPStatus
from typing import Any

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.verdict_request import VerdictRequest
from ...models.verdict_result import VerdictResult
from ...types import UNSET, Response, Unset


def _get_kwargs(
    *,
    body: VerdictRequest,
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
        "url": "/v2/review/verdicts",
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | VerdictResult:
    if response.status_code == 200:
        response_200 = VerdictResult.from_dict(response.json())

        return response_200

    if response.status_code == 403:
        response_403 = ErrorEnvelope.from_dict(response.json())

        return response_403

    if response.status_code == 409:
        response_409 = ErrorEnvelope.from_dict(response.json())

        return response_409

    if response.status_code == 415:
        response_415 = ErrorEnvelope.from_dict(response.json())

        return response_415

    if response.status_code == 429:
        response_429 = ErrorEnvelope.from_dict(response.json())

        return response_429

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | VerdictResult]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    *,
    client: AuthenticatedClient | Client,
    body: VerdictRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[ErrorEnvelope | VerdictResult]:
    """Verdict against a valid serve; the journalled verdict records the served digests.

     Requires: reviewer(review), valid unexpired unconsumed serve bound to this key (review.serve_invalid
    names the failure); a key linked to a disabled person is access.verb_ceiling, details.reason
    person_disabled (ADR-0085 N19; since v0.9.1), and reviewer effective access on the row's workspace,
    resolved by the refusal order of docs/architecture/roles-and-keys.md: access.grant_refused with
    needed_role reviewer where reader is effective there, access.not_found otherwise (ADR-0025 d1); a
    used_by: service key is refused with access.verb_ceiling before any lookup. An approve that would
    ratify a supersession whose target is no longer the tip of the successor's own workspace and
    claim_key is refused with 409 submission.tip_conflict (details.current_tip when readable); nothing
    is journalled and the serve_id is not consumed (ADR-0025 d10). An approval of a steering or
    guardrail version, an instruction, or of a successor of another kind that replaces one, counts only
    from a person's reviewer key (used_by person, no crew, no profile); any other key is refused 403
    review.person_required, details.reason instruction_needs_person and details.kind the instruction's
    kind, the replaced version's for such a successor, nothing is journalled and the version stays held,
    while a reject from it is admitted (ADR-0080 d3, d16). In a protected workspace, or one with a
    published or withdrawn release, an approval of an imported version counts only from a person's
    reviewer key of a person other than the importer, judged where the version is at the verdict; any
    other is 403 review.person_required, details.reason imported_needs_person, and the version stays
    held (ADR-0084 D4; since v0.9.0). Resulting state: promoted, held (more verdicts needed) or
    rejected. serve_id is optional: omitted, the verdict applies to the one review item this key has
    claimed through review next, and with none or several it is refused with request.validation,
    details.field /serve_id, nothing journalled; the default rests on the claimed queue row, not on a
    serve record (#130; ADR-0039 d10). The Idempotency-Key record, scoped to the key and a nil
    workspace, is looked up before the default resolves: a retry of a committed verdict replays its
    stored response with Idempotency-Replay: true and never applies to another item. Outside a person's
    own root, a verdict from a key acting for the person whose key wrote the version, approve or reject,
    is review.author_in_lineage with details.reason same_person; inside it the verdict counts, marked
    same_user (ADR-0001 d5; ADR-0082 d7; since v0.8.3).

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (VerdictRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | VerdictResult]
    """

    kwargs = _get_kwargs(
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
    *,
    client: AuthenticatedClient | Client,
    body: VerdictRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | VerdictResult | None:
    """Verdict against a valid serve; the journalled verdict records the served digests.

     Requires: reviewer(review), valid unexpired unconsumed serve bound to this key (review.serve_invalid
    names the failure); a key linked to a disabled person is access.verb_ceiling, details.reason
    person_disabled (ADR-0085 N19; since v0.9.1), and reviewer effective access on the row's workspace,
    resolved by the refusal order of docs/architecture/roles-and-keys.md: access.grant_refused with
    needed_role reviewer where reader is effective there, access.not_found otherwise (ADR-0025 d1); a
    used_by: service key is refused with access.verb_ceiling before any lookup. An approve that would
    ratify a supersession whose target is no longer the tip of the successor's own workspace and
    claim_key is refused with 409 submission.tip_conflict (details.current_tip when readable); nothing
    is journalled and the serve_id is not consumed (ADR-0025 d10). An approval of a steering or
    guardrail version, an instruction, or of a successor of another kind that replaces one, counts only
    from a person's reviewer key (used_by person, no crew, no profile); any other key is refused 403
    review.person_required, details.reason instruction_needs_person and details.kind the instruction's
    kind, the replaced version's for such a successor, nothing is journalled and the version stays held,
    while a reject from it is admitted (ADR-0080 d3, d16). In a protected workspace, or one with a
    published or withdrawn release, an approval of an imported version counts only from a person's
    reviewer key of a person other than the importer, judged where the version is at the verdict; any
    other is 403 review.person_required, details.reason imported_needs_person, and the version stays
    held (ADR-0084 D4; since v0.9.0). Resulting state: promoted, held (more verdicts needed) or
    rejected. serve_id is optional: omitted, the verdict applies to the one review item this key has
    claimed through review next, and with none or several it is refused with request.validation,
    details.field /serve_id, nothing journalled; the default rests on the claimed queue row, not on a
    serve record (#130; ADR-0039 d10). The Idempotency-Key record, scoped to the key and a nil
    workspace, is looked up before the default resolves: a retry of a committed verdict replays its
    stored response with Idempotency-Replay: true and never applies to another item. Outside a person's
    own root, a verdict from a key acting for the person whose key wrote the version, approve or reject,
    is review.author_in_lineage with details.reason same_person; inside it the verdict counts, marked
    same_user (ADR-0001 d5; ADR-0082 d7; since v0.8.3).

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (VerdictRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | VerdictResult
    """

    return sync_detailed(
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    *,
    client: AuthenticatedClient | Client,
    body: VerdictRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> Response[ErrorEnvelope | VerdictResult]:
    """Verdict against a valid serve; the journalled verdict records the served digests.

     Requires: reviewer(review), valid unexpired unconsumed serve bound to this key (review.serve_invalid
    names the failure); a key linked to a disabled person is access.verb_ceiling, details.reason
    person_disabled (ADR-0085 N19; since v0.9.1), and reviewer effective access on the row's workspace,
    resolved by the refusal order of docs/architecture/roles-and-keys.md: access.grant_refused with
    needed_role reviewer where reader is effective there, access.not_found otherwise (ADR-0025 d1); a
    used_by: service key is refused with access.verb_ceiling before any lookup. An approve that would
    ratify a supersession whose target is no longer the tip of the successor's own workspace and
    claim_key is refused with 409 submission.tip_conflict (details.current_tip when readable); nothing
    is journalled and the serve_id is not consumed (ADR-0025 d10). An approval of a steering or
    guardrail version, an instruction, or of a successor of another kind that replaces one, counts only
    from a person's reviewer key (used_by person, no crew, no profile); any other key is refused 403
    review.person_required, details.reason instruction_needs_person and details.kind the instruction's
    kind, the replaced version's for such a successor, nothing is journalled and the version stays held,
    while a reject from it is admitted (ADR-0080 d3, d16). In a protected workspace, or one with a
    published or withdrawn release, an approval of an imported version counts only from a person's
    reviewer key of a person other than the importer, judged where the version is at the verdict; any
    other is 403 review.person_required, details.reason imported_needs_person, and the version stays
    held (ADR-0084 D4; since v0.9.0). Resulting state: promoted, held (more verdicts needed) or
    rejected. serve_id is optional: omitted, the verdict applies to the one review item this key has
    claimed through review next, and with none or several it is refused with request.validation,
    details.field /serve_id, nothing journalled; the default rests on the claimed queue row, not on a
    serve record (#130; ADR-0039 d10). The Idempotency-Key record, scoped to the key and a nil
    workspace, is looked up before the default resolves: a retry of a committed verdict replays its
    stored response with Idempotency-Replay: true and never applies to another item. Outside a person's
    own root, a verdict from a key acting for the person whose key wrote the version, approve or reject,
    is review.author_in_lineage with details.reason same_person; inside it the verdict counts, marked
    same_user (ADR-0001 d5; ADR-0082 d7; since v0.8.3).

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (VerdictRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | VerdictResult]
    """

    kwargs = _get_kwargs(
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    *,
    client: AuthenticatedClient | Client,
    body: VerdictRequest,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str,
) -> ErrorEnvelope | VerdictResult | None:
    """Verdict against a valid serve; the journalled verdict records the served digests.

     Requires: reviewer(review), valid unexpired unconsumed serve bound to this key (review.serve_invalid
    names the failure); a key linked to a disabled person is access.verb_ceiling, details.reason
    person_disabled (ADR-0085 N19; since v0.9.1), and reviewer effective access on the row's workspace,
    resolved by the refusal order of docs/architecture/roles-and-keys.md: access.grant_refused with
    needed_role reviewer where reader is effective there, access.not_found otherwise (ADR-0025 d1); a
    used_by: service key is refused with access.verb_ceiling before any lookup. An approve that would
    ratify a supersession whose target is no longer the tip of the successor's own workspace and
    claim_key is refused with 409 submission.tip_conflict (details.current_tip when readable); nothing
    is journalled and the serve_id is not consumed (ADR-0025 d10). An approval of a steering or
    guardrail version, an instruction, or of a successor of another kind that replaces one, counts only
    from a person's reviewer key (used_by person, no crew, no profile); any other key is refused 403
    review.person_required, details.reason instruction_needs_person and details.kind the instruction's
    kind, the replaced version's for such a successor, nothing is journalled and the version stays held,
    while a reject from it is admitted (ADR-0080 d3, d16). In a protected workspace, or one with a
    published or withdrawn release, an approval of an imported version counts only from a person's
    reviewer key of a person other than the importer, judged where the version is at the verdict; any
    other is 403 review.person_required, details.reason imported_needs_person, and the version stays
    held (ADR-0084 D4; since v0.9.0). Resulting state: promoted, held (more verdicts needed) or
    rejected. serve_id is optional: omitted, the verdict applies to the one review item this key has
    claimed through review next, and with none or several it is refused with request.validation,
    details.field /serve_id, nothing journalled; the default rests on the claimed queue row, not on a
    serve record (#130; ADR-0039 d10). The Idempotency-Key record, scoped to the key and a nil
    workspace, is looked up before the default resolves: a retry of a committed verdict replays its
    stored response with Idempotency-Replay: true and never applies to another item. Outside a person's
    own root, a verdict from a key acting for the person whose key wrote the version, approve or reject,
    is review.author_in_lineage with details.reason same_person; inside it the verdict counts, marked
    same_user (ADR-0001 d5; ADR-0082 d7; since v0.8.3).

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str):
        body (VerdictRequest):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | VerdictResult
    """

    return (
        await asyncio_detailed(
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            idempotency_key=idempotency_key,
        )
    ).parsed
