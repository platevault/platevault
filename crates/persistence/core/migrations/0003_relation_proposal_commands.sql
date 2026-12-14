-- Spec 062 relation proposal commands (bead astro_plan-sgupp).
--
-- Additive, like 0002: 0001 and 0002 shipped, so their checksums must not
-- change. Adds what `relation_proposal.list`, `.query`, `.manual.create`,
-- `.accept` and `.reject` need and the schema lacks:
--   * who created a proposal (`RelationProposal.createdBy`);
--   * the manual review a `manual_relation` proposal carries
--     (`ManualRelationReview`: relation kind, review reason, target scope).
-- A manual proposal's missing-evidence codes live on its evidence envelope
-- (`relation_evidence_missing_code`), its target IDs in `proposal_target_scope`
-- and its outputs in the `proposal_*` tables.

-- The actor that created the proposal. NULL for a proposal written before this
-- migration; the read path reports the local principal for those (the desktop
-- has one, and automatic proposals are system-created).
ALTER TABLE relation_proposal
    ADD COLUMN created_by_actor_row_id INTEGER REFERENCES spec062_actor(row_id);

-- Write-once: the creator never changes after the insert.
CREATE TRIGGER guard_u_relation_proposal_created_by BEFORE UPDATE OF created_by_actor_row_id ON relation_proposal
WHEN NEW.created_by_actor_row_id IS NOT OLD.created_by_actor_row_id
BEGIN SELECT RAISE(ABORT, 'relation proposal creator is write-once'); END;

-- One row per `manual_relation` proposal.
CREATE TABLE relation_proposal_manual_review (
    proposal_row_id INTEGER PRIMARY KEY REFERENCES relation_proposal(row_id),
    relation_kind TEXT NOT NULL CHECK (relation_kind IN (
        'panel_add','panel_replace','panel_split','panel_merge',
        'mosaic_create','mosaic_edge','mosaic_split','mosaic_merge')),
    review_reason TEXT NOT NULL CHECK (length(trim(review_reason)) > 0),
    target_scope_kind TEXT NOT NULL CHECK (target_scope_kind IN (
        'same_target','existing_cross_target','new_reviewed_cross_target')),
    -- Set for `existing_cross_target`; a new association is created on accept.
    cross_target_association_row_id INTEGER REFERENCES cross_target_association(row_id),
    -- Set for `new_reviewed_cross_target`: the purpose the association gets.
    purpose TEXT CHECK (purpose IS NULL OR length(trim(purpose)) > 0),
    created_sequence INTEGER NOT NULL REFERENCES repository_change(sequence),
    CHECK ((target_scope_kind = 'existing_cross_target') = (cross_target_association_row_id IS NOT NULL)),
    CHECK ((target_scope_kind = 'new_reviewed_cross_target') = (purpose IS NOT NULL))
) STRICT;

CREATE TRIGGER imm_d_relation_proposal_manual_review BEFORE DELETE ON relation_proposal_manual_review BEGIN SELECT RAISE(ABORT, 'manual review is append-only'); END;
CREATE TRIGGER imm_u_relation_proposal_manual_review BEFORE UPDATE ON relation_proposal_manual_review BEGIN SELECT RAISE(ABORT, 'manual review is append-only'); END;

-- Proposal pages read newest first and filter by state and kind.
CREATE INDEX ix_relation_proposal_created ON relation_proposal(created_at DESC, public_id);
