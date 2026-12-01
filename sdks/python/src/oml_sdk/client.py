"""The hand-written wrapper over the generated layer (docs/engineering/sdks.md).

It adds what a generator cannot know: where the URL and key come from, one
Idempotency-Key per write that every retry of the call reuses, cursor
iteration, the one error type every refusal raises, and the seven verbs of
ADR-0039 d10 — `write`, `read`, `workspace`, `events`, `review_next`, `approve`
and `reject` — whose fields choose the route as `oml_write`'s and `oml_read`'s
choose theirs. Every request still goes through a generated operation, with
generated models.
"""

from __future__ import annotations

import dataclasses
import datetime
import importlib.metadata
import os
import time
import uuid
from collections.abc import Callable, Iterator, Mapping, Sequence
from typing import Any, Generic, Self, TypeVar

import httpx

from .errors import ApiError, ConfigError, TransportError, error_from_response, refused_locally
from .generated.api.events import tail_events
from .generated.api.keys import set_key_binding, whoami
from .generated.api.memories import (
    get_memory,
    get_skills,
    list_memories,
    recall_memories,
    submit_memory,
    supersede_memory,
    withdraw_memory,
)
from .generated.api.review import post_verdict, review_gates, review_next
from .generated.api.workspaces import (
    acknowledge_release_withdrawal,
    get_consumers,
    get_gate_list,
    get_impact_report,
    get_release,
    get_test_run,
    get_workspace,
    list_releases,
    override_release_gate,
    propose_gates,
    propose_release,
    ratify_gates,
    ratify_release,
    reject_gates,
    restore_release,
    run_tests,
    withdraw_gates,
    withdraw_release,
)
from .generated.client import Client
from .generated.models import (
    Anchor,
    ClaimKind,
    Consumers,
    DocumentFields,
    EventsPage,
    GateList,
    GateListProposal,
    GateOverrideResult,
    GetImpactReportBaseline,
    ImpactReport,
    KeyBinding,
    KeyBindingAnswer,
    KeyBindingKind,
    KeyBindingPins,
    KeyBindingRequest,
    ListReleasesResponse200,
    ListReleasesState,
    Memory,
    MemoryPage,
    MemorySummary,
    OverrideReleaseGateBody,
    OverrideReleaseGateGate,
    ProposeGatesBody,
    ProposeGatesBodyGatesItem,
    Origin,
    OriginKind,
    RatifyReleaseBody,
    RecallRequest,
    RecallRequestMatch,
    RecallRequestSearch,
    RecallRequestSourcesType0,
    RecallResponse,
    Release,
    ReleaseView,
    RestoreReleaseBody,
    RestoreReleaseResponse200,
    ReviewGates,
    RunTestsBody,
    Serve,
    ServedSkill,
    SkillFields,
    SkillSet,
    SubmitAccepted,
    SubmitRequest,
    SubmitRequestKind,
    SupersedeRequest,
    SupersedeRequestKind,
    TestRun,
    VerdictRequest,
    VerdictRequestVerdict,
    VerdictResult,
    WithdrawReleaseBody,
    WithdrawRequest,
    WithdrawResult,
    WorkspaceView,
)
from .generated.types import UNSET, Response

T = TypeVar("T")

# What every request sends as User-Agent: the server's request log names the
# client by it (ADR-0042 d9).
USER_AGENT = f"oml-sdk-python/{importlib.metadata.version('open-memory-lab-sdk')}"

RETRY_AFTER_CAP = 30.0  # seconds; the most a Retry-After is waited for
FIRST_BACKOFF = 0.2  # seconds, doubling per attempt, when no Retry-After is sent

# The rules errors.md states for the two codes a refusal raised before sending
# carries, as the server's refusal of the same arguments would.
VALIDATION_RULE = "The contract is openapi.yaml; what it does not admit is refused, not coerced."
UNRESOLVED_RULE = (
    "The target workspace comes from the request's workspace or, omitted, from the key's "
    "default_workspace. A key with neither is refused, never guessed for."
)

