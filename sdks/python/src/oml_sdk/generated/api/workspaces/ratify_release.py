from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.ratify_release_body import RatifyReleaseBody
from ...models.release_view import ReleaseView
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    release: str,
    *,
    body: RatifyReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}
    if not isinstance(x_request_id, Unset):
        headers["X-Request-Id"] = x_request_id

    if not isinstance(x_correlation_id, Unset):
        headers["X-Correlation-Id"] = x_correlation_id

    if not isinstance(traceparent, Unset):
        headers["traceparent"] = traceparent

    if not isinstance(idempotency_key, Unset):
        headers["Idempotency-Key"] = idempotency_key

    _kwargs: dict[str, Any] = {
        "method": "post",
        "url": "/v2/workspaces/{workspace}/releases/{release}/ratify".format(
            workspace=quote(str(workspace), safe=""),
            release=quote(str(release), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | ReleaseView:
    if response.status_code == 200:
        response_200 = ReleaseView.from_dict(response.json())

        return response_200

    if response.status_code == 415:
        response_415 = ErrorEnvelope.from_dict(response.json())

        return response_415

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | ReleaseView]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    workspace: str,
    release: str,
    *,
    client: AuthenticatedClient | Client,
    body: RatifyReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ReleaseView]:
    """A person other than the proposer's publishes the candidate and binds its semantic-version label
    (ADR-0085 d4, D3).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The proposer's own person is review.ratifier_is_proposer. Refused
    workspace.release_refused with details.reason state (no longer proposed), label_invalid (not
    MAJOR.MINOR.PATCH), label_taken (not above the workspace's latest published label) or
    label_not_major (a candidate with a breaking item whose label keeps the major number); the candidate
    stays proposed and the label stays unused. Journals workspace.release_ratified with the gate
    records. Since v0.9.1 the same commit writes the release's notes as the markdown document
    doc/releases/<label> in the workspace, authored by the server's reserved key and promoted by this
    verdict, a Release <label> heading and one line per added, changed or removed claim key with its
    version (ADR-0085 O6; N4 to N7 of 2026-12-03); a frozen workspace gets no document, and its notes
    stay generated on read. A held or approved claim already at doc/releases/<label> refuses the publish
    409 release.notes_key_taken with details.workspace and details.claim_key, and nothing is written.
    Since v0.9.0. A key that made the proposal never settles it, whatever person it counts as now:
    access.verb_ceiling with details.reason own_proposal (ADR-0097 S10; since v0.9.2).

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):
        body (RatifyReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ReleaseView]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        release=release,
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
    release: str,
    *,
    client: AuthenticatedClient | Client,
    body: RatifyReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ErrorEnvelope | ReleaseView | None:
    """A person other than the proposer's publishes the candidate and binds its semantic-version label
    (ADR-0085 d4, D3).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The proposer's own person is review.ratifier_is_proposer. Refused
    workspace.release_refused with details.reason state (no longer proposed), label_invalid (not
    MAJOR.MINOR.PATCH), label_taken (not above the workspace's latest published label) or
    label_not_major (a candidate with a breaking item whose label keeps the major number); the candidate
    stays proposed and the label stays unused. Journals workspace.release_ratified with the gate
    records. Since v0.9.1 the same commit writes the release's notes as the markdown document
    doc/releases/<label> in the workspace, authored by the server's reserved key and promoted by this
    verdict, a Release <label> heading and one line per added, changed or removed claim key with its
    version (ADR-0085 O6; N4 to N7 of 2026-12-03); a frozen workspace gets no document, and its notes
    stay generated on read. A held or approved claim already at doc/releases/<label> refuses the publish
    409 release.notes_key_taken with details.workspace and details.claim_key, and nothing is written.
    Since v0.9.0. A key that made the proposal never settles it, whatever person it counts as now:
    access.verb_ceiling with details.reason own_proposal (ADR-0097 S10; since v0.9.2).

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):
        body (RatifyReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ReleaseView
    """

    return sync_detailed(
        workspace=workspace,
        release=release,
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    release: str,
    *,
    client: AuthenticatedClient | Client,
    body: RatifyReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ErrorEnvelope | ReleaseView]:
    """A person other than the proposer's publishes the candidate and binds its semantic-version label
    (ADR-0085 d4, D3).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The proposer's own person is review.ratifier_is_proposer. Refused
    workspace.release_refused with details.reason state (no longer proposed), label_invalid (not
    MAJOR.MINOR.PATCH), label_taken (not above the workspace's latest published label) or
    label_not_major (a candidate with a breaking item whose label keeps the major number); the candidate
    stays proposed and the label stays unused. Journals workspace.release_ratified with the gate
    records. Since v0.9.1 the same commit writes the release's notes as the markdown document
    doc/releases/<label> in the workspace, authored by the server's reserved key and promoted by this
    verdict, a Release <label> heading and one line per added, changed or removed claim key with its
    version (ADR-0085 O6; N4 to N7 of 2026-12-03); a frozen workspace gets no document, and its notes
    stay generated on read. A held or approved claim already at doc/releases/<label> refuses the publish
    409 release.notes_key_taken with details.workspace and details.claim_key, and nothing is written.
    Since v0.9.0. A key that made the proposal never settles it, whatever person it counts as now:
    access.verb_ceiling with details.reason own_proposal (ADR-0097 S10; since v0.9.2).

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):
        body (RatifyReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | ReleaseView]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        release=release,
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
    release: str,
    *,
    client: AuthenticatedClient | Client,
    body: RatifyReleaseBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ErrorEnvelope | ReleaseView | None:
    """A person other than the proposer's publishes the candidate and binds its semantic-version label
    (ADR-0085 d4, D3).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace that
    counts as a person; an admin, agent or service key is refused access.verb_ceiling before any lookup
    (ADR-0085 d4, d13). The proposer's own person is review.ratifier_is_proposer. Refused
    workspace.release_refused with details.reason state (no longer proposed), label_invalid (not
    MAJOR.MINOR.PATCH), label_taken (not above the workspace's latest published label) or
    label_not_major (a candidate with a breaking item whose label keeps the major number); the candidate
    stays proposed and the label stays unused. Journals workspace.release_ratified with the gate
    records. Since v0.9.1 the same commit writes the release's notes as the markdown document
    doc/releases/<label> in the workspace, authored by the server's reserved key and promoted by this
    verdict, a Release <label> heading and one line per added, changed or removed claim key with its
    version (ADR-0085 O6; N4 to N7 of 2026-12-03); a frozen workspace gets no document, and its notes
    stay generated on read. A held or approved claim already at doc/releases/<label> refuses the publish
    409 release.notes_key_taken with details.workspace and details.claim_key, and nothing is written.
    Since v0.9.0. A key that made the proposal never settles it, whatever person it counts as now:
    access.verb_ceiling with details.reason own_proposal (ADR-0097 S10; since v0.9.2).

    Args:
        workspace (str): A workspace, by its node id, its name or its qualified name. Resolved
            server-side before any check that reads state; an unknown name answers exactly what an
            unknown id answers. A user key resolves a bare name in its own user root's namespace, plus
            universe and its root's name; every other key in the shared namespace (ADR-0044 d5). A
            derived path, a value of three or more labels or one whose first label is universe, is
            neither, and is refused (request.validation).
        release (str):
        x_request_id (str | Unset):
        x_correlation_id (str | Unset):
        traceparent (str | Unset):
        idempotency_key (str | Unset):
        body (RatifyReleaseBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | ReleaseView
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            release=release,
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
            idempotency_key=idempotency_key,
        )
    ).parsed
