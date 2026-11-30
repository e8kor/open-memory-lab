-- The read-only production counts ADR-0097 d27 item 1 asks for before the
-- v0.8.6 upgrade (ADR-0097, Consequences, "Production migration"). One row
-- per tenant and count; it changes nothing: the whole script runs in one
-- READ ONLY transaction, which PostgreSQL refuses to write in, and ends in a
-- ROLLBACK. Run it with scripts/ops/read_only_counts.sh, which says how.
--
-- It runs as the database owner role, which is NOSUPERUSER NOBYPASSRLS and
-- under FORCE ROW LEVEL SECURITY reads one tenant at a time, as the serving
-- role does (ADR-0034). So it first lists the tenants under
-- oml.startup_check, the one setting the tenants table's
-- lead_startup_enumeration policy admits a list under (migration 0003), and
-- then, for each tenant, clears that setting, sets oml.tenant_id and runs
-- the counts: psql's \gexec runs each column of each row the listing
-- returns as its own statement, with no function and nothing created. SET
-- LOCAL is set_config(name, value, true): it lasts to the transaction's end.
BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY;
SET LOCAL oml.startup_check = 'on';

\echo 'count,tenant,value'

SELECT format('SET LOCAL oml.startup_check = %L', ''),
       format('SET LOCAL oml.tenant_id = %L', id),
       $counts$
-- The counts, for the tenant oml.tenant_id names.
-- key_person: the person a key acts for, as the user root's id: a user
-- key's root, an accepted link's root, or a session key's user's root.
-- node_root: the user root a node lies in, the root itself included; none
-- for a shared node. admin_event, admin_replay and admin_replayed: migration
-- 0079's replay of the admin-entry events, the text between the "replay:"
-- markers identical to the migration's (scripts/tests asserts it). Common
-- table expressions, since a READ ONLY transaction creates nothing, a
-- temporary view included.
WITH RECURSIVE key_person AS (
  SELECT k.tenant_id, k.id AS key_id, k.role, k.used_by, k.credential, k.revoked_at,
         k.link_pending_user_id,
         COALESCE(k.user_root_id, k.linked_user_id, s.id) AS person_root
  FROM api_keys k
  LEFT JOIN workspaces s
    ON k.session_for IS NOT NULL AND s.tenant_id = k.tenant_id AND s.user_root
   AND s.name = k.session_for
), node_root AS (
  SELECT w.tenant_id, w.id AS node_id, r.id AS root_id
  FROM workspaces w
  JOIN workspaces r ON r.tenant_id = w.tenant_id AND r.user_root AND w.path <@ r.path
), tenant AS (
  -- The tenant this pass reads, so a superuser or BYPASSRLS role prints each tenant once.
  SELECT id, COALESCE(name::text, id::text) AS name FROM tenants
  WHERE id = current_setting('oml.tenant_id')::uuid
),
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
-- 1. The live admin keys the first start suspends as unlinked (ADR-0097
--    d21, D27): bearer keys linked to no person, with no link awaiting
--    acceptance, not used by a service (those convert to maintenance).
SELECT 'unlinked_admin_keys' AS count, t.name AS tenant, count(kp.key_id) AS value
FROM tenant t
LEFT JOIN key_person kp
  ON kp.tenant_id = t.id AND kp.role = 'admin' AND kp.revoked_at IS NULL
 AND kp.credential = 'bearer' AND kp.used_by <> 'service'
 AND kp.person_root IS NULL AND kp.link_pending_user_id IS NULL
GROUP BY t.name
UNION ALL
-- 2. Live admin keys used by a service: the first start converts the bearer
--    ones to maintenance.
SELECT 'service_admin_keys', t.name, count(k.id)
FROM tenant t
LEFT JOIN api_keys k
  ON k.tenant_id = t.id AND k.role = 'admin' AND k.used_by = 'service' AND k.revoked_at IS NULL
GROUP BY t.name
UNION ALL
-- 3. Grants of live keys on a node inside a user root other than the
--    key's own person's: capacity grants onto <user>-review or
--    <user>-curate in another person's root among them.
SELECT 'cross_root_grants', t.name, count(g.id)
FROM tenant t
LEFT JOIN (grants g
  JOIN key_person kp ON kp.tenant_id = g.tenant_id AND kp.key_id = g.key_id
                             AND kp.revoked_at IS NULL
  JOIN node_root nr ON nr.tenant_id = g.tenant_id AND nr.node_id = g.workspace_node_id)
  ON g.tenant_id = t.id AND kp.person_root IS DISTINCT FROM nr.root_id
