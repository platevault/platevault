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