# The arguments of `read`'s recall and listing modes: oml_read's (ADR-0039
# d4), and include_text, which the HTTP recall serves beside them.
READ_RECALL = (
    "as_of",
    "workspace",
    "k",
    "kinds",
    "include_text",
    "include_unreviewed",
    "max_tokens",
    "search",
    "match",
    "anchor_repo",
    "anchor_path_prefix",
    "origin_kinds",
    "sources",
)
READ_LISTING = (
    "as_of",
    "own",
    "workspace",
    "claim_key",
    "state",
    "kinds",
    "prefix",
    "include_text",
    "since",
    "until",
    "limit",
    "cursor",
    "anchor_repo",
    "anchor_path_prefix",
    "origin_kinds",
)


@dataclasses.dataclass(frozen=True)
class Written(Generic[T]):
    """A write's result, the Idempotency-Key every attempt of it sent, and
    whether the server answered with its stored response (Idempotency-Replay)."""

    value: T
    idempotency_key: str
    replayed: bool


class _Bearer(httpx.Auth):
    """Adds the key to each request and keeps it out of every repr."""

    def __init__(self, key: str) -> None:
        self.__key = key

    def auth_flow(self, request: httpx.Request):
        request.headers["Authorization"] = f"Bearer {self.__key}"
        yield request

    def __repr__(self) -> str:
        return "_Bearer(<key withheld>)"


def _raise_for_refusal(response: httpx.Response) -> None:
    """An httpx response hook: a non-2xx answer becomes its typed exception
    before the generated layer parses it."""
    if response.status_code >= 400:
        response.read()
        raise error_from_response(response.status_code, response.content, response.headers)


def _opt(value: Any) -> Any:
    return UNSET if value is None else value


def _replayed(response: Response[Any]) -> bool:
    return response.headers.get("idempotency-replay", "").lower() == "true"


def _invalid(field: str, message: str) -> ApiError:
    """`request.validation` naming `field`, raised before anything is sent."""
    return refused_locally(
        400, "request.validation", message, VALIDATION_RULE, {"field": f"/{field}"}
    )


def _outside_mode(sent: Mapping[str, Any], allowed: Sequence[str], mode: str) -> None:
    """Refuse, before sending, the first argument set outside `mode`'s."""
    for field, value in sent.items():
        if value is not None and field not in allowed:
            raise _invalid(
                field,
                f"{field} is not an argument of read's {mode} mode: "
                "artifact_id fetches, query recalls, and neither lists",
            )


def _start_pair(url: str | None, api_key: str | None) -> tuple[str, str]:
    """The URL-and-key pair from the first source that sets either value: the
    arguments, then OML_URL and OML_API_KEY. A source setting one alone is
    refused naming the other, so a key is never sent to a URL from another
    source (ADR-0039 d15, the CLI's rule)."""
    sources = (
        ("url", "api_key", "passed", url or None, api_key or None),
        ("OML_URL", "OML_API_KEY", "set", os.environ.get("OML_URL") or None,
         os.environ.get("OML_API_KEY") or None),
    )  # fmt: skip
    for url_name, key_name, verb, found_url, found_key in sources:
        if found_url and found_key:
            return found_url, found_key
        if found_url:
            raise ConfigError(f"{url_name} is {verb} without {key_name}")
        if found_key:
            raise ConfigError(f"{key_name} is {verb} without {url_name}")
    raise ConfigError("no URL and API key: pass url and api_key, or set OML_URL and OML_API_KEY")


def fence_for(format: str | None) -> str:
    """The Markdown fence info string of a claim's media type, so a client
    that renders fenced blocks can show a claim by its format: `mermaid`,
    `json`, `yaml`, the `lang` of a code snippet, `markdown`, and the empty
    string for plain text and for a media type this SDK does not know
    (ADR-0056 d9).
    """
    media = (format or "text/plain").split(";")[0].strip()
    if media == "text/markdown":
        return "markdown"
    if media == "text/vnd.oml.mermaid":
        return "mermaid"
    if media == "application/json":
        return "json"
    if media == "application/yaml":
        return "yaml"
    if media == "text/vnd.oml.code":
        for part in (format or "").split(";")[1:]:
            name, _, value = part.strip().partition("=")
            if name == "lang" and value:
                return value.strip()
    return ""


