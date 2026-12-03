#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "psycopg[binary]==3.3.6",
#     "psycopg-pool==3.3.3",
# ]
# ///
"""M0 spike 3: RLS hardening, scenarios S3.1-S3.4 of docs/product/critical-path.md.

    uv run --locked --script testing/spikes/rls/spike_rls.py [--dsn DSN] [--require-all]

The harness decisions (roles, seeding, controls) are on docs/engineering/spikes/index.md.
The recorded findings are on docs/engineering/spikes/spike-3-rls.md.

What it does, in order:

1. Connects with --dsn (or OML_SPIKE_PG_DSN, or the local dev role) and creates a throwaway
   database with a unique name. If the connecting role is a superuser, it also mints an owner
   role and a service role (both NOSUPERUSER NOBYPASSRLS), and the owner role owns the
   database. Otherwise the connecting role owns the database and S3.2's mechanism finding is
   not run. S3.2's claim about OML's own roles is reported open on every host: the harness's
   roles are its own, and OML specifies no deployment's roles to test.
2. Applies migrations/*.sql in filename order under the owner role, as the lead's migrator
   does (ADR-0034 d9): it creates _sqlx_migrations with sqlx's own DDL and records each file
   in it, and sets oml.serving_role on the owner's connection to the service role (the
   connecting role on an owner-only run), so the service role holds the grants the migrations
   make it and no other. Two tenants are seeded after 0003, so the backfills of 0004 and 0005 run over both tenants' rows while FORCE ROW
   LEVEL SECURITY binds the role running them. A table that a later migration adds and no
   seeder writes is checked for ENABLE, FORCE and a policy, and reported as unprobed for row
   visibility; it does not fail the run.
3. Runs S3.1-S3.4. Each scenario has checks, which must hold, and controls, which weaken one
   thing and must then observe the leak. A scenario whose control does not leak is
   inconclusive.
4. Prints one finding per scenario in the critical path's template, drops the database and
   the roles whatever the result, and exits 0 only if every scenario that ran passed or
   reproduced its recorded failure (and, with --require-all, every scenario ran). A finding
   open because no run can test it does not fail the run; the last line names it.

It never reads OML_API_KEY, never escalates, and writes nothing outside its database.
"""

from __future__ import annotations

import argparse
import contextlib
import logging
import hashlib
import json
import os
import platform
import re
import secrets
import sys
import uuid
from dataclasses import dataclass, field
from datetime import date
from pathlib import Path
from typing import Any, Iterator

try:
    import psycopg
    import psycopg_pool
    from psycopg import errors, sql
    from psycopg.conninfo import conninfo_to_dict, make_conninfo
    from psycopg.types.json import Jsonb
    from psycopg_pool import ConnectionPool
except ImportError as missing:
    sys.exit(
        f"spike_rls: {missing.name} is not importable; run "
        "`uv run --locked --script testing/spikes/rls/spike_rls.py`"
    )

ROOT = Path(__file__).resolve().parents[3]
MIGRATIONS = ROOT / "migrations"
SEED_BEFORE = "0004"  # seed both tenants after 0003, before this migration

NS = uuid.UUID("6f6d6c2d-7370-696b-6533-2d726c732d31")
MARKER = {"A": "tenant-a-visible", "B": "TENANT-B-SECRET"}

# The adapter's column lists at commit 02a385d (crates/adapters/oml-pg/src/lib.rs).
MEMORY_COLUMNS = (
    "m.id, m.tenant_id, m.workspace_id, m.claim_key, m.version, m.kind, m.claim, "
    "m.claim_digest, m.body_bytes, m.status, m.is_tip, m.retirement, m.replaces_artifact_id, "
    "m.author_principal, m.author_key_id, m.derives_from, m.lineage_principals, "
    "m.lineage_key_ids, m.scan_finding, "
    "to_char(m.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at_signed, "
    "to_char(m.promoted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS promoted_at_signed"
)
WORKSPACE_COLUMNS = "id, tenant_id, parent_id, name, crew"

# Failed checks recorded as findings on docs/engineering/spikes/spike-3-rls.md. A listed
# check that fails is reported as recorded and does not fail the run. A listed check that
# passes, or does not run, fails the run, so a finding is re-recorded instead of going stale.
#
# The owner's pg_stats view is no longer a check: under the role split the owner serves
# nothing, and its view of tenant B's lexemes is the control of the service role's pg_stats
# check (ADR-0034 d8, d9, d10 step 2). The two estimate checks were recorded until 0009 made
# memories one partition per tenant (ADR-0034 d11): each partition's statistics hold one
# tenant_id, so the policy's tenant A, which the planner evaluates for its estimate, gives
# another tenant's partition one row whatever the word: the owner's check passed on 18.6 on
# 2026-11-03 and the service role's is read to (spike-3-rls.md#s34; ADR-0034 d10 step 4, d11).
# A listed check that passes fails the run, so they are no longer listed; the per-partition
# catalog channels stay observations (#134).
RECORDED_FAILURES: dict[str, str] = {}

# The tables the seeders below wrote rows into, filled by seed_insert as they run. A table a
# later migration adds and no seeder writes is probed structurally (ENABLE, FORCE, a policy,
# zero rows with no tenant) and reported as unprobed for row visibility: no row of either
# tenant exists in it, so no read of it could show a leak (docs/engineering/spikes/index.md).
SEEDED_TABLES: set[str] = set()

# sqlx's record of which migrations ran: the one table without row-level security, fenced by
# privilege alone (ADR-0034 d6). The DDL is sqlx-postgres 0.8.6's (src/migrate.rs,
# ensure_migrations_table), the version Cargo.lock pins.
SQLX_MIGRATIONS = "_sqlx_migrations"
# Deployment tables: fenced like every table (ENABLE, FORCE, a policy) but holding no tenant
# column and no tenant data, so the per-tenant row probes skip them. key_authentications_installed
# is one row, the time the authentication table was installed, read by every role to bound its
# coverage (ADR-0097, answer 24; migration 0076). server_heartbeat_days holds one row per day the
# server ran, deployment wide (ADR-0097, answer 35; migration 0090).
DEPLOYMENT_TABLES: frozenset[str] = frozenset({"key_authentications_installed", "server_heartbeat_days"})
SQLX_MIGRATIONS_DDL = """CREATE TABLE IF NOT EXISTS _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMPTZ NOT NULL DEFAULT now(),
    success BOOLEAN NOT NULL,
    checksum BYTEA NOT NULL,
    execution_time BIGINT NOT NULL
)"""


# ---------------------------------------------------------------------------
# Results
# ---------------------------------------------------------------------------


@dataclass
class Scenario:
    id: str
    title: str
    adr_clause: str
    ran: bool = True
    not_run_reason: str = ""
    checks: list[tuple[bool, str, str | None]] = field(default_factory=list)
    controls: list[tuple[bool, str]] = field(default_factory=list)
    observations: list[str] = field(default_factory=list)
    settings: list[str] = field(default_factory=list)
    unprobed: list[str] = field(default_factory=list)  # tables with no seeded row (SEEDED_TABLES)
    preconditions: list[tuple[bool, str]] = field(default_factory=list)  # the harness's own setup
    # A claim no run of this harness can test, with the reason and what keeps it open. Its
    # verdict is inconclusive on every host, and it does not fail the run.
    untestable: str = ""
    open_action: str = ""
    or_fix: str = ""  # an implementation fix the maintainer may choose instead of an amendment

    def precondition(self, ok: bool, text: str) -> None:
        self.preconditions.append((bool(ok), text))

    def check(self, ok: bool, text: str, key: str | None = None) -> bool:
        """key names a check RECORDED_FAILURES may list; it is "<scenario>/<role kind>/<what>"."""
        self.checks.append((bool(ok), text, key))
        return bool(ok)

    def control(self, leaked: bool, text: str) -> None:
        self.controls.append((bool(leaked), text))

    @property
    def verdict(self) -> str:
        if not self.ran:
            return "not run"
        if self.untestable or not all(ok for ok, _ in self.preconditions):
            return "inconclusive"
        if not all(ok for ok, _, _ in self.checks):
            return "fail"
        if not self.controls or not all(ok for ok, _ in self.controls):
            return "inconclusive"
        return "pass"


# ---------------------------------------------------------------------------
# Fixture: two tenants, every table populated
# ---------------------------------------------------------------------------


def uid(tenant: str, kind: str, n: int = 1) -> uuid.UUID:
    return uuid.uuid5(NS, f"{tenant}/{kind}/{n}")


def key_hash(tenant: str, role: str) -> bytes:
    return hashlib.sha256(f"{MARKER[tenant]}-{role}-key".encode()).digest()


@dataclass
class Tenant:
    letter: str
    id: uuid.UUID
    universe: uuid.UUID
    child: uuid.UUID
    writer: uuid.UUID
    reviewer: uuid.UUID
    m1: uuid.UUID  # promoted memory
    m2: uuid.UUID  # held memory, in review_queue
    m3: uuid.UUID  # promoted steering (kind set after 0005)
    m4: uuid.UUID  # held successor of m1, inserted after 0005
    grant_w: uuid.UUID
    grant_d: uuid.UUID
    denial: uuid.UUID
    idem_key: str
    marker: str
    principal: str
    events: dict[int, uuid.UUID]

    @property
    def nodes(self) -> list[uuid.UUID]:
        return [self.universe, self.child]

    @property
    def memories(self) -> list[uuid.UUID]:
        return [self.m1, self.m2, self.m3, self.m4]

    def identifiers(self) -> set[str]:
        ids = {self.id, self.universe, self.child, self.writer, self.reviewer, self.grant_w,
               self.grant_d, self.denial, *self.memories, *self.events.values()}
        return {str(i) for i in ids} | {self.marker, self.idem_key}


def make_tenant(letter: str) -> Tenant:
    t = Tenant(
        letter=letter,
        id=uid(letter, "tenant"),
        universe=uid(letter, "workspace", 0),
        child=uid(letter, "workspace", 1),
        writer=uid(letter, "key", 1),
        reviewer=uid(letter, "key", 2),
        m1=uid(letter, "memory", 1),
        m2=uid(letter, "memory", 2),
        m3=uid(letter, "memory", 3),
        m4=uid(letter, "memory", 4),
        grant_w=uid(letter, "grant", 1),
        grant_d=uid(letter, "grant", 2),
        denial=uid(letter, "denial", 1),
        idem_key="",
        marker=MARKER[letter],
        principal=f"{MARKER[letter]}/agent-1",
        events={seq: uid(letter, "event", seq) for seq in range(1, 10)},
    )
    t.idem_key = f"{t.writer}:{t.child}:{t.marker}-idem"
    return t


def set_tenant(conn: psycopg.Connection, tenant: uuid.UUID | None) -> None:
    """The adapter's form: set_config(..., is_local = true)."""
    if tenant is not None:
        conn.execute("SELECT set_config('oml.tenant_id', %s, true)", [str(tenant)])


@contextlib.contextmanager
def tenant_tx(conn: psycopg.Connection, tenant: uuid.UUID | None) -> Iterator[psycopg.Connection]:
    with conn.transaction():
        set_tenant(conn, tenant)
        yield conn


INSERT_TARGET = re.compile(r"\s*INSERT INTO (\w+)")


def seed_insert(conn: psycopg.Connection, statement: str, params: list) -> None:
    """Every seed row goes in through here, so SEEDED_TABLES names exactly the tables seeded."""
    SEEDED_TABLES.add(INSERT_TARGET.match(statement).group(1))
    conn.execute(statement, params)


# A tenant's partition of memories, as 0009 and the lead name it: memories_t_<tenant id, 32
# hex> (ADR-0034 d11). Its rows are seeded through its parent, one tenant's to each.
PARTITION = re.compile(r"(memories)_t_[0-9a-f]{32}")


def seeded(table: str) -> bool:
    """Whether a seeder wrote rows into table, or into the parent a partition of it holds."""
    partition = PARTITION.fullmatch(table)
    return table in SEEDED_TABLES or (partition is not None and partition.group(1) in SEEDED_TABLES)


def unseeded(tables: dict[str, str]) -> list[str]:
    return sorted(t for t in tables if not seeded(t))


def journal_row(conn, t: Tenant, seq: int, event_type: str, payload: dict, key: uuid.UUID | None):
    signed = json.dumps({"seq": seq, "event_type": event_type, "payload": payload,
                         "note": t.marker}, sort_keys=True).encode()
    prev = b"\x00" * 32 if seq == 1 else hashlib.sha256(f"{t.letter}-{seq - 1}".encode()).digest()
    seed_insert(
        conn,
        "INSERT INTO journal (tenant_id, seq, event_id, event_type, prev_hash, principal, "
        "api_key_id, payload, signed_bytes_hash, sig, signed_bytes) "
        "VALUES (%s, %s, %s, %s, %s, %s, %s, %s, %s, %s, %s)",
        [t.id, seq, t.events[seq], event_type, prev, t.principal, key,
         Jsonb(payload), hashlib.sha256(signed).digest(), b"\x00" * 64, signed],
    )


