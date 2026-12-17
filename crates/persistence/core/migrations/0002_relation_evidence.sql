-- Spec 062 relation evidence envelopes and the links that point at them
-- (beads astro_plan-ucpii and astro_plan-sgupp).
--
-- This migration is additive. Version 1 shipped in the public v0.7.0 release
-- candidates, so its checksum must not change: every schema change after it
-- goes in a new numbered file like this one.
--
-- SQLite cannot add a UNIQUE column with ALTER TABLE, so each link's
-- uniqueness is a unique index. A unique index allows many NULLs, which is
-- what a link that is not stored yet needs.

-- One immutable evidence envelope per proposal, panel revision, mosaic
-- revision or mosaic edge (data-model.md, RelationEvidence).
CREATE TABLE relation_evidence (
    row_id INTEGER PRIMARY KEY,
    public_id TEXT NOT NULL UNIQUE,
    target_compatibility TEXT NOT NULL
        CHECK (target_compatibility IN ('same_target','reviewed_cross_target','incompatible')),
    parity TEXT NOT NULL CHECK (parity IN ('match','mismatch','unknown')),
    acquisition_geometry TEXT NOT NULL
        CHECK (acquisition_geometry IN ('compatible','incompatible','unknown')),
    equipment TEXT NOT NULL CHECK (equipment IN ('compatible','incompatible','unknown')),
    footprint_coverage_ppm INTEGER CHECK (footprint_coverage_ppm BETWEEN 0 AND 1000000),
    centre_separation_ppm INTEGER CHECK (centre_separation_ppm >= 0),
    residual_sky_rotation_udeg INTEGER,
    settings_revision_row_id INTEGER NOT NULL REFERENCES matching_settings_revision(row_id),
    input_digest TEXT NOT NULL,
    created_sequence INTEGER NOT NULL REFERENCES repository_change(sequence),
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE relation_evidence_missing_code (
    evidence_row_id INTEGER NOT NULL REFERENCES relation_evidence(row_id),
    ordinal INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 99),
    code TEXT NOT NULL,
    created_sequence INTEGER NOT NULL REFERENCES repository_change(sequence),
    PRIMARY KEY (evidence_row_id, ordinal)
) STRICT;

CREATE TABLE relation_evidence_allowed_rotation (
    evidence_row_id INTEGER NOT NULL REFERENCES relation_evidence(row_id),
    ordinal INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 15),
    lower_udeg INTEGER NOT NULL,
    upper_udeg INTEGER NOT NULL,
    created_sequence INTEGER NOT NULL REFERENCES repository_change(sequence),
    PRIMARY KEY (evidence_row_id, ordinal),
    CHECK (lower_udeg <= upper_udeg)
) STRICT;

CREATE TABLE relation_evidence_measurement (
    evidence_row_id INTEGER NOT NULL REFERENCES relation_evidence(row_id),
    ordinal INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 99),
    measurement_key TEXT NOT NULL,
    measured_value_micro INTEGER NOT NULL,
    unit TEXT NOT NULL,
    comparison TEXT NOT NULL CHECK (comparison IN ('lt','lte','eq','gte','gt')),
    threshold_value_micro INTEGER NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('pass','fail')),
    source_evidence_digest TEXT NOT NULL,
    created_sequence INTEGER NOT NULL REFERENCES repository_change(sequence),
    PRIMARY KEY (evidence_row_id, ordinal),
    UNIQUE (evidence_row_id, measurement_key)
) STRICT;

-- ucpii: panel and mosaic revisions record the matching-settings revision
-- they were accepted under and the envelope that justified them; a mosaic
-- edge records its envelope. Every link is nullable: the ingestion singleton
-- panel revision has no proposal and no envelope.
ALTER TABLE panel_group_revision
    ADD COLUMN representative_evidence_row_id INTEGER REFERENCES relation_evidence(row_id);
ALTER TABLE panel_group_revision
    ADD COLUMN matching_settings_revision_row_id INTEGER REFERENCES matching_settings_revision(row_id);
ALTER TABLE mosaic_revision
    ADD COLUMN captured_union_evidence_row_id INTEGER REFERENCES relation_evidence(row_id);
ALTER TABLE mosaic_revision
    ADD COLUMN matching_settings_revision_row_id INTEGER REFERENCES matching_settings_revision(row_id);
ALTER TABLE mosaic_edge_evidence
    ADD COLUMN evidence_row_id INTEGER REFERENCES relation_evidence(row_id);

-- sgupp: a proposal points at its envelope.
ALTER TABLE relation_proposal
    ADD COLUMN evidence_row_id INTEGER REFERENCES relation_evidence(row_id);

CREATE UNIQUE INDEX ux_panel_group_revision_representative_evidence
    ON panel_group_revision(representative_evidence_row_id);
CREATE UNIQUE INDEX ux_mosaic_revision_captured_union_evidence
    ON mosaic_revision(captured_union_evidence_row_id);
CREATE UNIQUE INDEX ux_mosaic_edge_evidence_evidence
    ON mosaic_edge_evidence(evidence_row_id);
CREATE UNIQUE INDEX ux_relation_proposal_evidence
    ON relation_proposal(evidence_row_id);

-- Envelopes and their children are append-only.
CREATE TRIGGER imm_d_relation_evidence BEFORE DELETE ON relation_evidence BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;
CREATE TRIGGER imm_u_relation_evidence BEFORE UPDATE ON relation_evidence BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;
CREATE TRIGGER imm_d_relation_evidence_missing_code BEFORE DELETE ON relation_evidence_missing_code BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;
CREATE TRIGGER imm_u_relation_evidence_missing_code BEFORE UPDATE ON relation_evidence_missing_code BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;
CREATE TRIGGER imm_d_relation_evidence_allowed_rotation BEFORE DELETE ON relation_evidence_allowed_rotation BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;
CREATE TRIGGER imm_u_relation_evidence_allowed_rotation BEFORE UPDATE ON relation_evidence_allowed_rotation BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;
CREATE TRIGGER imm_d_relation_evidence_measurement BEFORE DELETE ON relation_evidence_measurement BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;
CREATE TRIGGER imm_u_relation_evidence_measurement BEFORE UPDATE ON relation_evidence_measurement BEGIN SELECT RAISE(ABORT, 'relation evidence is append-only'); END;

-- A proposal's envelope is written with the proposal and never changes;
-- the decision update keeps it.
CREATE TRIGGER guard_u_relation_proposal_evidence BEFORE UPDATE OF evidence_row_id ON relation_proposal
WHEN NEW.evidence_row_id IS NOT OLD.evidence_row_id
BEGIN SELECT RAISE(ABORT, 'relation proposal evidence is write-once'); END;
