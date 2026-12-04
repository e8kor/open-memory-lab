-- no-transaction
-- 0092_recall_events_kind — an MCP resources/read is logged in recall_events
-- beside the recalls, marked by kind (#479; the operator's decision of
-- 2026-12-03, recorded in ADR-0054).
--
-- recall_events.kind: `recall` for a recall, every row before this migration
-- among them, or `resource_read` for an MCP resources/read of a document or a
-- skill. A resource read keeps no query text whatever the tenant's opt-in:
-- its digest is the URI's and its one hit the version served. The 30-day
-- purge, row security and the per-tenant partitions cover both kinds, since
-- they are the same table.
--
-- What it costs a live database: a column added with a constant default is
-- catalog-only on PostgreSQL 11 and later, so no row is rewritten. Each
-- statement is its own transaction, so the two checks are added NOT VALID
-- and each VALIDATE scans the partitions, at most 30 days of rows, under
-- SHARE UPDATE EXCLUSIVE, never under the ADD COLUMN's lock. A lock is waited
-- for at most 5 s, then the migration fails and is run again, which every
-- statement here survives: the column and each check are added only where
-- absent.

SET lock_timeout = '5s';

ALTER TABLE recall_events ADD COLUMN IF NOT EXISTS kind text NOT NULL DEFAULT 'recall';
COMMENT ON COLUMN recall_events.kind IS
    'recall, or resource_read for an MCP resources/read, which keeps no query text (#479).';

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint
                    WHERE conrelid = 'recall_events'::regclass
                      AND conname = 'recall_events_kind') THEN
        ALTER TABLE recall_events
            ADD CONSTRAINT recall_events_kind
                CHECK (kind IN ('recall', 'resource_read')) NOT VALID;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint
                    WHERE conrelid = 'recall_events'::regclass
                      AND conname = 'recall_events_resource_read_text') THEN
        ALTER TABLE recall_events
            ADD CONSTRAINT recall_events_resource_read_text
                CHECK (kind = 'recall' OR query_text IS NULL) NOT VALID;
    END IF;
END
$$;
ALTER TABLE recall_events VALIDATE CONSTRAINT recall_events_kind;
ALTER TABLE recall_events VALIDATE CONSTRAINT recall_events_resource_read_text;

RESET lock_timeout;