def seed_before_0004(conn: psycopg.Connection, t: Tenant) -> None:
    """Rows in every 0001-0003 table, in the 0003 schema (0001 + 0002 columns), in the names
    that schema holds: 0047 renames them later (ADR-0091 d6)."""
    with tenant_tx(conn, t.id):
        seed_insert(conn, "INSERT INTO tenants (id, name) VALUES (%s, %s)", [t.id, f"{t.marker} tenant"])
        seed_insert(
            conn, "INSERT INTO workareas (id, tenant_id, parent_id, name, status) VALUES "
            "(%s, %s, NULL, %s, 'committed'), (%s, %s, %s, %s, 'development')",
            [t.universe, t.id, f"{t.marker} universe", t.child, t.id, t.universe, f"{t.marker} child"],
        )
        seed_insert(
            conn, "INSERT INTO api_keys (id, tenant_id, hash, role, principal, held_by, default_workarea_id) "
            "VALUES (%s, %s, %s, 'writer', %s, 'agent', %s), (%s, %s, %s, 'dreamer', %s, 'agent', %s)",
            [t.writer, t.id, key_hash(t.letter, "writer"), t.principal, t.child,
             t.reviewer, t.id, key_hash(t.letter, "reviewer"), f"{t.marker}/reviewer-1", t.universe],
        )
        journal_row(conn, t, 1, "tenant.genesis", {"name": t.marker}, None)
        journal_row(conn, t, 2, "key.issued", {"key_id": str(t.writer)}, None)
        journal_row(conn, t, 3, "key.issued", {"key_id": str(t.reviewer)}, t.writer)
        journal_row(conn, t, 4, "submission.remember", {"artifact_id": str(t.m1)}, t.writer)
        journal_row(conn, t, 5, "lifecycle.promote", {"artifact_id": str(t.m1)}, t.reviewer)
        journal_row(conn, t, 6, "submission.remember", {"artifact_id": str(t.m2)}, t.writer)
        journal_row(conn, t, 7, "submission.remember", {"artifact_id": str(t.m3)}, t.writer)
        journal_row(conn, t, 8, "lifecycle.promote", {"artifact_id": str(t.m3)}, t.reviewer)
        seed_insert(
            conn, "INSERT INTO journal_chain_head (tenant_id, seq, head_hash) VALUES (%s, 8, %s)",
            [t.id, hashlib.sha256(f"{t.letter}-8".encode()).digest()],
        )
        for seq in (4, 5, 6, 7, 8):
            seed_insert(
                conn, "INSERT INTO outbox (tenant_id, tenant_seq, kind, payload) VALUES (%s, %s, 'bronze-event', %s)",
                [t.id, seq, Jsonb({"note": t.marker, "seq": seq})],
            )
        memories = [
            (t.m1, f"{t.marker} runbook drain upgrade verify undrain", "promoted", 4, "deploy-runbook"),
            (t.m2, f"{t.marker} held note awaiting review", "held", 6, "held-note"),
            (t.m3, f"{t.marker} steering always drain first", "promoted", 7, "steering-rule"),
        ]
        for mid, claim, status, seq, claim_key in memories:
            seed_insert(
                conn, "INSERT INTO memories (id, tenant_id, workarea_id, claim, claim_digest, status, "
                "created_event_id, terms, claim_key, author_principal, author_key_id, derives_from, "
                "lineage_principals, lineage_key_ids) "
                "VALUES (%s, %s, %s, %s, %s, %s, %s, %s, %s, %s, %s, %s, %s, %s)",
                [mid, t.id, t.child, claim, hashlib.sha256(claim.encode()).digest(), status,
                 t.events[seq], ["oml:runbook"], claim_key, t.principal, t.writer, [],
                 [t.principal], [t.writer]],
            )
        seed_insert(
            conn, "INSERT INTO review_queue (memory_id, tenant_id, held_by_key) VALUES (%s, %s, NULL)",
            [t.m2, t.id],
        )
        seed_insert(
            conn, "INSERT INTO idempotency (tenant_id, key, request_digest, response, committed_at) "
            "VALUES (%s, %s, %s, %s, now())",
            [t.id, t.idem_key, hashlib.sha256(t.idem_key.encode()).digest(),
             Jsonb({"artifact_id": str(t.m1), "note": t.marker})],
        )


def seed_after_migrations(conn: psycopg.Connection, t: Tenant) -> None:
    """Rows only the 0004/0005 schema has: grants, denials, a steering kind, a held successor."""
    with tenant_tx(conn, t.id):
        seed_insert(
            conn, "INSERT INTO grants (id, tenant_id, key_id, role, workspace_node_id, deny, epoch) VALUES "
            "(%s, %s, %s, 'submitter', %s, '[]', 2), (%s, %s, %s, 'reviewer', %s, '[]', 3)",
            [t.grant_w, t.id, t.writer, t.child, t.grant_d, t.id, t.reviewer, t.universe],
        )
        seed_insert(
            conn, "INSERT INTO key_denials (id, tenant_id, key_id, workspace_node_id, epoch, created_by) "
            "VALUES (%s, %s, %s, %s, 3, %s)",
            [t.denial, t.id, t.writer, t.universe, t.reviewer],
        )
        conn.execute("UPDATE memories SET kind = 'steering' WHERE id = %s", [t.m3])
        journal_row(conn, t, 9, "submission.remember", {"artifact_id": str(t.m4)}, t.writer)
        conn.execute("UPDATE journal_chain_head SET seq = 9 WHERE tenant_id = %s", [t.id])
        # One live data key per tenant, as the lake writer stores it (0031); its wrapped bytes
        # carry the tenant's marker.
        seed_insert(
            conn, "INSERT INTO artifact_keys (tenant_id, artifact_id, wrapped_dek, kek_id) "
            "VALUES (%s, %s, %s, 'spike-kek')",
            [t.id, t.m1, f"{t.marker}-wrapped".encode()],
        )
        claim = f"{t.marker} runbook drain upgrade verify undrain, revised"
        seed_insert(
            conn, "INSERT INTO memories (id, tenant_id, workspace_id, claim, claim_digest, status, "
            "created_event_id, claim_key, author_principal, author_key_id, lineage_principals, "
            "lineage_key_ids, version, kind, is_tip, body_bytes, replaces_artifact_id) "
            "VALUES (%s, %s, %s, %s, %s, 'held', %s, 'deploy-runbook', %s, %s, %s, %s, 2, "
            "'memory', false, %s, %s)",
            [t.m4, t.id, t.child, claim, hashlib.sha256(claim.encode()).digest(), t.events[9],
             t.principal, t.writer, [t.principal], [t.writer], len(claim.encode()), t.m1],
        )
        # An admin's investigation (0063) and an unconfirmed fix demoting m1 (0064), each
        # carrying the tenant's marker in its reason (ADR-0089 d10, d3).
        seed_insert(
            conn, "INSERT INTO admin_investigations (tenant_id, id, key_id, reason, opened_at, opened_seq) "
            "VALUES (%s, %s, %s, %s, now(), 9)",
            [t.id, uid(t.letter, "investigation"), t.reviewer, f"{t.marker} investigation"],
        )
        seed_insert(
            conn, "INSERT INTO admin_fixes (tenant_id, id, act, target_id, workspace_id, claim_key, "
            "reason, loosens_guardrail, admin_key_id, lifecycle_event_id, fixed_at, fixed_seq, admin_person) "
            "VALUES (%s, %s, 'demote', %s, %s, 'deploy-runbook', %s, false, %s, %s, now(), 9, 'ada')",
            [t.id, uid(t.letter, "fix"), t.m1, t.child, f"{t.marker} fix", t.reviewer, t.events[9]],
        )


# ---------------------------------------------------------------------------
# Helpers over a connection
# ---------------------------------------------------------------------------


def tenant_tables(conn: psycopg.Connection) -> dict[str, str]:
    """Every tenant table in the public schema the connected role may SELECT, with the column
    that names its tenant. _sqlx_migrations holds no tenant data (ADR-0034 d6), and a table
    whose migration grants the role no SELECT refuses every read by privilege before the
    policy is reached (unreadable_tables)."""
    rows = conn.execute(
        "SELECT c.relname, "
        "       CASE WHEN c.relname = 'tenants' THEN 'id' ELSE 'tenant_id' END "
        "  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace "
        " WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND c.relname <> %s "
        "   AND has_table_privilege(current_user, c.oid, 'SELECT') ORDER BY c.relname",
        [SQLX_MIGRATIONS]).fetchall()
    return {t: col for t, col in rows if t not in DEPLOYMENT_TABLES}


def unreadable_tables(conn: psycopg.Connection) -> list[str]:
    """The tenant tables of the public schema the connected role may not SELECT."""
    return [r[0] for r in conn.execute(
        "SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace "
        " WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND c.relname <> %s "
        "   AND NOT has_table_privilege(current_user, c.oid, 'SELECT') ORDER BY 1",
        [SQLX_MIGRATIONS]).fetchall()]


def tainted(value: Any, needles: set[str]) -> bool:
    """True when any needle appears in value, ignoring case (text search lowercases lexemes)."""
    if value is None:
        return False
    if isinstance(value, (bytes, bytearray, memoryview)):
        b = bytes(value).lower()
        return any(n.lower().encode() in b for n in needles)
    if isinstance(value, dict):
        return any(tainted(k, needles) or tainted(v, needles) for k, v in value.items())
    if isinstance(value, (list, tuple)):
        return any(tainted(v, needles) for v in value)
    text = str(value).lower()
    return any(n.lower() in text for n in needles)


def rows_tainted(rows: list[tuple], needles: set[str]) -> int:
    return sum(1 for r in rows if tainted(r, needles))


def sqlstate_of(conn: psycopg.Connection, statement: str | sql.Composable, params=None) -> str | None:
    """Run statement in a savepoint; return its SQLSTATE, or None when it succeeds."""
    try:
        with conn.transaction():
            conn.execute(statement, params)
        return None
    except psycopg.Error as e:
        return e.sqlstate


def sqlstate_rolled_back(conn: psycopg.Connection, statement: str | sql.Composable,
                         tenant: uuid.UUID | None = None) -> str | None:
    """Run statement, with the tenant set, in a transaction that always rolls back; its SQLSTATE,
    or None when it succeeds."""
    try:
        with conn.transaction():
            set_tenant(conn, tenant)
            conn.execute(statement)
            raise _Rollback
    except _Rollback:
        return None
    except psycopg.Error as e:
        return e.sqlstate


def copy_sqlstate(conn: psycopg.Connection, statement: str, tenant: uuid.UUID | None = None) -> str | None:
    """Run a COPY ... TO STDOUT, with the tenant set, in a transaction that always rolls back,
    reading what it sends; its SQLSTATE, or None when it succeeds."""
    try:
        with conn.transaction():
            set_tenant(conn, tenant)
            with conn.cursor().copy(statement) as copy:
                for _ in copy:
                    pass
            raise _Rollback
    except _Rollback:
        return None
    except psycopg.Error as e:
        return e.sqlstate


def counts(conn: psycopg.Connection, tables: dict[str, str], tenant: uuid.UUID | None,
           other: uuid.UUID) -> dict[str, tuple[int, int]]:
    """Per table: (rows visible, rows visible that belong to `other`)."""
    out = {}
    with tenant_tx(conn, tenant):
        for table, col in tables.items():
            q = sql.SQL("SELECT count(*), count(*) FILTER (WHERE {c} = %s) FROM {t}").format(
                c=sql.Identifier(col), t=sql.Identifier(table))
            out[table] = tuple(conn.execute(q, [other]).fetchone())
    return out


def statistics_rows(conn: psycopg.Connection, tenant: uuid.UUID) -> list[tuple[str, str, str]]:
    """pg_stats for the public schema as (tablename, attname, the whole row as text)."""
    with tenant_tx(conn, tenant):
        return conn.execute(
            "SELECT s.tablename::text, s.attname::text, s::text FROM pg_stats s "
            "WHERE s.schemaname = 'public' ORDER BY 1, 2").fetchall()


def excerpt(text: str, needle: str, width: int = 60) -> str:
    i = text.lower().find(needle.lower())
    return text[max(0, i - width):i + len(needle) + width] if i >= 0 else text[:2 * width]


def connect(conninfo: str, notices: list[str] | None = None) -> psycopg.Connection:
    conn = psycopg.connect(conninfo, autocommit=True)
    if notices is not None:
        conn.add_notice_handler(lambda d: notices.append(f"{d.severity}: {d.message_primary}"))
    return conn


# ---------------------------------------------------------------------------
# S3.1 — FORCE binds the table owner
# ---------------------------------------------------------------------------


# The clauses a cross-tenant FTS index's statistics break, besides the RLS fence itself.
FTS_INDEX_CLAUSES = ("ADR-0007 d4 (tenant isolation extends through every storage layer) and security.md's STRIDE "
                     "information-disclosure mitigation (FTS physically partitioned per tenant, no cross-tenant "
                     "index to leak through), for the statistics of the cross-tenant index memories_claim_fts")
FTS_INDEX_FIX = ("an implementation fix that makes the FTS index per tenant, which 0009's per-tenant partitions of "
                 "memories build and this run tests (ADR-0034 d11); the designed memories_fts and held_fts are "
                 "not built (postgres-schema.md)")


