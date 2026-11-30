-- 0087_import_rollbacks — an admin's import rollback and its member fixes
-- (ADR-0089 d2, d8; decision 7 of 2026-11-29; lane E's readings of
-- 2026-11-30; #472).
--
-- admin_fixes.act widens to `import_rollback`: the rollback's row names the
-- import as its target and no claim, as a release rollback names none, and
-- `members` lists each version the import recorded with what the rollback
-- did to it. Each member it demoted or retired is a fix row of its own
-- whose `parent_id` names the rollback, so its mark, a release's overlay
-- and the superseding of an earlier mark work as for any fix; only a
-- demote or a retire is a member. A held member is marked in its own
-- `memories.import_provenance` (`rolled_back`), which needs no column.
--
-- Every row is derived from the journal: admin.fix, admin.fix_confirmed
-- and admin.fix_reverted rebuild them (ADR-0090 d18).
--
-- What it costs a live database: two columns added with no default, a
-- catalog change; two CHECKs replaced and two added NOT VALID and then
-- validated, each scanning admin_fixes under the lock_timeout; no existing
-- row is rewritten, and every existing row has neither a parent nor
-- members.

SET LOCAL lock_timeout = '5s';

ALTER TABLE admin_fixes ADD COLUMN parent_id uuid;
COMMENT ON COLUMN admin_fixes.parent_id IS
    'The import rollback this demote or retire fix is a member of, settled with it alone (ADR-0089 d2).';
ALTER TABLE admin_fixes ADD COLUMN members jsonb;
COMMENT ON COLUMN admin_fixes.members IS
    'An import rollback''s members: each version the import recorded, its claim key and outcome, and the member fix where one was taken (ADR-0089 d2).';

-- lint:allow validate admin_fixes holds one row per admin fix, a handful per tenant, so the scan under this migration's lock is short
ALTER TABLE admin_fixes DROP CONSTRAINT admin_fixes_act_check;
ALTER TABLE admin_fixes ADD CONSTRAINT admin_fixes_act_check
    CHECK (act IN ('demote', 'edit', 'retire', 'erase', 'release_withdraw', 'release_repoint',
                   'import_rollback'))
    NOT VALID;
ALTER TABLE admin_fixes DROP CONSTRAINT admin_fixes_release_target;
ALTER TABLE admin_fixes ADD CONSTRAINT admin_fixes_release_target
    CHECK ((act IN ('release_withdraw', 'release_repoint', 'import_rollback')) = (claim_key = ''))
    NOT VALID;
ALTER TABLE admin_fixes ADD CONSTRAINT admin_fixes_rollback_members
    CHECK ((act = 'import_rollback') = (members IS NOT NULL)) NOT VALID;
ALTER TABLE admin_fixes ADD CONSTRAINT admin_fixes_rollback_member
    CHECK (parent_id IS NULL OR act IN ('demote', 'retire')) NOT VALID;
ALTER TABLE admin_fixes VALIDATE CONSTRAINT admin_fixes_act_check;
ALTER TABLE admin_fixes VALIDATE CONSTRAINT admin_fixes_release_target;
ALTER TABLE admin_fixes VALIDATE CONSTRAINT admin_fixes_rollback_members;
ALTER TABLE admin_fixes VALIDATE CONSTRAINT admin_fixes_rollback_member;
CREATE INDEX admin_fixes_parent ON admin_fixes (tenant_id, parent_id)
    WHERE parent_id IS NOT NULL;
