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
