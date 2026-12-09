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
