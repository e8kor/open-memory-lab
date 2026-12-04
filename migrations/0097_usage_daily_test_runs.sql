-- 0097_usage_daily_test_runs — the test_runs meter on the ledger (ADR-0086,
-- note of 2026-12-03; #554). account_activity.test_runs has counted each
-- account's test runs by UTC day since 0082; usage_daily.test_runs is the
-- ledger's copy of the day's count, which the day's rollup now writes.
--
-- The fill: the ledger rows already appended carry no count, since the
-- column did not exist. For each such row whose day account_activity still
-- holds (it keeps 62 days), the column takes that day's count; an older row
-- reads 0. This is the one write to an appended ledger row, made once here.
-- Forward-only: no earlier file is edited.
--
-- Run by the owner role, with oml.serving_role set as 0007 requires. The
-- fill reads and writes under each tenant's row security as 0067's does, so
-- an owner that is NOSUPERUSER NOBYPASSRLS runs it under FORCE: the tenants
-- are enumerated under 0003's startup policy and oml.tenant_id is set for
-- each before its UPDATE.
--
-- What it costs a live database: one column with a constant default, which
-- PostgreSQL adds without rewriting a row, under an ACCESS EXCLUSIVE lock
-- waited for at most 5 s; and the fill, one UPDATE per tenant joining its
-- ledger rows of the last 62 days to its activity rows, each a primary-key
-- match, the ledger holding one row a person a day.

SET LOCAL lock_timeout = '5s';

ALTER TABLE usage_daily
    ADD COLUMN test_runs bigint NOT NULL DEFAULT 0;
COMMENT ON COLUMN usage_daily.test_runs IS
    'The account''s test runs that UTC day, copied from account_activity.test_runs at the day''s '
    'rollup (ADR-0086 d5, note of 2026-12-03).';

DO $$
DECLARE
    t uuid;
BEGIN
    PERFORM set_config('oml.startup_check', 'on', true);
    FOR t IN SELECT id FROM tenants ORDER BY id LOOP
        PERFORM set_config('oml.tenant_id', t::text, true);
        UPDATE usage_daily u
           SET test_runs = a.test_runs
          FROM account_activity a
         WHERE u.tenant_id = t AND a.tenant_id = t
           AND a.user_root = u.user_root AND a.day = u.day
           AND a.test_runs > 0;
    END LOOP;
    PERFORM set_config('oml.tenant_id', '', true);
    PERFORM set_config('oml.startup_check', '', true);
END
$$;
