-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Refusals and failed saves for Activity (astro-plan-wre19.24). Each row is a
-- finished fact: what was attempted, what it affected, why it did not happen
-- and the command that repeats it. The table is additive and idempotent, so a
-- catalog of this schema version gains it on open.

CREATE TABLE IF NOT EXISTS activity_records (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('refusal', 'failed_save')),
    action TEXT NOT NULL CHECK (trim(action) <> ''),
    subject_kind TEXT NOT NULL CHECK (trim(subject_kind) <> ''),
    subject_id TEXT,
    subject_label TEXT NOT NULL,
    reason TEXT NOT NULL CHECK (trim(reason) <> ''),
    retry_command TEXT,
    retry_payload TEXT,
    recorded_at TEXT NOT NULL,
    CHECK ((retry_command IS NULL) = (retry_payload IS NULL))
) STRICT;

-- Committed settings edits for Activity (astro_plan-bsgbt, J10 S3, FR-130):
-- the settings a save changed, the value it replaced and the one it
-- committed, each as JSON text. A save that left the value as it was is not
-- an edit and has no row. Additive like `activity_records`.
CREATE TABLE IF NOT EXISTS settings_edits (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    action TEXT NOT NULL CHECK (trim(action) <> ''),
    subject_id TEXT,
    subject_label TEXT NOT NULL,
    before_value TEXT NOT NULL,
    after_value TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    CHECK (before_value <> after_value)
) STRICT;
