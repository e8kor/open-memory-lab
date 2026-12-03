-- 0090_server_heartbeat_days — the days the server ran, which recovery's
-- coverage counts (ADR-0097 d19; the amendment of 2026-12-03, answer 35;
-- #531).
--
-- server_heartbeat_days: one row per UTC day a lead process ran, written at
-- its start and by its minute sweep, at most once a day per process, as an
-- upsert. Deployment wide, it carries no tenant data. A day with a row
-- counts as covered whether or not any key authenticated that day, so a
-- quiet day no longer shortens the coverage of key_authentications (0076);
-- a day with no row, the server down all day, is a gap and still shortens
-- it, failing closed. Coverage is the contiguous run of heartbeat days
-- ending at the newest, bounded below by key_authentications_installed.
-- Rows are never purged: one row a day.
--
-- The backfill: every day key_authentications holds a row for was a day the
-- server ran, so each becomes a heartbeat day. The tenants are enumerated
-- under 0003's startup policy, as 0077 enumerates them, and each tenant's
-- rows are read with oml.tenant_id set, under FORCE ROW LEVEL SECURITY; the
-- rows written carry no tenant.
--
-- What it costs a live database: one new table, at most 30 rows written
-- (key_authentications keeps 30 days); no existing row is rewritten.

SET LOCAL lock_timeout = '5s';

CREATE TABLE server_heartbeat_days (
    day date PRIMARY KEY
);
COMMENT ON TABLE server_heartbeat_days IS
    'One row per UTC day the server ran: recovery counts a day with a row as covered (ADR-0097 d19, answer 35; #531).';

-- Fenced as every table is (the role split's check): the serving role
-- reads and writes it through a policy that admits every row, since it
-- holds no tenant data.
ALTER TABLE server_heartbeat_days ENABLE ROW LEVEL SECURITY;
ALTER TABLE server_heartbeat_days FORCE ROW LEVEL SECURITY;
CREATE POLICY heartbeat_rows ON server_heartbeat_days USING (true) WITH CHECK (true);

DO $$
DECLARE
    t uuid;
BEGIN
    PERFORM set_config('oml.startup_check', 'on', true);
    FOR t IN SELECT id FROM tenants ORDER BY id LOOP
        PERFORM set_config('oml.tenant_id', t::text, true);
        INSERT INTO server_heartbeat_days (day)
        SELECT DISTINCT day FROM key_authentications WHERE tenant_id = t
        ON CONFLICT (day) DO NOTHING;
    END LOOP;
    PERFORM set_config('oml.tenant_id', '', true);
    PERFORM set_config('oml.startup_check', '', true);
END $$;

DO $$
BEGIN
    EXECUTE format('GRANT SELECT, INSERT ON server_heartbeat_days TO %I',
                   current_setting('oml.serving_role'));
END $$;