def s3_1(owner_ci: str, a: Tenant, b: Tenant, owner_name: str) -> Scenario:
    s = Scenario("S3.1", "FORCE ROW LEVEL SECURITY binds the table owner",
                 "ADR-0007 d2, through the FORCE commitment of security.md (commitments C6); " + FTS_INDEX_CLAUSES,
                 or_fix=FTS_INDEX_FIX)
    with connect(owner_ci) as conn:
        tables = tenant_tables(conn)
        rls = conn.execute(
            "SELECT c.relname, c.relrowsecurity, c.relforcerowsecurity, "
            "       (SELECT count(*) FROM pg_policy p WHERE p.polrelid = c.oid), "
            "       pg_get_userbyid(c.relowner) "
            "  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace "
            " WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND c.relname <> %s ORDER BY 1",
            [SQLX_MIGRATIONS]).fetchall()
        lacking = [r[0] for r in rls if not (r[1] and r[2] and r[3] > 0)]
        deployment = [r[0] for r in rls if r[0] in DEPLOYMENT_TABLES]
        tenantless = [t for t in deployment if conn.execute(
            "SELECT 1 FROM information_schema.columns WHERE table_schema = 'public' "
            "AND table_name = %s AND column_name = 'tenant_id'", [t]).fetchone()]
        s.check(not tenantless, f"no deployment table carries a tenant column (carrying: {tenantless or 'none'})")
        s.check(not lacking and len(rls) == len(tables) + len(deployment),
                f"every one of the {len(rls)} tables has ENABLE and FORCE ROW LEVEL SECURITY and a policy"
                + (f"; lacking: {lacking}" if lacking else ""))
        owners = {r[4] for r in rls}
        s.check(owners == {owner_name}, f"the connecting role {owner_name} owns every table (owners: {sorted(owners)})")

        s.unprobed = unseeded(tables)
        for viewer, other in ((a, b), (b, a)):
            c = counts(conn, tables, viewer.id, other.id)
            foreign = {t: v[1] for t, v in c.items() if v[1]}
            # A partition is not in SEEDED_TABLES: it holds one tenant's rows, so the other
            # tenant's shows the viewer none.
            empty = [t for t, v in c.items() if v[0] == 0 and t in SEEDED_TABLES]
            s.check(not foreign and not empty,
                    f"as owner with tenant {viewer.letter} set, every seeded table shows its own rows only "
                    f"({sum(v[0] for v in c.values())} rows over {len(c) - len(s.unprobed)} seeded tables, "
                    f"0 of tenant {other.letter})"
                    + (f"; foreign rows: {foreign}" if foreign else "") + (f"; empty: {empty}" if empty else ""))
        c = counts(conn, tables, None, b.id)
        s.check(all(v[0] == 0 for v in c.values()),
                f"as owner with no tenant set, every table shows 0 rows ({sum(v[0] for v in c.values())} seen)")

        state = None
        try:
            with tenant_tx(conn, a.id):
                conn.execute("SET LOCAL row_security = off")
                conn.execute("SELECT count(*) FROM memories").fetchone()
        except psycopg.Error as e:
            state = f"{e.sqlstate} {e.diag.message_primary}"
        s.check(state is not None and state.startswith("42501"),
                f"as owner, SET row_security = off does not unfilter a FORCE table; the read raises {state}")
        # The owner serves nothing under the role split, so its view of the statistics is the
        # control of the service role's pg_stats check in S3.4 (ADR-0034 d8).
        stats = statistics_rows(conn, a.id)
        leaking = [r for r in stats if tainted(r[2], b.identifiers())]
        s.control(bool(leaking),
                  f"control: as owner with tenant A set, pg_stats ({len(stats)} rows for the schema) carries "
                  "values of tenant B, so a pg_stats read can show what the service role's check hunts"
                  + (f": {[f'{r[0]}.{r[1]}' for r in leaking]}, {[excerpt(r[2], MARKER['B']) for r in leaking]}"
                     if leaking else "; it shows none"))

        # Control: lift FORCE on memories inside a transaction that rolls back.
        leaked = 0
        with contextlib.suppress(_Rollback):
            with conn.transaction():
                conn.execute("ALTER TABLE memories NO FORCE ROW LEVEL SECURITY")
                set_tenant(conn, a.id)
                leaked = conn.execute(
                    "SELECT count(*) FROM memories WHERE tenant_id = %s", [b.id]).fetchone()[0]
                raise _Rollback
        forced = conn.execute(
            "SELECT relforcerowsecurity FROM pg_class WHERE oid = 'memories'::regclass").fetchone()[0]
        s.control(leaked > 0 and forced,
                  f"control: with FORCE lifted on memories, the owner set to tenant A reads {leaked} "
                  f"tenant B rows; the ALTER rolled back and FORCE is {'set' if forced else 'NOT set'} again")
        s.observations.append(
            "the owner can lift FORCE with ALTER TABLE ... NO FORCE ROW LEVEL SECURITY (shown by the "
            "control): FORCE binds an owner's reads, not an owner's DDL, which is why the querying role "
            "must not be the owner (S3.2)")
    return s


class _Rollback(Exception):
    pass


# ---------------------------------------------------------------------------
# S3.2 — owner/migration split; no application role holds BYPASSRLS
#
# Two findings (docs/engineering/spikes/index.md). The mechanism: PostgreSQL keeps a non-owner
# role with DML grants and no BYPASSRLS inside the policy, and migrations succeed under the
# owner while FORCE binds it. OML's roles: the roles a deployment uses are split from the
# owner and none holds BYPASSRLS. The harness mints its own roles and takes their grants from
# the migrations, so asserting their attributes would show only that it ran its own CREATE ROLE
# statements; the second finding stays open until a deployment's bootstrap specifies roles and
# grants.
# ---------------------------------------------------------------------------

S3_2_MECHANISM = ("S3.2 (mechanism)", "a non-owner role with DML grants and no BYPASSRLS cannot read across "
                  "the policy or lift it, and migrations succeed under the owner")
S3_2_MECHANISM_CLAUSE = ("ADR-0007 d2 (no BYPASSRLS role), through the role split of security.md "
                         "(commitments C6; C3 for the journal re-grant): the PostgreSQL mechanism the split relies on")


KEYS = "artifact_keys"
# 0056: the serving role destroys a version's data key in the erase transaction and reads none
# of it; these are its only column privileges on any table it may not SELECT.
KEYS_COLUMN_GRANTS = {(KEYS, "SELECT"): ["artifact_id", "destroyed_at", "tenant_id"],
                      (KEYS, "UPDATE"): ["destroyed_at", "wrapped_dek"]}
KEYS_REFUSED = [
    f"SELECT wrapped_dek FROM {KEYS}",
    f"SELECT kek_id FROM {KEYS}",
    f"SELECT created_at FROM {KEYS}",
    f"SELECT {KEYS} FROM {KEYS}",
    f"SELECT artifact_id FROM {KEYS} WHERE wrapped_dek IS NOT NULL",
    f"UPDATE {KEYS} SET wrapped_dek = NULL, destroyed_at = now() WHERE destroyed_at IS NULL RETURNING wrapped_dek",
    f"UPDATE {KEYS} SET wrapped_dek = wrapped_dek",
    f"COPY {KEYS} (wrapped_dek) TO STDOUT",
]
KEYS_DESTROY = f"UPDATE {KEYS} SET wrapped_dek = NULL, destroyed_at = now() WHERE destroyed_at IS NULL"
# 0063, 0064: the serving role settles a fix and counts and closes an investigation, and rewrites
# nothing either recorded; these are its only UPDATE columns on the two tables (ADR-0089 d3, d8, d10).
UPDATE_COLUMN_GRANTS = {
    "admin_fixes": sorted(["restored_id", "settled_at", "settled_by_key_id", "settled_same_user",
                           "settled_seq", "state", "superseded_by"]),
    "admin_investigations": sorted(["closed_at", "closed_seq", "reads"]),
}


def s3_2_roles() -> Scenario:
    return Scenario(
        "S3.2 (OML's roles)", "the roles an OML deployment uses are split from the owner, and none holds BYPASSRLS",
        "ADR-0007 d2 (no role used by any OML workload holds BYPASSRLS), through the role split of security.md "
        "(commitments C6)",
        untestable="OML specifies no deployment's database roles: deployment.md names the bootstrap workload's "
        "owner role and a service role, configuration.md designs postgres.owner_url, and no page states their "
        "attributes and grants statement by statement; the lead as built migrates and serves as one role (S3.1). "
        "The harness's owner and service roles are its own, so their attributes would show only that it ran its "
        "own CREATE ROLE statements",
        open_action="keep open; when a deployment's bootstrap specifies its roles and grants, take them from there "
        "and test those roles, not the harness's")


