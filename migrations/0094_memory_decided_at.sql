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
-- What it costs a live database: one nullable column, a catalog change;
-- then one UPDATE per tenant, which reads that tenant's reject and
-- withdrawal events once and rewrites each rejected or withdrawn row once.
-- It fires no search trigger, since each names its columns and none names
-- this one. A lock is waited for at most 5 s.

SET LOCAL lock_timeout = '5s';

ALTER TABLE memories ADD COLUMN decided_at timestamptz(6);
COMMENT ON COLUMN memories.decided_at IS
    'The at of the review.reject or memory.withdrawn event that ended a held version; NULL on every other state (ADR-0083 d15; #487).';

DO $$
DECLARE
    t uuid;
BEGIN
    PERFORM set_config('oml.startup_check', 'on', true);
    FOR t IN SELECT id FROM tenants ORDER BY id LOOP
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
    END LOOP;
    PERFORM set_config('oml.tenant_id', '', true);
    PERFORM set_config('oml.startup_check', '', true);
END $$;
