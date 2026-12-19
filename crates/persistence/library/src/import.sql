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

-- The availability epoch of each folder an import source path was seen at
-- (STO-IMP-FR-06). It moves, to a value never used before, each time any path
-- of the folder finds it gone, or back after that, and when a path leaves it
-- for another folder. `identity` is the folder's identity (JSON), NULL for a
-- path that never found a folder; `present` is the last look's answer.
-- A preview's digest stands only while the epoch it was read under is current.
CREATE TABLE IF NOT EXISTS import_source_folders (
    id INTEGER PRIMARY KEY,
    identity TEXT,
    epoch INTEGER NOT NULL CHECK (epoch >= 0),
    present INTEGER NOT NULL CHECK (present IN (0, 1))
) STRICT;

-- The folder each import source path (by its components) was last seen at.
-- A path keeps its folder while the folder is gone, so every spelling of it
-- shares the folder's epoch across a loss.
CREATE TABLE IF NOT EXISTS import_source_paths (
    path BLOB PRIMARY KEY NOT NULL,
    folder INTEGER NOT NULL REFERENCES import_source_folders (id)
) STRICT;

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

-- Every answer the user gave in review (LIB-FR-24), appended and never
-- changed or removed: a changed answer is a new row with a higher seq.
-- `items` is the JSON array of item seqs the answer is about, `answer` the
-- answer (JSON, `ImportAnswer`).
CREATE TABLE IF NOT EXISTS import_answers (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    op_id TEXT NOT NULL REFERENCES import_operations (id),
    items TEXT NOT NULL,
    answer TEXT NOT NULL,
    recorded_at TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS import_answers_op ON import_answers (op_id, seq);

CREATE TRIGGER IF NOT EXISTS import_answers_never_changed
BEFORE UPDATE ON import_answers
BEGIN
    SELECT RAISE(ABORT, 'import answers are append-only');
END;

CREATE TRIGGER IF NOT EXISTS import_answers_never_removed
BEFORE DELETE ON import_answers
BEGIN
    SELECT RAISE(ABORT, 'import answers are append-only');
END;

-- What became of each answer on each library session, by the answer's seq:
-- applied (written, or already so), superseded (a later answer or a change
-- since review decides the session) or refused (the catalog refused the
-- write for what it is; `detail` says why). A Retry of a refused answer
-- that then applies adds its applied row. Appended and never changed or
-- removed.
CREATE TABLE IF NOT EXISTS import_answer_outcomes (
    answer_seq INTEGER NOT NULL REFERENCES import_answers (seq),
    session_id TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('applied', 'superseded', 'refused')),
    detail TEXT,
    recorded_at TEXT NOT NULL,
    PRIMARY KEY (answer_seq, session_id, outcome)
) STRICT;

CREATE TRIGGER IF NOT EXISTS import_answer_outcomes_never_changed
BEFORE UPDATE ON import_answer_outcomes
BEGIN
    SELECT RAISE(ABORT, 'import answer outcomes are append-only');
END;

CREATE TRIGGER IF NOT EXISTS import_answer_outcomes_never_removed
BEFORE DELETE ON import_answer_outcomes
BEGIN
    SELECT RAISE(ABORT, 'import answer outcomes are append-only');
END;

-- #2407 r13, one sequence space: every import answer and every calibration
-- decision the user makes on a session's kind (confirm, No, reassign) takes
-- a seq from one counter, import_answers' AUTOINCREMENT sequence. The
-- latest entry on a (session, kind) is its target. Additive tables, created
-- at open like the rest of this file; nothing earlier changes.
--
-- A user's decision on a session's kind, with the seq it took.
CREATE TABLE IF NOT EXISTS calibration_decisions (
    seq INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('bias', 'dark', 'flat')),
    decided_at TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS calibration_decisions_kind
    ON calibration_decisions (session_id, kind, seq);

