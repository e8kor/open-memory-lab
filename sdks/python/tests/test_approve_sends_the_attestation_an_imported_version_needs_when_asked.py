"""`approve(attests_not_source_author=True)` sends the attestation that an
approval of a version an import wrote requires, and sends none unless asked
(ADR-0084 d4; decision 9 of 2026-11-29). Needs no server."""

import json

import httpx

from oml_sdk import OmlClient

RESULT = {"artifact_id": "art_1", "version": 1, "verdict": "approve", "state": "promoted"}


def _sent(**kwargs: object) -> dict:
    bodies: list[dict] = []

    def handler(request: httpx.Request) -> httpx.Response:
        bodies.append(json.loads(request.content))
        return httpx.Response(200, json=RESULT)

    with OmlClient(
        url="http://oml.invalid", api_key="oml_test", transport=httpx.MockTransport(handler)
    ) as client:
        client.approve(**kwargs)  # type: ignore[arg-type]
    return bodies[0]


def test_approve_sends_the_attestation_when_asked() -> None:
    assert _sent(attests_not_source_author=True) == {
        "verdict": "approve",
        "attests_not_source_author": True,
    }


def test_approve_sends_no_attestation_unless_asked() -> None:
    assert _sent() == {"verdict": "approve"}