GROUP BY t.name
UNION ALL
-- 4. Live user keys an admin key issued for a person other than the
--    admin's own, session keys aside.
SELECT 'admin_minted_user_keys', t.name, count(k.id)
FROM tenant t
LEFT JOIN (api_keys k
  JOIN key_person issuer ON issuer.tenant_id = k.tenant_id AND issuer.key_id = k.issued_by
                                 AND issuer.role = 'admin')
  ON k.tenant_id = t.id AND k.user_root_id IS NOT NULL AND k.revoked_at IS NULL
 AND k.credential <> 'session' AND issuer.person_root IS DISTINCT FROM k.user_root_id
GROUP BY t.name
UNION ALL
-- 5. Connect codes an admin key minted for a key in a person's root.
SELECT 'admin_minted_connect_codes', t.name, count(j.seq)
FROM tenant t
LEFT JOIN (journal j
  JOIN api_keys minter ON minter.tenant_id = j.tenant_id
                      AND minter.id = (j.payload->>'issued_by_key_id')::uuid AND minter.role = 'admin'
  JOIN key_person target ON target.tenant_id = j.tenant_id
                                AND target.key_id = (j.payload->>'key_id')::uuid
                                AND target.person_root IS NOT NULL)
  ON j.tenant_id = t.id AND j.event_type = 'connection.code_issued'
GROUP BY t.name
UNION ALL
-- 6. Open admin investigations.
SELECT 'open_investigations', t.name, count(i.id)
FROM tenant t
LEFT JOIN admin_investigations i ON i.tenant_id = t.id AND i.closed_at IS NULL
GROUP BY t.name
UNION ALL
-- 7. The distinct users an admin entry event ever named (allowed, changed
--    or accepted as admin), from the journal: what 0077 counted. It is not
--    what the upgrade leaves; count 8 is.
SELECT 'admin_persons_ever', t.name, count(DISTINCT j.payload->>'user')
FROM tenant t
LEFT JOIN journal j
  ON j.tenant_id = t.id
 AND j.event_type IN ('web.email_allowed', 'web.email_changed', 'web.email_accepted')
 AND (j.payload->>'admin')::boolean
GROUP BY t.name
UNION ALL
-- 8. Whether the tenant is in sole_admin after the upgrade: 1 when no two
--    distinct users ever held accepted, undisabled admin entries at the
--    same time, replayed as migration 0079 replays it (ADR-0097 d10).
SELECT 'sole_admin_after_upgrade', t.name, (SELECT CASE WHEN sole THEN 1 ELSE 0 END FROM admin_replayed)
FROM tenant t
UNION ALL
-- 9. The trusted federation sources that stop serving federated recall at
--    the upgrade to v0.9.0: protected or frozen workspaces other than
--    universe that hold an approved claim, accept federated reads, and lie
--    in no in-progress subtree, in a tenant whose federation policy is
--    enabled; none has a published release before that upgrade (ADR-0085
--    O3, decision 20 of 2026-11-29; review finding docs-9). A tenant with
--    federation off reads 0: it served nothing federated before.
SELECT 'federation_sources_without_release', t.name, count(DISTINCT w.id)
FROM tenant t
JOIN tenants tt ON tt.id = t.id
LEFT JOIN (workspaces w
  JOIN memories m ON m.tenant_id = w.tenant_id AND m.workspace_id = w.id
                 AND m.status = 'promoted' AND m.is_tip AND NOT m.retirement)
  ON w.tenant_id = t.id AND w.status IN ('protected', 'frozen') AND w.parent_id IS NOT NULL
 AND w.accept_federated AND tt.federation_enabled
 AND NOT EXISTS (SELECT 1 FROM workspaces a
                  WHERE a.tenant_id = w.tenant_id AND w.path <@ a.path
                    AND a.mode = 'in_progress')
GROUP BY t.name
ORDER BY 1, 2
$counts$
FROM tenants
ORDER BY id
\gexec

ROLLBACK;