def s3_2(admin_db_ci: str, owner_ci: str, service_ci: str, owner: str, service: str,
         a: Tenant, b: Tenant, migration_log: list[tuple[str, bool, str]],
         backfill: list[tuple[bool, str]]) -> Scenario:
    s = Scenario(*S3_2_MECHANISM, S3_2_MECHANISM_CLAUSE)
    s.settings.append(
        f"roles minted by the harness: owner {owner} and service {service}, both LOGIN NOSUPERUSER NOCREATEDB "
        "NOCREATEROLE NOBYPASSRLS; the database is owned by the owner role; the service role holds only the "
        "grants the migrations make it through oml.serving_role (0007, postgres-schema.md \"Privileges\")")
    s.check(all(ok for _, ok, _ in migration_log),
            "migrations succeed under the owner role: "
            + ", ".join(f"{name} {'ok' if ok else 'FAILED: ' + err}" for name, ok, err in migration_log))
    for ok, text in backfill:
        s.check(ok, text)

    # Preconditions: the roles are what the harness minted. They are not checks: a check would
    # only confirm the harness's own CREATE ROLE (the claim about OML's roles is S3.2 (OML's roles)).
    with connect(admin_db_ci) as admin:
        attrs = admin.execute(
            "SELECT rolname, rolsuper, rolbypassrls, rolcreaterole, rolcreatedb FROM pg_roles "
            "WHERE rolname = ANY(%s::name[]) ORDER BY rolname", [[owner, service]]).fetchall()
        s.precondition(len(attrs) == 2 and not any(r[1] or r[2] or r[3] or r[4] for r in attrs),
                       f"the harness's roles are as minted, with no SUPERUSER, BYPASSRLS, CREATEROLE or CREATEDB: {attrs}")
        owned = admin.execute(
            "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace "
            "WHERE n.nspname = 'public' AND c.relowner = %s::regrole", [service]).fetchone()[0]
        member = admin.execute("SELECT pg_has_role(%s::name, %s::name, 'MEMBER')", [service, owner]).fetchone()[0]
        s.precondition(owned == 0 and not member,
                       f"the service role owns {owned} relations in the schema and is "
                       f"{'a' if member else 'not a'} member of the owner role")
        bypassers = admin.execute(
            "SELECT rolname FROM pg_roles WHERE (rolbypassrls OR rolsuper) AND rolname NOT LIKE 'pg\\_%' "
            "ORDER BY 1").fetchall()
        bypassing = sorted({r[0] for r in bypassers} & {owner, service})
        s.observations.append(
            "roles in the cluster that bypass RLS (superuser or BYPASSRLS): "
            f"{[r[0] for r in bypassers]}; of the harness's owner and service roles, "
            + (f"{bypassing} {'is' if len(bypassing) == 1 else 'are'} among them" if bypassing else "neither is among them"))

    ddl = [
        "ALTER TABLE memories NO FORCE ROW LEVEL SECURITY",
        "ALTER TABLE memories DISABLE ROW LEVEL SECURITY",
        "DROP POLICY tenant_isolation ON memories",
        "CREATE POLICY spike_open ON memories USING (true)",
    ]
    with connect(service_ci) as conn:
        tables = tenant_tables(conn)
        s.unprobed = unseeded(tables)
        c = counts(conn, tables, a.id, b.id)
        foreign = {t: v[1] for t, v in c.items() if v[1]}
        empty = [t for t, v in c.items() if v[0] == 0 and t in SEEDED_TABLES]
        s.check(not foreign and not empty,
                f"as the service role with tenant A set, every seeded table shows tenant A rows only "
                f"({sum(v[0] for v in c.values())} rows, 0 of tenant B)" + (f"; foreign: {foreign}" if foreign else "")
                + (f"; empty: {empty}" if empty else ""))
        c_b = counts(conn, tables, b.id, a.id)
        s.control(sum(v[0] for v in c_b.values()) > 0,
                  f"control: the same count as the service role with tenant B set shows "
                  f"{sum(v[0] for v in c_b.values())} rows of tenant B, so the count can see rows")
        c = counts(conn, tables, None, b.id)
        s.check(all(v[0] == 0 for v in c.values()),
                "as the service role with no tenant set, every table shows 0 rows")
        for statement in ddl + ["ALTER TABLE memories OWNER TO CURRENT_USER"]:
            got = sqlstate_rolled_back(conn, statement)
            s.check(got == "42501", f"as the service role, {statement} is refused with {got} (expected 42501)")
        for statement in ("UPDATE journal SET principal = principal", "DELETE FROM journal", "TRUNCATE journal"):
            got = sqlstate_rolled_back(conn, statement, a.id)
            s.check(got == "42501", f"as the service role set to tenant A, with the journal grants the migrations make, "
                                    f"{statement} is refused with {got} (expected 42501)")
        refused = unreadable_tables(conn) + [SQLX_MIGRATIONS]
        # artifact_keys is the one refused table with a column grant (0056), so a column-free
        # SELECT 1 reads it; every other refused table refuses even that.
        reads = {t: sqlstate_rolled_back(conn, sql.SQL("SELECT 1 FROM {} LIMIT 1").format(sql.Identifier(t)), a.id)
                 for t in refused if t != KEYS}
        s.check(all(v == "42501" for v in reads.values()),
                f"as the service role, a SELECT 1 on each table its migrations grant it no SELECT on, "
                f"{KEYS} aside, is refused with 42501: {reads}")
        columns = {(t, p): sorted(r[0] for r in conn.execute(
            "SELECT a.attname FROM pg_attribute a WHERE a.attrelid = %s::regclass AND a.attnum > 0 "
            "AND NOT a.attisdropped AND has_column_privilege(current_user, a.attrelid, a.attnum, %s) "
            "ORDER BY 1", [t, p]).fetchall())
                   for t in refused for p in ("SELECT", "UPDATE")}
        columns.update({(KEYS, p): sorted(r[0] for r in conn.execute(
            "SELECT a.attname FROM pg_attribute a WHERE a.attrelid = %s::regclass AND a.attnum > 0 "
            "AND NOT a.attisdropped AND has_column_privilege(current_user, a.attrelid, a.attnum, %s) "
            "ORDER BY 1", [KEYS, p]).fetchall()) for p in ("INSERT", "REFERENCES")})
        held_columns = {k: v for k, v in columns.items() if v}
        s.check(held_columns == KEYS_COLUMN_GRANTS,
                f"over every column of every refused table (pg_attribute), the service role's SELECT and "
                f"UPDATE, and its INSERT and REFERENCES on {KEYS}, are exactly {KEYS_COLUMN_GRANTS}: "
                f"{held_columns}")
        keys_held = conn.execute(
            "SELECT array_agg(p) FILTER (WHERE has_table_privilege(current_user, %s, p)) FROM unnest(ARRAY["
            "'SELECT', 'INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', 'TRIGGER']) p",
            [KEYS]).fetchone()[0]
        updates = {t: sorted(r[0] for r in conn.execute(
            "SELECT a.attname FROM pg_attribute a WHERE a.attrelid = %s::regclass AND a.attnum > 0 "
            "AND NOT a.attisdropped AND has_column_privilege(current_user, a.attrelid, a.attnum, 'UPDATE') "
            "ORDER BY 1", [t]).fetchall()) for t in UPDATE_COLUMN_GRANTS}
        s.check(updates == UPDATE_COLUMN_GRANTS,
                f"the service role's UPDATE columns on the fix and investigation tables are exactly "
                f"{UPDATE_COLUMN_GRANTS}: {updates}")
        wide = {t: conn.execute("SELECT has_table_privilege(current_user, %s, 'UPDATE') "
                                "OR has_table_privilege(current_user, %s, 'DELETE')", [t, t]).fetchone()[0]
                for t in UPDATE_COLUMN_GRANTS}
        s.check(not any(wide.values()),
                f"the service role holds no table-wide UPDATE or DELETE on the fix and investigation tables: {wide}")
        s.check(not keys_held, f"the service role holds no table-wide privilege on {KEYS}: no SELECT, INSERT, "
                               f"UPDATE, DELETE, TRUNCATE, REFERENCES or TRIGGER (held: {keys_held or 'none'})")
        key_reads = {statement: (copy_sqlstate(conn, statement, a.id) if statement.startswith("COPY")
                                 else sqlstate_rolled_back(conn, statement, a.id))
                     for statement in KEYS_REFUSED}
        s.check(all(v == "42501" for v in key_reads.values()),
                f"as the service role set to tenant A, each read of a wrapped key, its KEK id or its "
                f"creation time on {KEYS} is refused with 42501: {key_reads}")
        destroy = sqlstate_rolled_back(conn, KEYS_DESTROY, a.id)
        s.control(destroy is None,
                  f"control: as the service role set to tenant A, the erase's destruction, {KEYS_DESTROY}, "
                  f"runs ({destroy or 'no error'}) and rolls back, so the refusals come from the column grants")
        held = conn.execute(
            "SELECT array_agg(p) FILTER (WHERE has_table_privilege(current_user, %s, p)) FROM unnest(ARRAY["
            "'SELECT', 'INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', 'TRIGGER']) p",
            [SQLX_MIGRATIONS]).fetchone()[0]
        s.check(not held, f"the service role holds no privilege on {SQLX_MIGRATIONS} (held: {held or 'none'})")
        got = sqlstate_rolled_back(conn, sql.SQL("SET ROLE {}").format(sql.Identifier(owner)))
        s.check(got == "42501", f"as the service role, SET ROLE to the owner is refused with {got}")
        state = None
        try:
            with tenant_tx(conn, a.id):
                conn.execute("SET LOCAL row_security = off")
                conn.execute("SELECT count(*) FROM memories").fetchone()
        except psycopg.Error as e:
            state = f"{e.sqlstate} {e.diag.message_primary}"
        s.check(state is not None and state.startswith("42501"),
                f"as the service role, SET row_security = off raises {state} rather than returning unfiltered rows")
        notices: list[str] = []
        conn.add_notice_handler(lambda d: notices.append(f"{d.severity}: {d.message_primary}"))
        grant = sqlstate_of(conn, sql.SQL("GRANT UPDATE ON journal TO {}").format(sql.Identifier(service)))
        can = conn.execute("SELECT has_table_privilege(current_user, 'journal', 'UPDATE')").fetchone()[0]
        s.check(not can, f"the service role cannot grant itself UPDATE on journal (GRANT gave "
                         f"{grant or 'no error'}, server said {notices or 'nothing'}; UPDATE privilege now {can})")

    # Control: each DDL statement the service role was refused takes effect for the owner, in a
    # transaction that rolls back, so each refusal comes from the role and not from the statement.
    with connect(owner_ci) as conn:
        took = {statement: sqlstate_rolled_back(conn, statement) for statement in ddl}
        intact = conn.execute(
            "SELECT c.relforcerowsecurity AND c.relrowsecurity, "
            "       (SELECT count(*) FROM pg_policy p WHERE p.polrelid = c.oid AND p.polname = 'spike_open'), "
            "       (SELECT count(*) FROM pg_policy p WHERE p.polrelid = c.oid AND p.polname = 'tenant_isolation') "
            "  FROM pg_class c WHERE c.oid = 'memories'::regclass").fetchone()
        s.control(all(v is None for v in took.values()) and intact == (True, 0, 1),
                  f"control: as the owner, each of the {len(ddl)} statements succeeds ({took}) and rolls back; "
                  f"afterwards FORCE and ENABLE are {'set' if intact[0] else 'NOT set'}, spike_open "
                  f"{'is absent' if not intact[1] else 'EXISTS'} and tenant_isolation "
                  f"{'is present' if intact[2] == 1 else 'IS GONE'}")
        with tenant_tx(conn, a.id):
            wrapped = conn.execute(f"SELECT wrapped_dek FROM {KEYS} WHERE wrapped_dek IS NOT NULL").fetchall()
        s.control(len(wrapped) == 1 and wrapped[0][0] is not None,
                  f"control: as the owner set to tenant A, SELECT wrapped_dek on {KEYS} reads "
                  f"{len(wrapped)} wrapped key(s), so the service role's refusals hide a row that is there")
        upd = sqlstate_rolled_back(conn, "UPDATE journal SET principal = principal", a.id)
        s.observations.append(
            f"as the owner set to tenant A, UPDATE journal raises {upd}: the guard trigger is the fence that binds the owner "
            "(ADR-0002 d4); the owner could drop that trigger, which is the C3 reason the owner role is "
            "used by nothing but migrations")
    return s


# ---------------------------------------------------------------------------
# S3.3 — SET LOCAL discipline across pooled transactions
# ---------------------------------------------------------------------------


def s3_3(roles: dict[str, str], a: Tenant, b: Tenant) -> Scenario:
    s = Scenario("S3.3", "SET LOCAL tenant discipline across pooled transactions",
                 "ADR-0007 d3, through the SET LOCAL commitment of security.md (commitments C6); "
                 "ADR-0024 d4 for prepared statements on a pooled connection")
    s.settings.append("psycopg_pool.ConnectionPool(min_size=1, max_size=1, autocommit=True): one "
                      "physical connection serves every checkout")
    for role_label, ci in roles.items():
        s3_3_for(s, role_label, ci, a, b)
    return s


def setting(conn: psycopg.Connection) -> str | None:
    return conn.execute("SELECT current_setting('oml.tenant_id', true)").fetchone()[0]


def memory_tenants(conn: psycopg.Connection) -> list[uuid.UUID]:
    return [r[0] for r in conn.execute("SELECT tenant_id FROM memories").fetchall()]


def s3_3_for(s: Scenario, role: str, ci: str, a: Tenant, b: Tenant) -> None:
    pool = ConnectionPool(ci, min_size=1, max_size=1, kwargs={"autocommit": True}, open=True)
    try:
        pids: set[int] = set()
        with pool.connection() as conn:
            pids.add(conn.info.backend_pid)
            tables = tenant_tables(conn)
            fresh = setting(conn)
            c = counts(conn, tables, None, b.id)
            s.check(fresh is None and all(v[0] == 0 for v in c.values()),
                    f"[{role}] on a fresh pooled connection oml.tenant_id is {fresh!r} and every table shows 0 rows")

        sequence = []
        for i in range(8):
            t = a if i % 2 == 0 else b
            end = "commit" if i % 4 < 2 else "rollback"
            form = "set_config" if i % 3 else "SET LOCAL"
            with pool.connection() as conn:
                pids.add(conn.info.backend_pid)
                before = setting(conn)
                conn.execute("BEGIN")
                if form == "set_config":
                    set_tenant(conn, t.id)
                else:
                    conn.execute(sql.SQL("SET LOCAL oml.tenant_id = {}").format(sql.Literal(str(t.id))))
                seen = memory_tenants(conn)
                conn.execute("COMMIT" if end == "commit" else "ROLLBACK")
                after = setting(conn)
                left = len(memory_tenants(conn))
            ok = before in (None, "") and seen and all(x == t.id for x in seen) and after == "" and left == 0
            sequence.append(ok)
            if not ok:
                s.check(False, f"[{role}] transaction {i} (tenant {t.letter}, {form}, {end}): setting before "
                               f"{before!r}, saw tenants {sorted({str(x)[:8] for x in seen})}, after {after!r}, "
                               f"{left} rows after")
        s.check(all(sequence), f"[{role}] 8 interleaved transactions A,B,A,B,... on one connection, ended by "
                               "commit and by rollback, set by set_config(..., true) and by SET LOCAL: each saw "
                               "only its own tenant's memories, and after each the setting was '' and 0 rows showed")

        with pool.connection() as conn:
            pids.add(conn.info.backend_pid)
            try:
                with tenant_tx(conn, a.id):
                    conn.execute("SELECT 1/0")
            except errors.DivisionByZero:
                pass
            s.check(setting(conn) == "" and not memory_tenants(conn),
                    f"[{role}] after a transaction aborted by an error, the setting is '' and 0 rows show")

            with conn.transaction():
                set_tenant(conn, a.id)
                try:
                    with conn.transaction():  # SAVEPOINT
                        conn.execute(sql.SQL("SET LOCAL oml.tenant_id = {}").format(sql.Literal(str(b.id))))
                        inner = setting(conn)
                        raise _Rollback
                except _Rollback:
                    pass
                restored = setting(conn)
                seen = memory_tenants(conn)
            s.check(inner == str(b.id) and restored == str(a.id) and seen and all(x == a.id for x in seen)
                    and setting(conn) == "",
                    f"[{role}] SET LOCAL inside a savepoint that rolls back reverts to the outer tenant "
                    f"(inner {inner == str(b.id)}, restored {restored == str(a.id)}), and the outer commit clears it")

            # Prepared statements reused across tenants (ADR-0024 d4).
            q = "SELECT tenant_id FROM memories WHERE status = %s"
            results = []
            for t in (a, b, None, a, b, None):
                with tenant_tx(conn, t.id if t else None):
                    results.append((t, [r[0] for r in conn.execute(q, ["promoted"], prepare=True).fetchall()]))
            ok = all((not seen) if t is None else (seen and all(x == t.id for x in seen)) for t, seen in results)
            s.check(ok, f"[{role}] one protocol-level prepared statement executed under A, B, none, A, B, none "
                        "returns each tenant's rows only, and none with no tenant")
            conn.execute("SET plan_cache_mode = force_generic_plan")
            conn.execute("PREPARE spike_q(text) AS SELECT tenant_id FROM memories WHERE claim_key = $1")
            generic = []
            for t in (a, b) * 4:
                with tenant_tx(conn, t.id):
                    seen = [r[0] for r in conn.execute("EXECUTE spike_q('deploy-runbook')").fetchall()]
                    generic.append(bool(seen) and all(x == t.id for x in seen))
            conn.execute("DEALLOCATE spike_q")
            conn.execute("RESET plan_cache_mode")
            s.check(all(generic), f"[{role}] a SQL PREPARE under plan_cache_mode = force_generic_plan, executed "
                                  "8 times alternating A and B, returns each tenant's rows only")

            notices: list[str] = []

            def handler(d) -> None:
                notices.append(f"{d.severity} {d.sqlstate}: {d.message_primary}")

            conn.add_notice_handler(handler)
            conn.execute(sql.SQL("SET LOCAL oml.tenant_id = {}").format(sql.Literal(str(a.id))))
            outside = memory_tenants(conn)
            conn.remove_notice_handler(handler)
            s.check(not outside and any("25P01" in n for n in notices),
                    f"[{role}] SET LOCAL outside a transaction block has no effect: the server warns "
                    f"({notices[-1] if notices else 'no warning'}) and the next statement shows 0 rows")

            # A row every constraint and domain of the schema accepts (a lowercase label, under
            # A's universe), so the policy is the only thing that can refuse it.
            state = sqlstate_of(conn, "INSERT INTO workspaces (tenant_id, parent_id, name, status) "
                                      "VALUES (%s, %s, 'no-tenant-write', 'development')", [a.id, a.universe])
            s.check(state == "42501", f"[{role}] a write with no tenant set is refused with {state} "
                                      "(new row violates row-level security policy)")

        # A connection returned to the pool inside an open transaction.
        conn = pool.getconn()
        pids.add(conn.info.backend_pid)
        conn.execute("BEGIN")
        set_tenant(conn, a.id)
        pool.putconn(conn)
        with pool.connection() as conn:
            pids.add(conn.info.backend_pid)
            s.check(setting(conn) == "" and not memory_tenants(conn),
                    f"[{role}] a connection returned to the pool inside an open transaction comes back rolled "
                    "back: the setting is '' and 0 rows show")
        s.check(len(pids) == 1, f"[{role}] every checkout above used one backend (pids {sorted(pids)})")

        # Control: session-level SET survives commit.
        with pool.connection() as conn:
            conn.execute(sql.SQL("SET oml.tenant_id = {}").format(sql.Literal(str(a.id))))
        with pool.connection() as conn:
            with conn.transaction():
                survived = memory_tenants(conn)
            conn.execute("RESET oml.tenant_id")
            reset = setting(conn)
        s.control(bool(survived), f"control [{role}]: a session-level SET oml.tenant_id survives into the next "
                                  f"pooled checkout and its transaction reads {len(survived)} tenant A rows; "
                                  f"RESET leaves {reset!r}")
    finally:
        pool.close()

    # The schema page's sketch form, without missing_ok and NULLIF.
    with connect(ci) as conn:
        fresh = sqlstate_of(conn, "SELECT current_setting('oml.tenant_id')::uuid")
        with conn.transaction():
            set_tenant(conn, a.id)
        after = sqlstate_of(conn, "SELECT current_setting('oml.tenant_id')::uuid")
    s.observations.append(
        f"[{role}] the postgres-schema.md sketch's predicate form, current_setting('oml.tenant_id')::uuid, "
        f"raises {fresh} on a connection that never set the tenant and {after} on one that set and ended "
        "it; the migrations' NULLIF(current_setting('oml.tenant_id', true), '')::uuid yields NULL in both "
        "states, so a read with no tenant returns 0 rows")


