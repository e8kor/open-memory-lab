-- `sole_admin` and `admin_since` replayed again from each tenant's
-- admin-entry events, now with every event whose fold writes `web_emails`
-- (ADR-0097 d10, d11, D29; the amendment of 2026-11-28 (fourth); final
-- review finding final-new-1). 0078's replay left out `web.signed_up`, which
-- the live folds apply as the insert `web.email_allowed` is
-- (MetadataFold::WebEmailAllowed, auth.rs), so an entry a person signed up
-- with and an admin later flagged was skipped by the change that flagged it,
-- and 0078 put a tenant with two live admin persons back in `sole_admin`.
-- 0078's comment, that no tenant the live folds took out of `sole_admin`
-- gets it back, is false for that case; this migration replaces its result.
-- The events and what the replay does with each, as the folds do:
--   web.email_allowed   inserts the entry (user, admin, pending), disabled
--                       only where a contest's restoration says so;
--                       admin_since is its time when admin and accepted;
--   web.signed_up       inserts the entry as web.email_allowed does: the
--                       sign-up's user, never admin, accepted, not disabled;
--   web.email_changed   sets user, admin and pending; admin_since is kept
--                       when the entry was admin, accepted and under the
--                       same user, else it is the change's time. A change to
--                       an entry no earlier event names inserts it, so a
--                       history the replay cannot read is counted, not
--                       skipped;
--   web.email_accepted  accepts the entry; admin_since is its time;
--   web.email_removed   deletes the entry;
--   web.user_disabled / web.user_enabled  set or clear disabled on every
--                       entry of that user;
-- and, as `fold_sole_admin` does after an insert, a change or an
-- acceptance, the tenant leaves `sole_admin` once two distinct users hold
-- an admin entry that is accepted and not disabled. The result replaces
-- the column, as 0078's did. `scripts/ops/read_only_counts.sql` carries the
-- same replay, the text between its "replay:" markers identical to this
-- one's, and scripts/tests asserts both that and that the replay reads
-- every event type the app seals with a fold that writes `web_emails`.
-- The tenants are enumerated under 0003's startup policy, and each is read
-- under its own binding, as 0077 and 0078 do.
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
-- replay: begin (identical in migration 0079 and scripts/ops/read_only_counts.sql)
admin_event AS (
  SELECT row_number() OVER (ORDER BY j.seq) AS n, j.event_type, j.at,
         j.payload ->> 'email_digest' AS d, j.payload ->> 'user' AS u,
         coalesce((j.payload ->> 'admin')::boolean, false) AS adm,
         coalesce((j.payload ->> 'pending')::boolean, false) AS pend,
         coalesce((j.payload ->> 'disabled')::boolean, false) AS dis
  FROM journal j
  WHERE j.tenant_id = current_setting('oml.tenant_id')::uuid
    AND j.event_type IN ('web.email_allowed', 'web.signed_up', 'web.email_changed',
                         'web.email_accepted', 'web.email_removed', 'web.user_disabled',
                         'web.user_enabled')
), admin_replay (n, st, sole) AS (
  SELECT 0::bigint, '{}'::jsonb, true
  UNION ALL
  SELECT e.n, x.st,
         r.sole AND NOT (
           e.event_type IN ('web.email_allowed', 'web.signed_up', 'web.email_changed',
                            'web.email_accepted')
           AND (SELECT count(DISTINCT v.value ->> 'user') FROM jsonb_each(x.st) v
                 WHERE (v.value ->> 'admin')::boolean
                   AND NOT (v.value ->> 'pending')::boolean
                   AND NOT (v.value ->> 'disabled')::boolean) >= 2)
  FROM admin_replay r
  JOIN admin_event e ON e.n = r.n + 1
  CROSS JOIN LATERAL (SELECT CASE
    -- An entry event that names no entry changes nothing.
    WHEN e.d IS NULL AND e.event_type NOT IN ('web.user_disabled', 'web.user_enabled')
      THEN r.st
    WHEN e.event_type = 'web.signed_up' THEN
      r.st || jsonb_build_object(e.d, jsonb_build_object(
        'user', e.u, 'admin', false, 'pending', false, 'disabled', false, 'since', null))
    WHEN e.event_type = 'web.email_allowed'
      OR (e.event_type = 'web.email_changed' AND NOT r.st ? e.d) THEN
      r.st || jsonb_build_object(e.d, jsonb_build_object(
        'user', e.u, 'admin', e.adm, 'pending', e.pend, 'disabled', e.dis,
        'since', CASE WHEN e.adm AND NOT e.pend THEN to_jsonb(e.at) END))
    WHEN e.event_type = 'web.email_changed' THEN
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
    WHEN e.event_type = 'web.email_removed' THEN r.st - e.d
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
