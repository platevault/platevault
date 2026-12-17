-- Spec 062 relation proposal provenance and manual relation review
-- (beads astro_plan-hdfkb, astro_plan-sgupp).
--
-- Additive, like 0002: version 1 and 2 shipped, so their checksums must not
-- change.

-- Who created the proposal. The RelationProposal DTO's `createdBy` is the
-- creating actor's canonical ID. Every proposal written since this migration
-- carries one; a row that predates it has NULL and reads as the local actor.
ALTER TABLE relation_proposal
    ADD COLUMN created_by_actor_row_id INTEGER REFERENCES spec062_actor(row_id);

-- The review a user wrote for a `manual_relation` proposal. The target set
-- goes in `proposal_target_scope`; the missing-evidence disclosure is the
-- proposal envelope's `relation_evidence_missing_code` rows.
CREATE TABLE relation_proposal_manual_review (
    proposal_row_id INTEGER PRIMARY KEY REFERENCES relation_proposal(row_id),
    relation_kind TEXT NOT NULL CHECK (relation_kind IN
        ('panel_add','panel_replace','panel_split','panel_merge',
         'mosaic_create','mosaic_edge','mosaic_split','mosaic_merge')),
    review_reason TEXT NOT NULL CHECK (length(trim(review_reason)) > 0),
    scope_kind TEXT NOT NULL CHECK (scope_kind IN
        ('same_target','existing_cross_target','new_reviewed_cross_target')),
    cross_target_association_row_id INTEGER REFERENCES cross_target_association(row_id),
    purpose TEXT CHECK (purpose IS NULL OR length(trim(purpose)) > 0),
    created_sequence INTEGER NOT NULL REFERENCES repository_change(sequence),
    CHECK ((scope_kind = 'existing_cross_target') = (cross_target_association_row_id IS NOT NULL)),
    CHECK ((scope_kind = 'new_reviewed_cross_target') = (purpose IS NOT NULL))
) STRICT;

-- A proposal's author and review never change once written.
CREATE TRIGGER guard_u_relation_proposal_created_by BEFORE UPDATE OF created_by_actor_row_id ON relation_proposal
WHEN NEW.created_by_actor_row_id IS NOT OLD.created_by_actor_row_id
BEGIN SELECT RAISE(ABORT, 'relation proposal author is write-once'); END;

CREATE TRIGGER imm_u_relation_proposal_manual_review BEFORE UPDATE ON relation_proposal_manual_review BEGIN SELECT RAISE(ABORT, 'relation proposal review is append-only'); END;
CREATE TRIGGER imm_d_relation_proposal_manual_review BEFORE DELETE ON relation_proposal_manual_review BEGIN SELECT RAISE(ABORT, 'relation proposal review is append-only'); END;