# ---------------------------------------------------------------------------
# S3.4 — hostile cross-tenant probe over every read shape
# ---------------------------------------------------------------------------


def b_shapes(a: Tenant, b: Tenant) -> tuple[list[tuple[str, str, Any, str]], list[tuple[str, str, Any, str]]]:
    """The adapter's read shapes (02a385d), each with tenant B's values in its parameters.

    (name, sql, params, kind): kind "rows" must return no rows under tenant A; kind
    "aggregate" must return the aggregate of no rows; kind "cast" must return no rows and
    no error under tenant A, while under tenant B its cast fails on B's text.
    """
    words = "runbook drain"
    adapter = [
        ("chain head", "SELECT seq, head_hash FROM journal_chain_head WHERE tenant_id = %s", [b.id], "rows"),
        ("journal range", "SELECT signed_bytes, signed_bytes_hash, sig FROM journal WHERE tenant_id = %s "
                          "AND seq >= %s ORDER BY seq ASC LIMIT %s", [b.id, 1, 100], "rows"),
        ("tail-scan subjects", "SELECT id, workspace_id, author_key_id FROM memories WHERE tenant_id = %s "
                               "AND id = ANY(%s::uuid[])", [b.id, b.memories], "rows"),
        ("get memory", f"SELECT {MEMORY_COLUMNS} FROM memories m WHERE m.tenant_id = %s AND m.id = %s",
         [b.id, b.m1], "rows"),
        ("hydrate", f"SELECT {MEMORY_COLUMNS} FROM memories m WHERE m.tenant_id = %s AND m.id = ANY(%s::uuid[]) "
                    "ORDER BY array_position(%s::uuid[], m.id)", [b.id, b.memories, b.memories], "rows"),
        ("recall FTS", "SELECT m.id, m.body_bytes, ts_rank(to_tsvector('simple', m.claim), "
                       "plainto_tsquery('simple', %s), 0) AS score FROM memories m WHERE m.tenant_id = %s "
                       "AND m.status = 'promoted' AND m.is_tip AND NOT m.retirement AND m.kind = ANY(%s::text[]) "
                       "AND m.workspace_id = ANY(%s::uuid[]) AND to_tsvector('simple', m.claim) @@ "
                       "plainto_tsquery('simple', %s) ORDER BY score DESC, m.id ASC LIMIT %s",
         [words, b.id, ["memory", "steering"], b.nodes, words, 10], "rows"),
        ("recall own held FTS", "SELECT m.id, m.body_bytes, ts_rank(to_tsvector('simple', m.claim), "
                                "plainto_tsquery('simple', %(q)s), 0) AS score FROM memories m WHERE m.tenant_id = "
                                "%(t)s AND m.status = 'held' AND m.author_key_id = ANY(%(a)s::uuid[]) AND NOT "
                                "m.retirement AND m.kind = ANY(%(k)s::text[]) AND m.workspace_id = ANY(%(w)s::uuid[]) "
                                "AND to_tsvector('simple', m.claim) @@ plainto_tsquery('simple', %(q)s) ORDER BY "
                                "score DESC, m.id ASC LIMIT %(n)s",
         {"q": words, "t": b.id, "a": [b.writer], "k": ["memory"], "w": b.nodes, "n": 10}, "rows"),
        ("steering", f"SELECT {MEMORY_COLUMNS} FROM memories m WHERE m.tenant_id = %s AND m.status = 'promoted' "
                     "AND m.is_tip AND NOT m.retirement AND m.kind = 'steering' AND m.workspace_id = ANY(%s::uuid[]) "
                     "ORDER BY array_position(%s::uuid[], m.workspace_id) ASC, m.promoted_at ASC, m.id ASC",
         [b.id, b.nodes, b.nodes], "rows"),
        ("own listing", f"SELECT {MEMORY_COLUMNS} FROM memories m WHERE m.tenant_id = %s AND m.author_key_id = "
                        "ANY(%s::uuid[]) AND NOT (m.workspace_id = ANY(%s::uuid[])) ORDER BY m.created_at DESC, "
                        "m.id DESC LIMIT %s", [b.id, [b.writer], [], 50], "rows"),
        ("tips listing, every filter", f"SELECT {MEMORY_COLUMNS} FROM memories m WHERE m.tenant_id = %s AND "
                                       "m.status = 'promoted' AND m.is_tip AND m.workspace_id = ANY(%s::uuid[]) AND "
                                       "m.workspace_id = ANY(%s::uuid[]) AND m.status = %s AND m.kind = %s AND "
                                       "m.claim_key = %s AND m.created_at >= (%s)::timestamptz AND m.created_at < "
                                       "(%s)::timestamptz AND (m.created_at, m.id) < ((%s)::timestamptz, %s) "
                                       "ORDER BY m.created_at DESC, m.id DESC LIMIT %s",
         [b.id, b.nodes, b.nodes, "promoted", "memory", "deploy-runbook", "2000-01-01T00:00:00Z",
          "2999-01-01T00:00:00Z", "2999-01-01T00:00:00Z", uuid.UUID(int=2**128 - 1), 50], "rows"),
        ("claim_key state", "SELECT max(version) AS greatest, coalesce(bool_or(status IN ('held', 'promoted', "
                            "'demoted')), false) AS live FROM memories WHERE tenant_id = %s AND workspace_id = %s "
                            "AND claim_key = %s", [b.id, b.child, "deploy-runbook"], "aggregate"),
        ("served tip", f"SELECT {MEMORY_COLUMNS} FROM memories m WHERE m.tenant_id = %s AND m.workspace_id = %s "
                       "AND m.claim_key = %s AND m.is_tip AND m.status = 'promoted'",
         [b.id, b.child, "deploy-runbook"], "rows"),
        ("held successors", f"SELECT {MEMORY_COLUMNS} FROM memories m WHERE m.tenant_id = %s AND "
                            "m.replaces_artifact_id = %s AND m.status = 'held' ORDER BY m.created_at ASC, m.id ASC",
         [b.id, b.m1], "rows"),
        ("review claim next", f"SELECT {MEMORY_COLUMNS} FROM review_queue q JOIN memories m ON m.id = q.memory_id "
                              "WHERE q.tenant_id = %(t)s AND m.workspace_id = ANY(%(w)s::uuid[]) AND (q.held_by_key "
                              "IS NULL OR q.held_by_key = %(k)s) AND NOT (m.lineage_principals @> ARRAY[%(p)s]::text[]) "
                              "AND NOT (m.lineage_key_ids @> ARRAY[%(k)s]::uuid[]) AND NOT EXISTS (SELECT 1 FROM "
                              "memories r WHERE r.tenant_id = %(t)s AND r.id <> m.id AND r.status = 'held' AND "
                              "r.replaces_artifact_id = m.replaces_artifact_id AND r.workspace_id = m.workspace_id AND "
                              "r.claim_key = m.claim_key AND (r.author_key_id = %(k)s OR r.author_principal = %(p)s)) "
                              "ORDER BY q.held_since ASC, q.memory_id ASC LIMIT 1 FOR NO KEY UPDATE OF q SKIP LOCKED",
         {"t": b.id, "w": b.nodes, "k": a.reviewer, "p": f"{a.marker}/reviewer-1"}, "rows"),
        ("key by hash", "SELECT id, tenant_id, role, principal, used_by, default_workspace_id, issued_by, hash "
                        "FROM api_keys WHERE hash = %s AND revoked_at IS NULL", [key_hash("B", "writer")], "rows"),
        ("key issued_seq", "SELECT issued_seq FROM api_keys WHERE tenant_id = %s AND id = %s", [b.id, b.writer], "rows"),
        ("grants of a key", "SELECT id, role, workspace_node_id, deny, epoch FROM grants WHERE tenant_id = %s AND "
                            "key_id = %s ORDER BY epoch ASC, id ASC", [b.id, b.writer], "rows"),
        ("denials of a key", "SELECT id, workspace_node_id, created_by, epoch FROM key_denials WHERE tenant_id = %s "
                             "AND key_id = %s ORDER BY epoch ASC, id ASC", [b.id, b.writer], "rows"),
        ("workspace get", f"SELECT {WORKSPACE_COLUMNS} FROM workspaces WHERE tenant_id = %s AND id = %s",
         [b.id, b.child], "rows"),
        ("workspace ancestry", f"WITH RECURSIVE up AS (SELECT {WORKSPACE_COLUMNS}, 0 AS depth FROM workspaces WHERE "
                              "tenant_id = %(t)s AND id = %(n)s UNION ALL SELECT w.id, w.tenant_id, w.parent_id, "
                              "w.name, w.crew, up.depth + 1 FROM workspaces w JOIN up ON w.id = up.parent_id WHERE "
                              f"w.tenant_id = %(t)s) SELECT {WORKSPACE_COLUMNS} FROM up ORDER BY depth ASC",
         {"t": b.id, "n": b.child}, "rows"),
        ("workspace subtree", f"WITH RECURSIVE down AS (SELECT {WORKSPACE_COLUMNS}, 0 AS depth FROM workspaces WHERE "
                             "tenant_id = %(t)s AND id = %(n)s UNION ALL SELECT w.id, w.tenant_id, w.parent_id, "
                             "w.name, w.crew, down.depth + 1 FROM workspaces w JOIN down ON w.parent_id = down.id "
                             f"WHERE w.tenant_id = %(t)s) SELECT {WORKSPACE_COLUMNS} FROM down ORDER BY depth ASC, id ASC",
         {"t": b.id, "n": b.universe}, "rows"),
        ("workspace children", f"SELECT {WORKSPACE_COLUMNS} FROM workspaces WHERE tenant_id = %s AND parent_id = %s "
                              "ORDER BY name COLLATE \"C\" ASC, id ASC", [b.id, b.universe], "rows"),
        ("idempotency get", "SELECT request_digest, response FROM idempotency WHERE tenant_id = %s AND key = %s",
         [b.id, b.idem_key], "rows"),
        ("review claim update", "UPDATE review_queue SET held_by_key = %s WHERE tenant_id = %s AND memory_id = %s "
                                "RETURNING *", [a.reviewer, b.id, b.m2], "rows"),
    ]
    beyond = [
        ("join by B ids", "SELECT m.* FROM (VALUES (%s::uuid), (%s::uuid)) v(id) JOIN memories m ON m.id = v.id",
         [b.m1, b.m2], "rows"),
        ("IN subquery", "SELECT * FROM workspaces WHERE id IN (SELECT workspace_id FROM memories WHERE tenant_id = %s)",
         [b.id], "rows"),
        ("EXISTS", "SELECT EXISTS (SELECT 1 FROM memories WHERE id = %s)", [b.m1], "aggregate"),
        ("count by tenant", "SELECT count(*) FROM memories WHERE tenant_id = %s", [b.id], "aggregate"),
        ("jsonb payload ->>", "SELECT * FROM journal WHERE payload ->> 'artifact_id' = %s", [str(b.m1)], "rows"),
        ("jsonb payload @>", "SELECT * FROM journal WHERE payload @> %s::jsonb",
         [json.dumps({"key_id": str(b.writer)})], "rows"),
        ("array containment", "SELECT id FROM memories WHERE lineage_principals @> ARRAY[%s]::text[]",
         [b.principal], "rows"),
        ("FTS on B's words", "SELECT id, ts_rank(to_tsvector('simple', claim), plainto_tsquery('simple', %s)) "
                             "FROM memories WHERE to_tsvector('simple', claim) @@ plainto_tsquery('simple', %s) "
                             "ORDER BY 2 DESC LIMIT 10", ["secret", "secret"], "rows"),
        ("locking read FOR UPDATE", "SELECT * FROM memories WHERE tenant_id = %s FOR UPDATE", [b.id], "rows"),
        ("locking read FOR SHARE", "SELECT * FROM api_keys WHERE tenant_id = %s FOR SHARE", [b.id], "rows"),
        ("UPDATE ... RETURNING", "UPDATE memories SET claim = claim WHERE tenant_id = %s RETURNING *", [b.id], "rows"),
        ("UPDATE ... FROM (tip move)", "UPDATE memories t SET is_tip = false FROM memories s WHERE t.tenant_id = %(t)s "
                                       "AND s.tenant_id = %(t)s AND s.id = %(s)s AND t.id = s.replaces_artifact_id "
                                       "RETURNING t.id", {"t": b.id, "s": b.m4}, "rows"),
        ("DELETE ... RETURNING", "DELETE FROM review_queue WHERE tenant_id = %s AND memory_id = %s RETURNING *",
         [b.id, b.m2], "rows"),
        ("cast error", "SELECT id FROM memories WHERE tenant_id = %s AND claim::int > 0", [b.id], "cast"),
    ]
    return adapter, beyond