class OmlClient:
    """A client for one OML server under one key.

    It starts from one pair: `url` and `api_key`, else `OML_URL` and
    `OML_API_KEY`, taken from the first source that sets either. A source
    setting one alone, or no source at all, raises `ConfigError` before
    anything is sent (ADR-0039 d15).
    """

    def __init__(
        self,
        url: str | None = None,
        api_key: str | None = None,
        *,
        retries: int = 2,
        timeout: float = 10.0,
        transport: httpx.BaseTransport | None = None,
    ) -> None:
        url, api_key = _start_pair(url, api_key)
        if retries < 0:
            raise ConfigError("retries must be 0 or more")
        self._url = url.rstrip("/")
        self._retries = retries
        http = httpx.Client(
            base_url=self._url,
            auth=_Bearer(api_key),
            headers={"User-Agent": USER_AGENT},
            timeout=timeout,
            transport=transport,
            event_hooks={"response": [_raise_for_refusal]},
        )
        self._api = Client(base_url=self._url).set_httpx_client(http)

    def __repr__(self) -> str:
        return f"OmlClient(url={self._url!r})"

    def close(self) -> None:
        self._api.get_httpx_client().close()

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *exc: object) -> None:
        self.close()

    # -- the retry loop ---------------------------------------------------

    def _send(self, call: Callable[[], Response[Any]]) -> Response[Any]:
        """Send one call, retrying transport failures and retryable refusals.
        The caller closes over everything the call sends, its
        Idempotency-Key included, so every attempt sends the same request."""
        attempt = 0
        while True:
            try:
                return call()
            except ApiError as refusal:
                if not refusal.retryable or attempt >= self._retries:
                    raise
                wait = refusal.retry_after
            except httpx.TransportError as failure:
                if attempt >= self._retries:
                    raise TransportError(f"the request failed in transit: {failure}") from failure
                wait = None
            time.sleep(
                min(wait, RETRY_AFTER_CAP) if wait is not None else FIRST_BACKOFF * 2**attempt
            )
            attempt += 1

    def _write(
        self, idempotency_key: str | None, call: Callable[[str], Response[Any]]
    ) -> Written[Any]:
        key = idempotency_key or str(uuid.uuid4())
        response = self._send(lambda: call(key))
        return Written(value=response.parsed, idempotency_key=key, replayed=_replayed(response))

    # -- the provider ring (/v1) --------------------------------------------

    def write(
        self,
        text: str,
        *,
        claim_key: str | None = None,
        kind: str | None = None,
        derives_from: Sequence[str] | None = None,
        workspace: str | None = None,
        replaces: str | None = None,
        expected_version: int | None = None,
        retirement: bool | None = None,
        reason: str | None = None,
        anchor: Mapping[str, Any] | None = None,
        format: str | None = None,
        title: str | None = None,
        origin_kind: str | None = None,
        skill: Mapping[str, str] | None = None,
        document: Mapping[str, str] | None = None,
        idempotency_key: str | None = None,
    ) -> Written[SubmitAccepted]:
        """Write a claim, held on arrival; the fields set choose the route
        (ADR-0039 d3). Without `replaces`, one `POST /v1/memories`, the
        server deriving the verb from `derives_from` and, omitted, the kind
        and the claim key. With `replaces`, a successor of that served tip,
        or with `retirement=True` a proposal to retire it, `text` saying why.
        `retirement` or `reason` without `replaces`, and `claim_key` with it,
        raise `request.validation` naming the field before anything is sent.
        With `replaces`, `expected_version` is required: the claim's latest
        version as last read, else `submission.version_conflict` (ADR-0057
        d19). `anchor` is the origin the author declares (ADR-0057 d1),
        `origin_kind` what kind of source the text came from, recorded
        `manual` when omitted (ADR-0063 d1, d2), `format` the media type of
        `text`, `text/plain` when omitted, and `title` the one line a claim
        that is not prose requires (ADR-0056). `skill`, `{"name",
        "description"}`, is required on kind `skill` and refused on every
        other kind (ADR-0080 d1); `document`, `{"title"}`, is optional on kind
        `document` (ADR-0081 d1). A supersession of a skill or a document
        sends them again, as every version carries its own.
        """
        skill_fields = SkillFields.from_dict(dict(skill)) if skill is not None else UNSET
        document_fields = (
            DocumentFields.from_dict(dict(document)) if document is not None else UNSET
        )
        if replaces is None:
            for field, value in (
                ("retirement", retirement),
                ("reason", reason),
                ("expected_version", expected_version),
            ):
                if value is not None:
                    raise _invalid(
                        field,
                        f"{field} is refused without replaces: it belongs to a supersession, "
                        "so pass replaces naming the version it changes",
                    )
            submission = SubmitRequest(
                body=text,
                claim_key=_opt(claim_key),
                kind=SubmitRequestKind(kind) if kind is not None else UNSET,
                workspace=_opt(workspace),
                derives_from=list(derives_from) if derives_from is not None else UNSET,
                anchor=Anchor.from_dict(dict(anchor)) if anchor is not None else UNSET,
                format_=_opt(format),
                title=_opt(title),
                origin=Origin(kind=OriginKind(origin_kind)) if origin_kind is not None else UNSET,
                skill=skill_fields,
                document=document_fields,
            )
            return self._write(
                idempotency_key,
                lambda key: submit_memory.sync_detailed(
                    client=self._api, body=submission, idempotency_key=key
                ),
            )
        if claim_key is not None:
            raise _invalid(
                "claim_key",
                "claim_key is refused with replaces: the new version takes its target's claim_key",
            )
        if expected_version is None:
            raise _invalid(
                "expected_version",
                "expected_version is required with replaces: the claim's latest version as last "
                "read, so a supersession never replaces a version it did not see",
            )
        successor = SupersedeRequest(
            body=text,
            expected_version=expected_version,
            anchor=Anchor.from_dict(dict(anchor)) if anchor is not None else UNSET,
            origin=Origin(kind=OriginKind(origin_kind)) if origin_kind is not None else UNSET,
            workspace=_opt(workspace),
            retirement=_opt(retirement),
            kind=SupersedeRequestKind(kind) if kind is not None else UNSET,
            derives_from=list(derives_from) if derives_from is not None else UNSET,
            reason=_opt(reason),
            format_=_opt(format),
            title=_opt(title),
            skill=skill_fields,
            document=document_fields,
        )
        return self._write(
            idempotency_key,
            lambda key: supersede_memory.sync_detailed(
                replaces, client=self._api, body=successor, idempotency_key=key
            ),
        )

    def read(
        self,
        artifact_id: str | None = None,
        *,
        query: str | None = None,
        workspace: str | None = None,
        k: int | None = None,
        kinds: Sequence[str] | None = None,
        include_text: bool | None = None,
        include_unreviewed: bool | None = None,
        max_tokens: int | None = None,
        search: str | None = None,
        match: str | None = None,
        own: bool | None = None,
        claim_key: str | None = None,
        state: str | None = None,
        prefix: str | None = None,
        since: datetime.datetime | None = None,
        until: datetime.datetime | None = None,
        limit: int | None = None,
        cursor: str | None = None,
        anchor_repo: str | None = None,
        anchor_path_prefix: str | None = None,
        origin_kinds: Sequence[str] | None = None,
        sources: str | Sequence[str] | None = None,
        as_of: datetime.datetime | None = None,
    ) -> Memory | RecallResponse | MemoryPage:
        """Read in `oml_read`'s three modes (ADR-0039 d4). `artifact_id`
        fetches one version with its text, a `Memory`. `query` recalls over
        promoted rows in `workspace`, else the key's default workspace, and the
        caller's own held rows with `include_unreviewed`, a `RecallResponse`.
        Neither reads one page of the catalog, newest first: what the key
        reads in `workspace`'s subtree, every kind unless `kinds`, entries
        without text unless `include_text`, per-kind counts on the first page;
        or with `own=True` the key's own rows with their text, a `MemoryPage`
        (ADR-0092 d6).
        A recall's `sources` is `"scope"`, `"wide"` or a list of workspace names
        searched alone, where the tenant enabled federation (ADR-0072 d5).
        `as_of`, in every mode, reads memory as it was at that past instant
        under today's access; the listing then defaults to `own=False`
        (ADR-0059 d14, d19).
        An argument outside the mode, and `query` beside `artifact_id`, raise
        `request.validation` naming it before anything is sent; only the
        fields given are sent."""
        recall = {
            "workspace": workspace,
            "k": k,
            "kinds": kinds,
            "include_text": include_text,
            "include_unreviewed": include_unreviewed,
            "max_tokens": max_tokens,
            "search": search,
            "match": match,
            "sources": sources,
        }
        listing = {
            "own": own,
            "claim_key": claim_key,
            "state": state,
            "prefix": prefix,
            "since": since,
            "until": until,
            "limit": limit,
            "cursor": cursor,
        }
        origin = {
            "anchor_repo": anchor_repo,
            "anchor_path_prefix": anchor_path_prefix,
            "origin_kinds": origin_kinds,
        }
        if artifact_id is not None:
            if query is not None:
                raise _invalid(
                    "query",
                    "query is refused with artifact_id: artifact_id fetches one version and "
                    "query recalls, so pass one",
                )
            _outside_mode(recall | listing | origin, (), "get")
            return self._send(
                lambda: get_memory.sync_detailed(artifact_id, client=self._api, as_of=_opt(as_of))
            ).parsed
        if query is not None:
            _outside_mode(listing, READ_RECALL, "recall")
            request = RecallRequest(
                query=query,
                workspace=_opt(workspace),
                k=_opt(k),
                kinds=[ClaimKind(kind) for kind in kinds] if kinds is not None else UNSET,
                include_text=_opt(include_text),
                include_unreviewed=_opt(include_unreviewed),
                max_tokens=_opt(max_tokens),
                search=RecallRequestSearch(search) if search is not None else UNSET,
                match=RecallRequestMatch(match) if match is not None else UNSET,
                anchor_repo=_opt(anchor_repo),
                anchor_path_prefix=_opt(anchor_path_prefix),
                origin_kinds=[OriginKind(k) for k in origin_kinds]
                if origin_kinds is not None
                else UNSET,
                sources=UNSET
                if sources is None
                else RecallRequestSourcesType0(sources)
                if isinstance(sources, str)
                else list(sources),
                as_of=_opt(as_of),
            )
            return self._send(
                lambda: recall_memories.sync_detailed(client=self._api, body=request)
            ).parsed
        _outside_mode(recall, READ_LISTING, "listing")
        return self._listing(
            workspace=workspace,
            as_of=as_of,
            kinds=kinds,
            include_text=include_text,
            **listing,
            **origin,
        )

    def _listing(
        self,
        *,
        own: bool | None = None,
        workspace: str | None = None,
        claim_key: str | None = None,
        state: str | None = None,
        kinds: Sequence[str] | None = None,
        prefix: str | None = None,
        include_text: bool | None = None,
        since: datetime.datetime | None = None,
        until: datetime.datetime | None = None,
        limit: int | None = None,
        cursor: str | None = None,
        anchor_repo: str | None = None,
        anchor_path_prefix: str | None = None,
        origin_kinds: Sequence[str] | None = None,
        as_of: datetime.datetime | None = None,
    ) -> MemoryPage:
        """One page of `GET /v1/memories`: the catalog, unless `own` is true
        (ADR-0092 d6); the own-work list carries its text."""
        return self._send(
            lambda: list_memories.sync_detailed(
                client=self._api,
                own=bool(own),
                as_of=_opt(as_of),
                claim_key=_opt(claim_key),
                state=_opt(state),
                kinds=[ClaimKind(k) for k in kinds] if kinds is not None else UNSET,
                prefix=_opt(prefix),
                include_text=True if own else _opt(include_text),
                workspace=_opt(workspace),
                since=_opt(since),
                until=_opt(until),
                limit=_opt(limit),
                cursor=_opt(cursor),
                anchor_repo=_opt(anchor_repo),
                anchor_path_prefix=_opt(anchor_path_prefix),
                origin_kinds=[OriginKind(k) for k in origin_kinds]
                if origin_kinds is not None
                else UNSET,
            )
        ).parsed

    def withdraw(
        self,
        artifact_id: str,
        *,
        reason: str | None = None,
        idempotency_key: str | None = None,
    ) -> Written[WithdrawResult]:
        """Withdraw a held version this key wrote, for a mistaken write: it is
        kept as withdrawn, leaves every review queue and is never served; no
        reviewer is involved (ADR-0083 d13). Only a held version is withdrawn
        (`memory.not_held`), and only by its author (`access.author_only`)."""
        request = WithdrawRequest(reason=_opt(reason))
        return self._write(
            idempotency_key,
            lambda key: withdraw_memory.sync_detailed(
                artifact_id, client=self._api, body=request, idempotency_key=key
            ),
        )

    def pages(self, **filters: Any) -> Iterator[MemoryPage]:
        """Every page of `read`'s listing, following `next_cursor` until it is
        null, with the same filters on every page. Cursors are positions, not
        snapshots: a row that changes between pages can be missed or repeated."""
        if "cursor" in filters:
            raise TypeError("pages() follows the cursor itself; pass filters only")
        cursor = None
        while True:
            page = self._listing(**filters, cursor=cursor)
            yield page
            if not page.next_cursor:
                return
            cursor = page.next_cursor

    def iter_memories(self, **filters: Any) -> Iterator[MemorySummary]:
        """Every row of `read`'s listing, across pages; see `pages`."""
        for page in self.pages(**filters):
            yield from page.items

    def skills(
        self,
        workspace: str | None = None,
        *,
        include_own_held: bool | None = None,
        cursor: str | None = None,
    ) -> SkillSet:
        """One page of the skills offered at `workspace`, else the key's
        default workspace: names, descriptions and resource URIs, 50 a page,
        without bodies (ADR-0080 d11). `include_own_held` offers the key's own
        held skills too, each marked unreviewed. A body is `read` with the
        skill's `artifact_id`. `set_digest` is the same on every page of one
        set, so a caller compares it to tell the set changed."""
        return self._send(
            lambda: get_skills.sync_detailed(
                client=self._api,
                workspace=_opt(workspace),
                include_own_held=_opt(include_own_held),
                cursor=_opt(cursor),
            )
        ).parsed

    def iter_skills(
        self, workspace: str | None = None, *, include_own_held: bool | None = None
    ) -> Iterator[ServedSkill]:
        """Every skill of the offered set, across pages, following
        `next_cursor` until it is null; see `skills`."""
        cursor = None
        while True:
            page = self.skills(workspace, include_own_held=include_own_held, cursor=cursor)
            yield from page.skills
            if not page.next_cursor:
                return
            cursor = page.next_cursor

    # -- workspaces and the journal (/v2) -------------------------------------

    def workspace(self, workspace: str | None = None) -> WorkspaceView:
        """One workspace node, by id or name, with this key's view of it: its
        children, edges, effective verbs and permission epoch. Omitted, the
        key's default workspace, which `GET /v2/whoami` names; a key with none
        raises `request.workspace_unresolved`."""
        if workspace is None:
            me = self._send(lambda: whoami.sync_detailed(client=self._api)).parsed
            if me.default_workspace is None:
                raise refused_locally(
                    422,
                    "request.workspace_unresolved",
                    "no workspace was named and this key has no default_workspace",
                    UNRESOLVED_RULE,
                    None,
                )
            workspace = me.default_workspace.id
        node = workspace
        return self._send(lambda: get_workspace.sync_detailed(node, client=self._api)).parsed

    def events(
        self,
        *,
        after_seq: int | None = None,
        workspace: str | None = None,
        limit: int | None = None,
    ) -> EventsPage:
        """One page of the journal tail of `workspace`'s subtree, else the key's
        default workspace's, in seq order after `after_seq`; pass the page's
        `next_after_seq` back to resume. Digests only, never claim text."""
        return self._send(
            lambda: tail_events.sync_detailed(
                client=self._api,
                after_seq=_opt(after_seq),
                workspace=_opt(workspace),
                limit=_opt(limit),
            )
        ).parsed

    # -- releases and bindings (/v2; ADR-0085) --------------------------------

    def releases(self, workspace: str, *, state: str | None = None) -> ListReleasesResponse200:
        """The workspace's releases, newest first, `state` one of `proposed`,
        `published` or `withdrawn` to narrow them; a candidate has no label
        until it is published (ADR-0085 D3)."""
        return self._send(
            lambda: list_releases.sync_detailed(
                workspace,
                client=self._api,
                state=ListReleasesState(state) if state is not None else UNSET,
            )
        ).parsed

    def release(self, workspace: str, release: str) -> ReleaseView:
        """One release of the workspace, by its id or its published label,
        with its manifest, its degraded members and its gate records."""
        return self._send(
            lambda: get_release.sync_detailed(workspace, release, client=self._api)
        ).parsed

    def propose_release(
        self, workspace: str, *, idempotency_key: str | None = None
    ) -> Written[ReleaseView]:
        """Cut a candidate of the workspace's subtree from its promoted tips,
        named by the id the server assigns and holding no label; a person's
        reviewer key only (ADR-0085 d1, d4)."""
        return self._write(
            idempotency_key,
            lambda key: propose_release.sync_detailed(
                workspace, client=self._api, idempotency_key=key
            ),
        )

    def publish_release(self, workspace: str, release: str, label: str) -> ReleaseView:
        """Publish the candidate `release` under `label`, `MAJOR.MINOR.PATCH`
        above the workspace's latest; a person other than the proposer's
        (ADR-0085 d4, D3)."""
        return self._send(
            lambda: ratify_release.sync_detailed(
                workspace, release, client=self._api, body=RatifyReleaseBody(label=label)
            )
        ).parsed

    def withdraw_release(
        self, workspace: str, release: str, *, reason: str | None = None
    ) -> Release:
        """Withdraw a published release: it keeps its label, and `latest` keys
        read the previous one from their next request (ADR-0085 d9)."""
        return self._send(
            lambda: withdraw_release.sync_detailed(
                workspace,
                release,
                client=self._api,
                body=WithdrawReleaseBody(reason=_opt(reason)),
            )
        ).parsed

    def acknowledge_withdrawal(self, workspace: str, release: str) -> Release:
        """Acknowledge a withdrawal that loosened a guardrail, as a person
        other than the withdrawer (ADR-0085 d9)."""
        return self._send(
            lambda: acknowledge_release_withdrawal.sync_detailed(
                workspace, release, client=self._api
            )
        ).parsed

    def consumers(self, workspace: str) -> Consumers:
        """The keys a release of the workspace reaches, counted by binding,
        with those that read it only through a public flag in `via_public`; a
        person's reviewer key reads the counts and an admin key the names too
        (ADR-0085 d8)."""
        return self._send(lambda: get_consumers.sync_detailed(workspace, client=self._api)).parsed

    def restore(self, workspace: str, to: str) -> RestoreReleaseResponse200:
        """Write, as this person's own held writes, the supersessions back to
        release `to`'s text and the retirements of keys it did not have; each
        is reviewed and cut like any change, and each is idempotent on the
        release and the version it supersedes (ADR-0085 d11)."""
        return self._send(
            lambda: restore_release.sync_detailed(
                workspace, client=self._api, body=RestoreReleaseBody(to=to)
            )
        ).parsed

    # -- tests, impact and the release gates (/v2; ADR-0086, ADR-0087) ---------

    def run_tests(self, workspace: str, *, against: str | None = None) -> TestRun:
        """Run the workspace's test suite on the server under this key,
        against `tip` (the default), `release:<label>` or `candidate:<id>`;
        a candidate run is a gate run (ADR-0086 d2, d5)."""
        return self._send(
            lambda: run_tests.sync_detailed(
                workspace, client=self._api, body=RunTestsBody(against=_opt(against))
            )
        ).parsed

    def test_run(self, workspace: str, run: str) -> TestRun:
        """One test run of the workspace with its full result, within its 90
        days (ADR-0086 d3)."""
        return self._send(
            lambda: get_test_run.sync_detailed(workspace, uuid.UUID(run), client=self._api)
        ).parsed

    def impact(self, workspace: str, candidate: str) -> ImpactReport:
        """What candidate `candidate` changes for the workspaces that receive
        it, over the workspaces this key reads (ADR-0087 d1)."""
        return self._send(
            lambda: get_impact_report.sync_detailed(
                workspace,
                client=self._api,
                candidate=uuid.UUID(candidate),
                baseline=GetImpactReportBaseline.LATEST,
            )
        ).parsed

    def gate_list(self, workspace: str) -> GateList:
        """The gates the workspace's review policy applies, and any pending
        proposal (ADR-0086 d6)."""
        return self._send(lambda: get_gate_list.sync_detailed(workspace, client=self._api)).parsed

    def propose_gates(self, workspace: str, gates: Sequence[str]) -> GateListProposal:
        """Propose which of `scan`, `tests` and `impact` the workspace applies;
        another person ratifies it (ADR-0086 d6)."""
        return self._send(
            lambda: propose_gates.sync_detailed(
                workspace,
                client=self._api,
                body=ProposeGatesBody(gates=[ProposeGatesBodyGatesItem(g) for g in gates]),
            )
        ).parsed

    def ratify_gates(self, workspace: str, proposal: str) -> GateListProposal:
        """Ratify another person's pending gate list (ADR-0086 d6)."""
        return self._send(
            lambda: ratify_gates.sync_detailed(workspace, uuid.UUID(proposal), client=self._api)
        ).parsed

    def withdraw_gates(self, workspace: str, proposal: str) -> GateListProposal:
        """Withdraw a pending gate list the calling key's person proposed
        (ADR-0086 F1-1)."""
        return self._send(
            lambda: withdraw_gates.sync_detailed(workspace, uuid.UUID(proposal), client=self._api)
        ).parsed

    def reject_gates(self, workspace: str, proposal: str) -> GateListProposal:
        """Reject another person's pending gate list (ADR-0086 F1-1)."""
        return self._send(
            lambda: reject_gates.sync_detailed(workspace, uuid.UUID(proposal), client=self._api)
        ).parsed

    def review_gates(self) -> ReviewGates:
        """The gates waiting on candidates this person's key would publish,
        and the gate lists it would ratify (ADR-0083 d11)."""
        return self._send(lambda: review_gates.sync_detailed(client=self._api)).parsed

    def override_gate(
        self,
        workspace: str,
        release: str,
        gate: str,
        reason: str,
        *,
        case: str | None = None,
        finding: str | None = None,
    ) -> GateOverrideResult:
        """Override one failing case (`tests`) or one blocking finding
        (`impact`) of a candidate with a reason; a person who may publish
        it, never the one who cut it (ADR-0086 d6)."""
        return self._send(
            lambda: override_release_gate.sync_detailed(
                workspace,
                release,
                OverrideReleaseGateGate(gate),
                client=self._api,
                body=OverrideReleaseGateBody(reason=reason, case=_opt(case), finding=_opt(finding)),
            )
        ).parsed

    def set_binding(
        self,
        key: str,
        binding: str,
        *,
        pins: Mapping[str, str] | None = None,
        reason: str | None = None,
        idempotency_key: str | None = None,
    ) -> Written[KeyBindingAnswer]:
        """Set what `key` reads through: `tip`, `latest`, or `pin` with
        `pins`, a published label per workspace id. The key's issuer or its own
        person widens it, an admin narrows it with a `reason`, and a key never
        changes its own (ADR-0085 d7)."""
        if (binding == "pin") != bool(pins):
            raise _invalid("pins", "pins are sent with binding pin, and only then")
        sent_pins: KeyBindingPins | Any = UNSET
        if pins:
            sent_pins = KeyBindingPins()
            sent_pins.additional_properties = dict(pins)
        request = KeyBindingRequest(
            binding=KeyBinding(kind=KeyBindingKind(binding), pins=sent_pins),
            reason=_opt(reason),
        )
        return self._write(
            idempotency_key,
            lambda idem: set_key_binding.sync_detailed(
                key, client=self._api, body=request, idempotency_key=idem
            ),
        )

    # -- the review ceremony (/v2), for a reviewer key ------------------------

    def review_next(self) -> Serve | None:
        """Serve exactly one held item to this reviewer, or None when nothing waits."""
        key = str(uuid.uuid4())
        response = self._send(
            lambda: review_next.sync_detailed(client=self._api, idempotency_key=key)
        )
        return response.parsed if response.status_code == 200 else None

    def approve(
        self,
        serve_id: str | None = None,
        *,
        reason: str | None = None,
        idempotency_key: str | None = None,
        attests_not_source_author: bool | None = None,
    ) -> Written[VerdictResult]:
        """Approve the `serve_id` that `review_next` returned, or, omitted, the
        one item this key has claimed (ADR-0039 d10); the id is opaque and
        never built here. An approval of a version an import wrote needs
        `attests_not_source_author=True` (ADR-0084 d4)."""
        return self._verdict(
            VerdictRequestVerdict.APPROVE,
            serve_id,
            reason,
            idempotency_key,
            attests_not_source_author,
        )

    def reject(
        self,
        serve_id: str | None = None,
        *,
        reason: str,
        idempotency_key: str | None = None,
    ) -> Written[VerdictResult]:
        """Reject the `serve_id` that `review_next` returned, or, omitted, the
        one item this key has claimed, with the reason a rejection requires."""
        return self._verdict(VerdictRequestVerdict.REJECT, serve_id, reason, idempotency_key)

    def _verdict(
        self,
        verdict: VerdictRequestVerdict,
        serve_id: str | None,
        reason: str | None,
        idempotency_key: str | None,
        attests_not_source_author: bool | None = None,
    ) -> Written[VerdictResult]:
        request = VerdictRequest(
            verdict=verdict,
            serve_id=_opt(serve_id),
            reason=_opt(reason),
            attests_not_source_author=_opt(attests_not_source_author),
        )
        return self._write(
            idempotency_key,
            lambda key: post_verdict.sync_detailed(
                client=self._api, body=request, idempotency_key=key
            ),
        )
