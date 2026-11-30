-- 0084_impact_reports_and_gate_lists — the impact report cache, the gate
-- list in a workspace's review policy, and gate records that run
-- (ADR-0087 d3, d7; ADR-0086 d6; decisions 1 and 15 of 2026-11-29; A7 of
-- 2026-11-30; #421, #420).
--
-- impact_reports: one report per candidate and read-scope digest, folded
-- from workspace.impact_report, a later one replacing it (d3: computed
-- once and cached per candidate digest).
--
-- gate_lists: one row per proposal of a workspace's gate list, folded from
-- workspace.gates_proposed and ratified by workspace.gates_set (decision
-- 15: the propose-and-ratify pattern of a ladder move); the newest
-- ratified row is the list in force, and a workspace with none applies
-- d6's default.
--
-- release_gates gains the outcomes `failed`, `overridden` and `off`, a
-- `detail` of ids and digests (the run, the report, the open items), and
-- the serving role's UPDATE, since gates 3 and 4 are recorded by a run, a
-- report and each override after the cut.
--
-- Every row is derived from the journal: the events above, and
-- workspace.test_run and workspace.gate_override for the gate records
-- (ADR-0090 d18).
--
-- What it costs a live database: two new, empty tables with their keys and
-- policies; on release_gates one column with no default and one CHECK
-- replaced, which validates its rows under the lock_timeout; no existing
-- row is rewritten.

SET LOCAL lock_timeout = '5s';

CREATE TABLE impact_reports (
    tenant_id uuid NOT NULL REFERENCES tenants (id),
    release_id uuid NOT NULL,
    scope_digest text NOT NULL,
    workspace_id uuid NOT NULL,
    manifest_digest text NOT NULL,
    key_id uuid NOT NULL,
    report jsonb NOT NULL,
    report_digest text NOT NULL,
    computed_at timestamptz NOT NULL,
    computed_seq bigint NOT NULL,
    PRIMARY KEY (tenant_id, release_id, scope_digest),
    FOREIGN KEY (tenant_id, release_id) REFERENCES releases (tenant_id, id)
);
COMMENT ON TABLE impact_reports IS
    'Impact reports cached per candidate and read scope (ADR-0087 d3, d7).';

ALTER TABLE impact_reports ENABLE ROW LEVEL SECURITY;
ALTER TABLE impact_reports FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON impact_reports
    USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid);

CREATE TABLE gate_lists (
    tenant_id uuid NOT NULL REFERENCES tenants (id),
    id uuid NOT NULL,
    workspace_id uuid NOT NULL,
    gates text[] NOT NULL CHECK (gates <@ ARRAY['scan', 'tests', 'impact']::text[]),
    proposer_key_id uuid NOT NULL,
    proposer_person oml_name,
    proposed_at timestamptz NOT NULL,
    proposed_seq bigint NOT NULL,
    ratifier_key_id uuid,
    ratified_at timestamptz,
    ratified_seq bigint,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, workspace_id) REFERENCES workspaces (tenant_id, id),
    CHECK ((ratifier_key_id IS NULL) = (ratified_at IS NULL))
);
CREATE INDEX gate_lists_by_workspace ON gate_lists (tenant_id, workspace_id, proposed_seq);
COMMENT ON TABLE gate_lists IS
    'Proposals of a workspace''s gate list; the newest ratified is in force (ADR-0086 d6; decision 15 of 2026-11-29).';

ALTER TABLE gate_lists ENABLE ROW LEVEL SECURITY;
ALTER TABLE gate_lists FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON gate_lists
    USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid);

ALTER TABLE release_gates ADD COLUMN detail jsonb;
-- Both checks are added NOT VALID, a catalog change under the lock, then
-- validated here:
-- lint:allow validate release_gates holds five rows per release at most and is new in this release, so the scan under this migration's lock is short
ALTER TABLE release_gates DROP CONSTRAINT release_gates_outcome_check;
ALTER TABLE release_gates ADD CONSTRAINT release_gates_outcome_check
    CHECK (outcome IN ('passed', 'failed', 'overridden', 'not_built', 'off')) NOT VALID;
-- An override is recorded only on a gate that ran (d6; decision 1).
ALTER TABLE release_gates DROP CONSTRAINT release_gates_check;
ALTER TABLE release_gates ADD CONSTRAINT release_gates_check
    CHECK (override_record IS NULL
           OR (gate IN ('tests', 'impact') AND outcome NOT IN ('not_built', 'off'))) NOT VALID;
ALTER TABLE release_gates VALIDATE CONSTRAINT release_gates_outcome_check;
ALTER TABLE release_gates VALIDATE CONSTRAINT release_gates_check;

DO $$
BEGIN
    EXECUTE format('GRANT SELECT, INSERT, UPDATE ON impact_reports TO %I',
                   current_setting('oml.serving_role'));
    EXECUTE format('GRANT SELECT, INSERT, UPDATE ON gate_lists TO %I',
                   current_setting('oml.serving_role'));
    EXECUTE format('GRANT UPDATE ON release_gates TO %I',
                   current_setting('oml.serving_role'));
END $$;