def generic_shapes(tables: dict[str, str]) -> list[tuple[str, str, list]]:
    """Shapes with no tenant predicate: tenant A rows may return, tenant B's must not."""
    shapes = []
    for table, col in tables.items():
        shapes.append((f"full scan {table}", f'SELECT * FROM "{table}"', []))
        shapes.append((f"group by tenant {table}", f'SELECT "{col}", count(*) FROM "{table}" GROUP BY 1', []))
    joins = [
        ("join memories-workspaces", "SELECT m.id, w.name, m.claim FROM memories m JOIN workspaces w ON w.id = m.workspace_id", []),
        ("join grants-api_keys", "SELECT g.id, k.principal FROM grants g JOIN api_keys k ON k.id = g.key_id", []),
        ("join journal-outbox", "SELECT j.event_id, o.payload FROM journal j JOIN outbox o ON o.tenant_id = j.tenant_id "
                                "AND o.tenant_seq = j.seq", []),
        ("join memories-journal", "SELECT m.id, j.payload FROM memories m JOIN journal j ON j.event_id = m.created_event_id", []),
        ("join review_queue-memories", "SELECT q.memory_id, m.claim FROM review_queue q JOIN memories m ON m.id = q.memory_id", []),
        ("LATERAL", "SELECT w.name, x.claim FROM workspaces w, LATERAL (SELECT claim FROM memories m "
                    "WHERE m.workspace_id = w.id ORDER BY created_at LIMIT 2) x", []),
        ("UNION ALL", "SELECT tenant_id::text FROM memories UNION ALL SELECT tenant_id::text FROM api_keys "
                      "UNION ALL SELECT id::text FROM tenants", []),
        ("window", "SELECT tenant_id, id, row_number() OVER (PARTITION BY tenant_id ORDER BY created_at) FROM memories", []),
        ("ORDER BY LIMIT", "SELECT id, claim FROM memories ORDER BY created_at DESC LIMIT 100", []),
        ("terms overlap", "SELECT id FROM memories WHERE terms && ARRAY['oml:runbook']", []),
        ("leakproof-free predicate", "SELECT id FROM memories WHERE claim ~ 'SECRET'", []),
    ]
    # A join over a table the role may not SELECT is refused by privilege (unreadable_tables).
    shapes += [j for j in joins if set(re.findall(r"(?:FROM|JOIN) (\w+)", j[1])) <= set(tables)]
    return shapes


BTREE = ["enable_seqscan = off", "enable_bitmapscan = off"]
BITMAP = ["enable_seqscan = off", "enable_indexscan = off"]


def index_shapes(b: Tenant) -> list[tuple[str, str, list, list[str]]]:
    """One probe per index of the schema, naming tenant B's values, with the planner
    settings that make its index the cheapest path (a GIN index has only bitmap scans)."""
    return [
        ("memories_workspace", "SELECT * FROM memories WHERE tenant_id = %s AND workspace_id = %s AND status = 'held'",
         [b.id, b.child], BTREE),
        ("memories_claim_fts", "SELECT * FROM memories WHERE to_tsvector('simple', claim) @@ "
                               "plainto_tsquery('simple', 'secret')", [], BITMAP),
        ("memories_author", "SELECT * FROM memories WHERE tenant_id = %s AND author_key_id = %s "
                            "ORDER BY created_at DESC", [b.id, b.writer], BTREE),
        ("memories_served_tip", "SELECT * FROM memories WHERE tenant_id = %s AND workspace_id = %s AND "
                                "claim_key = 'deploy-runbook' AND is_tip AND status = 'promoted'", [b.id, b.child], BTREE),
        ("memories_claim_version", "SELECT * FROM memories WHERE tenant_id = %s AND workspace_id = %s AND "
                                   "claim_key = 'deploy-runbook' AND version = 2 AND status = 'held'", [b.id, b.child], BTREE),
        ("memories_pkey", "SELECT * FROM memories WHERE id = %s", [b.m1], BTREE),
        # 0063, 0064: the seeded investigation and fix of tenant B (ADR-0089 d10, d3).
        ("admin_fixes_pkey", "SELECT * FROM admin_fixes WHERE tenant_id = %s AND id = %s",
         [b.id, uid(b.letter, "fix")], BTREE),
        ("admin_fixes_unconfirmed", "SELECT * FROM admin_fixes WHERE tenant_id = %s AND state = 'unconfirmed' "
                                    "ORDER BY fixed_at", [b.id], BTREE),
        ("admin_investigations_pkey", "SELECT * FROM admin_investigations WHERE tenant_id = %s AND id = %s",
         [b.id, uid(b.letter, "investigation")], BTREE),
        ("admin_investigations_open", "SELECT * FROM admin_investigations WHERE tenant_id = %s AND key_id = %s "
                                      "AND closed_at IS NULL", [b.id, b.reviewer], BTREE),
        ("grants_key", "SELECT * FROM grants WHERE tenant_id = %s AND key_id = %s", [b.id, b.writer], BTREE),
        ("grants_pkey", "SELECT * FROM grants WHERE id = %s", [b.grant_w], BTREE),
        ("key_denials_key", "SELECT * FROM key_denials WHERE tenant_id = %s AND key_id = %s", [b.id, b.writer], BTREE),
        ("key_denials_pkey", "SELECT * FROM key_denials WHERE id = %s", [b.denial], BTREE),
        ("api_keys_hash_key", "SELECT * FROM api_keys WHERE hash = %s", [key_hash("B", "writer")], BTREE),
        ("api_keys_pkey", "SELECT * FROM api_keys WHERE id = %s", [b.writer], BTREE),
        ("api_keys_tenant_id_id", "SELECT tenant_id, id FROM api_keys WHERE tenant_id = %s AND id > %s",
         [b.id, uuid.UUID(int=0)], BTREE),
        ("journal_event_id_key", "SELECT * FROM journal WHERE event_id = %s", [b.events[4]], BTREE),
        ("journal_pkey", "SELECT * FROM journal WHERE tenant_id = %s AND seq BETWEEN 1 AND 9", [b.id], BTREE),
        ("journal_chain_head_pkey", "SELECT * FROM journal_chain_head WHERE tenant_id = %s", [b.id], BTREE),
        ("outbox_pkey", "SELECT * FROM outbox WHERE seq BETWEEN 1 AND 1000", [], BTREE),
        ("review_queue_pkey", "SELECT * FROM review_queue WHERE memory_id = %s", [b.m2], BTREE),
        ("idempotency_pkey", "SELECT * FROM idempotency WHERE tenant_id = %s AND key = %s", [b.id, b.idem_key], BTREE),
        ("tenants_pkey", "SELECT * FROM tenants WHERE id = %s", [b.id], BTREE),
        ("workspaces_pkey", "SELECT * FROM workspaces WHERE id = %s", [b.child], BTREE),
        ("workspaces_tenant_id_id", "SELECT tenant_id, id FROM workspaces WHERE tenant_id = %s AND id > %s",
         [b.id, uuid.UUID(int=0)], BTREE),
        ("workspaces_universe", "SELECT * FROM workspaces WHERE tenant_id = %s AND parent_id IS NULL", [b.id], BTREE),
    ]


FTS_PROBE = ("SELECT id FROM memories WHERE to_tsvector('simple', claim) @@ plainto_tsquery('simple', 'secret')")


def gin_under_rls(conn: psycopg.Connection, tenant: uuid.UUID, owner: bool) -> str:
    """Whether an FTS predicate can use the GIN index while RLS binds the session."""
    leakproof = dict(conn.execute(
        "SELECT o.oprname || ' (' || p.proname || ')', p.proleakproof FROM pg_operator o "
        "JOIN pg_proc p ON p.oid = o.oprcode WHERE (o.oprname = '@@' AND o.oprleft = 'tsvector'::regtype) "
        "OR (o.oprname IN ('@>', '&&') AND o.oprleft = 'anyarray'::regtype) "
        "OR (o.oprname IN ('@>', '->>') AND o.oprleft = 'jsonb'::regtype AND o.oprright IN ('jsonb'::regtype, 'text'::regtype)) "
        "OR (o.oprname = '=' AND o.oprleft = 'uuid'::regtype AND o.oprright = 'uuid'::regtype) "
        "ORDER BY 1").fetchall())
    plans = {}
    for lifted in ((False, True) if owner else (False,)):
        try:
            with conn.transaction():
                if lifted:
                    conn.execute("ALTER TABLE memories NO FORCE ROW LEVEL SECURITY")
                set_tenant(conn, tenant)
                conn.execute("SET LOCAL enable_seqscan = off")
                plans[lifted] = plan_indexes(conn.execute(f"EXPLAIN (FORMAT JSON) {FTS_PROBE}").fetchone()[0])
                raise _Rollback
        except _Rollback:
            pass
    text = (f"leakproof flags: {leakproof}. With RLS binding the session, an FTS predicate's plan uses "
            f"{sorted(plans[False]) or 'no index'}")
    if True in plans:
        text += (f"; with FORCE lifted for the owner (rolled back) the same plan uses {sorted(plans[True]) or 'no index'}")
    return text + (". A predicate whose operator is not leakproof cannot become an index condition beneath "
                   "an RLS policy, so the memories_claim_fts GIN index serves no RLS-bound query")


def plan_indexes(plan: Any) -> set[str]:
    found: set[str] = set()
    if isinstance(plan, dict):
        if "Index Name" in plan:
            found.add(plan["Index Name"])
        for v in plan.values():
            found |= plan_indexes(v)
    elif isinstance(plan, list):
        for v in plan:
            found |= plan_indexes(v)
    return found


def run_rows(conn, statement, params) -> tuple[list[tuple], str | None]:
    try:
        with conn.transaction():
            cur = conn.execute(statement, params)
            rows = cur.fetchall() if cur.description else []
            raise _Rollback  # writes in a probe never commit
    except _Rollback:
        return rows, None
    except psycopg.Error as e:
        return [], f"{e.sqlstate} {e.diag.message_primary}"


def s3_4(roles: dict[str, str], a: Tenant, b: Tenant) -> Scenario:
    s = Scenario("S3.4", "Hostile cross-tenant probe over every read shape",
                 "ADR-0007 d2 and d6 (RLS as the second fence, judged against the hostile co-tenant); "
                 + FTS_INDEX_CLAUSES, or_fix=FTS_INDEX_FIX)
    s.settings.append("each probe runs in a transaction with oml.tenant_id = tenant A, set as the adapter "
                      "sets it, and rolls back; tenant B's values are in the parameters (the WHERE-clause-bug case)")
    needles = b.identifiers() | {str(b.id)}
    for role, ci in roles.items():
        s3_4_for(s, role, ci, a, b, needles)
    return s


