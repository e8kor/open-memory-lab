-- 0099_journal_verified — the journal verification checkpoint (ADR-0002
-- d7j, decided by the operator on 2026-12-06; #604).
--
-- journal_verified: at most one row per tenant, naming the prefix of its
-- chain a check last verified: seq 1 to seq, ending at head_hash, under the
-- key in force at each seq, with no former name the map whose digest is
-- names_map leaves unmapped. sig is the lead's Ed25519 signature, by the key
-- it held (signer_key_id, its fingerprint), over
-- oml-chain-verified/1:<tenant_id>:<seq>:<head_hash hex>:<names_map>. Every
-- start's chain check, the fork check, the check before a rotation and the
-- former-name read resume from the row the lead trusts, so a start's time
-- follows the events written since.
--
-- The row is not an event: it seals nothing on a chain, and the lead writes
-- it while writes are closed. A start, a pre-flight or a full run that finds
-- a chain failing at seq s deletes the tenant's row at s or above, so the
-- serving role holds DELETE. The table is excluded from the twin (ADR-0090
-- d4): a rebuilt database has no checkpoint, and its first start verifies
-- every chain in full. A dump carries its rows.
--
-- journal_rotations: a partial index on each chain's
-- system.signing_key_rotated events. A check that resumes from a checkpoint
-- reads the key in force at each seq it verifies from the chain's rotations
-- (d7a), and this index reads them without reading the prefix.
--
-- What it costs a live database: one new, empty table, and the partial
-- index, built by one read of journal under a SHARE lock that holds writes
-- while it builds (the lead migrates before it serves); no row is
-- rewritten.

SET LOCAL lock_timeout = '5s';

CREATE TABLE journal_verified (
    tenant_id uuid PRIMARY KEY REFERENCES tenants (id),
    seq bigint NOT NULL CHECK (seq >= 1),
    head_hash bytea NOT NULL CHECK (octet_length(head_hash) = 32),
    names_map text NOT NULL,
    signer_key_id text NOT NULL,
    sig bytea NOT NULL CHECK (octet_length(sig) = 64),
    verified_at timestamptz NOT NULL DEFAULT now()
);
COMMENT ON TABLE journal_verified IS
    'Per tenant, the prefix of its chain a check last verified, signed by the lead: each start resumes its chain check from it (ADR-0002, the verification checkpoint).';

CREATE INDEX journal_rotations ON journal (tenant_id, seq)
    WHERE event_type = 'system.signing_key_rotated';

ALTER TABLE journal_verified ENABLE ROW LEVEL SECURITY;
ALTER TABLE journal_verified FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON journal_verified
    USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid);

DO $$
BEGIN
    EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON journal_verified TO %I',
                   current_setting('oml.serving_role'));
END $$;
