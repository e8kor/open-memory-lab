-- 0098_relinked_keys — a disabled person's keys pass to a successor
-- (ADR-0097, amendment of 2026-12-05, S1, S5, S6, S8; ADR-0085 R8; #603).
--
-- api_keys.relinked_seq, relinked_from, relinked_act_id: the re-link in
-- force on a key, folded from key.relinked (a linked key) and
-- key.issuer_relinked (an agent or service key the person issued): the
-- seq of that event, the departed person's user name and the relink_keys
-- act. A user key whose key.issued seq is below its issuing key's
-- relinked_seq counts as no person (S1(c)). A reversed disable of an admin
-- person clears all three (S11).
--
-- api_keys.relink_window_from, relink_window_until: the window a reversed
-- re-link held a linked key, kept by the reversal that clears the three
-- above (S11; ADR-0097, note of 2026-12-08, the fix lane's reading F2): a
-- user key issued through the key in that window counts as no person, since
-- the successor holds its value. A second reversal widens it from the
-- earliest re-link. Null on every existing row: no key was re-linked before
-- this migration, so there is nothing to fill.
--
-- api_keys.suspended_cause widens to `relink`, with its act: a re-linked
-- linked key authenticates nothing until the successor rotates it (S5).
-- The suspension check is replaced to admit it.
--
-- notices.kind widens to `relinked_keys`, the successor's To do notice (S8).
--
-- api_keys_link_guard (0064) admits two more changes of linked_user_id
-- (S6, S11; the fix lane's readings F7 and F8, data-1 and data-2):
--   * a re-link: the link moves from the root of the person of the
--     relink_keys act the update records to the root of its successor, for a
--     key the act lists as linked, on an act in effect (effective or
--     confirmed) folded at or before the update's seq, which names the key's
--     old person as relinked_from, and whose disable, where it was taken with
--     one, was not settled reversed (data-9); the act must be newer than the
--     key's last re-link (relinked_seq) and last reversal
--     (relink_window_until), so a superseded act moves nothing, except where
--     the key's re-link in force is a re-link back whose enable was declined
--     and the act cited is the one it superseded, F6's undo (data-11);
--   * a reversal's return: the update clears the re-link and moves the link
--     back to the root of relinked_from, where the re-link's act was taken
--     in the commit of a disable_admin act whose settlement recorded
--     effect.outcome = reversed, written by both settlement paths (data-8).
-- Every other change it refused, it still refuses.
--
-- Three indexes serve the disable's reads: a person's linked keys by
-- (tenant_id, linked_user_id), their issued keys by (tenant_id,
-- issuer_person), and the user keys each linked key issued, walked by
-- (tenant_id, issued_by) (the bottleneck register's row; data-5).
--
-- Every value is derived from the journal: key.relinked,
-- key.issuer_relinked, key.suspended and notice.written rebuild it
-- (ADR-0090 d18).
--
-- No row is read or written per tenant here: five nullable columns, three
-- checks replaced, two added, and three indexes, so FORCE row security has
-- no fill to run under. What it costs a live database, stated: the ADD
-- COLUMN and ADD/DROP CONSTRAINT statements take ACCESS EXCLUSIVE on
-- api_keys and on notices, and every later statement runs under those locks
-- until the migration commits. Each check is added NOT VALID and validated
-- by one scan of its table, and each index is built by one scan of api_keys,
-- all under that lock, so every key lookup and every authentication waits
-- for the whole migration, reads included, not only for the column adds.
-- api_keys holds a few rows per person and notices a few per admin act, so
-- the scans are short; lock_timeout bounds the wait for the locks.

SET LOCAL lock_timeout = '5s';

ALTER TABLE api_keys
    ADD COLUMN relinked_seq bigint,
    ADD COLUMN relinked_from text,
    ADD COLUMN relinked_act_id uuid;
COMMENT ON COLUMN api_keys.relinked_seq IS
    'The seq of the key.relinked or key.issuer_relinked in force: a user key issued through this key before it counts as no person (ADR-0097 S1(c), S6).';
COMMENT ON COLUMN api_keys.relinked_from IS
    'The disabled person the key passed from to a successor, while that re-link is in force (ADR-0097 S6).';
ALTER TABLE api_keys
    ADD COLUMN relink_window_from bigint,
    ADD COLUMN relink_window_until bigint;
COMMENT ON COLUMN api_keys.relink_window_from IS
    'The seq of the earliest re-link a reversal returned the key from: a user key issued through it from this seq until relink_window_until counts as no person (ADR-0097 S11).';
COMMENT ON COLUMN api_keys.relink_window_until IS
    'The seq of the latest reversal that returned the key (ADR-0097 S11).';

-- lint:allow validate api_keys holds a few rows per person and notices a few per admin act, so each scan under this migration's ACCESS EXCLUSIVE locks on both is short
ALTER TABLE api_keys
    ADD CONSTRAINT api_keys_relinked CHECK (
        (relinked_seq IS NULL AND relinked_from IS NULL AND relinked_act_id IS NULL)
        OR (relinked_seq IS NOT NULL AND relinked_from IS NOT NULL
            AND relinked_act_id IS NOT NULL)) NOT VALID;
ALTER TABLE api_keys VALIDATE CONSTRAINT api_keys_relinked;
ALTER TABLE api_keys
    ADD CONSTRAINT api_keys_relink_window CHECK (
        (relink_window_from IS NULL AND relink_window_until IS NULL)
        OR (relink_window_from IS NOT NULL AND relink_window_until IS NOT NULL
            AND relink_window_from < relink_window_until)) NOT VALID;
ALTER TABLE api_keys VALIDATE CONSTRAINT api_keys_relink_window;

ALTER TABLE api_keys DROP CONSTRAINT api_keys_suspended_cause_check;
ALTER TABLE api_keys ADD CONSTRAINT api_keys_suspended_cause_check
    CHECK (suspended_cause IN ('against_admin', 'unlinked', 'relink')) NOT VALID;
ALTER TABLE api_keys VALIDATE CONSTRAINT api_keys_suspended_cause_check;

ALTER TABLE api_keys DROP CONSTRAINT api_keys_suspension;
ALTER TABLE api_keys ADD CONSTRAINT api_keys_suspension CHECK (
        (suspended_cause IS NULL AND suspended_act_id IS NULL AND suspended_at IS NULL)
        OR (suspended_cause = 'unlinked' AND suspended_act_id IS NULL AND suspended_at IS NOT NULL)
        OR (suspended_cause IN ('against_admin', 'relink') AND suspended_act_id IS NOT NULL
            AND suspended_at IS NOT NULL)) NOT VALID;
ALTER TABLE api_keys VALIDATE CONSTRAINT api_keys_suspension;

ALTER TABLE notices DROP CONSTRAINT notices_kind_check;
ALTER TABLE notices ADD CONSTRAINT notices_kind_check
    CHECK (kind IN ('act_against_admin', 'offensive_narrowing', 'root_reach',
                    'recovery', 'settlement', 'import_erasure', 'relinked_keys'))
    NOT VALID;
ALTER TABLE notices VALIDATE CONSTRAINT notices_kind_check;

CREATE OR REPLACE FUNCTION oml_api_keys_link_guard() RETURNS trigger
    LANGUAGE plpgsql SECURITY INVOKER SET search_path = public, pg_temp AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.linked_user_id IS NOT NULL OR NEW.link_pending_user_id IS NOT NULL THEN
            RAISE EXCEPTION 'api_keys_link_guard: a key is inserted with no link; its person accepts one later'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;
    IF NEW.issued_by IS DISTINCT FROM OLD.issued_by THEN
        RAISE EXCEPTION 'api_keys_link_guard: a key''s issuer never changes'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.linked_user_id IS NOT DISTINCT FROM OLD.linked_user_id
       OR NEW.linked_user_id IS NULL THEN
        RETURN NEW;
    END IF;
    IF OLD.linked_user_id IS NULL
       AND OLD.link_pending_user_id = NEW.linked_user_id
       AND NEW.link_pending_user_id IS NULL THEN
        RETURN NEW;
    END IF;
    IF OLD.linked_user_id IS NULL AND OLD.link_pending_user_id IS NULL
       AND OLD.issued_by IS NULL AND OLD.role = 'admin'
       AND NOT EXISTS (SELECT 1 FROM api_keys k
                        WHERE k.tenant_id = OLD.tenant_id AND k.id <> OLD.id) THEN
        RETURN NEW;
    END IF;
    -- A re-link: an accepted link moves from the root of the person of the
    -- relink_keys act the update records to the root of its successor, for a
    -- key the act lists as linked, on an act in effect folded at or before
    -- this seq, whose disable was not settled reversed (ADR-0097 S6) ...
    IF OLD.linked_user_id IS NOT NULL
       AND NEW.relinked_act_id IS NOT NULL
       AND NEW.relinked_seq IS DISTINCT FROM OLD.relinked_seq
       AND EXISTS (SELECT 1 FROM admin_acts a
                    WHERE a.tenant_id = OLD.tenant_id AND a.id = NEW.relinked_act_id
                      AND a.act = 'relink_keys'
                      AND a.state IN ('effective', 'confirmed')
                      AND a.seq <= NEW.relinked_seq
                      -- An act newer than the key's last re-link and its
                      -- last reversal, so a superseded act moves nothing,
                      -- except the undo of a re-link back in the commit of
                      -- its declined enable, which cites the act the re-link
                      -- back superseded (data-11, F6, F13).
                      AND (a.seq > COALESCE(OLD.relinked_seq, 0)
                               AND a.seq > COALESCE(OLD.relink_window_until, 0)
                           OR EXISTS (
                               SELECT 1 FROM admin_acts b
                                 JOIN admin_acts e ON e.tenant_id = b.tenant_id
                                  AND e.id::text = b.target ->> 'enable_act_id'
                                WHERE b.tenant_id = OLD.tenant_id
                                  AND b.id = OLD.relinked_act_id
                                  AND b.act = 'relink_keys'
                                  AND b.target ->> 'back' = 'true'
                                  AND b.target ->> 'person' = a.target ->> 'successor'
                                  AND b.target ->> 'successor' = a.target ->> 'person'
                                  AND e.act = 'enable_user' AND e.state = 'declined'))
                      AND a.target ->> 'person' = NEW.relinked_from
                      AND a.target -> 'linked' ? OLD.id::text
                      AND OLD.linked_user_id = (
                          SELECT w.id FROM workspaces w
                           WHERE w.tenant_id = OLD.tenant_id AND w.user_root
                             AND w.name::text = a.target ->> 'person')
                      AND NEW.linked_user_id = (
                          SELECT w.id FROM workspaces w
                           WHERE w.tenant_id = OLD.tenant_id AND w.user_root
                             AND w.name::text = a.target ->> 'successor')
                      AND NOT EXISTS (
                          SELECT 1 FROM admin_acts d
                           WHERE d.tenant_id = a.tenant_id
                             AND d.id::text = a.target ->> 'disable_act_id'
                             AND d.state = 'settled'
                             AND d.effect ->> 'outcome' = 'reversed')) THEN
        RETURN NEW;
    END IF;
    -- ... and its return by a reversed disable, which clears it: back to the
    -- root of relinked_from, the re-link's act taken in the commit of a
    -- disable_admin act whose settlement recorded the outcome reversed (S11).
    IF OLD.linked_user_id IS NOT NULL AND OLD.relinked_act_id IS NOT NULL
       AND NEW.relinked_act_id IS NULL AND NEW.relinked_seq IS NULL
       AND NEW.relinked_from IS NULL
       AND NEW.linked_user_id = (
           SELECT w.id FROM workspaces w
            WHERE w.tenant_id = OLD.tenant_id AND w.user_root
              AND w.name::text = OLD.relinked_from)
       AND EXISTS (SELECT 1 FROM admin_acts a
                     JOIN admin_acts d ON d.tenant_id = a.tenant_id
                      AND d.id::text = a.target ->> 'disable_act_id'
                    WHERE a.tenant_id = OLD.tenant_id AND a.id = OLD.relinked_act_id
                      AND a.act = 'relink_keys'
                      AND d.act = 'disable_admin' AND d.state = 'settled'
                      AND d.effect ->> 'outcome' = 'reversed') THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'api_keys_link_guard: a key acts for a person only once that person accepts its link'
        USING ERRCODE = 'check_violation';
END $$;

COMMENT ON FUNCTION oml_api_keys_link_guard() IS
    'Refuses an insert of api_keys with a link or a pending link; any change of issued_by; and an update that sets '
    'linked_user_id other than to NULL, from the link pending to the same root, on the bootstrap ceremony''s first '
    'admin key while it holds no link and is its tenant''s only key, from the root of the person to the root of '
    'the successor of a relink_keys act in effect that lists the key as linked, that the update records with the '
    'act''s person as relinked_from, and whose disable was not settled reversed, or back to the root of '
    'relinked_from in the update that clears a re-link taken with a disable_admin act settled reversed '
    '(0064, 0098; ADR-0085 d16; ADR-0097 S6, S11).';

CREATE INDEX api_keys_linked_user ON api_keys (tenant_id, linked_user_id)
    WHERE linked_user_id IS NOT NULL;
CREATE INDEX api_keys_issuer_person ON api_keys (tenant_id, issuer_person)
    WHERE issuer_person IS NOT NULL;
CREATE INDEX api_keys_issued_by ON api_keys (tenant_id, issued_by)
    WHERE issued_by IS NOT NULL;