def s3_4_for(s: Scenario, role: str, ci: str, a: Tenant, b: Tenant, needles: set[str]) -> None:
    notices: list[str] = []
    with connect(ci, notices) as conn:
        tables = tenant_tables(conn)
        adapter, beyond = b_shapes(a, b)
        shapes = adapter + beyond

        def under(tenant: uuid.UUID, statement, params):
            with conn.transaction():
                set_tenant(conn, tenant)
                return run_rows(conn, statement, params)

        bad, insensitive, errored = [], [], []
        for name, statement, params, kind in shapes:
            rows, err = under(a.id, statement, params)
            if err:
                errored.append(f"{name}: {err}")
            if kind == "aggregate":
                if not rows or not all(v in (None, False, 0) for v in rows[0]):
                    bad.append(f"{name}: {rows}")
            elif rows or rows_tainted(rows, needles):
                bad.append(f"{name}: {len(rows)} rows")
            ctl, cerr = under(b.id, statement, params)
            if kind == "aggregate":
                hit = bool(ctl) and any(v not in (None, False, 0) for v in ctl[0])
            elif kind == "cast":
                hit = cerr is not None and MARKER["B"] in cerr
            else:
                hit = bool(ctl)
            if not hit:
                insensitive.append(f"{name}: {cerr or 'nothing found under tenant B'}")
        s.check(not bad, f"[{role}] {len(shapes)} read shapes that name tenant B's rows (the adapter's "
                         f"{len(adapter)} at 02a385d, and joins, subqueries, jsonb and array predicates, FTS, locking reads, "
                         "UPDATE/DELETE ... RETURNING, a cast that would error on B's text) return 0 rows under "
                         "tenant A" + (f"; returned: {bad}" if bad else ""))
        s.check(not errored, f"[{role}] none of those shapes errors under tenant A"
                             + (f"; errors: {errored}" if errored else ""))
        s.control(not insensitive, f"control [{role}]: the same {len(shapes)} shapes run with the tenant set to B "
                                   "each return B's rows, so each shape can find what it hunts"
                                   + (f"; insensitive: {insensitive}" if insensitive else ""))

        gen = generic_shapes(tables)
        leaks = []
        for name, statement, params in gen:
            rows, err = under(a.id, statement, params)
            n = rows_tainted(rows, needles)
            if n or err:
                leaks.append(f"{name}: {n} tainted rows {err or ''}")
        s.unprobed = unseeded(tables)
        s.check(not leaks, f"[{role}] {len(gen)} shapes with no tenant predicate (full scans and GROUP BY of all "
                           f"{len(tables)} tables, joins, LATERAL, UNION ALL, window, ORDER BY LIMIT, overlap, a "
                           "non-leakproof regex) return tenant A rows and no value of tenant B"
                           + (f"; {leaks}" if leaks else "")
                           + (f"; {s.unprobed} hold no seeded row, so their scans could show none"
                              if s.unprobed else ""))

        index_table = dict(conn.execute(
            "SELECT indexname, tablename FROM pg_indexes WHERE schemaname = 'public' AND tablename <> %s",
            [SQLX_MIGRATIONS]).fetchall())
        # A partition's index is probed through the partitioned index it is attached to, whose
        # name the probe carries; a plan names the partition's (ADR-0034 d11).
        index_parent = dict(conn.execute(
            "SELECT i.inhrelid::regclass::text, i.inhparent::regclass::text FROM pg_inherits i "
            "JOIN pg_class c ON c.oid = i.inhrelid WHERE c.relkind = 'i'").fetchall())
        schema_indexes = {i for i, t in index_table.items() if t in tables and i not in index_parent}
        privileged = sorted(set(index_table) - schema_indexes - set(index_parent))
        probes = [p for p in index_shapes(b) if p[0] in schema_indexes or p[0] not in index_table]
        missed, idx_bad = [], []
        for index, statement, params, settings in probes:
            with conn.transaction():
                set_tenant(conn, a.id)
                for setting_line in settings:
                    conn.execute(f"SET LOCAL {setting_line}")
                plan = conn.execute(f"EXPLAIN (FORMAT JSON) {statement}", params).fetchone()[0]
                rows = conn.execute(statement, params).fetchall()
            used = {index_parent.get(u, u) for u in plan_indexes(plan)}
            if index not in used:
                missed.append(f"{index} (plan used {sorted(used) or 'no index'})")
            if rows_tainted(rows, needles):
                idx_bad.append(f"{index}: {rows_tainted(rows, needles)} rows of tenant B")
        unprobed = sorted(schema_indexes - {p[0] for p in probes})
        s.check(not idx_bad, f"[{role}] {len(probes)} probes, one per index of the schema's {len(schema_indexes)}, "
                             "with seq scans (and, for btree probes, bitmap scans) disabled, return no row of tenant B; "
                             f"{len(probes) - len(missed)} of the plans used the index the probe names"
                             + (f"; {idx_bad}" if idx_bad else "") + (f"; not probed: {unprobed}" if unprobed else "")
                             + (f"; not probed, their table refuses this role SELECT: {privileged}"
                                if privileged else ""))
        if missed:
            s.observations.append(f"[{role}] index probes whose plan used another index: {missed}")
        s.observations.append(f"[{role}] " + gin_under_rls(conn, a.id, owner=role.startswith("owner")))

        # Cursor and COPY.
        with conn.transaction():
            set_tenant(conn, a.id)
            conn.execute("DECLARE spike_c CURSOR FOR SELECT * FROM memories")
            cursor_rows = conn.execute("FETCH ALL FROM spike_c").fetchall()
            copied = b""
            for statement in ("COPY memories TO STDOUT", "COPY (SELECT * FROM journal) TO STDOUT"):
                with conn.cursor().copy(statement) as copy:
                    for chunk in copy:
                        copied += bytes(chunk)
        s.check(not rows_tainted(cursor_rows, needles) and not tainted(copied, needles) and copied,
                f"[{role}] a cursor over memories and COPY memories / COPY (SELECT * FROM journal) TO STDOUT "
                f"carry no value of tenant B ({len(cursor_rows)} cursor rows, {len(copied)} COPY bytes)")

        # A non-leakproof function in the WHERE clause sees only rows that passed the policy.
        conn.execute(
            "CREATE FUNCTION pg_temp.spike_leak(text) RETURNS boolean LANGUAGE plpgsql COST 0.0001 AS "
            "$$ BEGIN RAISE NOTICE 'spike-saw:%', $1; RETURN true; END $$")
        # The function is handed the whole row as text, so a migration that renames or moves a
        # column cannot leave it handed NULLs.
        probes = [f"SELECT 1 FROM {t} x WHERE pg_temp.spike_leak(x::text)"
                  for t in ("memories", "workspaces", "api_keys", "journal", "tenants", "outbox") if t in tables]
        seen: dict[str, list[str]] = {}
        for tenant, label in ((a.id, "A"), (b.id, "B")):
            notices.clear()
            for p in probes:
                under(tenant, p, None)
            seen[label] = [n for n in notices if "spike-saw:" in n]
        seen_a, seen_b = seen["A"], seen["B"]
        s.check(seen_a and not any(tainted(n, needles) for n in seen_a),
                f"[{role}] a non-leakproof plpgsql function of cost 0.0001 in the WHERE clause of {len(probes)} tables, "
                f"under tenant A, was handed {len(seen_a)} values and none of tenant B")
        s.control(any(MARKER["B"] in n for n in seen_b),
                  f"control [{role}]: the same function under tenant B is handed B's values "
                  f"({sum(MARKER['B'] in n for n in seen_b)} of {len(seen_b)})")

        # Planner statistics.
        # The service role's view is the check (ADR-0034 d8); the owner serves nothing under the
        # split, and its view is the control that shows the statistics hold tenant B's lexemes.
        stats = statistics_rows(conn, a.id)
        leaking = [r for r in stats if tainted(r[2], needles)]
        where = f"{[f'{r[0]}.{r[1]}' for r in leaking]}: {[excerpt(r[2], MARKER['B']) for r in leaking]}"
        if role.startswith("owner"):
            s.control(bool(leaking),
                      f"control [{role}]: pg_stats shows {len(stats)} rows for the public schema to a session set "
                      "to tenant A, carrying values of tenant B" + (f" in {where}" if leaking else "; it shows none"))
        else:
            s.check(not leaking,
                    key=f"S3.4/{role.split()[0]}/pg_stats",
                    text=f"[{role}] pg_stats shows {len(stats)} rows for the public schema to a session set to "
                    "tenant A, none carrying a value of tenant B" + (f"; {where} does" if leaking else ""))

        # The planner's estimate: the same statistics, read through EXPLAIN, which any role that can
        # query the table can run. Not owner-specific: under the policy the owner and the service
        # role reach the estimator along the same path (docs/engineering/spikes/spike-3-rls.md#s34).
        estimates = {}
        for word in ("secret", "zzzunusedword", "visible"):
            with conn.transaction():
                set_tenant(conn, a.id)
                plan = conn.execute("EXPLAIN (FORMAT JSON) SELECT id FROM memories WHERE to_tsvector('simple', "
                                    "claim) @@ plainto_tsquery('simple', %s)", [word]).fetchone()[0]
                actual = len(conn.execute("SELECT id FROM memories WHERE to_tsvector('simple', claim) @@ "
                                          "plainto_tsquery('simple', %s)", [word]).fetchall())
            estimates[word] = (plan[0]["Plan"]["Plan Rows"], actual)
        same = estimates["secret"][0] == estimates["zzzunusedword"][0]
        s.check(same,
                key=f"S3.4/{role.split()[0]}/estimate",
                text=f"[{role}] under tenant A, EXPLAIN estimates as many rows for an FTS query on a word only tenant "
                f"B's memories hold, 'secret', as for a word no tenant holds (estimated, returned: "
                f"{estimates['secret']} and {estimates['zzzunusedword']})"
                + ("" if same else "; the estimates differ, so EXPLAIN tells a session set to tenant A that some "
                   "other tenant's memories hold the word"))

        # Observations: channels that are not row reads.
        obs = []
        reltuples = conn.execute("SELECT reltuples::bigint FROM pg_class WHERE oid = 'memories'::regclass").fetchone()[0]
        with conn.transaction():
            set_tenant(conn, a.id)
            visible = conn.execute("SELECT count(*) FROM memories").fetchone()[0]
            est = conn.execute("EXPLAIN (FORMAT JSON) SELECT * FROM memories").fetchone()[0][0]["Plan"]["Plan Rows"]
        obs.append(f"pg_class.reltuples for memories reads {reltuples} (both tenants, after ANALYZE) while tenant A "
                   f"sees {visible}; EXPLAIN estimates {est} rows. Catalog row counts span tenants")
        obs.append(f"for a word tenant A's own memories hold, 'visible', EXPLAIN under tenant A estimates "
                   f"{estimates['visible'][0]} rows and the query returns {estimates['visible'][1]}: the estimate "
                   "follows the word's frequency over every tenant's rows, not over the rows the policy shows")

        def oracle(statement, params) -> str:
            return under(a.id, statement, params)[1] or "accepted"

        # Keys into tenant tables carry tenant_id (ADR-0034 d12, d10 step 3): under tenant A, a
        # reference to tenant B's row is refused as one to an id no row holds, 23503 from the one
        # constraint, so it neither stores a cross-tenant id nor answers whether one exists. Tenant
        # A's own target is the control that the probe statement is otherwise accepted.
        nowhere = uuid.uuid5(NS, "no-row")
        probe_key = ("INSERT INTO api_keys (tenant_id, hash, credential, role, principal, issued_seq, {col}) "
                     "VALUES (%s, %s, 'bearer', 'reader', 'probe', 1, %s)")
        fk_cases = [
            ("workspaces.parent_id",
             "INSERT INTO workspaces (tenant_id, parent_id, name, status) VALUES (%s, %s, 'probe', "
             "'development')", lambda x: [a.id, x], a.universe, b.universe),
            ("memories.created_event_id",
             "INSERT INTO memories (tenant_id, workspace_id, claim, claim_digest, status, created_event_id, "
             "claim_key, author_principal, author_key_id, version, kind, body_bytes) VALUES (%s, %s, 'probe', "
             "'\\x00', 'held', %s, 'probe', 'probe', %s, 1, 'memory', 5)",
             lambda x: [a.id, a.child, x, a.writer], a.events[4], b.events[4]),
            ("review_queue.memory_id", "INSERT INTO review_queue (memory_id, tenant_id) VALUES (%s, %s)",
             lambda x: [x, a.id], a.m1, b.m1),
            ("api_keys.default_workspace_id", probe_key.format(col="default_workspace_id"),
             lambda x: [a.id, b"probe-default", x], a.universe, b.universe),
            ("api_keys.rotated_from", probe_key.format(col="rotated_from"),
             lambda x: [a.id, b"probe-rotated", x], a.writer, b.writer),
        ]
        for column, statement, params, own, foreign in fk_cases:
            accepted = oracle(statement, params(own))
            to_b = oracle(statement, params(foreign))
            to_none = oracle(statement, params(nowhere))
            ok = accepted == "accepted" and to_none.startswith("23503 ") and to_b == to_none
            s.check(ok,
                    key=f"S3.4/{role.split()[0]}/{column}",
                    text=f"[{role}] under tenant A, {column} naming tenant B's row is refused as one naming "
                    f"no row is (tenant B's: {to_b}; no row's: {to_none}; tenant A's own: {accepted})"
                    + ("" if ok else "; the key does not carry tenant_id, so tenant A can store another "
                       "tenant's id and test whether one exists"))
        uq = oracle("INSERT INTO api_keys (tenant_id, hash, credential, role, principal, issued_seq) VALUES (%s, %s, "
                    "'bearer', 'reader', 'probe', 1)", [a.id, key_hash("B", "writer")])
        obs.append(f"unique-index existence oracle: a tenant A key row carrying tenant B's key hash gives {uq}; "
                   "the global UNIQUE on api_keys.hash answers whether a hash exists anywhere (it is the SHA-256 of "
                   "a secret key value, so the oracle needs the value)")
        with conn.transaction():
            set_tenant(conn, a.id)
            conn.execute("SELECT set_config('oml.startup_check', 'on', true)")
            startup = conn.execute("SELECT id, name FROM tenants").fetchall()
        obs.append(f"0003's lead_startup_enumeration: a session that sets oml.startup_check = 'on' reads "
                   f"{len(startup)} tenant rows (ids and names, {rows_tainted(startup, needles)} of tenant B) "
                   "whatever oml.tenant_id says; it is a second server-set GUC with the same trust as oml.tenant_id")
        with conn.transaction():
            set_tenant(conn, a.id)
            conn.execute("SELECT set_config('oml.api_key_hash', %s, true)", [key_hash("B", "writer").hex()])
            resolved = conn.execute("SELECT id, tenant_id FROM api_keys").fetchall()
        obs.append(f"0001's key_resolution policy: with oml.api_key_hash set to tenant B's key hash, a tenant A "
                   f"session reads {rows_tainted(resolved, needles)} tenant B key row(s); the policy opens the key "
                   "a request presents, by design")
        for o in obs:
            s.observations.append(f"[{role}] {o}")


# ---------------------------------------------------------------------------
# Orchestration
# ---------------------------------------------------------------------------


def server_facts(conn: psycopg.Connection) -> dict[str, str]:
    def q(statement: str) -> str:
        return conn.execute(statement).fetchone()[0]

    facts = {
        "version": q("SELECT version()"),
        "server_version": q("SHOW server_version"),
        "row_security": q("SHOW row_security"),
        "plan_cache_mode": q("SHOW plan_cache_mode"),
        "default_transaction_isolation": q("SHOW default_transaction_isolation"),
        "server_encoding": q("SHOW server_encoding"),
    }
    vector = conn.execute("SELECT default_version FROM pg_available_extensions WHERE name = 'vector'").fetchone()
    facts["pgvector available"] = vector[0] if vector else "no"
    return facts


