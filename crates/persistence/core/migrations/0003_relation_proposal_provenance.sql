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

-- The equipment basis of a proposal (FR-048): the metadata- and
-- equipment-resolution heads every session the proposal depends on had when
-- it was written; NULL when it had none. `basis_role` names why the session
-- is part of the basis: the kept source representative the accepted revision
-- carries, a proposed member, a subject, another member of a source revision,
-- or a member of a donor group the proposal retires. A session in several
-- roles is stored once, in the first of that order. `relation_proposal.accept`
-- refuses when any head moved since, or when the representative it would
-- keep is not the stamped one.
CREATE TABLE proposal_session_evidence (
    proposal_row_id INTEGER NOT NULL REFERENCES relation_proposal(row_id),
    session_row_id INTEGER NOT NULL REFERENCES session(row_id),
    resolution_row_id INTEGER REFERENCES session_metadata_resolution(row_id),
    equipment_resolution_row_id INTEGER REFERENCES session_equipment_resolution(row_id),
    basis_role TEXT NOT NULL CHECK (basis_role IN
        ('kept_representative','member','subject','source_member','donor_member')),
    PRIMARY KEY (proposal_row_id, session_row_id)
) STRICT;

CREATE TRIGGER imm_u_proposal_session_evidence BEFORE UPDATE ON proposal_session_evidence BEGIN SELECT RAISE(ABORT, 'proposal session evidence is append-only'); END;
CREATE TRIGGER imm_d_proposal_session_evidence BEFORE DELETE ON proposal_session_evidence BEGIN SELECT RAISE(ABORT, 'proposal session evidence is append-only'); END;

-- The accepted head revision of each donor group (a lineage predecessor the
-- proposal retires) when the proposal was written. `relation_proposal.accept`
-- refuses when a donor's head moved since.
CREATE TABLE proposal_donor_revision (
    proposal_row_id INTEGER NOT NULL REFERENCES relation_proposal(row_id),
    panel_group_row_id INTEGER NOT NULL REFERENCES panel_group(row_id),
    panel_revision_row_id INTEGER NOT NULL REFERENCES panel_group_revision(row_id),
    PRIMARY KEY (proposal_row_id, panel_group_row_id)
) STRICT;

CREATE TRIGGER imm_u_proposal_donor_revision BEFORE UPDATE ON proposal_donor_revision BEGIN SELECT RAISE(ABORT, 'proposal donor revision is append-only'); END;
CREATE TRIGGER imm_d_proposal_donor_revision BEFORE DELETE ON proposal_donor_revision BEGIN SELECT RAISE(ABORT, 'proposal donor revision is append-only'); END;

-- Endpoint flags of an allowed residual rotation range. A range with no row
-- here is closed at both ends, as every range written before this migration.
CREATE TABLE relation_evidence_allowed_rotation_bound (
    evidence_row_id INTEGER NOT NULL,
    ordinal INTEGER NOT NULL,
    lower_inclusive INTEGER NOT NULL CHECK (lower_inclusive IN (0, 1)),
    upper_inclusive INTEGER NOT NULL CHECK (upper_inclusive IN (0, 1)),
    PRIMARY KEY (evidence_row_id, ordinal),
    FOREIGN KEY (evidence_row_id, ordinal)
        REFERENCES relation_evidence_allowed_rotation(evidence_row_id, ordinal)
) STRICT;

CREATE TRIGGER imm_u_relation_evidence_allowed_rotation_bound BEFORE UPDATE ON relation_evidence_allowed_rotation_bound BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;
CREATE TRIGGER imm_d_relation_evidence_allowed_rotation_bound BEFORE DELETE ON relation_evidence_allowed_rotation_bound BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;
