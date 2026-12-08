-- no-transaction
-- 0100_proposer_person — a ladder move and an edge record their proposer's
-- person at the proposal (ADR-0097, note of 2026-12-08, E6, E7; ADR-0085,
-- note of 2026-12-08; #603).
--
-- workspace_transitions.proposer_person, claim_edges.proposer_person and
-- brief_edges.proposer_person hold, by name, the person the proposing key
-- counted as when it proposed (ADR-0097 d12), as releases.proposer_person
-- (0080) and gate_lists.proposer_person (0084) already do; NULL for a key
-- that counted as no person. The same-person checks read it, so a key
-- re-linked to a successor after its proposal is not read as the
-- successor's (ADR-0097 S7). For a row proposed from this release on, the
-- proposal's fold writes it from the workspace.status_proposed,
-- claim_edge.proposed and brief_edge.proposed events, which carry it;
-- nothing changes it after. An event written before this migration carries
-- none, so a row it proposed is filled by the backfill below and by nothing
-- the journal holds. The backfill records what it wrote, one
-- proposer_person_backfill row per proposal it found, NULL included, and a
-- rebuild restores exactly those rows from it with
-- oml_restore_proposer_persons() after its replay: the table is a twin part
-- (ADR-0090 d4, the row added 2026-12-08; ADR-0097, note of 2026-12-08, the
-- fix lane's readings F9 and F12), so a link changed after the upgrade, or a
-- row proposed after it, cannot change what the rebuild fills.
--
-- Backfill: every row written before this migration takes the person its
-- proposing key counts as when the migration runs, walked as
-- counted_person_of walks it: up issued_by while a key is a user key and no
-- session key, at most 31 steps, to a session key's session_for or a
-- tenant key's linked person; a user key with no issuer, an issuer the
-- tenant does not hold, a chain past 31 steps, one issued through a
-- re-linked key before its re-link, or one issued through a key in the
-- window a reversed re-link held it, counts as no person (S1(c), S11).
-- 0098's re-link columns are NULL on every row a release upgrade brings
-- here, since no server runs between the two; the re-link clauses serve a
-- database that ran this release's server before 0100, as a rebuild does.
-- Where the linked key the walk ends at carries a re-link whose seq is above
-- the proposal's, the row takes relinked_from, the person the key acted for
-- then (S6). A row the walk counts as no person stays NULL and reads as no
-- person, as the checks read such a key before this migration.
--
-- What it costs a live database, stated. The file is one DO statement run
-- outside a migration transaction, `-- no-transaction`, and it commits after
-- each step, as 0061 and 0095 do, so no lock outlives its own step:
--
-- 1. Three nullable columns with no default: catalog changes under one short
--    ACCESS EXCLUSIVE lock on each table, committed before any row is read;
--    the new, empty proposer_person_backfill table, its policy and the
--    restore function, in the same step.
-- 2. Three UPDATEs per tenant under its row security, `oml.tenant_id` set
--    and the owner bound by FORCE ROW LEVEL SECURITY, each tenant committed
--    alone: each walks that tenant's api_keys once (a few rows per person)
--    and rewrites each of its proposals once, under ROW EXCLUSIVE, so reads
--    never wait. An edge whose key carries a re-link reads its proposal's
--    seq from the journal by event type, one lookup per such edge. Then
--    three INSERTs record one proposer_person_backfill row per proposal, a
--    row already recorded kept as it is.
--
-- Each step waits at most 5 s for its lock, then the migration fails and is
-- run again: each column, the table and its policy are added only when
-- missing, and a backfill run
-- twice writes what it wrote once, filling only rows still NULL, so a retry
-- resumes where the failure left off.

DO $$
DECLARE
    t uuid;
BEGIN
    SET LOCAL lock_timeout = '5s';
    ALTER TABLE workspace_transitions ADD COLUMN IF NOT EXISTS proposer_person oml_name;
    ALTER TABLE claim_edges ADD COLUMN IF NOT EXISTS proposer_person oml_name;
    ALTER TABLE brief_edges ADD COLUMN IF NOT EXISTS proposer_person oml_name;
    COMMENT ON COLUMN workspace_transitions.proposer_person IS
        'The person the proposing key counted as at the proposal; NULL for none. The ladder''s same-person checks read it (ADR-0097 d17, E6).';
    COMMENT ON COLUMN claim_edges.proposer_person IS
        'The person the proposing key counted as at the proposal; NULL for none (ADR-0097, note of 2026-12-08, E6).';
    COMMENT ON COLUMN brief_edges.proposer_person IS
        'The person the proposing key counted as at the proposal; NULL for none. R2 by person reads it (ADR-0097, note of 2026-12-08, E6).';
    CREATE TABLE IF NOT EXISTS proposer_person_backfill (
        tenant_id uuid NOT NULL REFERENCES tenants (id),
        proposal_table text NOT NULL
            CHECK (proposal_table IN ('workspace_transitions', 'claim_edges', 'brief_edges')),
        row_id uuid NOT NULL,
        proposer_person oml_name,
        PRIMARY KEY (tenant_id, proposal_table, row_id)
    );
    COMMENT ON TABLE proposer_person_backfill IS
        'What this migration filled into proposer_person, one row per proposal written before it, NULL included; a rebuild restores those rows from it with oml_restore_proposer_persons(), since their events carry none (ADR-0090 d4; ADR-0097, note of 2026-12-08, F9).';
    ALTER TABLE proposer_person_backfill ENABLE ROW LEVEL SECURITY;
    ALTER TABLE proposer_person_backfill FORCE ROW LEVEL SECURITY;
    IF NOT EXISTS (SELECT 1 FROM pg_policy
                    WHERE polrelid = 'proposer_person_backfill'::regclass
                      AND polname = 'tenant_isolation') THEN
        CREATE POLICY tenant_isolation ON proposer_person_backfill
            USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)
            WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid);
    END IF;
    CREATE OR REPLACE FUNCTION oml_restore_proposer_persons() RETURNS bigint
        LANGUAGE plpgsql SECURITY INVOKER SET search_path = public, pg_temp AS $f$
    DECLARE
        n bigint := 0;
        m bigint;
    BEGIN
        UPDATE workspace_transitions x SET proposer_person = b.proposer_person
          FROM proposer_person_backfill b
         WHERE b.tenant_id = x.tenant_id AND b.proposal_table = 'workspace_transitions'
           AND b.row_id = x.id AND x.proposer_person IS NULL AND b.proposer_person IS NOT NULL;
        GET DIAGNOSTICS m = ROW_COUNT;
        n := n + m;
        UPDATE claim_edges x SET proposer_person = b.proposer_person
          FROM proposer_person_backfill b
         WHERE b.tenant_id = x.tenant_id AND b.proposal_table = 'claim_edges'
           AND b.row_id = x.id AND x.proposer_person IS NULL AND b.proposer_person IS NOT NULL;
        GET DIAGNOSTICS m = ROW_COUNT;
        n := n + m;
        UPDATE brief_edges x SET proposer_person = b.proposer_person
          FROM proposer_person_backfill b
         WHERE b.tenant_id = x.tenant_id AND b.proposal_table = 'brief_edges'
           AND b.row_id = x.id AND x.proposer_person IS NULL AND b.proposer_person IS NOT NULL;
        GET DIAGNOSTICS m = ROW_COUNT;
        RETURN n + m;
    END $f$;
    COMMENT ON FUNCTION oml_restore_proposer_persons() IS
        'Run by a rebuild after its replay, under each tenant''s oml.tenant_id: sets proposer_person on the rows 0100 filled, from proposer_person_backfill, and on no other row (ADR-0090 d4).';
    COMMIT;

    -- The tenant list is read under 0003's startup policy; the loop's first
    -- COMMIT materializes it, so the setting need only hold for its first
    -- fetch.
    PERFORM set_config('oml.startup_check', 'on', true);
    FOR t IN SELECT id FROM tenants ORDER BY id LOOP
        SET LOCAL lock_timeout = '5s';
        PERFORM set_config('oml.startup_check', 'on', true);
        PERFORM set_config('oml.tenant_id', t::text, true);

        -- Each proposing key walked to the key it counts as (counted_person_of),
        -- with the issued_seq of the key just below that one, NULL at the
        -- proposing key itself; then the person that key acted for at the
        -- proposal.
        UPDATE workspace_transitions x
           SET proposer_person = v.person
          FROM (WITH RECURSIVE walk(start_id, cur_id, below_seq, depth) AS (
                        SELECT k.id, k.id, NULL::bigint, 0
                          FROM api_keys k
                         WHERE k.tenant_id = t
                           AND k.id IN (SELECT p.proposer_key_id FROM workspace_transitions p
                                         WHERE p.tenant_id = t AND p.proposer_person IS NULL)
                    UNION ALL
                        SELECT w.start_id, i.id, c.issued_seq, w.depth + 1
                          FROM walk w
                          JOIN api_keys c ON c.tenant_id = t AND c.id = w.cur_id
                          JOIN api_keys i ON i.tenant_id = t AND i.id = c.issued_by
                         WHERE c.session_for IS NULL AND c.user_root_id IS NOT NULL
                           AND w.depth < 31
                ), counted AS (
                    SELECT w.start_id AS key_id, w.below_seq, k.session_for::text AS session_for,
                           k.linked_user_id, k.relinked_seq, k.relinked_from,
                           k.relink_window_from, k.relink_window_until,
                           (SELECT u.name::text FROM workspaces u
                             WHERE u.tenant_id = t AND u.id = k.linked_user_id) AS linked_name
                      FROM walk w
                      JOIN api_keys k ON k.tenant_id = t AND k.id = w.cur_id
                     WHERE k.session_for IS NOT NULL OR k.user_root_id IS NULL
                )
                SELECT r.id,
                       CASE
                           WHEN c.session_for IS NOT NULL THEN c.session_for
                           WHEN c.linked_user_id IS NULL THEN NULL
                           WHEN c.relinked_seq IS NOT NULL
                                AND c.relinked_seq > r.proposed_seq
                               THEN c.relinked_from
                           WHEN c.relinked_seq IS NOT NULL AND c.below_seq < c.relinked_seq THEN NULL
                           WHEN c.relink_window_from IS NOT NULL
                                AND c.below_seq >= c.relink_window_from
                                AND c.below_seq < c.relink_window_until THEN NULL
                           ELSE c.linked_name
                       END AS person
                  FROM workspace_transitions r
                  JOIN counted c ON c.key_id = r.proposer_key_id
                 WHERE r.tenant_id = t AND r.proposer_person IS NULL) v
         WHERE x.tenant_id = t AND x.id = v.id AND v.person IS NOT NULL;

        UPDATE claim_edges x
           SET proposer_person = v.person
          FROM (WITH RECURSIVE walk(start_id, cur_id, below_seq, depth) AS (
                        SELECT k.id, k.id, NULL::bigint, 0
                          FROM api_keys k
                         WHERE k.tenant_id = t
                           AND k.id IN (SELECT p.proposer_key_id FROM claim_edges p
                                         WHERE p.tenant_id = t AND p.proposer_person IS NULL)
                    UNION ALL
                        SELECT w.start_id, i.id, c.issued_seq, w.depth + 1
                          FROM walk w
                          JOIN api_keys c ON c.tenant_id = t AND c.id = w.cur_id
                          JOIN api_keys i ON i.tenant_id = t AND i.id = c.issued_by
                         WHERE c.session_for IS NULL AND c.user_root_id IS NOT NULL
                           AND w.depth < 31
                ), counted AS (
                    SELECT w.start_id AS key_id, w.below_seq, k.session_for::text AS session_for,
                           k.linked_user_id, k.relinked_seq, k.relinked_from,
                           k.relink_window_from, k.relink_window_until,
                           (SELECT u.name::text FROM workspaces u
                             WHERE u.tenant_id = t AND u.id = k.linked_user_id) AS linked_name
                      FROM walk w
                      JOIN api_keys k ON k.tenant_id = t AND k.id = w.cur_id
                     WHERE k.session_for IS NOT NULL OR k.user_root_id IS NULL
                )
                SELECT r.id,
                       CASE
                           WHEN c.session_for IS NOT NULL THEN c.session_for
                           WHEN c.linked_user_id IS NULL THEN NULL
                           WHEN c.relinked_seq IS NOT NULL
                                AND c.relinked_seq > (SELECT j.seq FROM journal j
                                                       WHERE j.tenant_id = t
                                                         AND j.event_type = 'claim_edge.proposed'
                                                         AND j.payload ->> 'edge_id' = r.id::text
                                                       LIMIT 1)
                               THEN c.relinked_from
                           WHEN c.relinked_seq IS NOT NULL AND c.below_seq < c.relinked_seq THEN NULL
                           WHEN c.relink_window_from IS NOT NULL
                                AND c.below_seq >= c.relink_window_from
                                AND c.below_seq < c.relink_window_until THEN NULL
                           ELSE c.linked_name
                       END AS person
                  FROM claim_edges r
                  JOIN counted c ON c.key_id = r.proposer_key_id
                 WHERE r.tenant_id = t AND r.proposer_person IS NULL) v
         WHERE x.tenant_id = t AND x.id = v.id AND v.person IS NOT NULL;

        UPDATE brief_edges x
           SET proposer_person = v.person
          FROM (WITH RECURSIVE walk(start_id, cur_id, below_seq, depth) AS (
                        SELECT k.id, k.id, NULL::bigint, 0
                          FROM api_keys k
                         WHERE k.tenant_id = t
                           AND k.id IN (SELECT p.proposer_key_id FROM brief_edges p
                                         WHERE p.tenant_id = t AND p.proposer_person IS NULL)
                    UNION ALL
                        SELECT w.start_id, i.id, c.issued_seq, w.depth + 1
                          FROM walk w
                          JOIN api_keys c ON c.tenant_id = t AND c.id = w.cur_id
                          JOIN api_keys i ON i.tenant_id = t AND i.id = c.issued_by
                         WHERE c.session_for IS NULL AND c.user_root_id IS NOT NULL
                           AND w.depth < 31
                ), counted AS (
                    SELECT w.start_id AS key_id, w.below_seq, k.session_for::text AS session_for,
                           k.linked_user_id, k.relinked_seq, k.relinked_from,
                           k.relink_window_from, k.relink_window_until,
                           (SELECT u.name::text FROM workspaces u
                             WHERE u.tenant_id = t AND u.id = k.linked_user_id) AS linked_name
                      FROM walk w
                      JOIN api_keys k ON k.tenant_id = t AND k.id = w.cur_id
                     WHERE k.session_for IS NOT NULL OR k.user_root_id IS NULL
                )
                SELECT r.id,
                       CASE
                           WHEN c.session_for IS NOT NULL THEN c.session_for
                           WHEN c.linked_user_id IS NULL THEN NULL
                           WHEN c.relinked_seq IS NOT NULL
                                AND c.relinked_seq > (SELECT j.seq FROM journal j
                                                       WHERE j.tenant_id = t
                                                         AND j.event_type = 'brief_edge.proposed'
                                                         AND j.payload ->> 'edge_id' = r.id::text
                                                       LIMIT 1)
                               THEN c.relinked_from
                           WHEN c.relinked_seq IS NOT NULL AND c.below_seq < c.relinked_seq THEN NULL
                           WHEN c.relink_window_from IS NOT NULL
                                AND c.below_seq >= c.relink_window_from
                                AND c.below_seq < c.relink_window_until THEN NULL
                           ELSE c.linked_name
                       END AS person
                  FROM brief_edges r
                  JOIN counted c ON c.key_id = r.proposer_key_id
                 WHERE r.tenant_id = t AND r.proposer_person IS NULL) v
         WHERE x.tenant_id = t AND x.id = v.id AND v.person IS NOT NULL;

        -- What was filled, for the rebuild (ADR-0090 d4): every row this
        -- tenant held before 0100, its value NULL included.
        INSERT INTO proposer_person_backfill (tenant_id, proposal_table, row_id, proposer_person)
        SELECT t, 'workspace_transitions', id, proposer_person FROM workspace_transitions
         WHERE tenant_id = t
        ON CONFLICT DO NOTHING;
        INSERT INTO proposer_person_backfill (tenant_id, proposal_table, row_id, proposer_person)
        SELECT t, 'claim_edges', id, proposer_person FROM claim_edges WHERE tenant_id = t
        ON CONFLICT DO NOTHING;
        INSERT INTO proposer_person_backfill (tenant_id, proposal_table, row_id, proposer_person)
        SELECT t, 'brief_edges', id, proposer_person FROM brief_edges WHERE tenant_id = t
        ON CONFLICT DO NOTHING;
        COMMIT;
    END LOOP;
END
$$;
