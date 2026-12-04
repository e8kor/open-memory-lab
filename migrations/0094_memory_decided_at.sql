-- no-transaction
-- 0094_memory_decided_at — the instant a held version was rejected or
-- withdrawn, kept on its row so the author's own read can serve it
-- (ADR-0083 d15; #487).
--
-- The Submitted view says "Rejected <date>" or "Withdrawn <date>". The
-- journal holds that instant in the version's review.reject or
-- memory.withdrawn event, which no read of a memory may scan for. So the
-- fold of each now writes, beside the state, the event's at:
--
--   decided_at   the at of the review.reject that rejected the version, or
--                of the memory.withdrawn that withdrew it; NULL on every
--                other state.
--
-- The row names no reviewing key and no principal: who rejected stays in
-- the journal's review events (ADR-0077 d2), so this migration adds no
-- attribution. The application serves the column to the author's own key
-- set alone.
--
-- Rows rejected or withdrawn before this migration are filled from the
-- journal, the record, for each tenant under its row security as 0044
-- enumerates them: each such version's latest review.reject or
-- memory.withdrawn event naming it as artifact_id. A row whose event the
-- journal does not hold keeps NULL and is served with no instant, as
-- before.
--
-- What it costs a live database, stated. The file is one DO statement run
-- outside a migration transaction, `-- no-transaction`, and it commits after
-- each step, as 0061 does, so no lock outlives its own step:
--
-- 1. One nullable column with no default: a catalog change on the parent and
--    each partition under one short ACCESS EXCLUSIVE lock on memories,
--    committed before any row is read.
-- 2. One UPDATE per tenant under its row security, each tenant committed
--    alone: it reads that tenant's reject and withdrawal events once and
--    rewrites each rejected or withdrawn row once, holding ROW EXCLUSIVE on
--    that tenant's partition, so reads never wait and writes wait only for
--    the rows it touches.
--
-- It fires no search trigger, since each names its columns and none names
-- this one. Each step waits at most 5 s for its lock, then the migration
-- fails and is run again: the column is added only when missing and a row
-- already filled is left alone, so a retry resumes where the failure left
-- off.

DO $$
DECLARE
    t uuid;
BEGIN
    SET LOCAL lock_timeout = '5s';
    ALTER TABLE memories ADD COLUMN IF NOT EXISTS decided_at timestamptz(6);
    COMMENT ON COLUMN memories.decided_at IS
        'The at of the review.reject or memory.withdrawn event that ended a held version; NULL on every other state (ADR-0083 d15; #487).';
    COMMIT;

    -- The tenant list is read under 0003's startup policy; the loop's first
    -- COMMIT materializes it, so the setting need only hold for its first
    -- fetch.
    PERFORM set_config('oml.startup_check', 'on', true);
    FOR t IN SELECT id FROM tenants ORDER BY id LOOP
        SET LOCAL lock_timeout = '5s';
        PERFORM set_config('oml.startup_check', 'on', true);
        PERFORM set_config('oml.tenant_id', t::text, true);
        UPDATE memories m
           SET decided_at = d.at
          FROM (SELECT DISTINCT ON (j.payload ->> 'artifact_id')
                       (j.payload ->> 'artifact_id')::uuid AS subject, j.event_type, j.at
                  FROM journal j
                 WHERE j.tenant_id = t
                   AND j.event_type IN ('review.reject', 'memory.withdrawn')
                 ORDER BY j.payload ->> 'artifact_id', j.seq DESC) d
         WHERE m.tenant_id = t AND m.id = d.subject
           AND m.decided_at IS NULL
           AND (m.status = 'rejected' AND d.event_type = 'review.reject'
                OR m.status = 'withdrawn' AND d.event_type = 'memory.withdrawn');
        COMMIT;
    END LOOP;
END
$$;
