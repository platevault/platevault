-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
-- A version 42 catalog, as main created it at 865e177f6: the schema modules of
-- crates/persistence/library/src/lib.rs at that commit, joined in SCHEMA order.
-- Generated, never edited: tests/support upgrades from it.

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Clean PlateVault library catalog (spec 064). No legacy schema is imported.
-- Paths are lossless native keys: one encoding byte (0 unix bytes, 1 UTF-16LE)
-- followed by the payload. Structured evidence is JSON of the shared model.

CREATE TABLE IF NOT EXISTS catalog_meta (
    key TEXT PRIMARY KEY NOT NULL,
    value INTEGER NOT NULL
) STRICT;

INSERT OR IGNORE INTO catalog_meta (key, value) VALUES ('schema_version', 42);
INSERT OR IGNORE INTO catalog_meta (key, value) VALUES ('grouping_revision', 0);
INSERT OR IGNORE INTO catalog_meta (key, value) VALUES ('scan_sequence', 0);
INSERT OR IGNORE INTO catalog_meta (key, value) VALUES ('target_generation', 0);

CREATE TABLE IF NOT EXISTS locations (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    path_key BLOB NOT NULL,
    role TEXT NOT NULL,
    identity TEXT NOT NULL,
    volume_filesystem TEXT NOT NULL,
    volume_stable_id TEXT NOT NULL,
    decision_revision INTEGER NOT NULL CHECK (decision_revision > 0),
    availability TEXT NOT NULL,
    last_observed_at TEXT,
    unavailable_reason TEXT,
    unavailable_at TEXT,
    -- Retired through a reviewed Retire location: history only, never reselected,
    -- rescanned or remapped, and no longer an overlap for registration.
    lifecycle TEXT NOT NULL DEFAULT 'active' CHECK (lifecycle IN ('active', 'retired')),
    -- The kind of volume the root was registered on (LIB-FR-01). While a network
    -- location's share is unmounted it reads Offline, never Missing (LIB-FR-19).
    volume_kind TEXT NOT NULL CHECK (volume_kind IN ('local', 'removable', 'network')),
    -- When the location's unfinished rehash of decided assets (D19) began; NULL
    -- once a scan reached its end over the whole location, or over a subtree
    -- with no asset left pending. Until then every scan resumes that rehash,
    -- even with no asset left pending: what it completed since then is kept and
    -- only the remaining files are hashed (LIB-FR-19).
    rehash_started_at TEXT,
    created_at TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS locations_volume ON locations (volume_filesystem, volume_stable_id);

CREATE TABLE IF NOT EXISTS scan_operations (
    id TEXT PRIMARY KEY NOT NULL,
    location_id TEXT NOT NULL REFERENCES locations (id),
    scope_key BLOB NOT NULL,
    state TEXT NOT NULL,
    root_identity TEXT NOT NULL,
    location_revision INTEGER NOT NULL,
    progress TEXT NOT NULL,
    complete_scopes TEXT NOT NULL,
    incomplete_scopes TEXT NOT NULL,
    identity_verified INTEGER NOT NULL CHECK (identity_verified IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision > 0),
    -- Set once the operation's first readable pass marked decided assets pending.
    verification_armed INTEGER NOT NULL DEFAULT 0 CHECK (verification_armed IN (0, 1)),
    sequence INTEGER NOT NULL UNIQUE,
    started_at TEXT NOT NULL,
    finished_at TEXT
) STRICT;

CREATE INDEX IF NOT EXISTS scan_operations_location ON scan_operations (location_id, sequence);

CREATE UNIQUE INDEX IF NOT EXISTS scan_operations_one_running
    ON scan_operations (location_id) WHERE state = 'running';

CREATE TABLE IF NOT EXISTS scan_issues (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    operation_id TEXT NOT NULL REFERENCES scan_operations (id),
    path_key BLOB NOT NULL,
    reason TEXT NOT NULL,
    availability TEXT NOT NULL,
    -- item: a file or folder that could not be read; note: why the operation
    -- stopped or was limited; interrupted: the note a restart writes.
    kind TEXT NOT NULL CHECK (kind IN ('item', 'note', 'interrupted'))
) STRICT;

CREATE INDEX IF NOT EXISTS scan_issues_operation ON scan_issues (operation_id, id);

CREATE TABLE IF NOT EXISTS session_lineage (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    correction_id TEXT NOT NULL,
    cause TEXT NOT NULL CHECK (cause IN ('correction', 'scan')),
    grouping_revision INTEGER NOT NULL,
    predecessors TEXT NOT NULL,
    successors TEXT NOT NULL,
    moved_assets TEXT NOT NULL,
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY NOT NULL,
    capture_key TEXT NOT NULL,
    grouping_revision INTEGER NOT NULL,
    decision_revision INTEGER NOT NULL,
    provisional TEXT NOT NULL,
    date_basis TEXT,
    -- The framing intake split a light session by (D-W107), with the split
    -- limits in force at its intake, as model `SessionFraming` JSON; NULL
    -- without pointing and for other frame types.
    framing TEXT CHECK (framing IS NULL OR json_valid(framing)),
    superseded_by INTEGER REFERENCES session_lineage (id),
    created_at TEXT NOT NULL,
    -- The user's name and notes (LIB-FR-28); a NULL name reads as the derived
    -- label and NULL notes as none. A regroup carries both to the successor
    -- holding the first frame.
    name TEXT CHECK (name IS NULL OR length(trim(name)) > 0),
    notes TEXT
) STRICT;

CREATE INDEX IF NOT EXISTS sessions_current_key ON sessions (capture_key) WHERE superseded_by IS NULL;

CREATE TABLE IF NOT EXISTS lineage_sessions (
    lineage_id INTEGER NOT NULL REFERENCES session_lineage (id),
    session_id TEXT NOT NULL REFERENCES sessions (id),
    role TEXT NOT NULL CHECK (role IN ('predecessor', 'successor')),
    PRIMARY KEY (lineage_id, session_id, role)
) STRICT;

CREATE INDEX IF NOT EXISTS lineage_sessions_session ON lineage_sessions (session_id);

CREATE TABLE IF NOT EXISTS assets (
    id TEXT PRIMARY KEY NOT NULL,
    location_id TEXT NOT NULL REFERENCES locations (id),
    path_key BLOB NOT NULL,
    fingerprint TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    modified_ns TEXT NOT NULL,
    format TEXT NOT NULL,
    availability TEXT NOT NULL,
    observed TEXT NOT NULL,
    effective TEXT NOT NULL,
    observation_revision INTEGER NOT NULL CHECK (observation_revision > 0),
    decision_revision INTEGER NOT NULL CHECK (decision_revision >= 0),
    quality TEXT NOT NULL,
    quality_basis TEXT,
    -- A decided asset, or a copy carrying a decided copy's digest, whose rehash in
    -- the latest readable scan has not finished.
    verification_pending INTEGER NOT NULL DEFAULT 0 CHECK (verification_pending IN (0, 1)),
    last_observed_at TEXT NOT NULL,
    -- When the current bytes were last hashed against this record (D19): totals
    -- count decisions as of this verification and never rehash to display.
    last_verified_at TEXT,
    last_operation_id TEXT REFERENCES scan_operations (id),
    session_id TEXT REFERENCES sessions (id),
    -- Derived from the recorded observation; never written directly.
    content_sha256 TEXT GENERATED ALWAYS AS (json_extract(fingerprint, '$.contentSha256')) VIRTUAL,
    capture_start TEXT GENERATED ALWAYS AS (
        coalesce(json_extract(effective, '$.dateObs'), json_extract(effective, '$.dateLocal'))
    ) VIRTUAL,
    UNIQUE (location_id, path_key)
) STRICT;

CREATE INDEX IF NOT EXISTS assets_session ON assets (session_id);
CREATE INDEX IF NOT EXISTS assets_size_mtime ON assets (location_id, size_bytes, modified_ns);
-- D16 logical captures: copies by digest, and duplicate candidates by session,
-- size and known capture start.
CREATE INDEX IF NOT EXISTS assets_content ON assets (content_sha256);
CREATE INDEX IF NOT EXISTS assets_session_size_start
    ON assets (session_id, size_bytes, capture_start, location_id);
CREATE INDEX IF NOT EXISTS assets_pending ON assets (location_id) WHERE verification_pending = 1;

-- Every asset except Trashed ones (LIB-FR-18), with every assets column: the one
-- predicate a query or total reads instead of assets to leave Trashed frames out.
CREATE VIEW IF NOT EXISTS live_assets AS
    SELECT * FROM assets WHERE availability <> 'trashed';

-- Recorded proof that two copies in different locations are one logical capture
-- (D16): they were byte-identical when one of them diverged, or they were an
-- unambiguous duplicate-candidate pair. Joins never rest on a bare size/start match.
CREATE TABLE IF NOT EXISTS copy_links (
    left_id TEXT NOT NULL REFERENCES assets (id),
    right_id TEXT NOT NULL REFERENCES assets (id),
    cause TEXT NOT NULL CHECK (cause IN ('identical', 'candidate')),
    PRIMARY KEY (left_id, right_id),
    CHECK (left_id < right_id)
) STRICT;

CREATE INDEX IF NOT EXISTS copy_links_right ON copy_links (right_id);

CREATE TABLE IF NOT EXISTS session_members (
    session_id TEXT NOT NULL REFERENCES sessions (id),
    asset_id TEXT NOT NULL REFERENCES assets (id),
    PRIMARY KEY (session_id, asset_id)
) STRICT;

CREATE INDEX IF NOT EXISTS session_members_asset ON session_members (asset_id);

-- Original header evidence per observation sequence; never rewritten.
CREATE TABLE IF NOT EXISTS observations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    asset_id TEXT NOT NULL REFERENCES assets (id),
    operation_id TEXT NOT NULL REFERENCES scan_operations (id),
    sequence INTEGER NOT NULL,
    fingerprint TEXT NOT NULL,
    format TEXT NOT NULL,
    metadata TEXT NOT NULL,
    observed_at TEXT NOT NULL,
    UNIQUE (asset_id, sequence)
) STRICT;

-- Manual catalog corrections; the latest row per (asset, field) is effective.
-- `source` says who decided the value (spec 053 FR-010): the user's own edit,
-- or the user's explicit accept of a measured frame-type suggestion.
-- `confidence` is the suggestion's persisted confidence in [0, 1], set exactly
-- for a heuristic_suggestion. Both come last, as version 38 added them, so an
-- upgraded table has the same columns.
CREATE TABLE IF NOT EXISTS corrections (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    correction_id TEXT NOT NULL,
    asset_id TEXT NOT NULL REFERENCES assets (id),
    field TEXT NOT NULL CHECK (field <> 'raw'),
    value TEXT NOT NULL,
    decision_revision INTEGER NOT NULL,
    observation_basis TEXT NOT NULL,
    created_at TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'manual_override'
        CHECK (source IN ('manual_override', 'heuristic_suggestion')),
    confidence REAL CHECK (
        (confidence IS NULL) = (source <> 'heuristic_suggestion')
        AND (confidence IS NULL OR (confidence >= 0 AND confidence <= 1))
    )
) STRICT;

CREATE INDEX IF NOT EXISTS corrections_asset ON corrections (asset_id, field, id);

-- Durable reviewed correction plans; confirmation is single-use and re-validates.
CREATE TABLE IF NOT EXISTS correction_previews (
    id TEXT PRIMARY KEY NOT NULL,
    expected TEXT NOT NULL,
    corrections TEXT NOT NULL,
    proposal TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'confirmed')),
    correction_id TEXT,
    created_at TEXT NOT NULL,
    confirmed_at TEXT
) STRICT;

CREATE TABLE IF NOT EXISTS quality_decisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    asset_id TEXT NOT NULL REFERENCES assets (id),
    quality TEXT NOT NULL,
    basis TEXT,
    decision_revision INTEGER NOT NULL,
    decided_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS targets (
    id TEXT PRIMARY KEY NOT NULL,
    designation TEXT NOT NULL CHECK (length(trim(designation)) > 0),
    common_name TEXT,
    object_type TEXT NOT NULL,
    ra_deg REAL,
    dec_deg REAL,
    frame TEXT,
    provenance TEXT NOT NULL,
    provider_id TEXT,
    decision_revision INTEGER NOT NULL CHECK (decision_revision > 0),
    updated_at TEXT NOT NULL,
    -- Angular size (version 33): the major axis, then the optional minor axis
    -- and position angle; all NULL when the extent is unknown.
    size_major_arcmin REAL,
    size_minor_arcmin REAL,
    size_pa_deg REAL,
    CHECK ((ra_deg IS NULL) = (dec_deg IS NULL) AND (ra_deg IS NULL) = (frame IS NULL))
) STRICT;

CREATE INDEX IF NOT EXISTS targets_dec ON targets (dec_deg);

CREATE TABLE IF NOT EXISTS target_aliases (
    target_id TEXT NOT NULL REFERENCES targets (id) ON DELETE CASCADE,
    normalized TEXT NOT NULL CHECK (length(normalized) > 0),
    text TEXT NOT NULL,
    kind TEXT NOT NULL,
    provenance TEXT NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY (target_id, normalized)
) STRICT;

CREATE INDEX IF NOT EXISTS target_aliases_key ON target_aliases (normalized);

CREATE TABLE IF NOT EXISTS equipment (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    camera TEXT,
    telescope TEXT,
    focal_length_mm REAL,
    pixel_size_um REAL,
    sensor_width_px INTEGER CHECK (sensor_width_px > 0),
    sensor_height_px INTEGER CHECK (sensor_height_px > 0),
    -- Mono or OSC comes from the camera; NULL while unknown.
    color_kind TEXT CHECK (color_kind IN ('mono', 'osc')),
    state TEXT NOT NULL,
    provenance TEXT NOT NULL,
    decision_revision INTEGER NOT NULL CHECK (decision_revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS associations (
    session_id TEXT NOT NULL REFERENCES sessions (id),
    kind TEXT NOT NULL CHECK (kind IN ('target', 'equipment')),
    target_id TEXT REFERENCES targets (id),
    equipment_id TEXT REFERENCES equipment (id),
    state TEXT NOT NULL,
    evidence TEXT NOT NULL,
    provenance TEXT NOT NULL,
    observation_basis TEXT NOT NULL,
    decision_revision INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    -- JSON of the automatic record a user confirmation replaced; NULL otherwise.
    recorded TEXT,
    PRIMARY KEY (session_id, kind),
    CHECK (kind = 'target' OR target_id IS NULL),
    CHECK (kind = 'equipment' OR equipment_id IS NULL)
) STRICT;

CREATE INDEX IF NOT EXISTS associations_target ON associations (target_id) WHERE target_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS remap_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    location_id TEXT NOT NULL REFERENCES locations (id),
    expected_revision INTEGER NOT NULL,
    proposed_root BLOB NOT NULL,
    proposed_identity TEXT NOT NULL,
    proposed_volume_kind TEXT NOT NULL
        CHECK (proposed_volume_kind IN ('local', 'removable', 'network')),
    items TEXT NOT NULL,
    blocked TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('reviewed', 'applied')),
    created_at TEXT NOT NULL,
    applied_at TEXT
) STRICT;

-- Durable Retire location reviews; confirmation is single-use and re-reads every
-- reference the review names.
CREATE TABLE IF NOT EXISTS retire_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    location_id TEXT NOT NULL REFERENCES locations (id),
    expected_revision INTEGER NOT NULL,
    review TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('reviewed', 'applied')),
    created_at TEXT NOT NULL,
    applied_at TEXT
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Naming templates (spec 071 STO-IMP-FR-07): one row per overridden frame
-- type. A type at its built-in default has no row; Restore defaults deletes
-- them all. Templates are validated by the application before they are stored
-- and again whenever they are resolved.

