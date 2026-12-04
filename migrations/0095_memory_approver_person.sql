-- no-transaction
-- 0095_memory_approver_person — whether the approving verdict that
-- ratified a memory version came from a person's reviewer key, kept on its
-- row (ADR-0080 d16; #460, the follow-up of #436).
--
-- doctor's instruction_approvals counts the served instruction tips a
-- person did not approve. It read approver_used_by, the reviewing key's
-- attestation, so a used_by person key that belonged to a crew or carried
-- a profile counted as a person, though ADR-0080 d16 does not let such a
-- key approve an instruction. The verdict's fold now writes, beside
-- approver_used_by:
--
--   approver_person  true where the approving key was a person's reviewer
--                    key at the verdict (role reviewer, used_by person, no
--                    crew, no profile: oml_domain::is_person_reviewer),
--                    false where it was another key; NULL on a version
--                    never promoted and where the journal names no
--                    verdict.
--
-- The row names no key: who reviewed stays in the journal (ADR-0077 d2).
--
-- Rows promoted before this migration are filled from the journal, the
-- record, as 0044 filled approver_used_by: for each tenant under its row
-- security, each version's latest lifecycle.promote or lifecycle.supersede,
-- the review.approve it names, and that event's key, read as it stands; a
-- key's crew and profile are fixed for its life (ADR-0026 d8). A promotion
-- that names no review.approve (an admin fix's, ADR-0089) keeps the reading
-- instruction_approvals took before, approver_used_by = 'person'; a row
-- with no approval stays NULL and is counted.
--
-- What it costs a live database, stated. The file is one DO statement run
-- outside a migration transaction, `-- no-transaction`, and it commits after
-- each step, as 0061 does, so no lock outlives its own step:
--
-- 1. One nullable column with no default: a catalog change on the parent and
--    each partition under one short ACCESS EXCLUSIVE lock on memories,
--    committed before any row is read.
-- 2. Two UPDATEs per tenant under its row security, each tenant committed
--    alone: they read that tenant's promotion and approval events once and
--    rewrite each promoted row at most twice, holding ROW EXCLUSIVE on that
--    tenant's partition, so reads never wait and writes wait only for the
--    rows they touch.
--
-- They fire no search trigger, since each names its columns and none names
-- this one. Each step waits at most 5 s for its lock, then the migration
-- fails and is run again: the column is added only when missing, and a
-- backfill run twice writes what it wrote once, so a retry resumes where
-- the failure left off.

DO $$
DECLARE
    t uuid;
BEGIN
    SET LOCAL lock_timeout = '5s';
    ALTER TABLE memories ADD COLUMN IF NOT EXISTS approver_person boolean;
    COMMENT ON COLUMN memories.approver_person IS
        'Whether the approving verdict came from a person''s reviewer key: reviewer, used_by person, no crew, no profile (ADR-0080 d16; #460).';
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
           SET approver_person = v.person
          FROM (SELECT p.subject,
                       (k.role = 'reviewer' AND k.used_by = 'person'
                        AND k.crew_id IS NULL AND k.profile IS NULL) AS person
                  FROM (SELECT DISTINCT ON (r.subject) r.subject, r.verdict
                          FROM (SELECT j.seq,
                                       COALESCE(j.payload ->> 'artifact_id',
                                                j.payload ->> 'new_artifact_id')::uuid AS subject,
                                       COALESCE(j.payload ->> 'ratification_event_id',
                                                j.payload ->> 'verdict_event_id')::uuid AS verdict
                                  FROM journal j
                                 WHERE j.tenant_id = t
                                   AND j.event_type IN ('lifecycle.promote',
                                                        'lifecycle.supersede')) r
                         ORDER BY r.subject, r.seq DESC) p
                  JOIN journal a
                    ON a.tenant_id = t AND a.event_id = p.verdict
                   AND a.event_type = 'review.approve'
                  JOIN api_keys k ON k.tenant_id = t AND k.id = a.api_key_id) v
         WHERE m.tenant_id = t AND m.id = v.subject AND m.approved_at IS NOT NULL;
        UPDATE memories
           SET approver_person = (approver_used_by = 'person')
         WHERE tenant_id = t AND approver_person IS NULL
           AND approved_at IS NOT NULL AND approver_used_by IS NOT NULL;
        COMMIT;
    END LOOP;
END
$$;
