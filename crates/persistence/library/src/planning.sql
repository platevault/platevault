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

-- Each night's plan (D-W151, PLAN-TGT-FR-18), keyed by its site-local
-- evening date. The row keeps its revision after its last Target leaves, so
-- no revision of a night's plan is reused.
CREATE TABLE IF NOT EXISTS night_plans (
    night TEXT PRIMARY KEY NOT NULL CHECK (night GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- The Targets in a night's plan, in schedule order; never a column of `targets`.
CREATE TABLE IF NOT EXISTS night_plan_targets (
    night TEXT NOT NULL REFERENCES night_plans (night),
    target_id TEXT NOT NULL REFERENCES targets (id),
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (night, target_id),
    UNIQUE (night, position)
) STRICT;
CREATE INDEX IF NOT EXISTS night_plan_targets_target ON night_plan_targets (target_id);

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
