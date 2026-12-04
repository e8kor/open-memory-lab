-- 0089_proposals_withdrawn_or_rejected — a pending gate-list proposal or
-- ladder move ends unratified: withdrawn by its proposer's person, or
-- rejected by another person's reviewer key (ADR-0086 F1-1 of 2026-12-01;
-- ADR-0009 d3 as F1-1 amends it; review finding gates-6).
--
-- gate_lists gains ended ('withdrawn' or 'rejected'), the key that ended
-- the proposal and the seq of the event that did; a row with none is
-- pending until ratified, and a row is never both ended and ratified.
--
-- workspace_transitions.state admits 'withdrawn' and 'rejected', and the
-- row gains the key that ended it and that event's seq; an ended row has
-- both, any other has neither.
--
-- Every row is derived from the journal: workspace.gates_withdrawn,
-- workspace.gates_rejected, workspace.transition_withdrawn and
-- workspace.transition_rejected carry the proposal and the ending key
-- (ADR-0090 d18).
--
-- What it costs a live database: five nullable columns with no default,
-- each a catalog change; on workspace_transitions one CHECK replaced and
-- one added, both NOT VALID then validated under the lock_timeout over a
-- table of one row per ladder proposal; on gate_lists two CHECKs added the
-- same way; no existing row is rewritten.

SET LOCAL lock_timeout = '5s';

ALTER TABLE gate_lists ADD COLUMN ended text;
ALTER TABLE gate_lists ADD COLUMN ended_by_key_id uuid;
ALTER TABLE gate_lists ADD COLUMN ended_seq bigint;
COMMENT ON COLUMN gate_lists.ended IS
    'withdrawn or rejected: how a pending proposal ended unratified; null while pending or once ratified (ADR-0086 F1-1).';
-- lint:allow validate gate_lists holds one row per gate-list proposal and is new in this release, so the scan under this migration's lock is short
ALTER TABLE gate_lists ADD CONSTRAINT gate_lists_ended_check
    CHECK (ended IN ('withdrawn', 'rejected')
           AND ended_by_key_id IS NOT NULL AND ended_seq IS NOT NULL
           AND ratifier_key_id IS NULL
           OR ended IS NULL AND ended_by_key_id IS NULL AND ended_seq IS NULL) NOT VALID;
ALTER TABLE gate_lists VALIDATE CONSTRAINT gate_lists_ended_check;

ALTER TABLE workspace_transitions ADD COLUMN ended_by_key_id uuid;
ALTER TABLE workspace_transitions ADD COLUMN ended_seq bigint;
COMMENT ON COLUMN workspace_transitions.ended_by_key_id IS
    'The key that withdrew or rejected a pending proposal (ADR-0086 F1-1).';
-- lint:allow validate workspace_transitions holds one row per ladder proposal, a handful per workspace, so the scan under this migration's lock is short
ALTER TABLE workspace_transitions DROP CONSTRAINT workspace_transitions_state_check;
ALTER TABLE workspace_transitions ADD CONSTRAINT workspace_transitions_state_check
    CHECK (state IN ('pending', 'ratified', 'withdrawn', 'rejected')) NOT VALID;
ALTER TABLE workspace_transitions ADD CONSTRAINT workspace_transitions_ended_has_key
    CHECK ((state IN ('withdrawn', 'rejected'))
           = (ended_by_key_id IS NOT NULL AND ended_seq IS NOT NULL)) NOT VALID;
ALTER TABLE workspace_transitions VALIDATE CONSTRAINT workspace_transitions_state_check;
ALTER TABLE workspace_transitions VALIDATE CONSTRAINT workspace_transitions_ended_has_key;
