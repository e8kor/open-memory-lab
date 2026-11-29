-- `sole_admin` and `admin_since` replayed from each tenant's admin-entry
-- events in journal order (ADR-0097 d10, d11, D29; the amendment of
-- 2026-11-28 (third); re-review finding server-new-1). 0077 counted every
-- user ever named in an admin event, so a pending admin invitation never
-- accepted, an admin entry moved to another user, and admin persons who
-- held the flag one after another each took a tenant out of `sole_admin`,
-- and an unchanged admin entry re-sent later moved its `admin_since`. This
-- replay applies the folds' own semantics to a per-entry state:
--   web.email_allowed   inserts the entry (user, admin, pending), disabled
--                       only where a contest's restoration says so;
--                       admin_since is its time when admin and accepted;
--   web.email_changed   sets user, admin and pending; admin_since is kept
--                       when the entry was admin, accepted and under the
--                       same user, else it is the change's time;
--   web.email_accepted  accepts the entry; admin_since is its time;
--   web.email_removed   deletes the entry;
--   web.user_disabled / web.user_enabled  set or clear disabled on every
--                       entry of that user;
-- and, as `fold_sole_admin` does after an allow, a change or an
-- acceptance, the tenant leaves `sole_admin` once two distinct users hold
-- an admin entry that is accepted and not disabled. The result replaces
-- the column: where 0077 cleared it wrongly it is true again. This is not
-- `sole_admin` returning (D29): no tenant the live folds took out of it
-- gets it back, since the replay of their events reaches the same step.
-- `scripts/ops/read_only_counts.sql` carries the same replay, the text
-- between its "replay:" markers identical to this one's (scripts/tests
-- asserts it), as the count `sole_admin_after_upgrade`.
-- The tenants are enumerated under 0003's startup policy, and each is read
-- under its own binding, as 0077 does.
SET LOCAL lock_timeout = '5s';

DO $$
DECLARE
    t uuid;
    replayed_st jsonb;
    replayed_sole boolean;
BEGIN
    PERFORM set_config('oml.startup_check', 'on', true);
    FOR t IN SELECT id FROM tenants ORDER BY id LOOP
        PERFORM set_config('oml.tenant_id', t::text, true);
        WITH RECURSIVE
-- replay: begin (identical in migration 0078 and scripts/ops/read_only_counts.sql)
admin_event AS (
  SELECT row_number() OVER (ORDER BY j.seq) AS n, j.event_type, j.at,
         j.payload ->> 'email_digest' AS d, j.payload ->> 'user' AS u,
         coalesce((j.payload ->> 'admin')::boolean, false) AS adm,
         coalesce((j.payload ->> 'pending')::boolean, false) AS pend,
         coalesce((j.payload ->> 'disabled')::boolean, false) AS dis
  FROM journal j
  WHERE j.tenant_id = current_setting('oml.tenant_id')::uuid
    AND j.event_type IN ('web.email_allowed', 'web.email_changed', 'web.email_accepted',
                         'web.email_removed', 'web.user_disabled', 'web.user_enabled')
), admin_replay (n, st, sole) AS (
  SELECT 0::bigint, '{}'::jsonb, true
  UNION ALL
  SELECT e.n, x.st,
         r.sole AND NOT (
           e.event_type IN ('web.email_allowed', 'web.email_changed', 'web.email_accepted')
           AND (SELECT count(DISTINCT v.value ->> 'user') FROM jsonb_each(x.st) v
                 WHERE (v.value ->> 'admin')::boolean
                   AND NOT (v.value ->> 'pending')::boolean
                   AND NOT (v.value ->> 'disabled')::boolean) >= 2)
  FROM admin_replay r
  JOIN admin_event e ON e.n = r.n + 1
  CROSS JOIN LATERAL (SELECT CASE
    WHEN e.event_type = 'web.email_allowed' THEN
      r.st || jsonb_build_object(e.d, jsonb_build_object(
        'user', e.u, 'admin', e.adm, 'pending', e.pend, 'disabled', e.dis,
        'since', CASE WHEN e.adm AND NOT e.pend THEN to_jsonb(e.at) END))
    WHEN e.event_type = 'web.email_changed' AND r.st ? e.d THEN
      r.st || jsonb_build_object(e.d, jsonb_build_object(
        'user', e.u, 'admin', e.adm, 'pending', e.pend,
        'disabled', r.st -> e.d -> 'disabled',
        'since', CASE WHEN e.adm AND NOT e.pend THEN
          CASE WHEN (r.st -> e.d ->> 'admin')::boolean
                    AND NOT (r.st -> e.d ->> 'pending')::boolean
                    AND r.st -> e.d ->> 'user' = e.u
               THEN coalesce(nullif(r.st -> e.d -> 'since', 'null'::jsonb), to_jsonb(e.at))
               ELSE to_jsonb(e.at) END END))
    WHEN e.event_type = 'web.email_accepted' AND r.st ? e.d THEN
      r.st || jsonb_build_object(e.d, (r.st -> e.d) || jsonb_build_object(
        'pending', false,
        'since', CASE WHEN (r.st -> e.d ->> 'admin')::boolean THEN to_jsonb(e.at) END))
    WHEN e.event_type = 'web.email_removed' AND e.d IS NOT NULL THEN r.st - e.d
    WHEN e.event_type IN ('web.user_disabled', 'web.user_enabled') THEN
      coalesce((SELECT jsonb_object_agg(v.key, CASE WHEN v.value ->> 'user' = e.u
                  THEN jsonb_set(v.value, '{disabled}', to_jsonb(e.event_type = 'web.user_disabled'))
                  ELSE v.value END)
                FROM jsonb_each(r.st) v), '{}'::jsonb)
    ELSE r.st END AS st) x
), admin_replayed AS (
  -- The replay's last step: each entry's state, and whether the tenant
  -- stays in sole_admin.
  SELECT st, sole FROM admin_replay ORDER BY n DESC LIMIT 1
)
-- replay: end
        SELECT r.st, r.sole INTO replayed_st, replayed_sole FROM admin_replayed r;
        UPDATE tenants SET sole_admin = replayed_sole
         WHERE id = t AND sole_admin IS DISTINCT FROM replayed_sole;
        UPDATE web_emails w
           SET admin_since = coalesce(
               (replayed_st -> ('sha256:' || encode(w.email_hash, 'hex')) ->> 'since')::timestamptz,
               w.admin_since, w.created_at)
         WHERE w.tenant_id = t AND w.admin AND w.pending_since IS NULL;
    END LOOP;
    PERFORM set_config('oml.tenant_id', '', true);
    PERFORM set_config('oml.startup_check', '', true);
END
$$;
