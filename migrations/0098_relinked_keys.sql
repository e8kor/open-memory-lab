-- 0098_relinked_keys — a disabled person's keys pass to a successor
-- (ADR-0097, amendment of 2026-12-05, S1, S5, S6, S8; ADR-0085 R8; #603).
--
-- api_keys.relinked_seq, relinked_from, relinked_act_id: the re-link in
-- force on a key, folded from key.relinked (a linked key) and
-- key.issuer_relinked (an agent or service key the person issued): the
-- seq of that event, the departed person's user name and the relink_keys
-- act. A user key whose key.issued seq is below its issuing key's
-- relinked_seq counts as no person (S1(c)). A reversed disable of an admin
-- person clears all three (S11). Null on every existing row: no key was
-- re-linked before this migration, so there is nothing to fill.
--
-- api_keys.suspended_cause widens to `relink`, with its act: a re-linked
-- linked key authenticates nothing until the successor rotates it (S5).
-- The suspension check is replaced to admit it.
--
-- notices.kind widens to `relinked_keys`, the successor's To do notice (S8).
--
-- api_keys_link_guard (0064) admits one more change of linked_user_id: from
-- one person's root to another's in the update that records the re-link in
-- force, named by a relink_keys act the same transaction folded, and back
-- in the update that clears it, a reversed disable's return (S6, S11). Every
-- other change it refused, it still refuses.
--
-- Two indexes serve the disable's reads, a person's linked keys by
-- (tenant_id, linked_user_id) and their issued keys by
-- (tenant_id, issuer_person) (the bottleneck register's row).
--
-- Every value is derived from the journal: key.relinked,
-- key.issuer_relinked, key.suspended and notice.written rebuild it
-- (ADR-0090 d18).
--
-- No row is read or written per tenant here: three nullable columns, three
-- checks replaced, one added, and two indexes, so FORCE row security has no
-- fill to run under. What it costs a live database: the column adds take no
-- rewrite; each check is added NOT VALID and validated by one scan of its
-- table under this migration's lock, api_keys and notices holding a few rows
-- per person and per admin act; each index is built by one scan of
-- api_keys under SHARE, which reads do not wait on.

SET LOCAL lock_timeout = '5s';

ALTER TABLE api_keys
    ADD COLUMN relinked_seq bigint,
    ADD COLUMN relinked_from text,
    ADD COLUMN relinked_act_id uuid;
COMMENT ON COLUMN api_keys.relinked_seq IS
    'The seq of the key.relinked or key.issuer_relinked in force: a user key issued through this key before it counts as no person (ADR-0097 S1(c), S6).';
COMMENT ON COLUMN api_keys.relinked_from IS
    'The disabled person the key passed from to a successor, while that re-link is in force (ADR-0097 S6).';

-- lint:allow validate api_keys holds a few rows per person, so the scans under this migration's lock are short
ALTER TABLE api_keys
    ADD CONSTRAINT api_keys_relinked CHECK (
        (relinked_seq IS NULL AND relinked_from IS NULL AND relinked_act_id IS NULL)
        OR (relinked_seq IS NOT NULL AND relinked_from IS NOT NULL
            AND relinked_act_id IS NOT NULL)) NOT VALID;
ALTER TABLE api_keys VALIDATE CONSTRAINT api_keys_relinked;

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
    -- A re-link: an accepted link moves to another person's root in the
    -- update that records it, named by a relink_keys act (ADR-0097 S6) ...
    IF OLD.linked_user_id IS NOT NULL
       AND NEW.relinked_act_id IS NOT NULL
       AND NEW.relinked_seq IS DISTINCT FROM OLD.relinked_seq
       AND EXISTS (SELECT 1 FROM admin_acts a
                    WHERE a.tenant_id = OLD.tenant_id AND a.id = NEW.relinked_act_id
                      AND a.act = 'relink_keys') THEN
        RETURN NEW;
    END IF;
    -- ... and its return by a reversed disable, which clears it (S11).
    IF OLD.linked_user_id IS NOT NULL AND OLD.relinked_act_id IS NOT NULL
       AND NEW.relinked_act_id IS NULL AND NEW.relinked_seq IS NULL THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'api_keys_link_guard: a key acts for a person only once that person accepts its link'
        USING ERRCODE = 'check_violation';
END $$;

CREATE INDEX api_keys_linked_user ON api_keys (tenant_id, linked_user_id)
    WHERE linked_user_id IS NOT NULL;
CREATE INDEX api_keys_issuer_person ON api_keys (tenant_id, issuer_person)
    WHERE issuer_person IS NOT NULL;
