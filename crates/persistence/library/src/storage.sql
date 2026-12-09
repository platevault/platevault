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
