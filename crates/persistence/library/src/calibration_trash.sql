-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
-- Move to Trash of a library master (CAL-FR-17): its versions are reserved
-- against new Project use in the transaction that checks use last, before any
-- file moves, and the reservation is released when the catalog records what
-- moved. While a version is reserved, no Project takes a session pinned to it,
-- no session in a Project is pinned to it, no View places it and no snapshot
-- names it. A reservation lives only while its move runs: every open clears
-- the ones a stopped app left, so a master is never held for good.
CREATE TABLE IF NOT EXISTS master_trash_reservations (
    version_id TEXT PRIMARY KEY NOT NULL REFERENCES adopted_masters (id),
    reserved_at TEXT NOT NULL
) STRICT;
DELETE FROM master_trash_reservations;

CREATE TRIGGER IF NOT EXISTS project_sessions_trash_reserved
BEFORE INSERT ON project_sessions
WHEN EXISTS (SELECT 1 FROM session_calibration_kinds k
    JOIN master_trash_reservations r ON r.version_id = k.input_master_id
    WHERE k.session_id = NEW.session_id AND k.state = 'pinned')
BEGIN SELECT RAISE(ABORT, 'the session''s master is being moved to the Trash'); END;

CREATE TRIGGER IF NOT EXISTS session_calibration_kinds_trash_reserved
BEFORE UPDATE OF state, input_master_id ON session_calibration_kinds
WHEN NEW.state = 'pinned'
    AND NEW.input_master_id IN (SELECT version_id FROM master_trash_reservations)
    AND (OLD.state IS NOT 'pinned' OR OLD.input_master_id IS NOT NEW.input_master_id)
    AND EXISTS (SELECT 1 FROM project_sessions WHERE session_id = NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'the master is being moved to the Trash'); END;

CREATE TRIGGER IF NOT EXISTS view_manifest_entries_trash_reserved
BEFORE INSERT ON view_manifest_entries
WHEN NEW.master_id IN (SELECT version_id FROM master_trash_reservations)
BEGIN SELECT RAISE(ABORT, 'the master is being moved to the Trash'); END;

CREATE TRIGGER IF NOT EXISTS project_snapshots_trash_reserved
BEFORE INSERT ON project_snapshots
WHEN EXISTS (SELECT 1 FROM json_tree(NEW.snapshot) t
    JOIN master_trash_reservations r ON r.version_id = t.value
    WHERE t.key = 'masterId')
BEGIN SELECT RAISE(ABORT, 'the master is being moved to the Trash'); END;
