-- 0088_import_ledger_per_source_workspace — an import's ledger and the keys
-- it counts as imported are per source workspace, not per source server and
-- tenant (ADR-0084 d8, d14; the fix-round reading of 2026-12-01; review
-- finding imports-1).
--
-- imports.source_workspace and import_ledger.source_workspace name the
-- source's exported workspace, the bundle manifest's first path. A target
-- that takes copies or release exports of two workspaces of one tenant
-- keeps one ledger for each, so a full release of one never plans the
-- other's keys as removed. Rows written before this migration carry '':
-- they still pin the source's key and still count as the last import of
-- each key, and they never count as a source workspace's own imported keys,
-- so no full release plans their keys removed.
--
-- Every row is derived from the journal: workspace.imported carries the
-- manifest, whose workspaces name the source (ADR-0090 d18).
--
-- What it costs a live database: two columns added with a constant default,
-- each a catalog change; import_ledger's primary key replaced, which builds
-- one unique index over import_ledger, a table of one row per target and
-- source, under the lock_timeout; no existing row is rewritten.

SET LOCAL lock_timeout = '5s';

ALTER TABLE imports ADD COLUMN source_workspace text NOT NULL DEFAULT '';
COMMENT ON COLUMN imports.source_workspace IS
    'The source workspace''s path, the bundle manifest''s first workspace; '''' before v0.9.0 (ADR-0084 d8, d14).';
ALTER TABLE import_ledger ADD COLUMN source_workspace text NOT NULL DEFAULT '';
COMMENT ON COLUMN import_ledger.source_workspace IS
    'The source workspace this ledger row is for; '''' for a row written before v0.9.0 (ADR-0084 d8, d14).';
ALTER TABLE import_ledger DROP CONSTRAINT import_ledger_pkey;
ALTER TABLE import_ledger ADD PRIMARY KEY
    (tenant_id, target_workspace_id, source_server_id, source_tenant_id, source_workspace);
