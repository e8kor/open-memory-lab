-- 0083_release_gates — ADR-0086 d6's gate records, each against the
-- candidate's manifest digest (decision 1 of 2026-11-29; #420).
--
-- A proposal records gate 1 (scan, the re-scan the cut passed) and gate 2
-- (review, which the manifest guarantees); a publish records gates 3 and
-- 4 (tests and impact) as `not_built` until #419 and #421 build them, and
-- gate 5 (publish). `override_record` holds a ratifier's override of gate 3
-- or 4 once those gates run; none can be recorded before.
--
-- Every row is derived from the journal: workspace.release_proposed and
-- workspace.release_ratified rebuild them (ADR-0090 d18).
--
-- What it costs a live database: one new, empty table with its key and
-- policy; no existing row is read or rewritten. A release published before
-- this migration has no row: no release shipped before it (0080 is in the
-- same release).

SET LOCAL lock_timeout = '5s';

CREATE TABLE release_gates (
    tenant_id uuid NOT NULL,
    release_id uuid NOT NULL,
    gate text NOT NULL CHECK (gate IN ('scan', 'review', 'tests', 'impact', 'publish')),
    manifest_digest text NOT NULL,
    outcome text NOT NULL CHECK (outcome IN ('passed', 'not_built')),
    server_version text NOT NULL,
    override_record jsonb,
    recorded_at timestamptz NOT NULL,
    recorded_seq bigint NOT NULL,
    PRIMARY KEY (tenant_id, release_id, gate),
    FOREIGN KEY (tenant_id, release_id) REFERENCES releases (tenant_id, id),
    -- Only gates 3 and 4 take an override, and only once they run (d6;
    -- decision 1 of 2026-11-29).
    CHECK (override_record IS NULL OR (gate IN ('tests', 'impact') AND outcome <> 'not_built'))
);
COMMENT ON TABLE release_gates IS
    'A release''s gate records against its manifest digest (ADR-0086 d6; decision 1 of 2026-11-29).';

ALTER TABLE release_gates ENABLE ROW LEVEL SECURITY;
ALTER TABLE release_gates FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON release_gates
    USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid);

DO $$
BEGIN
    EXECUTE format('GRANT SELECT, INSERT ON release_gates TO %I',
                   current_setting('oml.serving_role'));
END $$;
