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
