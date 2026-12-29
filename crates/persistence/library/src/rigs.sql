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
    -- JSON array of `{centreNm, fwhmNm}`, 1 to 8 (spec 047 FR-010c).
    passbands TEXT NOT NULL CHECK (json_array_length(passbands) BETWEEN 1 AND 8),
    -- JSON array of the bands derived from `passbands`; empty for a filter
    -- whose passbands map to no band (ArIII).
    bands TEXT NOT NULL,
    -- 1 grades the filter by its bands' Moon curves instead of the physical
    -- model (spec 047 FR-030); a filter with no band cannot set it.
    curve_override INTEGER NOT NULL DEFAULT 0 CHECK (
        curve_override IN (0, 1) AND (curve_override = 0 OR bands <> '[]')
    ),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- The user's own aliases of the built-in filters (F-33 part 2). The built-ins
-- and their seeded aliases are code; `alias_key` is the lowercase trimmed alias,
-- so one alias names one filter whatever its case.
CREATE TABLE IF NOT EXISTS builtin_filter_aliases (
    alias_key TEXT PRIMARY KEY NOT NULL,
    alias TEXT NOT NULL CHECK (length(trim(alias)) > 0),
    filter TEXT NOT NULL,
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
