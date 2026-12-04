from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.error_envelope import ErrorEnvelope
from ...models.run_tests_body import RunTestsBody
from ...models.test_run import TestRun
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    *,
    body: RunTestsBody,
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
        "url": "/v2/workspaces/{workspace}/test-runs".format(
            workspace=quote(str(workspace), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ErrorEnvelope | TestRun:
    if response.status_code == 201:
        response_201 = TestRun.from_dict(response.json())

        return response_201

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ErrorEnvelope | TestRun]:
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
    body: RunTestsBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | TestRun]:
    """Run the workspace's test suite on the server under the caller's key (ADR-0086 d2, d3, d5).

     Requires: a key that reads the workspace. Runs every promoted test case of the subtree the key
    reads, under the key's own access and never wider, with against (tip, the default; release:<label>;
    candidate:<id>, which an agent key never reads) in place of its binding. A latest or pinned agent
    key runs against tip only inside or above an in-progress workspace; elsewhere it is
    request.validation, details.field against (ADR-0085 d7; since the review fix of 2026-12-01). A key
    linked to a disabled person runs against a published or withdrawn release alone: tip or a candidate
    is request.validation, details.field against, naming person_disabled (ADR-0085 R7, N14; since
    v0.9.1). Each read is synthetic: no recall event, no rank, no recalls meter; the run counts once on
    the account's test_runs meter. A run against a candidate by a service key, or by a person's reviewer
    key that may ratify the candidate, is a gate run and records gate 3 for its digest; it is refused
    gate.run_scope_insufficient when the key does not read every workspace of the release subtree. Any
    other key's candidate run is advisory: it records gate false and no gate 3, and counts in the
    advisory pool (ADR-0086 R2 of 2026-12-01). Past 30 gate runs, or 30 advisory runs, an hour on the
    workspace, the two counted apart, it is limit.rate, details.quota test_runs_per_hour, details.runs
    gate or advisory (F1-2 of 2026-12-01); a suite over 200 cases is limit.quota, details.quota
    cases_per_suite; both before any case runs (decision 15 of 2026-11-29). Journals workspace.test_run
    with the ids, digests and each case's outcome, never a query, a hit or a tool input. Since v0.9.0.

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
        body (RunTestsBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | TestRun]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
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
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: RunTestsBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | TestRun | None:
    """Run the workspace's test suite on the server under the caller's key (ADR-0086 d2, d3, d5).

     Requires: a key that reads the workspace. Runs every promoted test case of the subtree the key
    reads, under the key's own access and never wider, with against (tip, the default; release:<label>;
    candidate:<id>, which an agent key never reads) in place of its binding. A latest or pinned agent
    key runs against tip only inside or above an in-progress workspace; elsewhere it is
    request.validation, details.field against (ADR-0085 d7; since the review fix of 2026-12-01). A key
    linked to a disabled person runs against a published or withdrawn release alone: tip or a candidate
    is request.validation, details.field against, naming person_disabled (ADR-0085 R7, N14; since
    v0.9.1). Each read is synthetic: no recall event, no rank, no recalls meter; the run counts once on
    the account's test_runs meter. A run against a candidate by a service key, or by a person's reviewer
    key that may ratify the candidate, is a gate run and records gate 3 for its digest; it is refused
    gate.run_scope_insufficient when the key does not read every workspace of the release subtree. Any
    other key's candidate run is advisory: it records gate false and no gate 3, and counts in the
    advisory pool (ADR-0086 R2 of 2026-12-01). Past 30 gate runs, or 30 advisory runs, an hour on the
    workspace, the two counted apart, it is limit.rate, details.quota test_runs_per_hour, details.runs
    gate or advisory (F1-2 of 2026-12-01); a suite over 200 cases is limit.quota, details.quota
    cases_per_suite; both before any case runs (decision 15 of 2026-11-29). Journals workspace.test_run
    with the ids, digests and each case's outcome, never a query, a hit or a tool input. Since v0.9.0.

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
        body (RunTestsBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | TestRun
    """

    return sync_detailed(
        workspace=workspace,
        client=client,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: RunTestsBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[ErrorEnvelope | TestRun]:
    """Run the workspace's test suite on the server under the caller's key (ADR-0086 d2, d3, d5).

     Requires: a key that reads the workspace. Runs every promoted test case of the subtree the key
    reads, under the key's own access and never wider, with against (tip, the default; release:<label>;
    candidate:<id>, which an agent key never reads) in place of its binding. A latest or pinned agent
    key runs against tip only inside or above an in-progress workspace; elsewhere it is
    request.validation, details.field against (ADR-0085 d7; since the review fix of 2026-12-01). A key
    linked to a disabled person runs against a published or withdrawn release alone: tip or a candidate
    is request.validation, details.field against, naming person_disabled (ADR-0085 R7, N14; since
    v0.9.1). Each read is synthetic: no recall event, no rank, no recalls meter; the run counts once on
    the account's test_runs meter. A run against a candidate by a service key, or by a person's reviewer
    key that may ratify the candidate, is a gate run and records gate 3 for its digest; it is refused
    gate.run_scope_insufficient when the key does not read every workspace of the release subtree. Any
    other key's candidate run is advisory: it records gate false and no gate 3, and counts in the
    advisory pool (ADR-0086 R2 of 2026-12-01). Past 30 gate runs, or 30 advisory runs, an hour on the
    workspace, the two counted apart, it is limit.rate, details.quota test_runs_per_hour, details.runs
    gate or advisory (F1-2 of 2026-12-01); a suite over 200 cases is limit.quota, details.quota
    cases_per_suite; both before any case runs (decision 15 of 2026-11-29). Journals workspace.test_run
    with the ids, digests and each case's outcome, never a query, a hit or a tool input. Since v0.9.0.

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
        body (RunTestsBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ErrorEnvelope | TestRun]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
        body=body,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    body: RunTestsBody,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> ErrorEnvelope | TestRun | None:
    """Run the workspace's test suite on the server under the caller's key (ADR-0086 d2, d3, d5).

     Requires: a key that reads the workspace. Runs every promoted test case of the subtree the key
    reads, under the key's own access and never wider, with against (tip, the default; release:<label>;
    candidate:<id>, which an agent key never reads) in place of its binding. A latest or pinned agent
    key runs against tip only inside or above an in-progress workspace; elsewhere it is
    request.validation, details.field against (ADR-0085 d7; since the review fix of 2026-12-01). A key
    linked to a disabled person runs against a published or withdrawn release alone: tip or a candidate
    is request.validation, details.field against, naming person_disabled (ADR-0085 R7, N14; since
    v0.9.1). Each read is synthetic: no recall event, no rank, no recalls meter; the run counts once on
    the account's test_runs meter. A run against a candidate by a service key, or by a person's reviewer
    key that may ratify the candidate, is a gate run and records gate 3 for its digest; it is refused
    gate.run_scope_insufficient when the key does not read every workspace of the release subtree. Any
    other key's candidate run is advisory: it records gate false and no gate 3, and counts in the
    advisory pool (ADR-0086 R2 of 2026-12-01). Past 30 gate runs, or 30 advisory runs, an hour on the
    workspace, the two counted apart, it is limit.rate, details.quota test_runs_per_hour, details.runs
    gate or advisory (F1-2 of 2026-12-01); a suite over 200 cases is limit.quota, details.quota
    cases_per_suite; both before any case runs (decision 15 of 2026-11-29). Journals workspace.test_run
    with the ids, digests and each case's outcome, never a query, a hit or a tool input. Since v0.9.0.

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
        body (RunTestsBody):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ErrorEnvelope | TestRun
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            client=client,
            body=body,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
