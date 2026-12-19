-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Calibration inputs (spec 068): master adoption reviews and operations, and
-- adopted masters. Raw sets, detected candidates and evaluations are computed on
-- read and never stored. Structured values are shared-model JSON.

-- A durable adoption review; it writes no file. The source is an indexed asset
-- or, once 070 lands, a RES output.
CREATE TABLE IF NOT EXISTS adoption_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    state TEXT NOT NULL CHECK (state IN ('open', 'adopted')),
    source_asset_id TEXT REFERENCES assets (id),
    source TEXT NOT NULL,
    classification TEXT NOT NULL,
    observed TEXT NOT NULL,
    origin TEXT NOT NULL,
    destination_location_id TEXT NOT NULL REFERENCES locations (id),
    destination_path_key BLOB NOT NULL,
    created_at TEXT NOT NULL,
    spent_at TEXT
) STRICT;
-- `spent_at`, version 38 (CAL-AC-09): when an operation of this review failed
-- because the source changed. Set once, in the transaction that records that
-- failure, and never cleared: a spent review starts no operation again.
CREATE INDEX IF NOT EXISTS adoption_reviews_source ON adoption_reviews (source_asset_id)
    WHERE source_asset_id IS NOT NULL;

-- A master copied into a Calibration location and verified there. The source's
-- catalog corrections are not carried (R16).
CREATE TABLE IF NOT EXISTS adopted_masters (
    id TEXT PRIMARY KEY NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    kind TEXT NOT NULL CHECK (kind IN ('bias', 'dark', 'flat')),
    location_id TEXT NOT NULL REFERENCES locations (id),
    path_key BLOB NOT NULL,
    fingerprint TEXT NOT NULL,
    content_sha256 TEXT NOT NULL CHECK (length(content_sha256) = 64),
    classification TEXT NOT NULL,
    observed TEXT NOT NULL,
    review_id TEXT NOT NULL UNIQUE REFERENCES adoption_reviews (id),
    source_asset_id TEXT REFERENCES assets (id),
    provenance TEXT NOT NULL,
    adopted_at TEXT NOT NULL,
    -- F4 (LIB-FR-26, D-W104): the physical camera a master was taken with,
    -- by model while the rigs hold one camera of it, or confirmed at import.
    camera_id TEXT REFERENCES cameras (id),
    camera_basis TEXT CHECK (camera_basis IN ('model', 'confirmed')),
    -- Version 28 (CAL-FR-16): when the user hid the master; NULL while it is in use.
    hidden_at TEXT,
    UNIQUE (location_id, path_key),
    CHECK ((camera_id IS NULL) = (camera_basis IS NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS adopted_masters_source ON adopted_masters (source_asset_id)
    WHERE source_asset_id IS NOT NULL;

-- The camera the user named for a digest whose handling records chose different
-- cameras (CAL-FR-05, astro_plan-m3ikd). Append-only: a newer row (higher seq)
-- supersedes an older one, and no row is edited or deleted. `answered` is the
-- JSON list of the records that chose a camera when it was made; the decision
-- stands for those, and a record made later chooses its own camera. Additive:
-- no version bump, as IF NOT EXISTS creates it in any current catalog.
CREATE TABLE IF NOT EXISTS master_camera_decisions (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    content_sha256 TEXT NOT NULL CHECK (length(content_sha256) = 64),
    camera_id TEXT NOT NULL,
    answered TEXT NOT NULL,
    decided_at TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS master_camera_decisions_digest
    ON master_camera_decisions (content_sha256, seq);
CREATE TRIGGER IF NOT EXISTS master_camera_decisions_no_update
    BEFORE UPDATE ON master_camera_decisions
    BEGIN SELECT RAISE(ABORT, 'master camera decisions are append-only'); END;
CREATE TRIGGER IF NOT EXISTS master_camera_decisions_no_delete
    BEFORE DELETE ON master_camera_decisions
    BEGIN SELECT RAISE(ABORT, 'master camera decisions are append-only'); END;

-- Dated versions of a library master (CAL-FR-14): each row makes an adopted
-- master a version of the record `master_id`, which is never itself a
-- version. A master in no row is a record of one version. Pins name the
-- version, so adding one moves no session.
CREATE TABLE IF NOT EXISTS adopted_master_versions (
    version_id TEXT PRIMARY KEY NOT NULL REFERENCES adopted_masters (id),
    master_id TEXT NOT NULL REFERENCES adopted_masters (id),
    added_at TEXT NOT NULL,
    CHECK (version_id <> master_id)
) STRICT;
CREATE INDEX IF NOT EXISTS adopted_master_versions_master
    ON adopted_master_versions (master_id);

-- One confirmation of a review; each lifecycle phase commits before the next
-- file effect. At most one operation of a review runs at a time.
CREATE TABLE IF NOT EXISTS adoption_operations (
    id TEXT PRIMARY KEY NOT NULL,
    review_id TEXT NOT NULL REFERENCES adoption_reviews (id),
    state TEXT NOT NULL CHECK (state IN ('running', 'completed', 'failed', 'interrupted')),
    phase TEXT NOT NULL CHECK (phase IN
        ('intent', 'temp_created', 'copied', 'installed', 'verified', 'registered')),
    temporary TEXT,
    installed TEXT,
    error TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    master_id TEXT REFERENCES adopted_masters (id),
    CHECK ((state = 'completed') = (master_id IS NOT NULL)),
    CHECK ((state = 'running') = (finished_at IS NULL))
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS adoption_operations_one_running
    ON adoption_operations (review_id) WHERE state = 'running';

-- Version 38 (CAL-FR-07, STO-FR-05): each Move to Trash of the unregistered
-- copy an adoption left at its destination. `moving` commits before the OS
-- Trash is asked and holds the destination: no adoption starts there while
-- it is moving, and it is not admitted while one runs there. `outcome` is
-- model `OwnCopyTrashOutcome` JSON: moved, refused or failed with a reason.
-- Opening the catalog settles a `moving` attempt failed (interrupted).
CREATE TABLE IF NOT EXISTS own_copy_trash_attempts (
    id TEXT PRIMARY KEY NOT NULL,
    operation_id TEXT NOT NULL REFERENCES adoption_operations (id),
    location_id TEXT NOT NULL REFERENCES locations (id),
    path_key BLOB NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('moving', 'moved', 'refused', 'failed')),
    outcome TEXT CHECK (outcome IS NULL OR json_valid(outcome)),
    started_at TEXT NOT NULL,
    finished_at TEXT,
    CHECK ((state = 'moving') = (finished_at IS NULL)),
    CHECK ((state = 'moving') = (outcome IS NULL))
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS own_copy_trash_attempts_one_moving
    ON own_copy_trash_attempts (location_id, path_key) WHERE state = 'moving';
CREATE INDEX IF NOT EXISTS own_copy_trash_attempts_operation
    ON own_copy_trash_attempts (operation_id);

-- One calibration process per raw calibration session (J36 P-CAL3,
-- astro-plan-1dhpb): Stack, Detect, Import, Register and Raws with each
-- step's state, as model `CalibrationProcess` JSON. Written step by step, so
-- a relaunch resumes at the first step that is not done.
CREATE TABLE IF NOT EXISTS calibration_processes (
    id TEXT PRIMARY KEY NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    session_id TEXT NOT NULL UNIQUE REFERENCES sessions (id),
    process TEXT NOT NULL CHECK (json_valid(process)),
    updated_at TEXT NOT NULL
) STRICT;
