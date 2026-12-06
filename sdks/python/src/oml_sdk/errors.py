"""One error type, `ApiError`, for every refusal, carrying the envelope of
docs/api/errors.md, in one subclass per error family (ADR-0039 d11).

docs/engineering/sdks.md, "What the wrapper covers": the class is chosen by the
code's family prefix, so a code this client has never seen lands in its
family's class and a family it has never seen lands in `ApiError`. Error bodies
are read here, not through the generated `ErrorEnvelope`, whose `ErrorCode`
enum refuses any code the spec it was generated from does not list.
"""

from __future__ import annotations

import json
from collections.abc import Mapping
from typing import Any


class OmlError(Exception):
    """Every error this package raises."""


class ConfigError(OmlError):
    """The client has no key or no server URL; nothing was sent."""


class TransportError(OmlError):
    """The request failed in transit after the last retry; the cause is chained."""


class ApiError(OmlError):
    """A refusal in the errors.md envelope. `code` is None only when the
    response carried no envelope (a proxy's error page, say); `request_id` is
    None also on a refusal the wrapper raised before sending, as the server
    answers the same arguments."""

    def __init__(
        self,
        *,
        status: int,
        code: str | None,
        message: str,
        rule: str | None,
        retryable: bool,
        details: Mapping[str, Any] | None,
        request_id: str | None,
        retry_after: float | None,
    ) -> None:
        super().__init__(message)
        self.status = status
        self.code = code
        self.message = message
        self.rule = rule
        self.retryable = retryable
        self.details = dict(details) if details else {}
        self.request_id = request_id
        self.retry_after = retry_after

    def __str__(self) -> str:
        text = f"{self.code or f'HTTP {self.status}'}: {self.message}"
        if self.rule:
            text += f" (rule: {self.rule})"
        if self.request_id:
            text += f" [{self.request_id}]"
        return text

    def __repr__(self) -> str:
        return f"{type(self).__name__}(status={self.status}, code={self.code!r})"


class AuthError(ApiError):
    """`auth`: who is calling."""


class OAuthError(ApiError):
    """`oauth`: connections, connect codes and the OAuth endpoints."""


class AccessError(ApiError):
    """`access`: what this key may do."""


class RequestError(ApiError):
    """`request`: the request itself."""


class IdempotencyError(ApiError):
    """`idempotency`: the replay contract."""


class SubmissionError(ApiError):
    """`submission`: admission refusals."""


class NamingError(ApiError):
    """`name`: the unique names of workspaces, crews, keys and tenants (named so
    beside Python's NameError)."""


class WorkspaceError(ApiError):
    """`workspace`: structure and status refusals."""


class ProposalError(ApiError):
    """`proposal`: a status move or a brief member already proposed (ADR-0095)."""


class ReviewError(ApiError):
    """`review`: independence and the serve binding."""


class SimulationError(ApiError):
    """`simulation`: the fence."""


class VocabError(ApiError):
    """`vocab`: vocabulary structure refusals."""


class UploadError(ApiError):
    """`upload`: attachment sessions."""


class MemoryStateError(ApiError):
    """`memory`: a version's own state."""


class LifecycleError(ApiError):
    """`lifecycle`: erased content."""


class AdminError(ApiError):
    """`admin`: admin investigations and fixes (ADR-0089)."""


class OperatorError(ApiError):
    """`operator`: a host verb the server refuses (ADR-0097 d19)."""


class JournalError(ApiError):
    """`journal`: a journal key check the server refuses to start (ADR-0002 d7i)."""


class ReleaseError(ApiError):
    """`release`: a release-bound read no published release serves (ADR-0085 D2)."""


class GateError(ApiError):
    """`gate`: a release gate's override by a key that may not ratify the release (ADR-0086 d6)."""


class LimitError(ApiError):
    """`limit`: rate and quota."""


class BundleError(ApiError):
    """`bundle`: a workspace bundle that cannot be written or read (ADR-0084)."""


class WorkspaceImportError(ApiError):
    """`import`: a bundle import the target or its ledger refuses (ADR-0084; named so beside Python's ImportError)."""


class ExportError(ApiError):
    """`export`: workspace exports the policy or the key's reads refuse."""


class SettingsError(ApiError):
    """`settings`: the settings document."""


class ServerError(ApiError):
    """`system`: the replica cannot serve (named so beside Python's SystemError)."""


FAMILIES: dict[str, type[ApiError]] = {
    "auth": AuthError,
    "oauth": OAuthError,
    "access": AccessError,
    "request": RequestError,
    "idempotency": IdempotencyError,
    "submission": SubmissionError,
    "name": NamingError,
    "workspace": WorkspaceError,
    "proposal": ProposalError,
    "review": ReviewError,
    "simulation": SimulationError,
    "vocab": VocabError,
    "upload": UploadError,
    "memory": MemoryStateError,
    "lifecycle": LifecycleError,
    "admin": AdminError,
    "operator": OperatorError,
    "journal": JournalError,
    "release": ReleaseError,
    "gate": GateError,
    "limit": LimitError,
    "bundle": BundleError,
    "import": WorkspaceImportError,
    "export": ExportError,
    "settings": SettingsError,
    "system": ServerError,
}


def _retry_after(headers: Mapping[str, str]) -> float | None:
    value = next((v for k, v in headers.items() if k.lower() == "retry-after"), None)
    try:
        return max(0.0, float(value)) if value is not None else None
    except ValueError:
        return None


def error_from_response(status: int, content: bytes, headers: Mapping[str, str]) -> ApiError:
    """The typed exception for one non-2xx response."""
    try:
        body = json.loads(content)
        error = body["error"]
        code = error["code"]
        if not isinstance(code, str):
            raise TypeError(code)
    except (ValueError, TypeError, KeyError):
        return ApiError(
            status=status,
            code=None,
            message=f"HTTP {status} without the error envelope",
            rule=None,
            retryable=False,
            details=None,
            request_id=None,
            retry_after=_retry_after(headers),
        )
    cls = FAMILIES.get(code.split(".", 1)[0], ApiError)
    details = error.get("details")
    request_id = body.get("request_id")
    return cls(
        status=status,
        code=code,
        message=str(error.get("message", "")),
        rule=error.get("rule") if isinstance(error.get("rule"), str) else None,
        retryable=error.get("retryable") is True,
        details=details if isinstance(details, Mapping) else None,
        request_id=request_id if isinstance(request_id, str) else None,
        retry_after=_retry_after(headers),
    )


def refused_locally(
    status: int, code: str, message: str, rule: str, details: Mapping[str, Any] | None
) -> ApiError:
    """The refusal the server answers the same arguments with, raised before
    anything is sent: its family's class, without a request_id."""
    return FAMILIES.get(code.split(".", 1)[0], ApiError)(
        status=status,
        code=code,
        message=message,
        rule=rule,
        retryable=False,
        details=details,
        request_id=None,
        retry_after=None,
    )