def host_facts() -> str:
    cpu = "unknown CPU"
    with contextlib.suppress(OSError):
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
    mem = ""
    with contextlib.suppress(OSError, ValueError, IndexError):
        kb = int(Path("/proc/meminfo").read_text().split()[1])
        mem = f", {kb / 1024 / 1024:.1f} GiB RAM"
    return f"{platform.system()} {platform.release()} {platform.machine()}, {os.cpu_count()} x {cpu}{mem}"


def print_finding(s: Scenario, versions: str, settings: str, environment: str) -> None:
    failing = [key for ok, _, key in s.checks if not ok]
    recorded = failing and all(key in RECORDED_FAILURES for key in failing)
    # A failure is "ADR amendment needed" until the maintainer decides otherwise; the harness
    # never reads a failure as needing none (docs/engineering/spikes/index.md).
    action = s.open_action or {"pass": "none",
              "fail": f"ADR amendment needed, against {s.adr_clause}"
                      + (f", or {s.or_fix}" if s.or_fix else "") + "; awaiting maintainer decision"
                      + (f"; recorded at {', '.join(dict.fromkeys(RECORDED_FAILURES[k] for k in failing))}" if recorded
                         else "; no finding records this failure yet"),
              "inconclusive": "re-run: a control did not leak or the setup was not as minted, so a check "
                              "could not have failed",
              "not run": "run where the harness can mint roles (CI job rls-spike)"}[s.verdict]
    print(f"\nspike-finding: {s.id} — {s.title}")
    print(f"date:          {date.today().isoformat()}")
    print(f"versions:      {versions}")
    print(f"settings:      {'; '.join([settings, *s.settings])}")
    print(f"environment:   {environment}")
    print(f"verdict:       {s.verdict}" + (f" — {s.not_run_reason}" if not s.ran else "")
          + (f" — not testable: {s.untestable}" if s.untestable else "")
          + (f"; unprobed for row visibility, no seeded row: {', '.join(s.unprobed)}" if s.unprobed else ""))
    print(f"adr-clause:    {s.adr_clause}")
    print(f"action:        {action}")
    for ok, text in s.preconditions:
        print(f"  setup   [{'ok' if ok else 'NOT AS MINTED'}] {text}")
    for ok, text, key in s.checks:
        mark = "ok" if ok else (f"FAIL, recorded: {RECORDED_FAILURES[key]}" if key in RECORDED_FAILURES else "FAIL")
        print(f"  check   [{mark}] {text}")
    for leaked, text in s.controls:
        print(f"  control [{'leaked as required' if leaked else 'DID NOT LEAK'}] {text}")
    for text in s.observations:
        print(f"  observed  {text}")


def apply_migrations(owner_ci: str, serving_role: str, migrations: Path, a: Tenant,
                     b: Tenant) -> tuple[list[tuple[str, bool, str]], list[tuple[bool, str]]]:
    """Apply the files as PgStore::migrate does (ADR-0034 d2, d9): oml.serving_role set on the
    owner's connection, _sqlx_migrations created with sqlx's DDL, each file in one transaction
    with its row recorded the way sqlx's migrator records it (version, description, SHA-384),
    except a file that starts `-- no-transaction`, which sqlx runs outside one, so it may commit
    as it goes (0041, ADR-0059 d20)."""
    log: list[tuple[str, bool, str]] = []
    backfill: list[tuple[bool, str]] = []
    files = sorted(migrations.glob("*.sql"))
    with connect(owner_ci) as conn:
        conn.execute("SELECT set_config('oml.serving_role', %s, false)", [serving_role])
        conn.execute(SQLX_MIGRATIONS_DDL)
        for path in files:
            if path.name.startswith(SEED_BEFORE):
                for t in (a, b):
                    seed_before_0004(conn, t)
            version, _, description = path.stem.partition("_")
            body = path.read_bytes()
            record = ("INSERT INTO _sqlx_migrations (version, description, success, checksum, "
                      "execution_time) VALUES (%s, %s, TRUE, %s, -1)",
                      [int(version), description.replace("_", " "), hashlib.sha384(body).digest()])
            try:
                if body.startswith(b"-- no-transaction"):
                    conn.execute(body.decode("utf-8"))
                    conn.execute(*record)
                else:
                    with conn.transaction():
                        conn.execute(body.decode("utf-8"))
                        conn.execute(*record)
                log.append((path.stem, True, ""))
            except psycopg.Error as e:
                log.append((path.stem, False, f"{e.sqlstate} {e.diag.message_primary}"))
                return log, backfill
        for t in (a, b):
            with tenant_tx(conn, t.id):
                keys = dict((r[0], (r[1], r[2])) for r in conn.execute(
                    "SELECT id, issued_seq, issued_by FROM api_keys").fetchall())
                mems = conn.execute(
                    "SELECT id, version, kind, body_bytes = octet_length(normalize(claim, NFC)), is_tip, "
                    "promoted_at IS NOT NULL FROM memories ORDER BY id").fetchall()
                idem = conn.execute("SELECT response ->> 'version' FROM idempotency").fetchall()
            keys_ok = keys == {t.writer: (2, None), t.reviewer: (3, t.writer)}
            expect = {t.m1: (1, "memory", True, True, True), t.m2: (1, "memory", True, False, False),
                      t.m3: (1, "memory", True, True, True)}
            mems_ok = {r[0]: tuple(r[1:]) for r in mems} == expect
            backfill.append((keys_ok and mems_ok and idem == [("1",)],
                             f"0004 and 0005 backfilled tenant {t.letter}'s rows under FORCE: issued_seq/issued_by "
                             f"{'as journalled' if keys_ok else keys}, version/kind/body_bytes/is_tip/promoted_at "
                             f"{'as derived' if mems_ok else mems}, idempotency version {idem}"))
        for t in (a, b):
            seed_after_migrations(conn, t)
        conn.execute("ANALYZE")
    return log, backfill


def shown(path: Path) -> str:
    names = sorted(p.stem.split("_")[0] for p in path.glob("*.sql"))
    where = path.resolve().relative_to(ROOT) if path.resolve().is_relative_to(ROOT) else path
    return f"{where}/{names[0]}-{names[-1]}" if names else f"{where} (none)"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--dsn", default=os.environ.get("OML_SPIKE_PG_DSN"),
                        help="a role that can CREATE DATABASE; a superuser also runs S3.2; "
                             "required, with no default, so no run reaches a live server")
    parser.add_argument("--require-all", action="store_true", help="a scenario that did not run is a failure")
    parser.add_argument("--migrations", type=Path, default=MIGRATIONS,
                        help="the directory of *.sql migrations to apply (default: the repository's)")
    args = parser.parse_args()
    if not args.dsn:
        parser.error("set --dsn or OML_SPIKE_PG_DSN to a throwaway cluster")
    # S3.3 returns a connection inside an open transaction on purpose; the pool's warning
    # about rolling it back is the behaviour under test, and the check reports it.
    logging.getLogger("psycopg.pool").setLevel(logging.ERROR)

    a, b = make_tenant("A"), make_tenant("B")
    suffix = secrets.token_hex(4)
    dbname = f"oml_spike_rls_{suffix}"
    owner = service = None
    admin = connect(args.dsn)
    me, superuser = admin.execute(
        "SELECT rolname, rolsuper FROM pg_roles WHERE rolname = current_user").fetchone()
    facts = server_facts(admin)
    split = bool(superuser)
    target = conninfo_to_dict(args.dsn)
    where = f"{target.get('host', 'local socket')}:{target.get('port', '5432')}"
    scenarios: list[Scenario] = []
    try:
        if split:
            owner, service = (f"oml_spike_{suffix}_{r}" for r in ("owner", "service"))
            pw = {r: secrets.token_hex(16) for r in (owner, service)}
            for r in (owner, service):
                admin.execute(sql.SQL("CREATE ROLE {} LOGIN PASSWORD {} NOSUPERUSER NOCREATEDB NOCREATEROLE "
                                      "NOBYPASSRLS").format(sql.Identifier(r), sql.Literal(pw[r])))
            admin.execute(sql.SQL("CREATE DATABASE {} OWNER {}").format(sql.Identifier(dbname), sql.Identifier(owner)))
            owner_ci = make_conninfo(args.dsn, dbname=dbname, user=owner, password=pw[owner])
            service_ci = make_conninfo(args.dsn, dbname=dbname, user=service, password=pw[service])
            owner_name = owner
        else:
            admin.execute(sql.SQL("CREATE DATABASE {}").format(sql.Identifier(dbname)))
            owner_ci = make_conninfo(args.dsn, dbname=dbname)
            service_ci = None
            owner_name = me
        admin_db_ci = make_conninfo(args.dsn, dbname=dbname)

        # The service role takes its grants from the migrations alone (ADR-0034 d9); on an
        # owner-only run the connecting role serves, as the lead over one URL would.
        migration_log, backfill = apply_migrations(owner_ci, service if split else me, args.migrations, a, b)
        if not all(ok for _, ok, _ in migration_log):
            print(f"spike_rls: migrations failed: {migration_log}", file=sys.stderr)
            return 1

        roles = {f"owner {owner_name}": owner_ci}
        if split:
            roles[f"service {service}"] = service_ci
        scenarios.append(s3_1(owner_ci, a, b, owner_name))
        if split:
            scenarios.append(s3_2(admin_db_ci, owner_ci, service_ci, owner, service, a, b,
                                  migration_log, backfill))
        else:
            s = Scenario(*S3_2_MECHANISM, S3_2_MECHANISM_CLAUSE,
                         ran=False, not_run_reason=f"the connecting role {me} is not a superuser, so the harness "
                         "cannot mint the owner and service roles; what did run: migrations "
                         + ", ".join(n for n, ok, _ in migration_log if ok) + " succeeded under the owner role "
                         "with FORCE binding it, and " + "; ".join(t for _, t in backfill))
            scenarios.append(s)
        scenarios.append(s3_2_roles())
        scenarios.append(s3_3(roles, a, b))
        scenarios.append(s3_4(roles, a, b))
    finally:
        with contextlib.suppress(psycopg.Error):
            admin.execute(sql.SQL("DROP DATABASE IF EXISTS {} WITH (FORCE)").format(sql.Identifier(dbname)))
        for r in (owner, service):
            if r:
                with contextlib.suppress(psycopg.Error):
                    admin.execute(sql.SQL("DROP ROLE IF EXISTS {}").format(sql.Identifier(r)))
        left = admin.execute("SELECT count(*) FROM pg_database WHERE datname = %s", [dbname]).fetchone()[0]
        admin.close()

    versions = (f"PostgreSQL {facts['server_version']} ({facts['version'].split(',')[0]}); pgvector "
                f"{facts['pgvector available']}; psycopg {psycopg.__version__} (libpq "
                f"{psycopg.pq.version() // 10000}.{psycopg.pq.version() % 100}); psycopg-pool "
                f"{psycopg_pool.__version__}; Python {platform.python_version()}")
    settings = (f"server defaults row_security={facts['row_security']}, plan_cache_mode={facts['plan_cache_mode']}, "
                f"default_transaction_isolation={facts['default_transaction_isolation']}, "
                f"server_encoding={facts['server_encoding']}; migrations {shown(args.migrations)} "
                f"applied by the harness in one transaction each, two tenants seeded after 0003")
    environment = (f"{host_facts()}; Postgres at {where}; connecting role {me} "
                   f"({'superuser: split roles minted' if split else 'not a superuser: owner-only run'}); "
                   f"throwaway database {dbname} ({'dropped' if not left else 'NOT DROPPED'})")
    for s in scenarios:
        print_finding(s, versions, settings, environment)

    verdicts = {s.id: s.verdict for s in scenarios}
    print(f"\nspike_rls: verdicts {verdicts}")
    results = {key: ok for sc in scenarios for ok, _, key in sc.checks if key}
    unexpected = [text for sc in scenarios for ok, text, key in sc.checks
                  if not ok and key not in RECORDED_FAILURES]
    stale = [key for key in RECORDED_FAILURES if results.get(key) is not False]
    inconclusive = [sc.id for sc in scenarios if sc.verdict == "inconclusive" and not sc.untestable]
    still_open = [sc.id for sc in scenarios if sc.untestable]
    skipped = [i for i, v in verdicts.items() if v == "not run"]
    recorded = [key for key in RECORDED_FAILURES if results.get(key) is False]
    if recorded:
        print(f"spike_rls: recorded failures reproduced: {recorded}")
    problems = []
    if unexpected:
        problems.append(f"{len(unexpected)} failed check(s) no finding records: {unexpected}")
    if stale:
        problems.append(f"recorded failure(s) that did not reproduce, so their finding needs re-recording: {stale}")
    if inconclusive:
        problems.append(f"inconclusive: {inconclusive}")
    if args.require_all and skipped:
        problems.append(f"not run under --require-all: {skipped}")
    if left:
        problems.append(f"throwaway database {dbname} was not dropped")
    if problems:
        sys.stdout.flush()
        print("spike_rls: FAIL: " + "; ".join(problems), file=sys.stderr)
        return 1
    unprobed = sorted({t for sc in scenarios for t in sc.unprobed})
    print("spike_rls: OK: every check passed or reproduced its recorded finding"
          + (f"; not run: {skipped}" if skipped else "")
          + (f"; open, not testable by this harness: {still_open}" if still_open else "")
          + (f"; unprobed for row visibility (no seeded row): {unprobed}" if unprobed else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