CREATE TABLE IF NOT EXISTS naming_templates (
    frame_type TEXT PRIMARY KEY NOT NULL CHECK (frame_type IN (
        'light', 'flat', 'dark', 'bias', 'master_flat', 'master_dark', 'master_bias'
    )),
    template TEXT NOT NULL CHECK (length(trim(template)) > 0)
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only

-- Telescope, reducer and filter records (spec 072 PLAN-EQ-FR-01, -05;
-- D-W87, D-W155). Each is its own record with a revision, edited only on
-- itself. A rig version names its telescope and reducer by id
-- (`rig_versions`); a rig's filter list selects filter records, so one filter
-- serves any number of rigs. Nothing cascades: a record a rig or rig version
-- uses is not deleted.
CREATE TABLE IF NOT EXISTS telescopes (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    focal_length_mm REAL CHECK (focal_length_mm IS NULL OR focal_length_mm > 0),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS reducers (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    factor REAL NOT NULL CHECK (factor > 0),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS filters (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    -- JSON array of the FITS FILTER values the filter matches.
    match_values TEXT NOT NULL,
    -- JSON array of the bands it passes, at least one.
    bands TEXT NOT NULL CHECK (json_array_length(bands) > 0),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- Ids of deleted rigs (equipment), cameras and telescope, reducer and filter
-- records. A deleted id is never created again, so a delete, edit or rig list
-- save read before the delete can never reach a later record under the same
-- id and revision.
CREATE TABLE IF NOT EXISTS deleted_equipment_records (
    id TEXT PRIMARY KEY NOT NULL
) STRICT;

-- Rig filter lists (spec 072 PLAN-EQ-FR-01). A rig is a saved `equipment`
-- row; its list of selected filter records is replaced whole in one
-- transaction, so a failed save leaves the previous list in effect. The list
-- revision lives apart from the equipment decision revision: editing filters
-- never changes the rig record, and editing a filter record changes no list.
CREATE TABLE IF NOT EXISTS rig_filter_lists (
    equipment_id TEXT PRIMARY KEY NOT NULL REFERENCES equipment (id),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS rig_filters (
    equipment_id TEXT NOT NULL REFERENCES rig_filter_lists (equipment_id),
    filter_id TEXT NOT NULL REFERENCES filters (id),
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (equipment_id, filter_id),
    UNIQUE (equipment_id, position)
) STRICT;
CREATE INDEX IF NOT EXISTS rig_filters_filter ON rig_filters (filter_id);

-- Submitted equipment and rig writes (PLAN-EQ-FR-06): the id a caller mints
-- once per user submit and sends again on each retry, recorded in the
-- write's own transaction with its command, request and result. A retry of
-- a recorded id returns `result` and writes nothing; the id sent with another
-- command or request is refused.
CREATE TABLE IF NOT EXISTS equipment_submissions (
    id TEXT PRIMARY KEY NOT NULL,
    command TEXT NOT NULL,
    request TEXT NOT NULL,
    result TEXT NOT NULL,
    recorded_at TEXT NOT NULL
) STRICT;

-- FILTER values a rig's Not now set aside (PLAN-EQ-FR-04, PLAN-EQ-AC-04),
-- stored trimmed as observed. Show deletes the row; deleting the rig drops
-- them. Nothing else reads them: a hidden value stays unknown.
CREATE TABLE IF NOT EXISTS rig_hidden_filters (
    equipment_id TEXT NOT NULL REFERENCES equipment (id) ON DELETE CASCADE,
    value TEXT NOT NULL CHECK (length(value) > 0 AND value = trim(value)),
    hidden_at TEXT NOT NULL,
    PRIMARY KEY (equipment_id, value)
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Physical cameras and rig versions (spec 064 LIB-FR-26, 072 PLAN-EQ-FR-07/08;
-- D-W95, D-W104). A camera keeps one identity across rigs; its alias is a
-- unique editable label, and its defaults settle its sessions as No darks or
-- No bias. Editing a rig (an `equipment` row) adds an immutable dated version;
-- a session keeps the version of its confirmed rig it was captured with.
-- Optics are shared-model JSON (`OpticsSignature`); `camera_id`,
-- `telescope_id` and `reducer_id` repeat its records for the foreign keys and
-- must agree with it.

CREATE TABLE IF NOT EXISTS cameras (
    id TEXT PRIMARY KEY NOT NULL,
    model TEXT NOT NULL CHECK (length(trim(model)) > 0),
    -- Comparison keys (trimmed, NFC, lowercase) computed by the model.
    model_key TEXT NOT NULL CHECK (length(model_key) > 0),
    alias TEXT CHECK (alias IS NULL OR length(trim(alias)) > 0),
    alias_key TEXT UNIQUE,
    no_darks INTEGER NOT NULL CHECK (no_darks IN (0, 1)),
    no_bias INTEGER NOT NULL CHECK (no_bias IN (0, 1)),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL,
    -- Mono or OSC and the sensor, from the camera alone; NULL while unknown.
    -- Last, as version 36 added them, so an upgraded table has the same columns.
    color_kind TEXT CHECK (color_kind IN ('mono', 'osc')),
    pixel_size_um REAL CHECK (pixel_size_um IS NULL OR pixel_size_um BETWEEN 4.9e-324 AND 1.7976931348623157e308),
    sensor_width_px INTEGER CHECK (sensor_width_px IS NULL OR sensor_width_px BETWEEN 1 AND 4294967295),
    sensor_height_px INTEGER CHECK (sensor_height_px IS NULL OR sensor_height_px BETWEEN 1 AND 4294967295),
    CHECK ((alias IS NULL) = (alias_key IS NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS cameras_model ON cameras (model_key);

CREATE TABLE IF NOT EXISTS rig_versions (
    id TEXT PRIMARY KEY NOT NULL,
    equipment_id TEXT NOT NULL REFERENCES equipment (id),
    valid_from TEXT NOT NULL CHECK (date(valid_from) IS valid_from),
    camera_id TEXT REFERENCES cameras (id),
    telescope_id TEXT REFERENCES telescopes (id),
    reducer_id TEXT REFERENCES reducers (id),
    optics TEXT NOT NULL,
    rotator TEXT NOT NULL CHECK (rotator IN ('present', 'absent', 'unknown')),
    created_at TEXT NOT NULL,
    UNIQUE (equipment_id, valid_from),
    CHECK (json_extract(optics, '$.cameraId') IS camera_id),
    CHECK (json_extract(optics, '$.telescopeId') IS telescope_id),
    CHECK (json_extract(optics, '$.reducerId') IS reducer_id)
) STRICT;
CREATE INDEX IF NOT EXISTS rig_versions_telescope ON rig_versions (telescope_id);
CREATE INDEX IF NOT EXISTS rig_versions_reducer ON rig_versions (reducer_id);

CREATE TRIGGER IF NOT EXISTS rig_versions_immutable_update
BEFORE UPDATE ON rig_versions
BEGIN SELECT RAISE(ABORT, 'a rig version is immutable; editing a rig adds a version'); END;

CREATE TRIGGER IF NOT EXISTS rig_versions_immutable_delete
BEFORE DELETE ON rig_versions
BEGIN SELECT RAISE(ABORT, 'a rig version is immutable; editing a rig adds a version'); END;

-- The rig version a light session was captured with: a version of its
-- confirmed rig. A later or backdated edit of that rig never rebinds it.
CREATE TABLE IF NOT EXISTS session_rig_versions (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions (id),
    rig_version_id TEXT NOT NULL REFERENCES rig_versions (id),
    recorded_at TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS session_rig_versions_version ON session_rig_versions (rig_version_id);

CREATE TRIGGER IF NOT EXISTS session_rig_versions_confirmed_rig
BEFORE INSERT ON session_rig_versions
WHEN NOT EXISTS (
    SELECT 1 FROM associations a JOIN rig_versions v ON v.equipment_id = a.equipment_id
    WHERE a.session_id = NEW.session_id AND a.kind = 'equipment' AND a.state = 'confirmed'
        AND v.id = NEW.rig_version_id
)
BEGIN SELECT RAISE(ABORT, 'a session records a version of its confirmed rig'); END;

CREATE TRIGGER IF NOT EXISTS session_rig_versions_kept
BEFORE UPDATE ON session_rig_versions
WHEN NEW.session_id IS NOT OLD.session_id OR (
    NEW.rig_version_id IS NOT OLD.rig_version_id
    AND (SELECT equipment_id FROM rig_versions WHERE id = NEW.rig_version_id)
        IS (SELECT equipment_id FROM rig_versions WHERE id = OLD.rig_version_id)
)
BEGIN SELECT RAISE(ABORT, 'a session keeps the rig version it was captured with'); END;

CREATE TRIGGER IF NOT EXISTS session_rig_versions_confirmed_rig_update
BEFORE UPDATE OF rig_version_id ON session_rig_versions
WHEN NOT EXISTS (
    SELECT 1 FROM associations a JOIN rig_versions v ON v.equipment_id = a.equipment_id
    WHERE a.session_id = NEW.session_id AND a.kind = 'equipment' AND a.state = 'confirmed'
        AND v.id = NEW.rig_version_id
)
BEGIN SELECT RAISE(ABORT, 'a session records a version of its confirmed rig'); END;

-- The camera a calibration session was taken with (adopted masters carry
-- theirs on `adopted_masters`): by model while the rigs hold one camera of
-- it, or the camera confirmed at import.
CREATE TABLE IF NOT EXISTS session_cameras (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions (id),
    camera_id TEXT NOT NULL REFERENCES cameras (id),
    basis TEXT NOT NULL CHECK (basis IN ('model', 'confirmed')),
    recorded_at TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS session_cameras_camera ON session_cameras (camera_id);

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Observing plans (spec 072): Tier 1 planning decisions appended to the clean
-- library catalog after projects.sql. Windows, upcoming reminders and calendar
-- snapshots are computed on read and never stored. Planning writes touch only
-- these tables, never a Target, session, Project or image file.

-- Saved observing sites; the zone is an IANA name the user chose.
CREATE TABLE IF NOT EXISTS observing_sites (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE CHECK (length(trim(name)) > 0 AND name = trim(name)),
    latitude_deg REAL NOT NULL CHECK (latitude_deg >= -90 AND latitude_deg <= 90),
    longitude_deg REAL NOT NULL CHECK (longitude_deg >= -180 AND longitude_deg <= 180),
    elevation_m REAL,
    time_zone TEXT NOT NULL CHECK (length(time_zone) > 0),
    revision INTEGER NOT NULL CHECK (revision > 0),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    -- The obstruction floor (contract plan-criteria-ipc.md v3): degrees above
    -- the horizon a Target must clear to count as visible or rising. Last, so
    -- a fresh catalog lays the table out as version 30's `ADD COLUMN` does.
    obstruction_floor_deg REAL NOT NULL DEFAULT 0
        CHECK (obstruction_floor_deg >= 0 AND obstruction_floor_deg < 90)
) STRICT;

-- The one stored planning setting; no row reads no default at revision 0.
CREATE TABLE IF NOT EXISTS planning_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    default_site_id TEXT REFERENCES observing_sites (id),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- Home's criteria live in `library_plan_criteria` (plan_criteria.sql) from
-- version 30; an upgraded catalog keeps its old row as
-- `home_criteria_retired`, read by nothing.

-- The default reminder lead time (PLAN-FR-06) in minutes under its own
-- revision, longer than 30 minutes and at most 7 days like every reminder's;
-- no row reads the spec's 12 hours at revision 0.
CREATE TABLE IF NOT EXISTS reminder_lead_time (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    lead_minutes INTEGER NOT NULL CHECK (lead_minutes > 30 AND lead_minutes <= 10080),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- Per-Target reminder subscriptions with the values confirmed at activation;
-- `criteria` is the shared model's JSON of the explicit criteria.
CREATE TABLE IF NOT EXISTS reminder_subscriptions (
    target_id TEXT PRIMARY KEY NOT NULL REFERENCES targets (id),
    site_id TEXT NOT NULL REFERENCES observing_sites (id),
    site_revision INTEGER NOT NULL CHECK (site_revision > 0),
    settings_revision INTEGER NOT NULL CHECK (settings_revision > 0),
    criteria TEXT NOT NULL,
    lead_minutes INTEGER NOT NULL CHECK (lead_minutes > 30 AND lead_minutes <= 10080),
    state TEXT NOT NULL
        CHECK (state IN ('enabled', 'blocked', 'needs_reconfirmation', 'disabled')),
    block_reason TEXT,
    revision INTEGER NOT NULL CHECK (revision > 0),
    activated_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK ((state = 'blocked') = (block_reason IS NOT NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS reminder_subscriptions_site ON reminder_subscriptions (site_id);

-- One row per claimed Target, site and UTC window-start identity, committed
-- before submission. Every state keeps the identity taken; none says delivered.
CREATE TABLE IF NOT EXISTS reminder_deliveries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    target_id TEXT NOT NULL REFERENCES targets (id),
    site_id TEXT NOT NULL REFERENCES observing_sites (id),
    window_start_utc TEXT NOT NULL,
    window_end_utc TEXT NOT NULL,
    night TEXT NOT NULL,
    due_at TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('sending', 'submitted', 'failed', 'uncertain')),
    reason TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (target_id, site_id, window_start_utc)
) STRICT;
CREATE INDEX IF NOT EXISTS reminder_deliveries_state ON reminder_deliveries (state);

-- The saved plan (D-W151, PLAN-TGT-FR-18): a Target is planned or not,
-- whatever the night. One row holds the plan's revision; it keeps it after the
-- last Target leaves, so no revision is reused.
CREATE TABLE IF NOT EXISTS target_plan (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- The planned Targets in schedule order; never a column of `targets`.
CREATE TABLE IF NOT EXISTS target_plan_members (
    target_id TEXT PRIMARY KEY NOT NULL REFERENCES targets (id),
    position INTEGER NOT NULL UNIQUE CHECK (position >= 0)
) STRICT;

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

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Session intake and calibration pins (spec 064 LIB-FR-17, LIB-FR-20 to
-- LIB-FR-26; 068 CAL-FR-19 to CAL-FR-23; D-W78, D-W101 to D-W106, D-W113).
--
-- Finish review is recorded per session at the grouping revision it covered;
-- a regroup that adds frames to the session leaves it Needs review again, and
-- reopening review deletes the row. A light session's calibration record
-- holds every kind (bias, dark, flat), each unresolved, suggested, pinned to
-- a raw set or a master version, or declined (No). Pins are shared-model
-- `PinState` JSON; the input columns repeat the target for foreign keys and
-- reference queries and must agree with it. Every change advances the
-- session's calibration generation, which writers compare (CAS) so a stale
-- matching job or review never overwrites a pin or a No. A pin stays when its
-- file changes or goes missing (D-W113).

CREATE TABLE IF NOT EXISTS session_reviews (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions (id),
    grouping_revision INTEGER NOT NULL CHECK (grouping_revision >= 0),
    finished_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS session_calibration (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions (id),
    generation INTEGER NOT NULL CHECK (generation > 0),
    -- Matching still has to run: recorded in the ingestion transaction, and
    -- on a rig confirmation or calibration arriving later; reconciled after
    -- commit and on restart.
    matching_pending INTEGER NOT NULL CHECK (matching_pending IN (0, 1)),
    updated_at TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS session_calibration_pending
    ON session_calibration (session_id) WHERE matching_pending = 1;

CREATE TABLE IF NOT EXISTS session_calibration_kinds (
    session_id TEXT NOT NULL REFERENCES session_calibration (session_id),
    kind TEXT NOT NULL CHECK (kind IN ('bias', 'dark', 'flat')),
    state TEXT NOT NULL CHECK (state IN ('unresolved', 'suggested', 'pinned', 'declined')),
    input_session_id TEXT REFERENCES sessions (id),
    input_master_id TEXT REFERENCES adopted_masters (id),
    input_revision INTEGER CHECK (input_revision IS NULL OR input_revision >= 0),
    pin TEXT NOT NULL,
    decided_at TEXT NOT NULL,
    PRIMARY KEY (session_id, kind),
    CHECK (json_extract(pin, '$.state') = state),
    CHECK ((state IN ('suggested', 'pinned'))
        = (input_session_id IS NOT NULL OR input_master_id IS NOT NULL)),
    CHECK (input_session_id IS NULL OR input_master_id IS NULL),
    CHECK ((input_revision IS NULL) = (input_session_id IS NULL AND input_master_id IS NULL)),
    CHECK (input_session_id IS NOT session_id),
    CHECK (input_session_id IS json_extract(pin, '$.target.input.sessionId')),
    CHECK (input_master_id IS json_extract(pin, '$.target.input.masterId')),
    CHECK (input_revision IS coalesce(
        json_extract(pin, '$.target.input.groupingRevision'),
        json_extract(pin, '$.target.input.revision')
    ))
) STRICT;
-- Hide and Move to Trash of a master, and a raw set's removal, join the
-- sessions that use it.
CREATE INDEX IF NOT EXISTS session_calibration_kinds_master
    ON session_calibration_kinds (input_master_id) WHERE input_master_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS session_calibration_kinds_raw_set
    ON session_calibration_kinds (input_session_id) WHERE input_session_id IS NOT NULL;

-- A calibration record starts with every kind unresolved.
CREATE TRIGGER IF NOT EXISTS session_calibration_kinds_created
AFTER INSERT ON session_calibration
BEGIN
    INSERT INTO session_calibration_kinds (session_id, kind, state, pin, decided_at) VALUES
        (NEW.session_id, 'bias', 'unresolved', '{"state":"unresolved"}', NEW.updated_at),
        (NEW.session_id, 'dark', 'unresolved', '{"state":"unresolved"}', NEW.updated_at),
        (NEW.session_id, 'flat', 'unresolved', '{"state":"unresolved"}', NEW.updated_at);
END;

CREATE TRIGGER IF NOT EXISTS session_calibration_kinds_kept
BEFORE DELETE ON session_calibration_kinds
BEGIN SELECT RAISE(ABORT, 'a session keeps a state for every calibration kind'); END;

CREATE TRIGGER IF NOT EXISTS session_calibration_kinds_identity
BEFORE UPDATE OF session_id, kind ON session_calibration_kinds
WHEN NEW.session_id IS NOT OLD.session_id OR NEW.kind IS NOT OLD.kind
BEGIN SELECT RAISE(ABORT, 'a session keeps a state for every calibration kind'); END;

CREATE TRIGGER IF NOT EXISTS session_calibration_kinds_generation
AFTER UPDATE ON session_calibration_kinds
BEGIN
    UPDATE session_calibration SET generation = generation + 1
    WHERE session_id = NEW.session_id;
END;

CREATE TRIGGER IF NOT EXISTS session_calibration_pending_generation
AFTER UPDATE OF matching_pending ON session_calibration
WHEN NEW.matching_pending IS NOT OLD.matching_pending AND NEW.generation = OLD.generation
BEGIN
    UPDATE session_calibration SET generation = generation + 1
    WHERE session_id = NEW.session_id;
END;

CREATE TRIGGER IF NOT EXISTS session_calibration_generation_forward
BEFORE UPDATE OF generation ON session_calibration
WHEN NEW.generation < OLD.generation
BEGIN SELECT RAISE(ABORT, 'a calibration generation only advances'); END;

-- Every change of a session's calibration kind, the state before and after,
-- in order (J11 S6): a reassignment or a removal leaves the pin it replaced
-- here. Rows are never rewritten.
-- Additive and idempotent, so a catalog of this schema version gains it on open.
CREATE TABLE IF NOT EXISTS session_calibration_history (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('bias', 'dark', 'flat')),
    before_pin TEXT NOT NULL,
    after_pin TEXT NOT NULL,
    actor TEXT NOT NULL CHECK (actor IN ('user', 'system', 'legacy', 'unknown')),
    recorded_at TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS session_calibration_history_session
    ON session_calibration_history (session_id, sequence);

-- Who makes the pin change in progress: `write_kind` names "user" for a
-- decision the user made or "system" for matching, and clears it after the
-- change. A change made any other way finds no row and is recorded as
-- "unknown"; "legacy" marks a row recorded before the actor was (version 40
-- upgrade).
CREATE TABLE IF NOT EXISTS session_calibration_actor (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    actor TEXT NOT NULL CHECK (actor IN ('user', 'system'))
) STRICT;

-- The earlier trigger wrote no actor; every pin change is recorded by this one.
DROP TRIGGER IF EXISTS session_calibration_kinds_history;
CREATE TRIGGER IF NOT EXISTS session_calibration_kinds_history_actor
AFTER UPDATE OF pin ON session_calibration_kinds
WHEN NEW.pin IS NOT OLD.pin
BEGIN
    INSERT INTO session_calibration_history
        (session_id, kind, before_pin, after_pin, actor, recorded_at)
    VALUES (NEW.session_id, NEW.kind, OLD.pin, NEW.pin,
        COALESCE((SELECT actor FROM session_calibration_actor WHERE id = 1), 'unknown'),
        NEW.decided_at);
END;

CREATE TRIGGER IF NOT EXISTS session_calibration_history_kept
BEFORE UPDATE ON session_calibration_history
BEGIN SELECT RAISE(ABORT, 'calibration history is never rewritten'); END;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Trash episodes of frames the storage custody moved to the OS Trash (LIB-FR-18,
-- D-W43). An episode names the storage operation that trashed the frame
-- and the SHA-256 that operation verified immediately before the move. A
-- rescan that finds the recorded path again closes the episode with
-- put_back_at; the row stays as history. At most one episode per asset is open.
CREATE TABLE IF NOT EXISTS asset_trash_episodes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    asset_id TEXT NOT NULL REFERENCES assets (id),
    storage_operation_id TEXT NOT NULL,
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    trashed_at TEXT NOT NULL,
    put_back_at TEXT
) STRICT;

CREATE INDEX IF NOT EXISTS asset_trash_episodes_asset ON asset_trash_episodes (asset_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS asset_trash_episodes_open
    ON asset_trash_episodes (asset_id) WHERE put_back_at IS NULL;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only

-- Projects (spec 065): the processing unit (D-W93). A Project write changes
-- only these tables and its inputs (project_inputs.sql). Suggestions are
-- derived on read from confirmed Target and rig associations over
-- `live_assets` and are never stored, and progress is computed on read. A
-- Project has no capture-site column.
CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    notes TEXT,
    revision INTEGER NOT NULL CHECK (revision > 0),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    -- F4 (D-W94, D-W97): Open until Wrap up closes it, Closing while Close's
    -- archive transfer runs, then Closed or Archived and locked for good
    -- (project_lifecycle.sql). `revision` is the desired-state revision every
    -- edit advances and an Apply sheet records.
    lifecycle TEXT NOT NULL DEFAULT 'open'
        CHECK (lifecycle IN ('open', 'closing', 'closed', 'archived')),
    closed_at TEXT,
    -- The View step's settings (VSEL-FR-16, PREP-FR-06, PRJ-FR-28): input
    -- mode, this Project's keyword names (NULL: the Settings defaults), the
    -- application, and the chosen processing location as native-path JSON
    -- (NULL until chosen: there is no assumed root).
    view_mode TEXT NOT NULL DEFAULT 'symlinks' CHECK (view_mode IN ('symlinks', 'copies')),
    group_keyword TEXT,
    panel_keyword TEXT,
    profile_id TEXT REFERENCES profiles (id),
    processing_parent TEXT,
    CHECK ((lifecycle = 'open') = (closed_at IS NULL)),
    CHECK ((group_keyword IS NULL) = (panel_keyword IS NULL))
) STRICT;

-- A subject is a saved Target, which identifies the subject within its
-- Project; `name` is an optional label. A mosaic's panels are the Project's
-- panel groups (project_inputs.sql).
CREATE TABLE IF NOT EXISTS project_subjects (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects (id),
    target_id TEXT NOT NULL REFERENCES targets (id),
    name TEXT CHECK (name IS NULL OR length(trim(name)) > 0),
    position INTEGER NOT NULL,
    -- The optional "Finish by" night or season window as JSON (PRJ-FR-23);
    -- last, as version 37 added it, so an upgraded table has the same columns.
    deadline TEXT,
    UNIQUE (project_id, target_id),
    UNIQUE (project_id, id)
) STRICT;
CREATE INDEX IF NOT EXISTS project_subjects_target ON project_subjects (target_id);

-- The rigs (saved equipment) taking part, in order.
CREATE TABLE IF NOT EXISTS project_rigs (
    project_id TEXT NOT NULL REFERENCES projects (id),
    equipment_id TEXT NOT NULL REFERENCES equipment (id),
    position INTEGER NOT NULL,
    PRIMARY KEY (project_id, equipment_id)
) STRICT;
CREATE INDEX IF NOT EXISTS project_rigs_equipment ON project_rigs (equipment_id);

-- Goals per subject and channel, or per mosaic panel group. A NULL channel is
-- the channel of frames that record no FILTER. `quality_bars` is the goal's
-- own JSON list of quality criteria, at most one of each (PRJ-FR-03, D-W90).
CREATE TABLE IF NOT EXISTS project_goals (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects (id),
    subject_id TEXT NOT NULL,
    -- A goal of a mosaic panel group (PRJ-FR-03, PRJ-FR-29); groups, not
    -- names, scope panel goals (project_inputs.sql).
    group_id TEXT,
    kind TEXT NOT NULL CHECK (kind IN ('integration', 'frame_count')),
    channel TEXT CHECK (channel IS NULL OR length(trim(channel)) > 0),
    goal_seconds INTEGER CHECK (goal_seconds IS NULL OR goal_seconds > 0),
    goal_frames INTEGER CHECK (goal_frames IS NULL OR goal_frames > 0),
    quality_bars TEXT NOT NULL,
    position INTEGER NOT NULL,
    FOREIGN KEY (project_id, subject_id) REFERENCES project_subjects (project_id, id),
    FOREIGN KEY (project_id, group_id) REFERENCES project_groups (project_id, id),
    CHECK ((kind = 'integration') = (goal_seconds IS NOT NULL)),
    CHECK ((kind = 'frame_count') = (goal_frames IS NOT NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS project_goals_project ON project_goals (project_id, position);

-- User goal templates; the built-in ones live in code. Applying a template
-- copies its values into a Project, so a later edit changes no Project.
-- `deadline` is the deadline rule applying the template sets, as JSON
-- (PRJ-FR-23); NULL sets none. Last, as version 37 added it.
CREATE TABLE IF NOT EXISTS goal_templates (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    goals TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL,
    deadline TEXT
) STRICT;

-- The goals of a removed subject, kept hidden (D-W128, PRJ-FR-02): each
-- `project_goals` row moves here with its id when its subject is removed, by
-- its subject's Target. No read counts or shows them. When the Target is a
-- subject again they move back with their ids, except a panel goal whose
-- group is gone or no longer a panel, which is dropped then.
CREATE TABLE IF NOT EXISTS project_hidden_goals (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects (id),
    target_id TEXT NOT NULL REFERENCES targets (id),
    group_id TEXT,
    kind TEXT NOT NULL,
    channel TEXT,
    goal_seconds INTEGER,
    goal_frames INTEGER,
    quality_bars TEXT NOT NULL,
    position INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS project_hidden_goals_target
    ON project_hidden_goals (project_id, target_id, position);

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Frame review (spec 067): measurement runs, cached measurement records and
-- reviewed or confirmed SubframeSelector imports, appended to the clean
-- library catalog. These rows reference assets and never change an asset,
-- digest, quality, session, association, correction, View or Project row.
-- Runs and records are re-derivable (Tier 2); a confirmed import is a user
-- decision (Tier 1).

CREATE TABLE IF NOT EXISTS measurement_runs (
    id TEXT PRIMARY KEY NOT NULL,
    sequence INTEGER NOT NULL UNIQUE,
    method_name TEXT NOT NULL,
    method_version INTEGER NOT NULL CHECK (method_version > 0),
    state TEXT NOT NULL
        CHECK (state IN ('running', 'completed', 'canceled', 'interrupted', 'failed')),
    revision INTEGER NOT NULL CHECK (revision > 0),
    requested INTEGER NOT NULL CHECK (requested >= 0),
    already_cached INTEGER NOT NULL CHECK (already_cached >= 0),
    measured INTEGER NOT NULL DEFAULT 0 CHECK (measured >= 0),
    failed INTEGER NOT NULL DEFAULT 0 CHECK (failed >= 0),
    unavailable INTEGER NOT NULL DEFAULT 0 CHECK (unavailable >= 0),
    started_at TEXT NOT NULL,
    finished_at TEXT
) STRICT;

-- At most one Running run per catalog.
CREATE UNIQUE INDEX IF NOT EXISTS measurement_runs_one_running
    ON measurement_runs (state) WHERE state = 'running';

-- The requested assets in queue order; a frame is settled once its record,
-- failed outcome or issue is committed.
CREATE TABLE IF NOT EXISTS measurement_run_queue (
    run_id TEXT NOT NULL REFERENCES measurement_runs (id),
    asset_id TEXT NOT NULL REFERENCES assets (id),
    position INTEGER NOT NULL,
    settled INTEGER NOT NULL DEFAULT 0 CHECK (settled IN (0, 1)),
    PRIMARY KEY (run_id, asset_id)
) STRICT;

CREATE INDEX IF NOT EXISTS measurement_run_queue_open
    ON measurement_run_queue (asset_id) WHERE settled = 0;

CREATE TABLE IF NOT EXISTS measurement_run_issues (
    run_id TEXT NOT NULL REFERENCES measurement_runs (id),
    position INTEGER NOT NULL,
    asset_id TEXT NOT NULL REFERENCES assets (id),
    kind TEXT NOT NULL,
    parameters TEXT NOT NULL CHECK (json_valid(parameters)),
    PRIMARY KEY (run_id, position)
) STRICT;

-- One row per asset and method name holds its latest record; the record JSON
-- keeps the latest earlier record of each other content digest (`earlier`).
CREATE TABLE IF NOT EXISTS measurement_records (
    id TEXT PRIMARY KEY NOT NULL,
    asset_id TEXT NOT NULL REFERENCES assets (id),
    run_id TEXT NOT NULL REFERENCES measurement_runs (id),
    method_name TEXT NOT NULL,
    method_version INTEGER NOT NULL CHECK (method_version > 0),
    outcome TEXT NOT NULL CHECK (outcome IN ('measured', 'failed')),
    content_sha256 TEXT,
    record TEXT NOT NULL,
    measured_at TEXT NOT NULL,
    UNIQUE (asset_id, method_name)
) STRICT;

-- Each asset's current content identity (PIX-FR-01): `current_digest` is the
-- SHA-256 of its current bytes, NULL when unknown. Every observation that the
-- bytes may have changed bumps `epoch` and clears the digest in one write; a
-- hasher binds its digest only while `epoch` still equals the epoch it read
-- before hashing, so a later invalidation always wins. `pending` marks a hash
-- owed (Review showed the frame): Verifying, durably. An asset with no row is
-- at epoch 0 with no digest. Measurement validity is derived from this row.
CREATE TABLE IF NOT EXISTS asset_identity (
    asset_id TEXT PRIMARY KEY NOT NULL REFERENCES assets (id),
    epoch INTEGER NOT NULL CHECK (epoch >= 0),
    current_digest TEXT,
    pending INTEGER NOT NULL CHECK (pending IN (0, 1))
) STRICT;

-- Every write of an asset's fingerprint is an observation (PIX-FR-01): when it
-- changes the size, mtime or recorded digest, the identity takes a new epoch
-- with no digest in the same write, unless the digest it records is already the
-- bound current digest under unchanged stats (a bind writing its own digest).
-- It covers each writer of the row: a scan, a quality decision, a remap, and a
-- binary that predates this table, which writes the row but not the identity.
CREATE TRIGGER IF NOT EXISTS asset_identity_observes_fingerprint
AFTER UPDATE OF fingerprint ON assets
WHEN json_extract(OLD.fingerprint, '$.sizeBytes') IS NOT json_extract(NEW.fingerprint, '$.sizeBytes')
    OR json_extract(OLD.fingerprint, '$.modifiedNs') IS NOT json_extract(NEW.fingerprint, '$.modifiedNs')
    OR json_extract(OLD.fingerprint, '$.contentSha256') IS NOT json_extract(NEW.fingerprint, '$.contentSha256')
BEGIN
    INSERT INTO asset_identity (asset_id, epoch, current_digest, pending)
    VALUES (NEW.id, 1, NULL, 0)
    ON CONFLICT (asset_id) DO UPDATE SET epoch = epoch + 1, current_digest = NULL
    WHERE NOT (
        json_extract(OLD.fingerprint, '$.sizeBytes') IS json_extract(NEW.fingerprint, '$.sizeBytes')
        AND json_extract(OLD.fingerprint, '$.modifiedNs') IS json_extract(NEW.fingerprint, '$.modifiedNs')
        AND current_digest IS NOT NULL
        AND current_digest IS json_extract(NEW.fingerprint, '$.contentSha256')
    );
END;

-- A completed hash moves `last_verified_at`. A hash whose row digest is not the
-- bound current digest is an observation that the binding is wrong, also from
-- a binary that predates this table and rehashes without an epoch.
CREATE TRIGGER IF NOT EXISTS asset_identity_observes_verification
AFTER UPDATE OF last_verified_at ON assets
WHEN NEW.last_verified_at IS NOT OLD.last_verified_at
BEGIN
    UPDATE asset_identity SET epoch = epoch + 1, current_digest = NULL
    WHERE asset_id = NEW.id AND current_digest IS NOT NULL
        AND current_digest IS NOT json_extract(NEW.fingerprint, '$.contentSha256');
END;

CREATE TABLE IF NOT EXISTS measurement_imports (
    id TEXT PRIMARY KEY NOT NULL,
    sequence INTEGER NOT NULL UNIQUE,
    format TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('reviewed', 'confirmed')),
    revision INTEGER NOT NULL CHECK (revision > 0),
    source TEXT NOT NULL,
    module_version TEXT,
    psf_type TEXT,
    preamble TEXT NOT NULL,
    layout TEXT NOT NULL,
    scope TEXT NOT NULL,
    reviewed_at TEXT NOT NULL,
    confirmed_at TEXT
) STRICT;

CREATE TABLE IF NOT EXISTS measurement_import_columns (
    import_id TEXT NOT NULL REFERENCES measurement_imports (id),
    position INTEGER NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY (import_id, position)
) STRICT;

CREATE TABLE IF NOT EXISTS measurement_import_rows (
    import_id TEXT NOT NULL REFERENCES measurement_imports (id),
    line INTEGER NOT NULL,
    match_state TEXT NOT NULL,
    asset_id TEXT REFERENCES assets (id),
    body TEXT NOT NULL,
    PRIMARY KEY (import_id, line)
) STRICT;

-- The fingerprint and digest each scope asset was reviewed against.
CREATE TABLE IF NOT EXISTS measurement_import_bases (
    import_id TEXT NOT NULL REFERENCES measurement_imports (id),
    asset_id TEXT NOT NULL REFERENCES assets (id),
    basis TEXT NOT NULL,
    PRIMARY KEY (import_id, asset_id)
) STRICT;

-- Confirmed values of mapped columns; kept apart from built-in records.
CREATE TABLE IF NOT EXISTS measurement_import_values (
    import_id TEXT NOT NULL REFERENCES measurement_imports (id),
    line INTEGER NOT NULL,
    position INTEGER NOT NULL,
    asset_id TEXT NOT NULL REFERENCES assets (id),
    body TEXT NOT NULL,
    PRIMARY KEY (import_id, line, position)
) STRICT;

CREATE INDEX IF NOT EXISTS measurement_import_values_asset
    ON measurement_import_values (asset_id);

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Frame review thumbnails (spec 067 PIX-FR-12, D-W40): display-only decodes,
-- each bound to the SHA-256 of the bytes it was decoded from and the
-- observation those bytes were read under. Only the latest bytes of an asset
-- stay cached. Rows are re-derivable (Tier 2) and never change an asset,
-- digest, quality, session or measurement row.

CREATE TABLE IF NOT EXISTS frame_thumbnails (
    asset_id TEXT NOT NULL REFERENCES assets (id),
    sha256 TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    stretch TEXT NOT NULL,
    plane INTEGER NOT NULL CHECK (plane >= 0),
    level INTEGER NOT NULL CHECK (level BETWEEN 0 AND 8),
    width INTEGER NOT NULL CHECK (width > 0),
    height INTEGER NOT NULL CHECK (height > 0),
    gray BLOB NOT NULL,
    mask BLOB,
    decoded_at TEXT NOT NULL,
    PRIMARY KEY (asset_id, sha256)
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Storage custody journal (spec 071, STO-FR-04/05/07/08/12). One row per
-- reviewed operation and one per item. An item's phase is recorded before the
-- step it leads into can be observed on disk, so a resumed operation decides
-- from recorded identities and never from whether a file name is present.
-- `path` is a lossless native key; structured evidence is JSON of the model.

CREATE TABLE IF NOT EXISTS storage_operations (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('trash', 'copy', 'move')),
    state TEXT NOT NULL CHECK (state IN ('reviewed', 'running', 'settled')),
    revision INTEGER NOT NULL CHECK (revision > 0),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS storage_operations_open
    ON storage_operations (created_at) WHERE state <> 'settled';

CREATE TABLE IF NOT EXISTS storage_items (
    op_id TEXT NOT NULL REFERENCES storage_operations (id),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    path BLOB NOT NULL,
    -- A catalog source's registered location root, as a native key: custody
    -- reaches `path` from it without following a link. NULL for an entry
    -- checked by its path alone.
    root BLOB,
    -- Entry kind (file, or link with its target text) and no-follow fingerprint.
    identity TEXT NOT NULL,
    sha256 TEXT CHECK (sha256 IS NULL OR length(sha256) = 64),
    -- Retained originals and kept copies re-verified before the move.
    relied_on TEXT NOT NULL,
    destination TEXT,
    -- The partial copy a transfer wrote, by identity.
    written TEXT,
    phase TEXT NOT NULL CHECK (phase IN (
        'pending', 'writing', 'installed', 'destination_verified', 'retiring', 'settled'
    )),
    outcome TEXT CHECK (outcome IN (
        'trashed', 'copied', 'moved', 'source_kept', 'blocked', 'uncertain'
    )),
    reason TEXT,
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (op_id, seq),
    CHECK ((phase = 'settled') = (outcome IS NOT NULL))
) STRICT;

-- Move items settled before `storage_verified_copies` existed whose blocked
-- reason a step both before and after `destination_verified` gives: a
-- verification failure, or a source that cannot be read (the copy reads it,
-- and so does the check before the source retires). Whether the copy had
-- verified is unknown: Activity calls such an item unverified, never a lost
-- copy. Filled once, on the first open that creates the table below; every
-- later item is told apart by its row there.
CREATE TABLE IF NOT EXISTS storage_undecided_copies (
    op_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (op_id, seq),
    FOREIGN KEY (op_id, seq) REFERENCES storage_items (op_id, seq)
) STRICT;

INSERT OR IGNORE INTO storage_undecided_copies (op_id, seq)
SELECT i.op_id, i.seq FROM storage_items i
JOIN storage_operations o ON o.id = i.op_id
WHERE o.kind = 'move' AND i.outcome = 'blocked'
  AND json_valid(i.reason)
  AND json_extract(i.reason, '$.code') IN (
      'destination_mismatch', 'destination_changed', 'source_drift', 'kept_copy_unproven',
      'source_unavailable'
  )
  AND NOT EXISTS (
      SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'storage_verified_copies'
  );

-- The Move items whose destination verified. Settling overwrites an item's
-- phase, so a Move whose source then failed to reach the OS Trash, or whose
-- removal outcome is unknown, is told apart from one whose copy never landed
-- by its row here.
CREATE TABLE IF NOT EXISTS storage_verified_copies (
    op_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (op_id, seq),
    FOREIGN KEY (op_id, seq) REFERENCES storage_items (op_id, seq)
) STRICT;

CREATE TRIGGER IF NOT EXISTS storage_verified_copies_on_phase
AFTER UPDATE OF phase ON storage_items WHEN NEW.phase = 'destination_verified'
BEGIN
    INSERT OR IGNORE INTO storage_verified_copies (op_id, seq) VALUES (NEW.op_id, NEW.seq);
END;

-- A catalog opened before this table existed can hold an open Move whose items
-- already passed `destination_verified`: in that phase or in `retiring`, which
-- resume never re-enters. Record them before recovery settles them. Plain
-- Trash also uses `retiring` without a copy, so only Moves count. Idempotent:
-- every Move item in either phase passed the trigger above once it existed.
INSERT OR IGNORE INTO storage_verified_copies (op_id, seq)
SELECT i.op_id, i.seq FROM storage_items i
JOIN storage_operations o ON o.id = i.op_id
WHERE o.kind = 'move' AND i.phase IN ('destination_verified', 'retiring');

-- A settled Move item whose reason only source retirement gives also passed
-- `destination_verified`: only the OS Trash step reports `trash_failed`, and
-- recovery reports `interrupted` only for an item it found retiring. This
-- covers Moves that settled before the table above existed; on any catalog
-- it adds nothing the trigger did not already record.
INSERT OR IGNORE INTO storage_verified_copies (op_id, seq)
SELECT i.op_id, i.seq FROM storage_items i
JOIN storage_operations o ON o.id = i.op_id
WHERE o.kind = 'move' AND json_valid(i.reason) AND (
    (i.outcome IN ('blocked', 'uncertain')
     AND json_extract(i.reason, '$.code') = 'trash_failed')
    OR (i.outcome = 'uncertain' AND json_extract(i.reason, '$.code') = 'interrupted')
);

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Import (spec 071 STO-IMP-FR-01..06/08). A saved source is a folder the OS
-- has mounted, kept under a name for Import new. An import operation records
-- the preview the user approved: one item per source file with its settle
-- observation, reviewed evidence (fingerprint and SHA-256), header metadata,
-- route and phase. Items carry the storage journal item of their transfer, so
-- a resumed import decides from recorded identities, never from file names.
-- Paths are lossless native keys; structured evidence is JSON of the model.

CREATE TABLE IF NOT EXISTS import_sources (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    path BLOB NOT NULL UNIQUE,
    last_imported_at TEXT,
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS import_operations (
    id TEXT PRIMARY KEY NOT NULL,
    source_id TEXT REFERENCES import_sources (id),
    source_path BLOB NOT NULL,
    -- The source folder's identity as the preview observed it (JSON): another
    -- folder at the path, or an unmounted share's mount point, is not the source.
    source_identity TEXT NOT NULL,
    mode TEXT CHECK (mode IS NULL OR mode IN ('copy', 'move')),
    state TEXT NOT NULL CHECK (state IN ('previewed', 'running', 'interrupted', 'settled')),
    -- The location chosen per role where a role has several.
    choices TEXT NOT NULL,
    -- The import's own centre and rotation limits (JSON of the model's
    -- SplitLimits); NULL splits with the workflow settings' default.
    split_override TEXT,
    revision INTEGER NOT NULL CHECK (revision > 0),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    settled_at TEXT,
    -- The framing margins Start recorded (JSON of the model's FramingMargins):
    -- the run, Retry and every later view split with them. NULL in a preview.
    started_margins TEXT,
    CHECK ((state = 'previewed') = (mode IS NULL))
) STRICT;

CREATE INDEX IF NOT EXISTS import_operations_source ON import_operations (source_id, created_at);

CREATE TABLE IF NOT EXISTS import_items (
    op_id TEXT NOT NULL REFERENCES import_operations (id),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    source_path BLOB NOT NULL,
    sha256 TEXT CHECK (sha256 IS NULL OR length(sha256) = 64),
    -- Header frame type (NULL: Unclassified) and the type the user set.
    classification TEXT,
    user_type TEXT,
    destination_location_id TEXT REFERENCES locations (id),
    destination_path BLOB,
    phase TEXT NOT NULL CHECK (phase IN (
        'ready', 'unclassified', 'settling', 'duplicate', 'blocked', 'excluded',
        'pending', 'landed', 'copied', 'moved', 'source_kept', 'failed', 'uncertain'
    )),
    -- Custody reason of a failed, kept or uncertain transfer.
    reason TEXT,
    -- The rest of the item and its evidence.
    detail TEXT NOT NULL,
    storage_op_id TEXT REFERENCES storage_operations (id),
    storage_seq INTEGER,
    PRIMARY KEY (op_id, seq),
    UNIQUE (op_id, source_path),
    CHECK ((storage_op_id IS NULL) = (storage_seq IS NULL))
) STRICT;

-- Import new: frames imported earlier from the same saved source, by digest.
CREATE INDEX IF NOT EXISTS import_items_sha256 ON import_items (sha256) WHERE sha256 IS NOT NULL;

-- The items still pointed at a transfer, for the backfill below.
CREATE INDEX IF NOT EXISTS import_items_storage_op ON import_items (storage_op_id)
    WHERE storage_op_id IS NOT NULL;

-- Which Import a transfer ran for. `import_items.storage_op_id` only points at
-- a transfer while it runs and is cleared when the item settles, so ownership
-- is kept here, where settling never touches it. Activity and the storage
-- overview list a transfer found here under its Import, never on its own.
CREATE TABLE IF NOT EXISTS import_transfers (
    storage_op_id TEXT PRIMARY KEY NOT NULL REFERENCES storage_operations (id),
    op_id TEXT NOT NULL REFERENCES import_operations (id)
) STRICT;

CREATE TRIGGER IF NOT EXISTS import_transfers_on_insert
AFTER INSERT ON import_items WHEN NEW.storage_op_id IS NOT NULL
BEGIN
    INSERT OR IGNORE INTO import_transfers (storage_op_id, op_id)
        VALUES (NEW.storage_op_id, NEW.op_id);
END;

CREATE TRIGGER IF NOT EXISTS import_transfers_on_update
AFTER UPDATE OF storage_op_id ON import_items WHEN NEW.storage_op_id IS NOT NULL
BEGIN
    INSERT OR IGNORE INTO import_transfers (storage_op_id, op_id)
        VALUES (NEW.storage_op_id, NEW.op_id);
END;

-- shortcut: a catalog written before this table records only the transfers
-- still pointed at; an older settled Import's transfer can list on its own.
INSERT OR IGNORE INTO import_transfers (storage_op_id, op_id)
    SELECT storage_op_id, op_id FROM import_items WHERE storage_op_id IS NOT NULL;

-- The library sessions a started import holds (spec 071, astro_plan-c3vln):
-- each repin receiver Start froze, and each session its landed lights form,
-- recorded in the transaction that makes the session visible. A hold is a
-- job's, one row per (session, job): two jobs whose lights land in one
-- session each hold it, and it is free only once the last of them settles.
CREATE TABLE IF NOT EXISTS session_holds (
    session_id TEXT NOT NULL,
    op_id TEXT NOT NULL REFERENCES import_operations (id),
    PRIMARY KEY (session_id, op_id)
) STRICT;
CREATE INDEX IF NOT EXISTS session_holds_op ON session_holds (op_id);

-- The import whose worker writes in the current transaction: set by that
-- worker only, and cleared before every commit.
CREATE TABLE IF NOT EXISTS session_hold_owner (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    op_id TEXT NOT NULL
) STRICT;

CREATE TRIGGER IF NOT EXISTS session_holds_released
AFTER UPDATE OF state ON import_operations WHEN NEW.state = 'settled'
BEGIN
    DELETE FROM session_holds WHERE op_id = NEW.id;
END;

-- Every table holding a decision a frozen import applies refuses a write on a
-- held session unless no other job holds it and the transaction is the worker
-- of the job that does: calibration kinds (pins, suggestions, Nos, defaults),
-- associations (Target and rig), the recorded camera and the recorded rig
-- version. Names and notes are not decisions and are not held.
CREATE TRIGGER IF NOT EXISTS session_calibration_kinds_held_insert
BEFORE INSERT ON session_calibration_kinds
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id = NEW.session_id
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS session_calibration_kinds_held_update
BEFORE UPDATE ON session_calibration_kinds
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id IN (OLD.session_id, NEW.session_id)
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS session_calibration_kinds_held_delete
BEFORE DELETE ON session_calibration_kinds
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id = OLD.session_id
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS associations_held_insert
BEFORE INSERT ON associations
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id = NEW.session_id
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS associations_held_update
BEFORE UPDATE ON associations
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id IN (OLD.session_id, NEW.session_id)
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS associations_held_delete
BEFORE DELETE ON associations
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id = OLD.session_id
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS session_cameras_held_insert
BEFORE INSERT ON session_cameras
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id = NEW.session_id
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS session_cameras_held_update
BEFORE UPDATE ON session_cameras
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id IN (OLD.session_id, NEW.session_id)
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS session_cameras_held_delete
BEFORE DELETE ON session_cameras
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id = OLD.session_id
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS session_rig_versions_held_insert
BEFORE INSERT ON session_rig_versions
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id = NEW.session_id
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS session_rig_versions_held_update
BEFORE UPDATE ON session_rig_versions
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id IN (OLD.session_id, NEW.session_id)
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

CREATE TRIGGER IF NOT EXISTS session_rig_versions_held_delete
BEFORE DELETE ON session_rig_versions
WHEN EXISTS (SELECT 1 FROM session_holds h WHERE h.session_id = OLD.session_id
    AND h.op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))
BEGIN SELECT RAISE(ABORT, 'session held by an import'); END;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Activity's one durable record (astro-plan-wre19.24, astro_plan-bsgbt, FR-131).
-- Each row is a finished fact: what was attempted, what it affected and either
-- why it did not happen (a refusal or failed save, with the command that
-- repeats it) or what a committed settings edit changed (its value before and
-- after, as JSON text). A save that left the value as it was has no row.
-- A catalog made before `settings_edit` existed is rebuilt on open
-- (`activity_records_upgrade`), keeping its rows and carrying in each edit an
-- older `settings_edits` table held. A table made before `actor` existed is
-- rebuilt the same way, each row recorded as the user's: every writer was a
-- command the user ran.

CREATE TABLE IF NOT EXISTS activity_records (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('refusal', 'failed_save', 'settings_edit')),
    action TEXT NOT NULL CHECK (trim(action) <> ''),
    subject_kind TEXT NOT NULL CHECK (trim(subject_kind) <> ''),
    subject_id TEXT,
    subject_label TEXT NOT NULL,
    reason TEXT NOT NULL CHECK (trim(reason) <> ''),
    retry_command TEXT,
    retry_payload TEXT,
    recorded_at TEXT NOT NULL,
    before_value TEXT,
    after_value TEXT,
    -- Who performed it (FR-133).
    actor TEXT NOT NULL CHECK (actor IN ('user', 'system')),
    CHECK ((retry_command IS NULL) = (retry_payload IS NULL)),
    CHECK ((kind = 'settings_edit') = (before_value IS NOT NULL AND after_value IS NOT NULL)),
    CHECK ((before_value IS NULL) = (after_value IS NULL)),
    CHECK (before_value IS NULL OR before_value <> after_value)
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only

-- The Targets list (spec 072 PLAN-TGT-FR-01/10). My targets is the ★
-- favourites plus every subject of an open Project; only the favourites are
-- stored here, the subjects come from the Project tables on read.
CREATE TABLE IF NOT EXISTS target_favourites (
    target_id TEXT PRIMARY KEY NOT NULL REFERENCES targets (id) ON DELETE CASCADE,
    added_at TEXT NOT NULL
) STRICT;

-- Saved presets: the Show mode, catalogues, built-in preset and sort as one
-- JSON document. Built-in presets are defined in code and never stored.
CREATE TABLE IF NOT EXISTS targets_presets (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    -- Case-folded name; unique, so two presets never share a name.
    name_key TEXT NOT NULL UNIQUE,
    filters TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Handoff profiles (spec 069 PREP-FR-01/02) with their capability evidence.
-- A Project names the profile its View opens in (`projects.profile_id`).

CREATE TABLE IF NOT EXISTS profiles (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    kind TEXT NOT NULL CHECK (kind IN ('wbpp', 'siril', 'seti', 'generic')),
    executable TEXT,
    -- Launch arguments: a JSON array of strings.
    args TEXT NOT NULL,
    capability_evidence TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The library's F4 workflow settings (D-W114): framing and panel margins,
-- flat rotation and age, the dark and bias window, the group keyword names,
-- the default input mode, whether raw calibration frames are kept and the
-- old-master badge age (CAL-FR-15, J36 S8), and each band's Moon-avoidance
-- curve (PLAN-FR-02), as shared-model `WorkflowSettings` JSON. One row at
-- most; without it every value reads the owner-approved default at
-- revision 0. Schema version 24 added the calibration and Moon fields.
CREATE TABLE IF NOT EXISTS workflow_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    settings TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Library default and Project override planning criteria (D-W175,
-- contracts/plan-criteria-ipc.md). Appended after projects.sql, whose
-- `projects` rows the overrides reference.

-- The library's planning criteria: one row, seeded at revision 1 when a
-- catalog is created or upgraded (persistence plan_criteria.rs), so a new library
-- plans without the user setting anything. `moon` is the shared model's
-- `MoonAvoidance` JSON, every band's curve.
CREATE TABLE IF NOT EXISTS library_plan_criteria (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    min_altitude_deg REAL NOT NULL CHECK (min_altitude_deg >= 0 AND min_altitude_deg < 90),
    darkness TEXT NOT NULL CHECK (darkness IN ('civil', 'nautical', 'astronomical')),
    moon TEXT NOT NULL CHECK (json_valid(moon)),
    min_duration_minutes INTEGER NOT NULL CHECK (min_duration_minutes BETWEEN 1 AND 1440),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- A Project's overrides: NULL inherits the library value. `moon` holds only
-- the overridden bands, `{}` when none. No row reads no override at revision
-- 0; a save that clears every field keeps the row and its revision, so a
-- stale first writer still conflicts. Only the Project's deletion removes it.
CREATE TABLE IF NOT EXISTS project_plan_criteria_override (
    project_id TEXT PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
    min_altitude_deg REAL
        CHECK (min_altitude_deg IS NULL OR (min_altitude_deg >= 0 AND min_altitude_deg < 90)),
    darkness TEXT CHECK (darkness IS NULL OR darkness IN ('civil', 'nautical', 'astronomical')),
    moon TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(moon)),
    min_duration_minutes INTEGER
        CHECK (min_duration_minutes IS NULL OR min_duration_minutes BETWEEN 1 AND 1440),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The Target lookup provider (spec 064 LIB-FR-13): whether online lookup is
-- on and which provider an explicit lookup asks, as shared-model
-- `LookupSettings` JSON. One row at most; without it the setting reads its
-- default (online off, CDS Sesame) at revision 0.
CREATE TABLE IF NOT EXISTS lookup_provider (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    settings TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The library's first-run setup state (064 LIB-FR-01, LIB-FR-27): how the
-- user last left setup, finished or deferred by Set up later. One row at
-- most; without it setup has not started. A new table, so `IF NOT EXISTS`
-- adds it to an existing catalog without a schema version bump.
CREATE TABLE IF NOT EXISTS library_setup (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL CHECK (state IN ('finished', 'deferred')),
    updated_at TEXT NOT NULL
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- A Project's desired state (spec 065 PRJ-FR-05/08/09/27 to PRJ-FR-31, 066
-- VSEL-FR-12/15/16; D-W94 to D-W96, D-W105, D-W107). A Project holds whole
-- sessions the user added, each in one group of one rig, and for each session
-- the exact logical captures (D16) and copies it held when added, so a
-- regroup, an availability change or an association edit never replaces a
-- chosen frame. Each capture and copy is allocated once per Project. There
-- are no membership revisions: these rows are the desired state and the
-- installed View manifest (project_view.sql) the applied state. Structured
-- values are shared-model JSON.
--
-- The admission rule (`platevault_model::admit_session`) holds here too: only
-- a current session that is Ready at its current grouping revision, on the
-- group's rig, with every calibration kind pinned or declined joins, at the
-- basis it was admitted on. Persistence checks it first and names every
-- blocker; these triggers refuse whatever slips past. One row joins without
-- being Ready or settled: a successor a regroup carries into an open Project
-- that holds its predecessor, in the same transaction, so no frame leaves the
-- Project; it reads Needs review there and Apply waits for it (D-W100).

CREATE TABLE IF NOT EXISTS project_groups (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects (id),
    rig_id TEXT NOT NULL REFERENCES equipment (id),
    name TEXT NOT NULL CHECK (length(name) > 0 AND name = trim(name)),
    -- The name's comparison key (trimmed, NFC, lowercase): two groups of a
    -- Project never share a name, so never silently a folder.
    name_key TEXT NOT NULL CHECK (length(name_key) > 0),
    panel INTEGER NOT NULL CHECK (panel IN (0, 1)),
    origin TEXT NOT NULL CHECK (origin IN ('framing', 'user')),
    optics TEXT NOT NULL,
    -- NULL reads "Framing unknown".
    framing TEXT,
    position INTEGER NOT NULL CHECK (position >= 0),
    created_at TEXT NOT NULL,
    UNIQUE (project_id, id),
    UNIQUE (project_id, name_key)
) STRICT;
CREATE INDEX IF NOT EXISTS project_groups_project ON project_groups (project_id, position);

CREATE TRIGGER IF NOT EXISTS project_groups_identity_fixed
BEFORE UPDATE OF id, project_id, rig_id ON project_groups
WHEN NEW.id IS NOT OLD.id OR NEW.project_id IS NOT OLD.project_id OR NEW.rig_id IS NOT OLD.rig_id
BEGIN SELECT RAISE(ABORT, 'a group''s Project and rig are fixed'); END;

CREATE TABLE IF NOT EXISTS project_sessions (
    project_id TEXT NOT NULL REFERENCES projects (id),
    session_id TEXT NOT NULL REFERENCES sessions (id),
    group_id TEXT NOT NULL,
    placement TEXT NOT NULL CHECK (placement IN ('framing', 'user', 'framing_unknown')),
    -- The confirmed Target the session joined on: its goals keep counting it
    -- after the Library re-confirms it as a Target the Project lacks
    -- (PRJ-AC-26).
    target_id TEXT NOT NULL REFERENCES targets (id),
    -- The admission basis (`AdmissionBasis`).
    grouping_revision INTEGER NOT NULL CHECK (grouping_revision >= 0),
    calibration_generation INTEGER NOT NULL CHECK (calibration_generation > 0),
    added_at TEXT NOT NULL,
    PRIMARY KEY (project_id, session_id),
    FOREIGN KEY (project_id, group_id) REFERENCES project_groups (project_id, id)
) STRICT;
-- Fan-out of Library changes to the open Projects holding a session, and
-- Archive's "held by another Project".
CREATE INDEX IF NOT EXISTS project_sessions_session ON project_sessions (session_id);
CREATE INDEX IF NOT EXISTS project_sessions_group ON project_sessions (project_id, group_id);

CREATE TRIGGER IF NOT EXISTS project_sessions_admit_current
BEFORE INSERT ON project_sessions
WHEN (SELECT superseded_by FROM sessions WHERE id = NEW.session_id) IS NOT NULL
BEGIN SELECT RAISE(ABORT, 'a superseded session never joins a Project; add its successor'); END;

-- A session joins only Ready: its rig confirmed and its review finished at
-- the current grouping. Its Target is decided in Rust in the same transaction
-- (`admission::current_target_association`, D-W124): a user confirmation, or
-- the one current Target whose footprint holds every light's pointing, read
-- with the bundled seed's extent where a saved Target stores none. That
-- geometry cannot be read here, and a stored inferred association never
-- gates, so this trigger does not read the Target association.
-- Version 33 replaced the version 32 trigger, which required an agreeing alias
-- and took qualified coordinates as geometry (`project_inputs::upgrade_from_32`).
CREATE TRIGGER IF NOT EXISTS project_sessions_admit_ready
BEFORE INSERT ON project_sessions
WHEN NOT EXISTS (
    SELECT 1 FROM lineage_sessions successor
    JOIN lineage_sessions predecessor ON predecessor.lineage_id = successor.lineage_id
        AND predecessor.role = 'predecessor'
    JOIN project_sessions held ON held.session_id = predecessor.session_id
        AND held.project_id = NEW.project_id
    WHERE successor.session_id = NEW.session_id AND successor.role = 'successor'
) AND (NOT EXISTS (
    SELECT 1 FROM associations WHERE session_id = NEW.session_id AND kind = 'equipment'
        AND state = 'confirmed'
) OR NOT EXISTS (
    SELECT 1 FROM session_reviews r JOIN sessions s ON s.id = r.session_id
    WHERE r.session_id = NEW.session_id AND r.grouping_revision = s.grouping_revision
))
BEGIN SELECT RAISE(ABORT, 'only a Ready session joins a Project'); END;

CREATE TRIGGER IF NOT EXISTS project_sessions_admit_rig
BEFORE INSERT ON project_sessions
WHEN EXISTS (
    SELECT 1 FROM associations WHERE session_id = NEW.session_id AND kind = 'equipment'
        AND state = 'confirmed'
) AND NOT EXISTS (
    SELECT 1 FROM associations a JOIN project_groups g ON g.rig_id = a.equipment_id
    WHERE a.session_id = NEW.session_id AND a.kind = 'equipment' AND a.state = 'confirmed'
        AND g.id = NEW.group_id
)
BEGIN SELECT RAISE(ABORT, 'a session joins a group on its own rig'); END;

CREATE TRIGGER IF NOT EXISTS project_sessions_admit_settled
BEFORE INSERT ON project_sessions
WHEN NOT EXISTS (
    SELECT 1 FROM lineage_sessions successor
    JOIN lineage_sessions predecessor ON predecessor.lineage_id = successor.lineage_id
        AND predecessor.role = 'predecessor'
    JOIN project_sessions held ON held.session_id = predecessor.session_id
        AND held.project_id = NEW.project_id
    WHERE successor.session_id = NEW.session_id AND successor.role = 'successor'
) AND (
    SELECT count(*) FROM session_calibration_kinds
    WHERE session_id = NEW.session_id AND state IN ('pinned', 'declined')
) < 3
BEGIN SELECT RAISE(ABORT, 'only a session with settled calibration joins a Project'); END;

CREATE TRIGGER IF NOT EXISTS project_sessions_admit_basis
BEFORE INSERT ON project_sessions
WHEN NEW.grouping_revision IS NOT (SELECT grouping_revision FROM sessions WHERE id = NEW.session_id)
    OR NEW.calibration_generation
        IS NOT (SELECT generation FROM session_calibration WHERE session_id = NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'the admission basis is stale; review the session again'); END;

CREATE TRIGGER IF NOT EXISTS project_sessions_identity_fixed
BEFORE UPDATE OF project_id, session_id, target_id ON project_sessions
WHEN NEW.project_id IS NOT OLD.project_id OR NEW.session_id IS NOT OLD.session_id
    OR NEW.target_id IS NOT OLD.target_id
BEGIN SELECT RAISE(ABORT, 'a held session''s Project, identity and joined Target are fixed'); END;

-- Moving a session keeps it on its rig: groups follow rigs (PRJ-FR-31).
CREATE TRIGGER IF NOT EXISTS project_sessions_move_keeps_rig
BEFORE UPDATE OF group_id ON project_sessions
WHEN (SELECT rig_id FROM project_groups WHERE id = NEW.group_id)
    IS NOT (SELECT rig_id FROM project_groups WHERE id = OLD.group_id)
BEGIN SELECT RAISE(ABORT, 'a session moves only between groups of its rig'); END;

-- One row per logical capture the Project holds, keyed by its smallest copy
-- asset id when chosen; `quality_when_added` is `ApplicableQuality` JSON. A
-- later Library rejection is not written here: it reads as a pending
-- removal from the Library.
CREATE TABLE IF NOT EXISTS project_captures (
    project_id TEXT NOT NULL,
    capture_key TEXT NOT NULL REFERENCES assets (id),
    session_id TEXT NOT NULL,
    inclusion TEXT NOT NULL CHECK (inclusion IN ('included', 'excluded')),
    basis TEXT NOT NULL CHECK (basis IN ('usable', 'explicit', 'unusable', 'user')),
    quality_when_added TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, capture_key),
    FOREIGN KEY (project_id, session_id)
        REFERENCES project_sessions (project_id, session_id) ON DELETE CASCADE,
    CHECK ((inclusion = 'included') = (basis IN ('usable', 'explicit')))
) STRICT;
CREATE INDEX IF NOT EXISTS project_captures_session ON project_captures (project_id, session_id);

CREATE TRIGGER IF NOT EXISTS project_captures_identity_fixed
BEFORE UPDATE OF project_id, capture_key, session_id ON project_captures
WHEN NEW.project_id IS NOT OLD.project_id OR NEW.capture_key IS NOT OLD.capture_key
    OR NEW.session_id IS NOT OLD.session_id
BEGIN SELECT RAISE(ABORT, 'a held capture''s identity is fixed'); END;

-- Every copy of a held capture with its decision revision and observation
-- fingerprint when chosen (D19). A copy belongs to one capture per Project,
-- and the key is never larger than any of its copies.
CREATE TABLE IF NOT EXISTS project_capture_copies (
    project_id TEXT NOT NULL,
    capture_key TEXT NOT NULL,
    asset_id TEXT NOT NULL REFERENCES assets (id),
    decision_revision INTEGER NOT NULL CHECK (decision_revision >= 0),
    fingerprint TEXT NOT NULL,
    PRIMARY KEY (project_id, asset_id),
    FOREIGN KEY (project_id, capture_key)
        REFERENCES project_captures (project_id, capture_key) ON DELETE CASCADE,
    CHECK (capture_key <= asset_id)
) STRICT;
CREATE INDEX IF NOT EXISTS project_capture_copies_capture
    ON project_capture_copies (project_id, capture_key);
CREATE INDEX IF NOT EXISTS project_capture_copies_asset ON project_capture_copies (asset_id);

CREATE TRIGGER IF NOT EXISTS project_capture_copies_fixed
BEFORE UPDATE ON project_capture_copies
BEGIN SELECT RAISE(ABORT, 'a copy basis is fixed when chosen'); END;

-- Goals of a group belong to mosaic panel groups, and a panel group with
-- goals stays a panel until they are removed.
CREATE TRIGGER IF NOT EXISTS project_goals_panel_group
BEFORE INSERT ON project_goals
WHEN NEW.group_id IS NOT NULL
    AND (SELECT panel FROM project_groups WHERE id = NEW.group_id) IS NOT 1
BEGIN SELECT RAISE(ABORT, 'a group goal belongs to a mosaic panel group'); END;

CREATE TRIGGER IF NOT EXISTS project_goals_panel_group_update
BEFORE UPDATE OF group_id ON project_goals
WHEN NEW.group_id IS NOT NULL
    AND (SELECT panel FROM project_groups WHERE id = NEW.group_id) IS NOT 1
BEGIN SELECT RAISE(ABORT, 'a group goal belongs to a mosaic panel group'); END;

CREATE TRIGGER IF NOT EXISTS project_groups_panel_goals
BEFORE UPDATE OF panel ON project_groups
WHEN NEW.panel = 0 AND EXISTS (SELECT 1 FROM project_goals WHERE group_id = OLD.id)
BEGIN SELECT RAISE(ABORT, 'a panel group with goals stays a panel'); END;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- A Project's lifecycle, its one active operation, Wrap up and the Closed
-- snapshot (spec 065 PRJ-FR-14/25, 069 PREP-FR-19, 070 RES-FR-06/07, 071
-- STO-FR-13; D-W80, D-W97, D-W111, D-W112).
--
-- Close is Wrap up's last step: every step recorded (Clean up, Trash, then
-- Archive, each Finished or Skipped) and the snapshot taken, then the Project
-- reads Closing while its archive transfer runs, then Archived, or Closed.
-- A Project that is not open is locked: its row and every desired-state row
-- refuse edits. Whether a Closed Project may ever reopen is a provisional rule
-- the model's `ClosePolicy` alone decides, so this schema refuses only the
-- moves among the closing states that are never allowed.

CREATE TRIGGER IF NOT EXISTS projects_lifecycle_forward
BEFORE UPDATE OF lifecycle ON projects
WHEN NEW.lifecycle IS NOT OLD.lifecycle AND NEW.lifecycle <> 'open' AND NOT (
    (OLD.lifecycle = 'open' AND NEW.lifecycle IN ('closing', 'closed'))
    OR (OLD.lifecycle = 'closing' AND NEW.lifecycle IN ('closed', 'archived'))
)
BEGIN
    SELECT RAISE(ABORT, 'a Project closes forward: Open, Closing, then Closed or Archived');
END;

CREATE TRIGGER IF NOT EXISTS projects_close_after_wrap_up
BEFORE UPDATE OF lifecycle ON projects
WHEN OLD.lifecycle = 'open' AND NEW.lifecycle <> 'open'
    AND (SELECT count(*) FROM project_wrap_up_steps WHERE project_id = NEW.id) < 3
BEGIN SELECT RAISE(ABORT, 'a Project closes after every Wrap up step is recorded'); END;

CREATE TRIGGER IF NOT EXISTS projects_close_records_snapshot
BEFORE UPDATE OF lifecycle ON projects
WHEN OLD.lifecycle = 'open' AND NEW.lifecycle <> 'open'
    AND NOT EXISTS (SELECT 1 FROM project_snapshots WHERE project_id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'Close records the Project''s snapshot first'); END;

CREATE TRIGGER IF NOT EXISTS projects_closing_archives
BEFORE UPDATE OF lifecycle ON projects
WHEN OLD.lifecycle = 'open' AND NEW.lifecycle = 'closing' AND NOT EXISTS (
    SELECT 1 FROM project_wrap_up_steps
    WHERE project_id = NEW.id AND step = 'archive' AND outcome = 'finished'
)
BEGIN SELECT RAISE(ABORT, 'a Project reads Closing only while its archive transfer runs'); END;

-- Only the lifecycle and `updated_at` change once a Project is not open.
CREATE TRIGGER IF NOT EXISTS projects_locked
BEFORE UPDATE OF name, notes, revision, created_at, closed_at, view_mode,
    group_keyword, panel_keyword, profile_id, processing_parent ON projects
WHEN OLD.lifecycle <> 'open' AND NEW.lifecycle IS OLD.lifecycle
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

-- One PlateVault operation per Project at a time (PREP-FR-19): reserved in a
-- write transaction before any effect and settled once.
CREATE TABLE IF NOT EXISTS project_operations (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects (id),
    kind TEXT NOT NULL CHECK (
        kind IN ('apply', 'copy_to_output', 'clean_up', 'trash', 'archive')
    ),
    state TEXT NOT NULL CHECK (state IN ('active', 'settled')),
    reserved_at TEXT NOT NULL,
    settled_at TEXT,
    UNIQUE (project_id, id),
    CHECK ((state = 'settled') = (settled_at IS NOT NULL))
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS project_operations_one_active
    ON project_operations (project_id) WHERE state = 'active';

CREATE TRIGGER IF NOT EXISTS project_operations_reserved_active
BEFORE INSERT ON project_operations
WHEN NEW.state <> 'active'
BEGIN SELECT RAISE(ABORT, 'an operation is reserved active'); END;

CREATE TRIGGER IF NOT EXISTS project_operations_admitted
BEFORE INSERT ON project_operations
WHEN NOT (
    SELECT lifecycle = 'open' OR (lifecycle = 'closing' AND NEW.kind = 'archive')
    FROM projects WHERE id = NEW.project_id
)
BEGIN
    SELECT RAISE(ABORT, 'a Closed Project takes no operation; a Closing one only its archive');
END;

CREATE TRIGGER IF NOT EXISTS project_operations_settle_once
BEFORE UPDATE ON project_operations
WHEN OLD.state = 'settled' OR NEW.id IS NOT OLD.id OR NEW.project_id IS NOT OLD.project_id
    OR NEW.kind IS NOT OLD.kind OR NEW.reserved_at IS NOT OLD.reserved_at
BEGIN SELECT RAISE(ABORT, 'an operation settles once and keeps its identity'); END;

CREATE TRIGGER IF NOT EXISTS project_operations_kept
BEFORE DELETE ON project_operations
BEGIN SELECT RAISE(ABORT, 'an operation record is kept'); END;

-- The Closed snapshot (`ClosedSnapshot` JSON): taken while the Project is
-- still open, in Close's transaction, and immutable after. A Project never
-- applied freezes its desired basis with no generation.
CREATE TABLE IF NOT EXISTS project_snapshots (
    project_id TEXT PRIMARY KEY NOT NULL REFERENCES projects (id),
    applied_generation INTEGER CHECK (applied_generation IS NULL OR applied_generation > 0),
    snapshot TEXT NOT NULL,
    taken_at TEXT NOT NULL,
    CHECK (json_extract(snapshot, '$.projectId') = project_id),
    CHECK (json_extract(snapshot, '$.appliedGeneration') IS applied_generation)
) STRICT;

CREATE TRIGGER IF NOT EXISTS project_snapshots_taken_open
BEFORE INSERT ON project_snapshots
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS project_snapshots_immutable_update
BEFORE UPDATE ON project_snapshots
BEGIN SELECT RAISE(ABORT, 'a Closed snapshot is immutable'); END;

CREATE TRIGGER IF NOT EXISTS project_snapshots_immutable_delete
BEFORE DELETE ON project_snapshots
BEGIN SELECT RAISE(ABORT, 'a Closed snapshot is immutable'); END;

-- Wrap up's recorded steps, in their fixed order. A later step is recorded
-- only after the one before it; reopening an earlier step removes the later
-- ones first. Nothing changes once the Project is not open.
CREATE TABLE IF NOT EXISTS project_wrap_up_steps (
    project_id TEXT NOT NULL REFERENCES projects (id),
    step TEXT NOT NULL CHECK (step IN ('clean_up', 'trash', 'archive')),
    outcome TEXT NOT NULL CHECK (outcome IN ('finished', 'skipped')),
    operation_id TEXT,
    recorded_at TEXT NOT NULL,
    PRIMARY KEY (project_id, step),
    FOREIGN KEY (project_id, operation_id) REFERENCES project_operations (project_id, id)
) STRICT;

CREATE TRIGGER IF NOT EXISTS project_wrap_up_steps_in_order
BEFORE INSERT ON project_wrap_up_steps
WHEN (NEW.step = 'trash' AND NOT EXISTS (
        SELECT 1 FROM project_wrap_up_steps WHERE project_id = NEW.project_id AND step = 'clean_up'
    ))
    OR (NEW.step = 'archive' AND NOT EXISTS (
        SELECT 1 FROM project_wrap_up_steps WHERE project_id = NEW.project_id AND step = 'trash'
    ))
BEGIN SELECT RAISE(ABORT, 'Wrap up runs Clean up, Trash, then Archive'); END;

CREATE TRIGGER IF NOT EXISTS project_wrap_up_steps_reopen_in_order
BEFORE DELETE ON project_wrap_up_steps
WHEN (OLD.step = 'clean_up' AND EXISTS (
        SELECT 1 FROM project_wrap_up_steps WHERE project_id = OLD.project_id AND step = 'trash'
    ))
    OR (OLD.step = 'trash' AND EXISTS (
        SELECT 1 FROM project_wrap_up_steps WHERE project_id = OLD.project_id AND step = 'archive'
    ))
BEGIN SELECT RAISE(ABORT, 'Wrap up runs Clean up, Trash, then Archive'); END;

-- ── The lock on a Project's desired state ──────────────────────────────────
-- Every row a Project owns refuses inserts, updates and deletes once the
-- Project is not open (PRJ-FR-25): Library and calibration changes, Apply
-- and edits never touch a Closed Project.

CREATE TRIGGER IF NOT EXISTS project_wrap_up_steps_locked_insert
BEFORE INSERT ON project_wrap_up_steps
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_wrap_up_steps_locked_update
BEFORE UPDATE ON project_wrap_up_steps
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_wrap_up_steps_locked_delete
BEFORE DELETE ON project_wrap_up_steps
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS project_subjects_locked_insert
BEFORE INSERT ON project_subjects
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_subjects_locked_update
BEFORE UPDATE ON project_subjects
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_subjects_locked_delete
BEFORE DELETE ON project_subjects
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS project_rigs_locked_insert
BEFORE INSERT ON project_rigs
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_rigs_locked_update
BEFORE UPDATE ON project_rigs
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_rigs_locked_delete
BEFORE DELETE ON project_rigs
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS project_goals_locked_insert
BEFORE INSERT ON project_goals
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_goals_locked_update
BEFORE UPDATE ON project_goals
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_goals_locked_delete
BEFORE DELETE ON project_goals
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS project_groups_locked_insert
BEFORE INSERT ON project_groups
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_groups_locked_update
BEFORE UPDATE ON project_groups
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_groups_locked_delete
BEFORE DELETE ON project_groups
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS project_sessions_locked_insert
BEFORE INSERT ON project_sessions
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_sessions_locked_update
BEFORE UPDATE ON project_sessions
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_sessions_locked_delete
BEFORE DELETE ON project_sessions
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS project_captures_locked_insert
BEFORE INSERT ON project_captures
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_captures_locked_update
BEFORE UPDATE ON project_captures
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_captures_locked_delete
BEFORE DELETE ON project_captures
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS project_capture_copies_locked_insert
BEFORE INSERT ON project_capture_copies
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_capture_copies_locked_delete
BEFORE DELETE ON project_capture_copies
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS project_hidden_goals_locked_insert
BEFORE INSERT ON project_hidden_goals
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_hidden_goals_locked_update
BEFORE UPDATE ON project_hidden_goals
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;
CREATE TRIGGER IF NOT EXISTS project_hidden_goals_locked_delete
BEFORE DELETE ON project_hidden_goals
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- A Project's applied state: the one rebuilt View, entry names, the Apply
-- journal and what `View (previous)/` still holds (spec 069 PREP-FR-06/09,
-- PREP-FR-16/19, 066 VSEL-FR-14/20/21, 071 STO-FR-10; D-W98 to D-W100, D-W110,
-- D-W113, D-W114). Manifests are internal CAS generations of one View, never
-- `(rev N)` folders: at most one building, one installed (`View/`) and one
-- previous (`View (previous)/`) per Project, and once built a manifest's
-- entries never change. Entry paths are native-path keys relative to `View/`
-- and leftover paths relative to the Project folder; structured values are
-- shared-model JSON whose key fields the columns repeat and must agree with.

CREATE TABLE IF NOT EXISTS view_manifests (
    project_id TEXT NOT NULL REFERENCES projects (id),
    generation INTEGER NOT NULL CHECK (generation > 0),
    state TEXT NOT NULL CHECK (
        state IN ('building', 'installed', 'previous', 'retired', 'discarded')
    ),
    -- The Apply that built it.
    operation_id TEXT NOT NULL,
    -- The Project revision the build used.
    desired_revision INTEGER NOT NULL CHECK (desired_revision > 0),
    mode TEXT NOT NULL CHECK (mode IN ('symlinks', 'copies')),
    -- `ProjectBasis` JSON: what the build placed it from.
    basis TEXT NOT NULL,
    created_at TEXT NOT NULL,
    installed_at TEXT,
    PRIMARY KEY (project_id, generation),
    FOREIGN KEY (project_id, operation_id) REFERENCES project_operations (project_id, id),
    CHECK (json_extract(basis, '$.mode') = mode),
    CHECK ((state IN ('installed', 'previous', 'retired')) = (installed_at IS NOT NULL))
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS view_manifests_one_building
    ON view_manifests (project_id) WHERE state = 'building';
CREATE UNIQUE INDEX IF NOT EXISTS view_manifests_one_installed
    ON view_manifests (project_id) WHERE state = 'installed';
CREATE UNIQUE INDEX IF NOT EXISTS view_manifests_one_previous
    ON view_manifests (project_id) WHERE state = 'previous';

-- What Open found changed in a generation's View since Apply (`ViewDrift`
-- JSON), until a later Open finds the bytes back and deletes it (PREP-FR-10).
-- A new Apply installs a new generation, which has no row, and a removed
-- generation takes its row with it.
CREATE TABLE IF NOT EXISTS view_drift (
    project_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    drift TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    PRIMARY KEY (project_id, generation),
    FOREIGN KEY (project_id, generation)
        REFERENCES view_manifests (project_id, generation) ON DELETE CASCADE
) STRICT;

CREATE TRIGGER IF NOT EXISTS view_manifests_built_by_apply
BEFORE INSERT ON view_manifests
WHEN NEW.state <> 'building' OR NOT EXISTS (
    SELECT 1 FROM project_operations
    WHERE id = NEW.operation_id AND project_id = NEW.project_id AND kind = 'apply'
        AND state = 'active'
)
BEGIN SELECT RAISE(ABORT, 'a View is built by the Project''s active Apply'); END;

CREATE TRIGGER IF NOT EXISTS view_manifests_generation_grows
BEFORE INSERT ON view_manifests
WHEN NEW.generation
    <= (SELECT coalesce(max(generation), 0) FROM view_manifests WHERE project_id = NEW.project_id)
BEGIN SELECT RAISE(ABORT, 'a View generation only grows'); END;

CREATE TRIGGER IF NOT EXISTS view_manifests_fixed
BEFORE UPDATE OF project_id, generation, operation_id, desired_revision, mode, basis, created_at
    ON view_manifests
WHEN NEW.project_id IS NOT OLD.project_id OR NEW.generation IS NOT OLD.generation
    OR NEW.operation_id IS NOT OLD.operation_id OR NEW.desired_revision IS NOT OLD.desired_revision
    OR NEW.mode IS NOT OLD.mode OR NEW.basis IS NOT OLD.basis OR NEW.created_at IS NOT OLD.created_at
BEGIN SELECT RAISE(ABORT, 'a View manifest is fixed once built'); END;

CREATE TRIGGER IF NOT EXISTS view_manifests_state
BEFORE UPDATE OF state, installed_at ON view_manifests
WHEN (NEW.state IS NOT OLD.state AND NOT (
        (OLD.state = 'building' AND NEW.state IN ('installed', 'discarded'))
        OR (OLD.state = 'installed' AND NEW.state IN ('previous', 'retired'))
        OR (OLD.state = 'previous' AND NEW.state = 'retired')
    ))
    OR (OLD.installed_at IS NOT NULL AND NEW.installed_at IS NOT OLD.installed_at)
BEGIN
    SELECT RAISE(ABORT, 'a View state moves building, installed, previous, then retired');
END;

CREATE TRIGGER IF NOT EXISTS view_manifests_locked
BEFORE UPDATE ON view_manifests
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

CREATE TRIGGER IF NOT EXISTS view_manifests_kept
BEFORE DELETE ON view_manifests
WHEN OLD.state IN ('building', 'installed', 'previous')
    OR (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'only a retired or discarded View record is removed'); END;

-- One placed entry (`ManifestEntry` JSON). A light names its capture and the
-- copy placed; a calibration entry its raw frame or master version. Nothing
-- is a hard link: each Copies entry is its own file (D-W81, 063 FR-005).
CREATE TABLE IF NOT EXISTS view_manifest_entries (
    project_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    seq INTEGER NOT NULL CHECK (seq >= 0),
    path_key BLOB NOT NULL,
    input TEXT NOT NULL CHECK (input IN ('light', 'flat', 'dark', 'bias')),
    placement TEXT NOT NULL CHECK (placement IN ('symlink', 'copy', 'clone')),
    capture_key TEXT,
    asset_id TEXT REFERENCES assets (id),
    master_id TEXT REFERENCES adopted_masters (id),
    group_id TEXT,
    source_sha256 TEXT NOT NULL CHECK (length(source_sha256) = 64),
    entry TEXT NOT NULL,
    PRIMARY KEY (project_id, generation, seq),
    UNIQUE (project_id, generation, path_key),
    FOREIGN KEY (project_id, generation) REFERENCES view_manifests (project_id, generation),
    CHECK ((asset_id IS NULL) <> (master_id IS NULL)),
    CHECK ((input = 'light') = (capture_key IS NOT NULL)),
    CHECK (input <> 'light' OR asset_id IS NOT NULL),
    CHECK (json_extract(entry, '$.seq') = seq),
    CHECK (json_extract(entry, '$.sourceSha256') = source_sha256),
    CHECK (json_extract(entry, '$.placement.kind') = placement)
) STRICT;
-- Archive's repointing and the calibration library's Hide and Move to Trash
-- find the Views that place a source.
CREATE INDEX IF NOT EXISTS view_manifest_entries_asset
    ON view_manifest_entries (asset_id) WHERE asset_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS view_manifest_entries_master
    ON view_manifest_entries (master_id) WHERE master_id IS NOT NULL;

CREATE TRIGGER IF NOT EXISTS view_manifest_entries_built_insert
BEFORE INSERT ON view_manifest_entries
WHEN (SELECT state FROM view_manifests
    WHERE project_id = NEW.project_id AND generation = NEW.generation) IS NOT 'building'
BEGIN SELECT RAISE(ABORT, 'a View''s entries are fixed once built'); END;

CREATE TRIGGER IF NOT EXISTS view_manifest_entries_built_update
BEFORE UPDATE ON view_manifest_entries
WHEN (SELECT state FROM view_manifests
    WHERE project_id = OLD.project_id AND generation = OLD.generation) IS NOT 'building'
BEGIN SELECT RAISE(ABORT, 'a View''s entries are fixed once built'); END;

CREATE TRIGGER IF NOT EXISTS view_manifest_entries_built_delete
BEFORE DELETE ON view_manifest_entries
WHEN (SELECT state FROM view_manifests
    WHERE project_id = OLD.project_id AND generation = OLD.generation)
    IN ('installed', 'previous')
BEGIN SELECT RAISE(ABORT, 'a View''s entries are fixed once built'); END;

-- Symlinks mode places links and, for a frame with a recorded correction,
-- its isolated patched copy (PREP-FR-03, PREP-FR-04); Copies mode copies and
-- clones.
CREATE TRIGGER IF NOT EXISTS view_manifest_entries_mode
BEFORE INSERT ON view_manifest_entries
WHEN CASE (SELECT mode FROM view_manifests
        WHERE project_id = NEW.project_id AND generation = NEW.generation)
    WHEN 'symlinks' THEN NEW.placement <> 'symlink' AND NOT (NEW.placement = 'copy'
        AND coalesce(json_array_length(NEW.entry, '$.headerPatch'), 0) > 0)
    ELSE NEW.placement = 'symlink' END
BEGIN
    SELECT RAISE(ABORT, 'Symlinks mode places links and patched copies, and Copies mode no links');
END;

-- An input's entry basename, fixed for life (PREP-FR-19, D-W114): a newcomer
-- whose name clashes takes a suffix, and the existing entry keeps its name.
CREATE TABLE IF NOT EXISTS project_entry_names (
    project_id TEXT NOT NULL REFERENCES projects (id),
    input TEXT NOT NULL CHECK (input IN ('capture', 'calibration_frame', 'master')),
    input_id TEXT NOT NULL,
    basename TEXT NOT NULL CHECK (
        length(basename) > 0 AND basename NOT IN ('.', '..')
        AND instr(basename, '/') = 0 AND instr(basename, char(92)) = 0
    ),
    reserved_at TEXT NOT NULL,
    PRIMARY KEY (project_id, input, input_id)
) STRICT;

CREATE TRIGGER IF NOT EXISTS project_entry_names_fixed_update
BEFORE UPDATE ON project_entry_names
BEGIN SELECT RAISE(ABORT, 'an entry name is fixed for life'); END;

CREATE TRIGGER IF NOT EXISTS project_entry_names_fixed_delete
BEFORE DELETE ON project_entry_names
BEGIN SELECT RAISE(ABORT, 'an entry name is fixed for life'); END;

CREATE TRIGGER IF NOT EXISTS project_entry_names_locked
BEFORE INSERT ON project_entry_names
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project is locked'); END;

-- One Apply's durable journal (`ApplyJournal`): the phase is recorded before
-- each effect, moves only forward, and settles once with the outcome that is
-- true from where it settled. `expected` is `ExpectedTree` JSON; `stop` is
-- the `ApplyStop` JSON of a Failed or Canceled Apply, one of its codes with
-- its count, and is `canceled` exactly when the outcome is. While Apply
-- waits for a tool to release a file in View (PREP-FR-18), still
-- `build_verified`, `waiting_held` is the JSON of the folder a tool holds
-- (`held`, a `NativePath`) and the application holding it (`holder`, or null;
-- a bare `NativePath` from before it was recorded names none) and
-- `waiting_since` when the wait began; the write that moves
-- the phase on clears both. `report` is the `ApplyReport` JSON it settled
-- with, written by the same write that settles it.
CREATE TABLE IF NOT EXISTS apply_operations (
    operation_id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN (
        'reserved', 'sources_verified', 'building', 'build_verified', 'waiting_for_release',
        'old_moved', 'new_installed', 'manifest_committed', 'foreign_transferred',
        'retiring_previous', 'settled'
    )),
    settled_from TEXT CHECK (settled_from IS NULL OR settled_from IN (
        'reserved', 'sources_verified', 'building', 'build_verified', 'waiting_for_release',
        'old_moved', 'new_installed', 'manifest_committed', 'foreign_transferred',
        'retiring_previous'
    )),
    outcome TEXT CHECK (outcome IS NULL OR outcome IN ('applied', 'failed', 'canceled')),
    expected TEXT NOT NULL,
    stop TEXT CHECK (stop IS NULL OR (json_valid(stop) AND json_extract(stop, '$.code') IS NOT NULL
        AND json_extract(stop, '$.code') IN (
        'canceled', 'interrupted', 'catalog_moved', 'originals_unverified',
        'building_not_cleared', 'entry_not_placed', 'build_unverified', 'view_unreadable',
        'previous_unreadable', 'kept_not_moved', 'project_folder_replaced', 'view_replaced',
        'previous_appeared', 'aside_failed', 'not_installed'
    ))),
    waiting_held TEXT CHECK (waiting_held IS NULL OR json_valid(waiting_held)),
    waiting_since TEXT,
    report TEXT CHECK (report IS NULL OR json_valid(report)),
    updated_at TEXT NOT NULL,
    FOREIGN KEY (project_id, operation_id) REFERENCES project_operations (project_id, id),
    FOREIGN KEY (project_id, generation) REFERENCES view_manifests (project_id, generation),
    CHECK ((phase = 'settled') = (outcome IS NOT NULL)),
    CHECK ((phase = 'settled') = (settled_from IS NOT NULL)),
    CHECK (outcome IS NOT 'applied'
        OR settled_from IN ('manifest_committed', 'foreign_transferred', 'retiring_previous')),
    CHECK (outcome NOT IN ('failed', 'canceled') OR settled_from IN (
        'reserved', 'sources_verified', 'building', 'build_verified', 'waiting_for_release',
        'old_moved'
    )),
    CHECK ((stop IS NOT NULL) = (coalesce(outcome, 'applied') <> 'applied')),
    CHECK (stop IS NULL
        OR (json_extract(stop, '$.code') = 'canceled') = (outcome IS 'canceled')),
    CHECK ((waiting_held IS NULL) = (waiting_since IS NULL)),
    CHECK (waiting_held IS NULL OR phase = 'build_verified'),
    CHECK ((phase = 'settled') = (report IS NOT NULL))
) STRICT;
-- A Project's latest Apply (Home's Next action, PRJ-FR-18 rule 2): the
-- highest generation, since every Apply builds a new manifest.
CREATE INDEX IF NOT EXISTS apply_operations_project
    ON apply_operations (project_id, generation);

CREATE TRIGGER IF NOT EXISTS apply_operations_of_an_apply
BEFORE INSERT ON apply_operations
WHEN (SELECT kind FROM project_operations WHERE id = NEW.operation_id) IS NOT 'apply'
    OR NEW.phase <> 'reserved'
BEGIN SELECT RAISE(ABORT, 'an Apply journal starts Reserved for an Apply operation'); END;

CREATE TRIGGER IF NOT EXISTS apply_operations_forward
BEFORE UPDATE ON apply_operations
WHEN OLD.phase = 'settled' OR NEW.operation_id IS NOT OLD.operation_id
    OR NEW.project_id IS NOT OLD.project_id OR NEW.generation IS NOT OLD.generation
    OR (
        CASE NEW.phase
            WHEN 'reserved' THEN 0 WHEN 'sources_verified' THEN 1 WHEN 'building' THEN 2
            WHEN 'build_verified' THEN 3 WHEN 'waiting_for_release' THEN 4
            WHEN 'old_moved' THEN 5 WHEN 'new_installed' THEN 6
            WHEN 'manifest_committed' THEN 7 WHEN 'foreign_transferred' THEN 8
            WHEN 'retiring_previous' THEN 9 ELSE 10
        END
    ) < (
        CASE OLD.phase
            WHEN 'reserved' THEN 0 WHEN 'sources_verified' THEN 1 WHEN 'building' THEN 2
            WHEN 'build_verified' THEN 3 WHEN 'waiting_for_release' THEN 4
            WHEN 'old_moved' THEN 5 WHEN 'new_installed' THEN 6
            WHEN 'manifest_committed' THEN 7 WHEN 'foreign_transferred' THEN 8
            WHEN 'retiring_previous' THEN 9 ELSE 10
        END
    )
BEGIN SELECT RAISE(ABORT, 'an Apply moves forward through its phases and settles once'); END;

-- An Apply's Project operation settles only after its journal has.
CREATE TRIGGER IF NOT EXISTS project_operations_apply_settled
BEFORE UPDATE OF state ON project_operations
WHEN NEW.state = 'settled' AND OLD.kind = 'apply' AND EXISTS (
    SELECT 1 FROM apply_operations WHERE operation_id = OLD.id AND phase <> 'settled'
)
BEGIN SELECT RAISE(ABORT, 'an Apply settles its journal first'); END;

-- The files PlateVault didn't place, as the Apply sheet listed them with the
-- user's tick (VSEL-FR-20); `evidence` is `EntryEvidence` JSON. Only a ticked
-- file moves, after the swap; `reason` is why one didn't (`ForeignItemFailure`).
-- `claimed` is set before a ticked file's move starts and its outcome is
-- recorded once it ends: only a claimed item still pending, whose move an
-- interruption may have left unfinished, may lose the unfinished copy at its
-- destination (e6tgr).
CREATE TABLE IF NOT EXISTS apply_foreign_items (
    operation_id TEXT NOT NULL REFERENCES apply_operations (operation_id),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    path_key BLOB NOT NULL,
    evidence TEXT NOT NULL,
    ticked INTEGER NOT NULL CHECK (ticked IN (0, 1)),
    state TEXT NOT NULL CHECK (state IN ('pending', 'moved', 'stayed', 'failed')),
    reason TEXT CHECK (reason IS NULL OR reason IN (
        'name_taken', 'changed', 'folder_not_made', 'not_moved'
    )),
    claimed INTEGER NOT NULL DEFAULT 0 CHECK (claimed IN (0, 1)),
    PRIMARY KEY (operation_id, seq),
    UNIQUE (operation_id, path_key),
    CHECK (state <> 'moved' OR ticked = 1),
    CHECK ((state = 'failed') = (reason IS NOT NULL)),
    CHECK (claimed = 0 OR ticked = 1)
) STRICT;

-- What an Apply left behind (STO-FR-10): changed or unverifiable copies,
-- unticked files and links that failed the no-follow check, today in
-- `View (previous)/`. Apply waits until the user has reviewed each (D-W110),
-- and a kept file is not asked about again (decision record §9). Paths are
-- relative to the Project folder; the next Apply moves kept files on to
-- `View (kept)/` and records them moved (D-W110).
CREATE TABLE IF NOT EXISTS view_previous_items (
    project_id TEXT NOT NULL REFERENCES projects (id),
    path_key BLOB NOT NULL,
    reason TEXT NOT NULL CHECK (
        reason IN ('changed_copy', 'unverified_copy', 'unticked_file', 'unverified_link')
    ),
    evidence TEXT NOT NULL,
    review TEXT NOT NULL CHECK (review IN ('pending', 'kept', 'moved', 'trashed')),
    operation_id TEXT,
    recorded_at TEXT NOT NULL,
    reviewed_at TEXT,
    PRIMARY KEY (project_id, path_key),
    FOREIGN KEY (project_id, operation_id) REFERENCES project_operations (project_id, id),
    CHECK ((review = 'pending') = (reviewed_at IS NULL))
) STRICT;

CREATE TRIGGER IF NOT EXISTS view_previous_items_reviewed_once
BEFORE UPDATE OF review ON view_previous_items
WHEN OLD.review <> 'pending' AND NEW.review IS NOT OLD.review
    AND NOT (OLD.review = 'kept' AND NEW.review IN ('moved', 'trashed'))
BEGIN SELECT RAISE(ABORT, 'a reviewed leftover is not asked about again'); END;

CREATE TRIGGER IF NOT EXISTS project_operations_previous_reviewed
BEFORE INSERT ON project_operations
WHEN NEW.kind = 'apply' AND EXISTS (
    SELECT 1 FROM view_previous_items WHERE project_id = NEW.project_id AND review = 'pending'
)
BEGIN
    SELECT RAISE(ABORT, 'Apply waits until every file left in View (previous)/ is reviewed');
END;

-- A kept file's move from `View (previous)/` to `View (kept)/` (D-W110),
-- claimed by the Apply before the move starts and dropped once its outcome
-- is recorded: the file, the kept name it takes and the `EntryEvidence` JSON
-- of what leaves. Recovery of the claiming Apply settles what an
-- interruption left: a move that finished is recorded, and only the claimed
-- kept name may lose the unfinished copy an interrupted copy left there
-- (e6tgr). Paths are relative to the Project folder.
CREATE TABLE IF NOT EXISTS apply_kept_moves (
    operation_id TEXT NOT NULL REFERENCES apply_operations (operation_id),
    path_key BLOB NOT NULL,
    kept_key BLOB NOT NULL,
    evidence TEXT NOT NULL,
    claimed_at TEXT NOT NULL,
    PRIMARY KEY (operation_id, path_key),
    UNIQUE (operation_id, kept_key)
) STRICT;

-- A Closed snapshot freezes the last View that was installed, or none when
-- the Project was never applied.
CREATE TRIGGER IF NOT EXISTS project_snapshots_applied_view
BEFORE INSERT ON project_snapshots
WHEN NEW.applied_generation IS NOT (
    SELECT max(generation) FROM view_manifests
    WHERE project_id = NEW.project_id AND installed_at IS NOT NULL
)
BEGIN
    SELECT RAISE(ABORT, 'a Closed snapshot freezes the last applied View, or none if never applied');
END;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- A Project's `Output/` observations and the once-only offer of a generated
-- master found in its `Processing/` (spec 070 RES-FR-01/02/08/11, CAL-FR-06;
-- D-W93, D-W98). Every file in `Output/` is a Result: nothing is accepted and
-- nothing records which inputs produced it. Paths are native-path keys
-- relative to `Output/` or `Processing/`; `observation` is shared-model
-- `OutputObservation` JSON whose key fields the columns repeat.

CREATE TABLE IF NOT EXISTS project_outputs (
    project_id TEXT NOT NULL REFERENCES projects (id),
    path_key BLOB NOT NULL,
    observation TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('settling', 'settled', 'unreadable')),
    origin TEXT NOT NULL CHECK (origin IN ('observed', 'copied')),
    -- The panel group whose `Output/Panels/` folder holds the file.
    panel_group_id TEXT,
    -- The digest Copy to Output verified; the watcher never hashes.
    sha256 TEXT CHECK (sha256 IS NULL OR length(sha256) = 64),
    first_seen_at TEXT NOT NULL,
    last_observed_at TEXT NOT NULL,
    PRIMARY KEY (project_id, path_key),
    CHECK (origin <> 'copied' OR sha256 IS NOT NULL),
    CHECK (json_extract(observation, '$.state') = state),
    CHECK (json_extract(observation, '$.origin') = origin),
    CHECK (json_extract(observation, '$.panelGroupId') IS panel_group_id),
    CHECK (json_extract(observation, '$.sha256') IS sha256)
) STRICT;

CREATE TRIGGER IF NOT EXISTS project_outputs_panel_insert
BEFORE INSERT ON project_outputs
WHEN NEW.panel_group_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM project_groups
    WHERE id = NEW.panel_group_id AND project_id = NEW.project_id AND panel = 1
)
BEGIN SELECT RAISE(ABORT, 'an Output file belongs only to a panel group of its Project'); END;

CREATE TRIGGER IF NOT EXISTS project_outputs_panel_update
BEFORE UPDATE OF panel_group_id ON project_outputs
WHEN NEW.panel_group_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM project_groups
    WHERE id = NEW.panel_group_id AND project_id = NEW.project_id AND panel = 1
)
BEGIN SELECT RAISE(ABORT, 'an Output file belongs only to a panel group of its Project'); END;

-- A Closed Project's Output step is read-only (RES-FR-07): its observations,
-- Kinds and Channels stay as they were when it closed.
CREATE TRIGGER IF NOT EXISTS project_outputs_open_insert
BEFORE INSERT ON project_outputs
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project''s Output is read-only'); END;

CREATE TRIGGER IF NOT EXISTS project_outputs_open_update
BEFORE UPDATE ON project_outputs
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
    OR NEW.project_id IS NOT OLD.project_id OR NEW.path_key IS NOT OLD.path_key
BEGIN SELECT RAISE(ABORT, 'a Closed Project''s Output is read-only'); END;

CREATE TRIGGER IF NOT EXISTS project_outputs_open_delete
BEFORE DELETE ON project_outputs
WHEN (SELECT lifecycle FROM projects WHERE id = OLD.project_id) IS NOT 'open'
BEGIN SELECT RAISE(ABORT, 'a Closed Project''s Output is read-only'); END;

-- A Copy to Output in flight (RES-FR-02): the Project's `copy_to_output`
-- operation, the storage journal operation that copies the file, and the
-- `OutputObservation` JSON it lists once the copy verifies. The row goes when
-- the copy settles, so nothing durable links a Result to its source.
CREATE TABLE IF NOT EXISTS output_copies (
    operation_id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL,
    storage_operation_id TEXT NOT NULL UNIQUE REFERENCES storage_operations (id),
    path_key BLOB NOT NULL,
    observation TEXT NOT NULL,
    UNIQUE (project_id, path_key),
    FOREIGN KEY (project_id, operation_id) REFERENCES project_operations (project_id, id),
    CHECK (json_extract(observation, '$.origin') = 'copied'),
    CHECK (json_extract(observation, '$.sha256') IS NOT NULL)
) STRICT;

CREATE TRIGGER IF NOT EXISTS output_copies_reserved
BEFORE INSERT ON output_copies
WHEN NOT EXISTS (
    SELECT 1 FROM project_operations
    WHERE id = NEW.operation_id AND project_id = NEW.project_id AND kind = 'copy_to_output'
        AND state = 'active'
)
BEGIN SELECT RAISE(ABORT, 'a Copy to Output runs under the Project''s active copy operation'); END;

-- A Copy to Output's operation settles only after its copy has.
CREATE TRIGGER IF NOT EXISTS project_operations_copy_settled
BEFORE UPDATE OF state ON project_operations
WHEN NEW.state = 'settled' AND OLD.kind = 'copy_to_output' AND EXISTS (
    SELECT 1 FROM output_copies WHERE operation_id = OLD.id
)
BEGIN SELECT RAISE(ABORT, 'a Copy to Output settles its copy first'); END;

-- CAL's once-only offer (`ProcessingMasterOffer` JSON in `offer`): a digest
-- is offered once per Project, whatever path a rerun writes it to.
CREATE TABLE IF NOT EXISTS processing_master_offers (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects (id),
    path_key BLOB NOT NULL,
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    kind TEXT NOT NULL CHECK (kind IN ('bias', 'dark', 'flat')),
    offer TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('offered', 'dismissed', 'adopted')),
    offered_at TEXT NOT NULL,
    decided_at TEXT,
    UNIQUE (project_id, sha256),
    CHECK ((state = 'offered') = (decided_at IS NULL))
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Wrap up's own records (spec 065 PRJ-FR-14/15/25, 071 STO-FR-01/04/06/13 to
-- STO-FR-16; D-W43, D-W80, D-W97, D-W111): the View entries Clean up removed,
-- the files a Trash step moved, the files an archive moves and the kept-View
-- links it repointed. The file work itself runs through the storage journal
-- (storage.sql); each row here names its journal item by `seq`. Paths are
-- native-path keys relative to the location the row names; structured values
-- are shared-model JSON.

-- A View entry Clean up removed (STO-FR-01/04), by its manifest seq: a Closed
-- Project's kept View is its last installed manifest less these. Recorded
-- only by the Project's own Clean up while it is open, and kept.
CREATE TABLE IF NOT EXISTS view_entry_removals (
    project_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    operation_id TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('deleted', 'trashed')),
    removed_at TEXT NOT NULL,
    PRIMARY KEY (project_id, generation, seq),
    FOREIGN KEY (project_id, generation, seq)
        REFERENCES view_manifest_entries (project_id, generation, seq),
    FOREIGN KEY (project_id, operation_id) REFERENCES project_operations (project_id, id)
) STRICT;

CREATE TRIGGER IF NOT EXISTS view_entry_removals_by_clean_up
BEFORE INSERT ON view_entry_removals
WHEN NOT EXISTS (
    SELECT 1 FROM project_operations
    WHERE id = NEW.operation_id AND project_id = NEW.project_id AND kind = 'clean_up'
        AND state = 'active'
)
BEGIN SELECT RAISE(ABORT, 'only the Project''s running Clean up removes a View entry'); END;

CREATE TRIGGER IF NOT EXISTS view_entry_removals_kept_update
BEFORE UPDATE ON view_entry_removals
BEGIN SELECT RAISE(ABORT, 'a removal record is kept'); END;
CREATE TRIGGER IF NOT EXISTS view_entry_removals_kept_delete
BEFORE DELETE ON view_entry_removals
BEGIN SELECT RAISE(ABORT, 'a removal record is kept'); END;

-- One item a Trash step moves (PRJ-FR-15, STO-FR-14 to STO-FR-16): the row it
-- came from, the frame or copy it names, and whether the catalog took its
-- Trashed outcome. Only a ticked row is ever recorded here (D-W43).
CREATE TABLE IF NOT EXISTS wrap_up_trash_items (
    storage_operation_id TEXT NOT NULL REFERENCES storage_operations (id),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    project_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    trash_group TEXT NOT NULL CHECK (
        trash_group IN ('rejected_frames', 'processing_files', 'duplicate_copies')
    ),
    -- The frame's capture key or the duplicate copy's asset id.
    item_id TEXT,
    -- The library copy it moves; a Processing file is none.
    asset_id TEXT REFERENCES assets (id),
    recorded_at TEXT,
    PRIMARY KEY (storage_operation_id, seq),
    FOREIGN KEY (project_id, operation_id) REFERENCES project_operations (project_id, id),
    CHECK ((trash_group = 'processing_files') = (asset_id IS NULL)),
    CHECK ((trash_group = 'processing_files') = (item_id IS NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS wrap_up_trash_items_operation
    ON wrap_up_trash_items (operation_id);

CREATE TRIGGER IF NOT EXISTS wrap_up_trash_items_by_trash
BEFORE INSERT ON wrap_up_trash_items
WHEN NOT EXISTS (
    SELECT 1 FROM project_operations
    WHERE id = NEW.operation_id AND project_id = NEW.project_id AND kind = 'trash'
        AND state = 'active'
)
BEGIN SELECT RAISE(ABORT, 'only the Project''s running Trash step records a move'); END;

-- One file an archive moves (STO-FR-06/07/13): its session, where it goes,
-- the kept-View links that read it (`KeptViewLink` JSON), and whether the
-- catalog record moved to the verified archive copy. Wrap up's archive names
-- its Project operation; Sessions > Archive has none.
CREATE TABLE IF NOT EXISTS archive_moves (
    storage_operation_id TEXT NOT NULL REFERENCES storage_operations (id),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    project_id TEXT,
    project_operation_id TEXT,
    session_id TEXT NOT NULL REFERENCES sessions (id),
    asset_id TEXT NOT NULL REFERENCES assets (id),
    from_location_id TEXT NOT NULL REFERENCES locations (id),
    from_path BLOB NOT NULL,
    -- The record's observation the review read; the record moves only from it.
    from_fingerprint TEXT NOT NULL,
    to_location_id TEXT NOT NULL REFERENCES locations (id),
    to_path BLOB NOT NULL,
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    links TEXT NOT NULL,
    repointed_at TEXT,
    outcome TEXT CHECK (outcome IN ('archived', 'source_retained', 'blocked', 'uncertain')),
    reason TEXT,
    PRIMARY KEY (storage_operation_id, seq),
    FOREIGN KEY (project_id, project_operation_id) REFERENCES project_operations (project_id, id),
    CHECK ((project_id IS NULL) = (project_operation_id IS NULL)),
    CHECK (outcome IS NOT 'archived' OR repointed_at IS NOT NULL),
    CHECK ((outcome IN ('blocked', 'uncertain', 'source_retained')) <= (reason IS NOT NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS archive_moves_project_operation
    ON archive_moves (project_operation_id) WHERE project_operation_id IS NOT NULL;
-- The moves whose record left its source and whose original waits there to
-- be retired: new-capture discovery reads them per source location
-- (`Catalog::location_recorded_paths`). Settled rows, which are kept, stay out.
CREATE INDEX IF NOT EXISTS archive_moves_in_flight
    ON archive_moves (from_location_id) WHERE repointed_at IS NOT NULL AND outcome IS NULL;

-- A move settles once, except that a retry (STO-FR-08) reopens a blocked or
-- source-retained one: its outcome and reason clear and nothing else changes
-- (`Catalog::reopen_archive_move`). Recreated on every open, so an existing
-- catalog takes the retry rule without a schema version.
DROP TRIGGER IF EXISTS archive_moves_settle_once;
CREATE TRIGGER archive_moves_settle_once
BEFORE UPDATE ON archive_moves
WHEN (OLD.outcome IS NOT NULL AND NOT (
        OLD.outcome IN ('blocked', 'source_retained')
        AND NEW.outcome IS NULL AND NEW.reason IS NULL
    ))
    OR NEW.storage_operation_id IS NOT OLD.storage_operation_id OR NEW.seq IS NOT OLD.seq
    OR NEW.asset_id IS NOT OLD.asset_id OR NEW.to_path IS NOT OLD.to_path
    OR (OLD.repointed_at IS NOT NULL AND NEW.repointed_at IS NOT OLD.repointed_at)
BEGIN SELECT RAISE(ABORT, 'an archive move settles once and keeps its identity'); END;

-- When each archive move settled, and what it was refused at
-- (`ArchiveRefused`): the file, its unverified copy, a kept-View link or the
-- archive folder, so Activity names the real subject of its reason and ends
-- a Sessions > Archive when its last move settled, not when its last copy
-- verified. Written with the move's outcome; a move settled before this
-- table existed has none. `refused` is NULL for an archived move.
CREATE TABLE IF NOT EXISTS archive_move_settlements (
    storage_operation_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    refused TEXT CHECK (refused IN ('file', 'unverified_copy', 'view_link', 'archive_folder')),
    settled_at TEXT NOT NULL,
    PRIMARY KEY (storage_operation_id, seq),
    FOREIGN KEY (storage_operation_id, seq) REFERENCES archive_moves (storage_operation_id, seq)
) STRICT;

-- The kept-View link a move was refused at (`ArchiveRefused::ViewLink`): the
-- link a final no-follow check found changed since its repoint, so progress
-- shows that reference as blocked, not as the completed repoint it once was.
-- Written with the move's settlement and removed when a retry reopens it.
CREATE TABLE IF NOT EXISTS archive_move_refused_links (
    storage_operation_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    project_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    entry_seq INTEGER NOT NULL,
    PRIMARY KEY (storage_operation_id, seq, project_id, generation, entry_seq),
    FOREIGN KEY (storage_operation_id, seq) REFERENCES archive_moves (storage_operation_id, seq)
) STRICT;

-- A kept-View link an archive repointed (D-W111, STO-FR-06): recorded beside
-- the frozen manifest, so a Closed Project's sessions, goals, snapshot and
-- Wrap up record stay unchanged. The entry's latest repoint names the target
-- it now reads, with the SHA-256 the transfer verified, and the link's own
-- identity, which a later no-follow check expects.
CREATE TABLE IF NOT EXISTS view_entry_repoints (
    project_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    storage_operation_id TEXT NOT NULL REFERENCES storage_operations (id),
    target_location_id TEXT NOT NULL REFERENCES locations (id),
    target_path BLOB NOT NULL,
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    link_identity TEXT NOT NULL,
    repointed_at TEXT NOT NULL,
    PRIMARY KEY (project_id, generation, seq, storage_operation_id),
    FOREIGN KEY (project_id, generation, seq)
        REFERENCES view_manifest_entries (project_id, generation, seq)
) STRICT;

CREATE TRIGGER IF NOT EXISTS view_entry_repoints_kept_view
BEFORE INSERT ON view_entry_repoints
WHEN (SELECT lifecycle FROM projects WHERE id = NEW.project_id) IS 'open'
BEGIN SELECT RAISE(ABORT, 'only a Closed Project''s kept View is repointed'); END;

CREATE TRIGGER IF NOT EXISTS view_entry_repoints_kept_update
BEFORE UPDATE ON view_entry_repoints
BEGIN SELECT RAISE(ABORT, 'a repoint record is kept'); END;
CREATE TRIGGER IF NOT EXISTS view_entry_repoints_kept_delete
BEFORE DELETE ON view_entry_repoints
BEGIN SELECT RAISE(ABORT, 'a repoint record is kept'); END;

-- One item a library clean-up moves (STO-FR-18, LIB-FR-22): a Trash journal
-- no Project owns. Written in the transaction that records the journal, so
-- only an operation the clean-up itself confirmed is ever resumed as one.
-- `asset_id` is the reviewed copy: recovery reconciles it, never whatever
-- now sits at its path. `item_id` is the frame's capture key for a rejected
-- frame (its copies move as a group) or the copy's own id for a duplicate.
-- `recorded_at` is set in the transaction that records the reviewed copy
-- Trashed; `unrecorded_reason` holds why the catalog refused to, so that
-- copy is reported and never retried while its siblings still reconcile.
CREATE TABLE IF NOT EXISTS library_cleanup_items (
    storage_operation_id TEXT NOT NULL REFERENCES storage_operations (id),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    trash_group TEXT NOT NULL CHECK (trash_group IN ('rejected_frames', 'duplicate_copies')),
    item_id TEXT NOT NULL,
    asset_id TEXT NOT NULL REFERENCES assets (id),
    recorded_at TEXT,
    unrecorded_reason TEXT,
    -- Set in the transaction that read the copy's holds and found none: from
    -- then until its item settles, no View entry or pin may name the copy.
    reserved_at TEXT,
    PRIMARY KEY (storage_operation_id, seq)
) STRICT;

-- A copy a library clean-up has reserved for its move takes no new hold
-- until its item settles: no View entry
-- and no calibration pin names it. Execution reads the holds and records the
-- reservation in one write transaction, so a hold either predates the
-- reservation and keeps the copy, or waits until the move settled.
CREATE VIEW IF NOT EXISTS library_cleanup_reserved AS
SELECT c.asset_id FROM library_cleanup_items c
JOIN storage_items s ON s.op_id = c.storage_operation_id AND s.seq = c.seq
WHERE c.reserved_at IS NOT NULL AND s.outcome IS NULL;

CREATE TRIGGER IF NOT EXISTS view_entry_not_on_reserved_copy
BEFORE INSERT ON view_manifest_entries
WHEN NEW.asset_id IN (SELECT asset_id FROM library_cleanup_reserved)
BEGIN SELECT RAISE(ABORT, 'the copy is being moved to the OS Trash by a library clean-up'); END;

CREATE TRIGGER IF NOT EXISTS view_entry_not_moved_to_reserved_copy
BEFORE UPDATE OF asset_id ON view_manifest_entries
WHEN NEW.asset_id IN (SELECT asset_id FROM library_cleanup_reserved)
BEGIN SELECT RAISE(ABORT, 'the copy is being moved to the OS Trash by a library clean-up'); END;

CREATE TRIGGER IF NOT EXISTS calibration_pin_not_on_reserved_copy_insert
BEFORE INSERT ON session_calibration_kinds
WHEN NEW.state = 'pinned' AND (
    EXISTS (SELECT 1 FROM json_each(NEW.pin, '$.target.files') f
            WHERE json_extract(f.value, '$.assetId')
                IN (SELECT asset_id FROM library_cleanup_reserved))
    OR EXISTS (SELECT 1 FROM adopted_masters m JOIN assets a
            ON a.location_id = m.location_id AND a.path_key = m.path_key
            WHERE m.id = NEW.input_master_id
            AND a.id IN (SELECT asset_id FROM library_cleanup_reserved)))
BEGIN SELECT RAISE(ABORT, 'the copy is being moved to the OS Trash by a library clean-up'); END;

CREATE TRIGGER IF NOT EXISTS calibration_pin_not_on_reserved_copy_update
BEFORE UPDATE OF state, pin, input_master_id ON session_calibration_kinds
WHEN NEW.state = 'pinned' AND (
    EXISTS (SELECT 1 FROM json_each(NEW.pin, '$.target.files') f
            WHERE json_extract(f.value, '$.assetId')
                IN (SELECT asset_id FROM library_cleanup_reserved))
    OR EXISTS (SELECT 1 FROM adopted_masters m JOIN assets a
            ON a.location_id = m.location_id AND a.path_key = m.path_key
            WHERE m.id = NEW.input_master_id
            AND a.id IN (SELECT asset_id FROM library_cleanup_reserved)))
BEGIN SELECT RAISE(ABORT, 'the copy is being moved to the OS Trash by a library clean-up'); END;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
-- Issue dismissals (063 FR-032, D-W92, D-W158): the fingerprint of each issue
-- the user dismissed, which is its kind, subject, count and bytes. An issue
-- counts again as soon as its fingerprint differs. Reading never writes here:
-- a row goes on Restore, or when a location's availability write ends the
-- offline or denied issue it hides, so going offline again brings it back.
-- Dismissing changes nothing else.

CREATE TABLE IF NOT EXISTS issue_dismissals (
    fingerprint TEXT PRIMARY KEY NOT NULL CHECK (length(fingerprint) > 0),
    dismissed_at TEXT NOT NULL
) STRICT;

-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
-- Entity versions for Undo (063 FR-029): the version of each entity that has
-- no revision of its own (a frame type's naming template, one rig's hidden
-- FILTER values, one session's review record). Every write to such an entity
-- moves its version by one in the write's own transaction, so an Undo can tell
-- whether anything changed the entity since the action it reverses. A missing
-- row is version 0. Bookkeeping only, never a setting.

CREATE TABLE IF NOT EXISTS entity_versions (
    kind TEXT NOT NULL CHECK (length(kind) > 0),
    entity_id TEXT NOT NULL CHECK (length(entity_id) > 0),
    version INTEGER NOT NULL CHECK (version > 0),
    PRIMARY KEY (kind, entity_id)
);

-- A session's review version also moves with every change to anything its
-- review reads, whichever code path writes it (063 FR-029, r5): a frame's
-- mark (quality and its basis), its availability (Trash), its fingerprint and
-- pending verification (copy joins), a frame joining or leaving the session,
-- and the session's own grouping or supersession. A review judges logical
-- captures, whose copies at other locations are joined by digest, so a
-- change to a copy moves the version of every session holding one of the
-- digest's copies. An Undo of Reopen review is then stale after any such
-- change, even one a later write reverted. A write that changes none of
-- these columns moves nothing.
CREATE TRIGGER IF NOT EXISTS session_review_version_on_frame
AFTER UPDATE OF quality, quality_basis, availability, fingerprint, verification_pending, session_id
ON assets
WHEN NEW.quality IS NOT OLD.quality
    OR NEW.quality_basis IS NOT OLD.quality_basis
    OR NEW.availability IS NOT OLD.availability
    OR NEW.fingerprint IS NOT OLD.fingerprint
    OR NEW.verification_pending IS NOT OLD.verification_pending
    OR NEW.session_id IS NOT OLD.session_id
BEGIN
    INSERT INTO entity_versions (kind, entity_id, version)
        SELECT 'session-review', id, 1 FROM (
            SELECT NEW.session_id AS id
            UNION SELECT OLD.session_id
            UNION SELECT session_id FROM assets WHERE content_sha256 IN (
                json_extract(NEW.fingerprint, '$.contentSha256'),
                json_extract(OLD.fingerprint, '$.contentSha256')
            )
        ) WHERE id IS NOT NULL
        ON CONFLICT (kind, entity_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER IF NOT EXISTS session_review_version_on_frame_added
AFTER INSERT ON assets
BEGIN
    INSERT INTO entity_versions (kind, entity_id, version)
        SELECT 'session-review', id, 1 FROM (
            SELECT NEW.session_id AS id
            UNION SELECT session_id FROM assets
                WHERE content_sha256 = json_extract(NEW.fingerprint, '$.contentSha256')
        ) WHERE id IS NOT NULL
        ON CONFLICT (kind, entity_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER IF NOT EXISTS session_review_version_on_frame_removed
AFTER DELETE ON assets
BEGIN
    INSERT INTO entity_versions (kind, entity_id, version)
        SELECT 'session-review', id, 1 FROM (
            SELECT OLD.session_id AS id
            UNION SELECT session_id FROM assets
                WHERE content_sha256 = json_extract(OLD.fingerprint, '$.contentSha256')
        ) WHERE id IS NOT NULL
        ON CONFLICT (kind, entity_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER IF NOT EXISTS session_review_version_on_grouping
AFTER UPDATE OF grouping_revision, superseded_by ON sessions
WHEN NEW.grouping_revision IS NOT OLD.grouping_revision
    OR NEW.superseded_by IS NOT OLD.superseded_by
BEGIN
    INSERT INTO entity_versions (kind, entity_id, version)
        VALUES ('session-review', NEW.id, 1)
        ON CONFLICT (kind, entity_id) DO UPDATE SET version = version + 1;
END;