CREATE TRIGGER IF NOT EXISTS calibration_decisions_never_changed
BEFORE UPDATE ON calibration_decisions
BEGIN
    SELECT RAISE(ABORT, 'calibration decisions are append-only');
END;

CREATE TRIGGER IF NOT EXISTS calibration_decisions_never_removed
BEFORE DELETE ON calibration_decisions
BEGIN
    SELECT RAISE(ABORT, 'calibration decisions are append-only');
END;

-- The (session, kind) each answer of a started import reached once its
-- frames were in: an answer counts toward that kind's target from then on,
-- whatever became of it. Appended and never changed or removed.
CREATE TABLE IF NOT EXISTS import_answer_sessions (
    answer_seq INTEGER NOT NULL REFERENCES import_answers (seq),
    session_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('bias', 'dark', 'flat')),
    recorded_at TEXT NOT NULL,
    PRIMARY KEY (answer_seq, session_id, kind)
) STRICT;

CREATE INDEX IF NOT EXISTS import_answer_sessions_kind
    ON import_answer_sessions (session_id, kind, answer_seq);

CREATE TRIGGER IF NOT EXISTS import_answer_sessions_never_changed
BEFORE UPDATE ON import_answer_sessions
BEGIN
    SELECT RAISE(ABORT, 'import answer sessions are append-only');
END;

CREATE TRIGGER IF NOT EXISTS import_answer_sessions_never_removed
BEFORE DELETE ON import_answer_sessions
BEGIN
    SELECT RAISE(ABORT, 'import answer sessions are append-only');
END;

-- A calibration answer with an outcome already reached its session.
INSERT OR IGNORE INTO import_answer_sessions (answer_seq, session_id, kind, recorded_at)
    SELECT p.answer_seq, p.session_id, json_extract(a.answer, '$.kind'), p.recorded_at
    FROM import_answer_outcomes p JOIN import_answers a ON a.seq = p.answer_seq
    WHERE json_extract(a.answer, '$.type') = 'calibration'
        AND json_extract(a.answer, '$.kind') IN ('bias', 'dark', 'flat');

-- A catalog written before the answers table kept each light's answers in
-- its item detail: copy each one in once, as an answer about that item.
-- Copied: the answers of items still to index, and those an indexed item
-- still held as pending (`answersPending`) when its run stopped. The
-- answers of an item indexed and applied are not copied: none is applied
-- twice.
INSERT INTO import_answers (op_id, items, answer, recorded_at)
    SELECT i.op_id, json_array(i.seq),
        json_object('type', 'calibration', 'kind', json_extract(c.value, '$.kind'),
            'given', json(c.value)),
        'before answers were kept'
    FROM import_items i, json_each(i.detail, '$.calibrationChoice') c
    WHERE (json_extract(i.detail, '$.indexed') = 0
            OR json_extract(i.detail, '$.answersPending') = 1)
        AND NOT EXISTS (
        SELECT 1 FROM import_answers a WHERE a.op_id = i.op_id
            AND a.items = json_array(i.seq)
            AND a.answer = json_object('type', 'calibration',
                'kind', json_extract(c.value, '$.kind'), 'given', json(c.value)));

INSERT INTO import_answers (op_id, items, answer, recorded_at)
    SELECT i.op_id, json_array(i.seq),
        json_object('type', 'repin', 'sessionId', json_extract(r.value, '$.sessionId'),
            'given', json(r.value)),
        'before answers were kept'
    FROM import_items i, json_each(i.detail, '$.repinOptIns') r
    WHERE (json_extract(i.detail, '$.indexed') = 0
            OR json_extract(i.detail, '$.answersPending') = 1)
        AND NOT EXISTS (
        SELECT 1 FROM import_answers a WHERE a.op_id = i.op_id
            AND a.items = json_array(i.seq)
            AND a.answer = json_object('type', 'repin',
                'sessionId', json_extract(r.value, '$.sessionId'), 'given', json(r.value)));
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
