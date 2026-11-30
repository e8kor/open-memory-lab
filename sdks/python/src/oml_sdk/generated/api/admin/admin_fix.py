from http import HTTPStatus
from typing import Any

import httpx

from ...client import AuthenticatedClient, Client
from ...models.admin_act import AdminAct
from ...models.admin_fix_body import AdminFixBody
from ...models.error_envelope import ErrorEnvelope
from ...models.fix import Fix
from ...types import UNSET, Response, Unset


def _get_kwargs(
    *,
    body: AdminFixBody,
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
        "url": "/v2/admin/fixes",
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> AdminAct | ErrorEnvelope | Fix:
    if response.status_code == 201:
        response_201 = Fix.from_dict(response.json())

        return response_201

    if response.status_code == 202:
        response_202 = AdminAct.from_dict(response.json())

        return response_202

    if response.status_code == 403:
        response_403 = ErrorEnvelope.from_dict(response.json())

        return response_403

    if response.status_code == 404:
        response_404 = ErrorEnvelope.from_dict(response.json())

        return response_404

    if response.status_code == 409:
        response_409 = ErrorEnvelope.from_dict(response.json())

        return response_409

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[AdminAct | ErrorEnvelope | Fix]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    *,
    client: AuthenticatedClient | Client,
    body: AdminFixBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminAct | ErrorEnvelope | Fix]:
    """Take a marked break-glass fix that serves at once and waits for a person to confirm or revert it.

     Requires: admin key role, used by a person and linked to that person (ADR-0089 d1, the operator's
    decision of 2026-11-19); another admin key answers admin.fix_requires_person, details.reason
    not_used_by_person or unlinked, every other role access.verb_ceiling. act is demote (an approved
    version; the claim's tip returns to its latest earlier approved version, or none), edit (body and
    optional title replace the served tip), retire (the served tip is retired, reason as its body) or
    erase (every version of the claim is crypto-shredded: at once, marked sole_admin, in a tenant that
    has never had two live admin persons; otherwise every approved version of the claim is demoted at
    once as the fix, the bytes are kept, and the shred waits, unexpiring, on a second admin person's
    POST /v2/admin/acts/{act}/confirm, while a decline leaves the claim demoted (ADR-0097 d4). An erase
    of a version that is not approved, outside sole_admin, has nothing to demote: it answers 202 with
    the pending shred act alone and makes no fix, the operator's decision of 2026-11-27). reason is 1 to
    1,024 bytes, stored in clear and scanned. One commit journals the lifecycle event the act causes,
    then admin.fix naming it. An edit's body is scanned as its kind requires: a veto answers
    submission.scan_veto and a hold admin.fix_held_by_scan. In a frozen workspace an edit or retirement
    answers workspace.frozen. A demotion of a version that is not approved answers
    admin.fix_target_not_promoted. Since v0.9.0 act may roll a release back (ADR-0085 d13; ADR-0089 A3
    of 2026-11-30): release_withdraw withdraws a published release at once, journalled
    workspace.release_withdrawn naming the fix; release_repoint re-points the release's workspace's
    latest to that earlier published release, journalled workspace.release_repointed and read latest_by
    admin_fix until a person's next publish there, which settles the fix superseded. Each sets
    loosens_guardrail when the served set loosens and is confirmed or reverted only by a person other
    than the admin's own. A release that is not published answers workspace.release_refused,
    details.reason state; a re-point to a release not earlier than the workspace's newest, or the one
    latest serves there now, details.reason not_earlier. Since v0.9.0 act may roll an import back
    (ADR-0089 d2; decision 7 of 2026-11-29; #472): import_rollback names an import of the tenant that
    has ended (a running one is request.validation, details.field /target); as the head reads them, each
    version the import recorded that is its claim's approved tip is retired where the import created the
    key and demoted otherwise, each as a member fix of its own journalled admin.fix with parent_fix_id;
    each held one is marked import_rolled_back, read as rolled_back in its import_provenance; each
    approved one that is no longer its claim's tip is left and named superseded, and any other skipped.
    members names each. The rollback is confirmed or reverted whole, never one member: a revert restores
    each member whose claim still serves what the rollback made it serve, names the others superseded,
    and clears the marks. Not idempotent. Since v0.8.4.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (AdminFixBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminAct | ErrorEnvelope | Fix]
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
    body: AdminFixBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminAct | ErrorEnvelope | Fix | None:
    """Take a marked break-glass fix that serves at once and waits for a person to confirm or revert it.

     Requires: admin key role, used by a person and linked to that person (ADR-0089 d1, the operator's
    decision of 2026-11-19); another admin key answers admin.fix_requires_person, details.reason
    not_used_by_person or unlinked, every other role access.verb_ceiling. act is demote (an approved
    version; the claim's tip returns to its latest earlier approved version, or none), edit (body and
    optional title replace the served tip), retire (the served tip is retired, reason as its body) or
    erase (every version of the claim is crypto-shredded: at once, marked sole_admin, in a tenant that
    has never had two live admin persons; otherwise every approved version of the claim is demoted at
    once as the fix, the bytes are kept, and the shred waits, unexpiring, on a second admin person's
    POST /v2/admin/acts/{act}/confirm, while a decline leaves the claim demoted (ADR-0097 d4). An erase
    of a version that is not approved, outside sole_admin, has nothing to demote: it answers 202 with
    the pending shred act alone and makes no fix, the operator's decision of 2026-11-27). reason is 1 to
    1,024 bytes, stored in clear and scanned. One commit journals the lifecycle event the act causes,
    then admin.fix naming it. An edit's body is scanned as its kind requires: a veto answers
    submission.scan_veto and a hold admin.fix_held_by_scan. In a frozen workspace an edit or retirement
    answers workspace.frozen. A demotion of a version that is not approved answers
    admin.fix_target_not_promoted. Since v0.9.0 act may roll a release back (ADR-0085 d13; ADR-0089 A3
    of 2026-11-30): release_withdraw withdraws a published release at once, journalled
    workspace.release_withdrawn naming the fix; release_repoint re-points the release's workspace's
    latest to that earlier published release, journalled workspace.release_repointed and read latest_by
    admin_fix until a person's next publish there, which settles the fix superseded. Each sets
    loosens_guardrail when the served set loosens and is confirmed or reverted only by a person other
    than the admin's own. A release that is not published answers workspace.release_refused,
    details.reason state; a re-point to a release not earlier than the workspace's newest, or the one
    latest serves there now, details.reason not_earlier. Since v0.9.0 act may roll an import back
    (ADR-0089 d2; decision 7 of 2026-11-29; #472): import_rollback names an import of the tenant that
    has ended (a running one is request.validation, details.field /target); as the head reads them, each
    version the import recorded that is its claim's approved tip is retired where the import created the
    key and demoted otherwise, each as a member fix of its own journalled admin.fix with parent_fix_id;
    each held one is marked import_rolled_back, read as rolled_back in its import_provenance; each
    approved one that is no longer its claim's tip is left and named superseded, and any other skipped.
    members names each. The rollback is confirmed or reverted whole, never one member: a revert restores
    each member whose claim still serves what the rollback made it serve, names the others superseded,
    and clears the marks. Not idempotent. Since v0.8.4.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (AdminFixBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminAct | ErrorEnvelope | Fix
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
    body: AdminFixBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[AdminAct | ErrorEnvelope | Fix]:
    """Take a marked break-glass fix that serves at once and waits for a person to confirm or revert it.

     Requires: admin key role, used by a person and linked to that person (ADR-0089 d1, the operator's
    decision of 2026-11-19); another admin key answers admin.fix_requires_person, details.reason
    not_used_by_person or unlinked, every other role access.verb_ceiling. act is demote (an approved
    version; the claim's tip returns to its latest earlier approved version, or none), edit (body and
    optional title replace the served tip), retire (the served tip is retired, reason as its body) or
    erase (every version of the claim is crypto-shredded: at once, marked sole_admin, in a tenant that
    has never had two live admin persons; otherwise every approved version of the claim is demoted at
    once as the fix, the bytes are kept, and the shred waits, unexpiring, on a second admin person's
    POST /v2/admin/acts/{act}/confirm, while a decline leaves the claim demoted (ADR-0097 d4). An erase
    of a version that is not approved, outside sole_admin, has nothing to demote: it answers 202 with
    the pending shred act alone and makes no fix, the operator's decision of 2026-11-27). reason is 1 to
    1,024 bytes, stored in clear and scanned. One commit journals the lifecycle event the act causes,
    then admin.fix naming it. An edit's body is scanned as its kind requires: a veto answers
    submission.scan_veto and a hold admin.fix_held_by_scan. In a frozen workspace an edit or retirement
    answers workspace.frozen. A demotion of a version that is not approved answers
    admin.fix_target_not_promoted. Since v0.9.0 act may roll a release back (ADR-0085 d13; ADR-0089 A3
    of 2026-11-30): release_withdraw withdraws a published release at once, journalled
    workspace.release_withdrawn naming the fix; release_repoint re-points the release's workspace's
    latest to that earlier published release, journalled workspace.release_repointed and read latest_by
    admin_fix until a person's next publish there, which settles the fix superseded. Each sets
    loosens_guardrail when the served set loosens and is confirmed or reverted only by a person other
    than the admin's own. A release that is not published answers workspace.release_refused,
    details.reason state; a re-point to a release not earlier than the workspace's newest, or the one
    latest serves there now, details.reason not_earlier. Since v0.9.0 act may roll an import back
    (ADR-0089 d2; decision 7 of 2026-11-29; #472): import_rollback names an import of the tenant that
    has ended (a running one is request.validation, details.field /target); as the head reads them, each
    version the import recorded that is its claim's approved tip is retired where the import created the
    key and demoted otherwise, each as a member fix of its own journalled admin.fix with parent_fix_id;
    each held one is marked import_rolled_back, read as rolled_back in its import_provenance; each
    approved one that is no longer its claim's tip is left and named superseded, and any other skipped.
    members names each. The rollback is confirmed or reverted whole, never one member: a revert restores
    each member whose claim still serves what the rollback made it serve, names the others superseded,
    and clears the marks. Not idempotent. Since v0.8.4.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (AdminFixBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[AdminAct | ErrorEnvelope | Fix]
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
    body: AdminFixBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> AdminAct | ErrorEnvelope | Fix | None:
    """Take a marked break-glass fix that serves at once and waits for a person to confirm or revert it.

     Requires: admin key role, used by a person and linked to that person (ADR-0089 d1, the operator's
    decision of 2026-11-19); another admin key answers admin.fix_requires_person, details.reason
    not_used_by_person or unlinked, every other role access.verb_ceiling. act is demote (an approved
    version; the claim's tip returns to its latest earlier approved version, or none), edit (body and
    optional title replace the served tip), retire (the served tip is retired, reason as its body) or
    erase (every version of the claim is crypto-shredded: at once, marked sole_admin, in a tenant that
    has never had two live admin persons; otherwise every approved version of the claim is demoted at
    once as the fix, the bytes are kept, and the shred waits, unexpiring, on a second admin person's
    POST /v2/admin/acts/{act}/confirm, while a decline leaves the claim demoted (ADR-0097 d4). An erase
    of a version that is not approved, outside sole_admin, has nothing to demote: it answers 202 with
    the pending shred act alone and makes no fix, the operator's decision of 2026-11-27). reason is 1 to
    1,024 bytes, stored in clear and scanned. One commit journals the lifecycle event the act causes,
    then admin.fix naming it. An edit's body is scanned as its kind requires: a veto answers
    submission.scan_veto and a hold admin.fix_held_by_scan. In a frozen workspace an edit or retirement
    answers workspace.frozen. A demotion of a version that is not approved answers
    admin.fix_target_not_promoted. Since v0.9.0 act may roll a release back (ADR-0085 d13; ADR-0089 A3
    of 2026-11-30): release_withdraw withdraws a published release at once, journalled
    workspace.release_withdrawn naming the fix; release_repoint re-points the release's workspace's
    latest to that earlier published release, journalled workspace.release_repointed and read latest_by
    admin_fix until a person's next publish there, which settles the fix superseded. Each sets
    loosens_guardrail when the served set loosens and is confirmed or reverted only by a person other
    than the admin's own. A release that is not published answers workspace.release_refused,
    details.reason state; a re-point to a release not earlier than the workspace's newest, or the one
    latest serves there now, details.reason not_earlier. Since v0.9.0 act may roll an import back
    (ADR-0089 d2; decision 7 of 2026-11-29; #472): import_rollback names an import of the tenant that
    has ended (a running one is request.validation, details.field /target); as the head reads them, each
    version the import recorded that is its claim's approved tip is retired where the import created the
    key and demoted otherwise, each as a member fix of its own journalled admin.fix with parent_fix_id;
    each held one is marked import_rolled_back, read as rolled_back in its import_provenance; each
    approved one that is no longer its claim's tip is left and named superseded, and any other skipped.
    members names each. The rollback is confirmed or reverted whole, never one member: a revert restores
    each member whose claim still serves what the rollback made it serve, names the others superseded,
    and clears the marks. Not idempotent. Since v0.8.4.

    Args:
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        body (AdminFixBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        AdminAct | ErrorEnvelope | Fix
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
