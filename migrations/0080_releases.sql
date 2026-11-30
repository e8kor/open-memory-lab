-- 0080_releases — workspace releases (ADR-0085 d1-d4, d9, d13; the
-- amendments of 2026-11-18, D3, and of 2026-11-19, O4; #414).
--
-- releases: one row per candidate, folded from workspace.release_proposed
-- and moved by workspace.release_ratified (the label is bound then, D3),
-- workspace.release_withdrawn and workspace.release_withdrawal_acknowledged.
-- A candidate is named by its id; a published release's label is unique per
-- workspace and never reused, withdrawn or not (ADR-0026 d1, d10).
--
-- release_members: the manifest, fixed at the cut (d1): one row per claim
-- key's promoted tip in the release's subtree. The signed digest in the
-- proposal event covers exactly these rows.
--
-- release_pointers: an admin's release rollback that re-points a
-- workspace's `latest` to an earlier published release (d13), until a
-- person's next publish there ends it.
--
-- Every row is derived from the journal: the four events above and the
-- admin act of a rollback rebuild them (ADR-0090 d18).
--
-- admin_fixes.act widens to the two release rollbacks (ADR-0089 d2 and A3
-- of 2026-11-30): `release_withdraw` and `release_repoint`, whose target_id
-- is a release and whose claim_key is empty.
--
-- What it costs a live database: three new, empty tables with their keys
-- and policies, and one CHECK replaced on admin_fixes, which validates its
-- rows under the lock_timeout; no existing row is rewritten.

SET LOCAL lock_timeout = '5s';

CREATE TABLE releases (
    tenant_id uuid NOT NULL REFERENCES tenants (id),
    id uuid NOT NULL,
    workspace_id uuid NOT NULL,
    state text NOT NULL CHECK (state IN ('proposed', 'published', 'withdrawn', 'refused')),
    label text CHECK (label ~ '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'),
    manifest_digest text NOT NULL,
    member_count integer NOT NULL CHECK (member_count >= 0),
    breaking jsonb NOT NULL DEFAULT '[]'::jsonb,
    proposer_key_id uuid NOT NULL,
    proposer_person oml_name,
    proposed_at timestamptz NOT NULL,
    proposed_seq bigint NOT NULL,
    publisher_key_id uuid,
    publisher_person oml_name,
    published_at timestamptz,
    published_seq bigint,
    withdrawn_by_key_id uuid,
    withdrawn_by_person oml_name,
    withdrawn_at timestamptz,
    withdraw_reason text,
    loosens_guardrail boolean NOT NULL DEFAULT false,
    acknowledged_by_key_id uuid,
    acknowledged_by_person oml_name,
    acknowledged_at timestamptz,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, workspace_id) REFERENCES workspaces (tenant_id, id),
    -- A candidate and a refused one hold no label; a published or withdrawn
    -- one always does (D3).
    CHECK ((state IN ('proposed', 'refused')) = (label IS NULL))
);
CREATE UNIQUE INDEX releases_label ON releases (tenant_id, workspace_id, label)
    WHERE label IS NOT NULL;
CREATE INDEX releases_by_workspace ON releases (tenant_id, workspace_id, state, published_seq);
COMMENT ON TABLE releases IS
    'One row per release candidate; the label is bound at publish and never reused (ADR-0085 d1, d2, D3).';

ALTER TABLE releases ENABLE ROW LEVEL SECURITY;
ALTER TABLE releases FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON releases
    USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid);

CREATE TABLE release_members (
    tenant_id uuid NOT NULL,
    release_id uuid NOT NULL,
    memory_id uuid NOT NULL,
    workspace_id uuid NOT NULL,
    claim_key text NOT NULL,
    version integer NOT NULL CHECK (version > 0),
    kind text NOT NULL,
    digest text NOT NULL,
    severity text CHECK (severity IN ('never', 'must', 'should')),
    PRIMARY KEY (tenant_id, release_id, memory_id),
    FOREIGN KEY (tenant_id, release_id) REFERENCES releases (tenant_id, id),
    UNIQUE (tenant_id, release_id, workspace_id, claim_key)
);
CREATE INDEX release_members_by_memory ON release_members (tenant_id, memory_id);
COMMENT ON TABLE release_members IS
    'A release manifest: the promoted tip of each claim key in the subtree at the cut, never changed (ADR-0085 d1).';

ALTER TABLE release_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE release_members FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON release_members
    USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid);

CREATE TABLE release_pointers (
    tenant_id uuid NOT NULL,
    workspace_id uuid NOT NULL,
    release_id uuid NOT NULL,
    latest_by text NOT NULL CHECK (latest_by IN ('admin_fix')),
    fix_id uuid,
    set_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, workspace_id),
    FOREIGN KEY (tenant_id, release_id) REFERENCES releases (tenant_id, id)
);
COMMENT ON TABLE release_pointers IS
    'An admin release rollback re-pointing a workspace''s latest, until a person''s next publish (ADR-0085 d13).';

ALTER TABLE release_pointers ENABLE ROW LEVEL SECURITY;
ALTER TABLE release_pointers FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON release_pointers
    USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid);

-- Added NOT VALID, a catalog change under the lock, then validated here:
-- lint:allow validate admin_fixes holds one row per admin fix, a handful per tenant, so the scan under this migration's lock is short
ALTER TABLE admin_fixes DROP CONSTRAINT admin_fixes_act_check;
ALTER TABLE admin_fixes ADD CONSTRAINT admin_fixes_act_check
    CHECK (act IN ('demote', 'edit', 'retire', 'erase', 'release_withdraw', 'release_repoint'))
    NOT VALID;
-- A release rollback names its release and no claim (A3 of 2026-11-30).
ALTER TABLE admin_fixes ADD CONSTRAINT admin_fixes_release_target
    CHECK ((act IN ('release_withdraw', 'release_repoint')) = (claim_key = '')) NOT VALID;
ALTER TABLE admin_fixes VALIDATE CONSTRAINT admin_fixes_act_check;
ALTER TABLE admin_fixes VALIDATE CONSTRAINT admin_fixes_release_target;

DO $$
BEGIN
    EXECUTE format('GRANT SELECT, INSERT, UPDATE ON releases TO %I',
                   current_setting('oml.serving_role'));
    EXECUTE format('GRANT SELECT, INSERT ON release_members TO %I',
                   current_setting('oml.serving_role'));
    EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON release_pointers TO %I',
                   current_setting('oml.serving_role'));
END $$;
