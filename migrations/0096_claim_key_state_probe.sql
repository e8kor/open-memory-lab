-- no-transaction
-- The claim-key state probe (ADR-0025 d18; #328).
--
-- `claim_key_state` answers every submit and supersede with the greatest version of a claim key
-- in a workspace, whether any version of it is held or promoted, and whether any is demoted:
-- one aggregate over `memories` by (tenant_id, workspace_id, claim_key), every state included,
-- rejected and erased ones too, since a claim key's version number is read off its greatest
-- stored version. The unique index `memories_claim_version` holds the held, promoted and demoted
-- versions alone (0005), so the aggregate, which names no state, cannot use it, and
-- the workspace index on `(tenant_id, workspace_id, status)` (0009) finds the claim's workspace, not the claim: the statement read every row
-- of the workspace, 17.6 ms at 63,002 versions on PostgreSQL 18 (#328), inside the head-conflict
-- window of #100. This index answers it by an index-only probe of the claim's own entries: the
-- three equality columns, then `version` and `status` as payload.
--
-- What it costs a live database, stated: one entry for every stored version, so each insert and
-- each status change writes one more index entry, and each partition's build reads its tenant's
-- rows under a SHARE lock that makes that tenant's writes wait until the build ends. The file
-- is run as 0041 is, outside a migration transaction, building the partitions in name order
-- and committing after each build and attach, so no lock is held past its own partition's
-- build; each transaction waits at most 5 s for its lock, then the migration fails and is run
-- again, every step skipped when already done. Reads never wait: SHARE does not conflict with
-- them. A tenant partition created later inherits the index. Forward-only: undoing it is
-- DROP INDEX memories_claim_chain, which drops each partition's index with it.

DO $$
DECLARE
    part regclass;
    name text;
BEGIN
    SET LOCAL lock_timeout = '5s';
    CREATE INDEX IF NOT EXISTS memories_claim_chain
        ON ONLY memories (tenant_id, workspace_id, claim_key)
        INCLUDE (version, status);
    COMMIT;
    FOR part IN SELECT inhrelid::regclass FROM pg_inherits
                 WHERE inhparent = 'memories'::regclass
                 ORDER BY inhrelid::regclass::text
    LOOP
        SET LOCAL lock_timeout = '5s';
        -- A partition created after the parent index exists has its copy
        -- already, and a retry finds the ones it attached.
        CONTINUE WHEN EXISTS (
            SELECT 1 FROM pg_inherits i JOIN pg_index x ON x.indexrelid = i.inhrelid
             WHERE i.inhparent = 'memories_claim_chain'::regclass AND x.indrelid = part);
        name := replace(part::text, '"', '') || '_claim_chain';
        EXECUTE format(
            'CREATE INDEX IF NOT EXISTS %I ON %s (tenant_id, workspace_id, claim_key) '
            'INCLUDE (version, status)',
            name, part);
        EXECUTE format('ALTER INDEX memories_claim_chain ATTACH PARTITION %I', name);
        COMMIT;
    END LOOP;
END $$;
