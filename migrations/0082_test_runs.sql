-- 0082_test_runs — a workspace's test runs and the test_runs meter
-- (ADR-0086 d2, d3, d5; decision 15 of 2026-11-29; #419).
--
-- test_runs: one row per run, folded from workspace.test_run: what it ran
-- against (`tip`, `release:<label>`, `candidate:<id>`), the target's and
-- the read scope's digests, the server version, whether it is a gate run,
-- each case's claim key, version and outcome, and the full result served
-- to the caller. The fold drops the tenant's rows older than 90 days, so a
-- full result is kept 90 days; the journal keeps the ids and outcomes for
-- good (d3; decision 15).
--
-- account_activity.test_runs: one account's runs in one UTC day, counted
-- by the run's own commit (d3: a run counts once on the test_runs meter
-- and never on recalls).
--
-- Every row is derived from the journal: workspace.test_run rebuilds them
-- (ADR-0090 d18), and the 90-day drop is the fold's.
--
-- What it costs a live database: one new, empty table with its key, index
-- and policy, and one column with a constant default on account_activity,
-- which PostgreSQL 11 and later add in the catalog without rewriting a
-- row.

SET LOCAL lock_timeout = '5s';

CREATE TABLE test_runs (
    tenant_id uuid NOT NULL REFERENCES tenants (id),
    id uuid NOT NULL,
    workspace_id uuid NOT NULL,
    key_id uuid NOT NULL,
    user_root uuid,
    against text NOT NULL CHECK (against = 'tip' OR against LIKE 'release:%' OR against LIKE 'candidate:%'),
    release_id uuid,
    target_digest text NOT NULL,
    scope_digest text NOT NULL,
    server_version text NOT NULL,
    gate boolean NOT NULL,
    cases jsonb NOT NULL,
    results jsonb NOT NULL,
    created_at timestamptz NOT NULL,
    created_seq bigint NOT NULL,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, workspace_id) REFERENCES workspaces (tenant_id, id),
    FOREIGN KEY (tenant_id, release_id) REFERENCES releases (tenant_id, id),
    -- Only a run against a candidate is a gate run (d5).
    CHECK (NOT gate OR against LIKE 'candidate:%')
);
CREATE INDEX test_runs_by_workspace ON test_runs (tenant_id, workspace_id, created_at);
COMMENT ON TABLE test_runs IS
    'A workspace''s test runs, each full result kept 90 days (ADR-0086 d2, d3; decision 15 of 2026-11-29).';

ALTER TABLE test_runs ENABLE ROW LEVEL SECURITY;
ALTER TABLE test_runs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON test_runs
    USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid);

ALTER TABLE account_activity ADD COLUMN test_runs bigint NOT NULL DEFAULT 0;
-- Added NOT VALID, a catalog change under the lock, then validated here:
-- lint:allow validate every row holds the constant default 0, and account_activity keeps 62 days of one row per account a day, so the scan under this migration's lock is short
ALTER TABLE account_activity ADD CONSTRAINT account_activity_test_runs_check
    CHECK (test_runs >= 0) NOT VALID;
ALTER TABLE account_activity VALIDATE CONSTRAINT account_activity_test_runs_check;
COMMENT ON COLUMN account_activity.test_runs IS
    'The account''s test runs that UTC day (ADR-0086 d3).';

DO $$
BEGIN
    EXECUTE format('GRANT SELECT, INSERT, DELETE ON test_runs TO %I',
                   current_setting('oml.serving_role'));
END $$;
