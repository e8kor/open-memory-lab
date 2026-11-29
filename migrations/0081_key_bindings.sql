-- 0081_key_bindings — what a key reads through: the tip, the latest published
-- release or a pin, resolved per workspace (ADR-0085 d5, d6, d7; #415).
--
-- api_keys.binding: the key's binding as one JSON object, `{"kind":"tip"}`,
-- `{"kind":"latest"}` or `{"kind":"pin","pins":{"<workspace id>":"<label>"}}`,
-- with `"one_person": true` on a key an admin issued at `tip` while its
-- tenant had one person (decision 4 of 2026-11-29). Set at issuance and
-- changed only by `key.binding_set`, never by the key itself (d7). Every key
-- issued before this migration keeps `tip`, today's behaviour, which the
-- column default gives it without rewriting a row (d7, "keys issued before
-- this record keep tip").
--
-- recall_events.release_id: the release a recall was served from, for a
-- release-bound key; null for a `tip` key, a fallback read, and every recall
-- recorded before it (d12, ADR-0054).
--
-- What it costs a live database: a column added with a constant default is
-- catalog-only on PostgreSQL 11 and later, so no row of api_keys is
-- rewritten; one nullable column on recall_events, catalog-only as well.

SET LOCAL lock_timeout = '5s';

ALTER TABLE api_keys ADD COLUMN binding jsonb NOT NULL DEFAULT '{"kind":"tip"}'::jsonb;
COMMENT ON COLUMN api_keys.binding IS
    'What the key reads through: tip, latest or a pin per workspace (ADR-0085 d6, d7).';

ALTER TABLE api_keys
    ADD CONSTRAINT api_keys_binding_kind
        CHECK (binding->>'kind' IN ('tip', 'latest', 'pin')) NOT VALID;
ALTER TABLE api_keys VALIDATE CONSTRAINT api_keys_binding_kind;

ALTER TABLE recall_events ADD COLUMN release_id uuid;
COMMENT ON COLUMN recall_events.release_id IS
    'The release a release-bound recall was served from; null otherwise (ADR-0085 d12).';
