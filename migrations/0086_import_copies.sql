-- 0086_import_copies — a same-server copy's import row, which has no
-- upload (ADR-0084 d14; decision 10 of 2026-11-29; C1 of 2026-11-30; #471).
--
-- imports.upload_id becomes nullable, and imports.copy says which rows may
-- omit it: a copy streams a workspace of this server and tenant into an
-- open workspace with no bundle between, so it binds no upload session;
-- every other import binds exactly one (ADR-0004 d3). The check holds the
-- two together: a copy has no upload, and an upload's import is no copy.
--
-- Every row is derived from the journal: workspace.imported names a copy's
-- source under `copy` and an upload's under `upload_digest` (ADR-0090
-- d18).
--
-- What it costs a live database: one column added with a constant default,
-- a catalog change; NOT NULL dropped on upload_id; one CHECK added NOT
-- VALID and validated, which scans imports under the lock_timeout; no
-- existing row is rewritten, and every existing row is an upload's import.

SET LOCAL lock_timeout = '5s';

ALTER TABLE imports ADD COLUMN copy boolean NOT NULL DEFAULT false;
COMMENT ON COLUMN imports.copy IS
    'A same-server copy (ADR-0084 d14), which binds no upload; false for an upload''s import.';
ALTER TABLE imports ALTER COLUMN upload_id DROP NOT NULL;
-- lint:allow validate imports holds one row per import a person ran, so the scan under this migration's lock is short
ALTER TABLE imports ADD CONSTRAINT imports_upload_unless_copy
    CHECK ((upload_id IS NULL) = copy) NOT VALID;
ALTER TABLE imports VALIDATE CONSTRAINT imports_upload_unless_copy;
