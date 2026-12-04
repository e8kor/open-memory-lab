from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ...client import AuthenticatedClient, Client
from ...models.consumers import Consumers
from ...models.error_envelope import ErrorEnvelope
from ...types import UNSET, Response, Unset


def _get_kwargs(
    workspace: str,
    *,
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
        "method": "get",
        "url": "/v2/workspaces/{workspace}/consumers".format(
            workspace=quote(str(workspace), safe=""),
        ),
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Consumers | ErrorEnvelope:
    if response.status_code == 200:
        response_200 = Consumers.from_dict(response.json())

        return response_200

    response_default = ErrorEnvelope.from_dict(response.json())

    return response_default


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[Consumers | ErrorEnvelope]:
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
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[Consumers | ErrorEnvelope]:
    """The keys a release of the workspace reaches, by binding, with the public reach as its own bucket
    (ADR-0085 d8).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace, or an
    admin key; any other key is access.verb_ceiling. Counts every live, unexpired bearer key of the
    tenant that is not an admin's and reads the node: by_binding through its own scope, via_public only
    through the node's or an ancestor's public flag (decision 5 of 2026-11-29). scopes names each grant
    node on the node's chain with the keys it brings. keys, with each key's name, is served to an admin
    key alone. Journals nothing. Since v0.9.0.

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

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[Consumers | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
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
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Consumers | ErrorEnvelope | None:
    """The keys a release of the workspace reaches, by binding, with the public reach as its own bucket
    (ADR-0085 d8).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace, or an
    admin key; any other key is access.verb_ceiling. Counts every live, unexpired bearer key of the
    tenant that is not an admin's and reads the node: by_binding through its own scope, via_public only
    through the node's or an ancestor's public flag (decision 5 of 2026-11-29). scopes names each grant
    node on the node's chain with the keys it brings. keys, with each key's name, is served to an admin
    key alone. Journals nothing. Since v0.9.0.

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

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Consumers | ErrorEnvelope
    """

    return sync_detailed(
        workspace=workspace,
        client=client,
        x_request_id=x_request_id,
        x_correlation_id=x_correlation_id,
        traceparent=traceparent,
    ).parsed


async def asyncio_detailed(
    workspace: str,
    *,
    client: AuthenticatedClient | Client,
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Response[Consumers | ErrorEnvelope]:
    """The keys a release of the workspace reaches, by binding, with the public reach as its own bucket
    (ADR-0085 d8).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace, or an
    admin key; any other key is access.verb_ceiling. Counts every live, unexpired bearer key of the
    tenant that is not an admin's and reads the node: by_binding through its own scope, via_public only
    through the node's or an ancestor's public flag (decision 5 of 2026-11-29). scopes names each grant
    node on the node's chain with the keys it brings. keys, with each key's name, is served to an admin
    key alone. Journals nothing. Since v0.9.0.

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

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[Consumers | ErrorEnvelope]
    """

    kwargs = _get_kwargs(
        workspace=workspace,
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
    x_request_id: str | Unset = UNSET,
    x_correlation_id: str | Unset = UNSET,
    traceparent: str | Unset = UNSET,
) -> Consumers | ErrorEnvelope | None:
    """The keys a release of the workspace reaches, by binding, with the public reach as its own bucket
    (ADR-0085 d8).

     Requires: a person's key (used_by person) with reviewer effective access on the workspace, or an
    admin key; any other key is access.verb_ceiling. Counts every live, unexpired bearer key of the
    tenant that is not an admin's and reads the node: by_binding through its own scope, via_public only
    through the node's or an ancestor's public flag (decision 5 of 2026-11-29). scopes names each grant
    node on the node's chain with the keys it brings. keys, with each key's name, is served to an admin
    key alone. Journals nothing. Since v0.9.0.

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

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Consumers | ErrorEnvelope
    """

    return (
        await asyncio_detailed(
            workspace=workspace,
            client=client,
            x_request_id=x_request_id,
            x_correlation_id=x_correlation_id,
            traceparent=traceparent,
        )
    ).parsed
