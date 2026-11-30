-- 0085_import_erasure_notices — an import's erasure notice in
-- the notices store (ADR-0084 d13; decision 8 of 2026-11-29; #470).
--
-- notices.kind widens to `import_erasure`: when a re-import carries an
-- erasure marker for a version an earlier import brought in, the import's
-- commit writes one row per person holding reviewer on the target
-- workspace, its detail naming only the target's artifact id and version.
-- The target's erasure of that version, or a person's Keep
-- (`import.erasure_notice_kept`), sets dismissed_at on every row of it.
--
-- Every row is derived from the journal: notice.written, lifecycle.erase
-- and import.erasure_notice_kept rebuild it (ADR-0090 d18).
--
-- What it costs a live database: one CHECK replaced on notices, which
-- validates its rows under the lock_timeout; no existing row is rewritten.

SET LOCAL lock_timeout = '5s';

-- lint:allow validate notices holds a few rows per admin act, so the scan under this migration's lock is short
ALTER TABLE notices DROP CONSTRAINT notices_kind_check;
ALTER TABLE notices ADD CONSTRAINT notices_kind_check
    CHECK (kind IN ('act_against_admin', 'offensive_narrowing', 'root_reach',
                    'recovery', 'settlement', 'import_erasure'))
    NOT VALID;
ALTER TABLE notices VALIDATE CONSTRAINT notices_kind_check;
