-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
-- Entity versions for Undo (063 FR-029): the version of each entity that has
-- no revision of its own (a frame type's naming template, one rig's hidden
-- FILTER values, one session's review record). Every write to such an entity
-- moves its version by one in the write's own transaction, so an Undo can tell
-- whether anything changed the entity since the action it reverses. A missing
-- row is version 0. Bookkeeping only, never a setting.

CREATE TABLE IF NOT EXISTS entity_versions (
    kind TEXT NOT NULL CHECK (length(kind) > 0),
    entity_id TEXT NOT NULL CHECK (length(entity_id) > 0),
    version INTEGER NOT NULL CHECK (version > 0),
    PRIMARY KEY (kind, entity_id)
);

-- A session's review version also moves with every change to anything its
-- review reads, whichever code path writes it (063 FR-029, r5): a frame's
-- mark (quality and its basis), its availability (Trash), its fingerprint and
-- pending verification (copy joins), a frame joining or leaving the session,
-- and the session's own grouping or supersession. A review judges logical
-- captures, whose copies at other locations are joined by digest, so a
-- change to a copy moves the version of every session holding one of the
-- digest's copies. An Undo of Reopen review is then stale after any such
-- change, even one a later write reverted. A write that changes none of
-- these columns moves nothing.
CREATE TRIGGER IF NOT EXISTS session_review_version_on_frame
AFTER UPDATE OF quality, quality_basis, availability, fingerprint, verification_pending, session_id
ON assets
WHEN NEW.quality IS NOT OLD.quality
    OR NEW.quality_basis IS NOT OLD.quality_basis
    OR NEW.availability IS NOT OLD.availability
    OR NEW.fingerprint IS NOT OLD.fingerprint
    OR NEW.verification_pending IS NOT OLD.verification_pending
    OR NEW.session_id IS NOT OLD.session_id
BEGIN
    INSERT INTO entity_versions (kind, entity_id, version)
        SELECT 'session-review', id, 1 FROM (
            SELECT NEW.session_id AS id
            UNION SELECT OLD.session_id
            UNION SELECT session_id FROM assets WHERE content_sha256 IN (
                json_extract(NEW.fingerprint, '$.contentSha256'),
                json_extract(OLD.fingerprint, '$.contentSha256')
            )
        ) WHERE id IS NOT NULL
        ON CONFLICT (kind, entity_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER IF NOT EXISTS session_review_version_on_frame_added
AFTER INSERT ON assets
BEGIN
    INSERT INTO entity_versions (kind, entity_id, version)
        SELECT 'session-review', id, 1 FROM (
            SELECT NEW.session_id AS id
            UNION SELECT session_id FROM assets
                WHERE content_sha256 = json_extract(NEW.fingerprint, '$.contentSha256')
        ) WHERE id IS NOT NULL
        ON CONFLICT (kind, entity_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER IF NOT EXISTS session_review_version_on_frame_removed
AFTER DELETE ON assets
BEGIN
    INSERT INTO entity_versions (kind, entity_id, version)
        SELECT 'session-review', id, 1 FROM (
            SELECT OLD.session_id AS id
            UNION SELECT session_id FROM assets
                WHERE content_sha256 = json_extract(OLD.fingerprint, '$.contentSha256')
        ) WHERE id IS NOT NULL
        ON CONFLICT (kind, entity_id) DO UPDATE SET version = version + 1;
END;

CREATE TRIGGER IF NOT EXISTS session_review_version_on_grouping
AFTER UPDATE OF grouping_revision, superseded_by ON sessions
WHEN NEW.grouping_revision IS NOT OLD.grouping_revision
    OR NEW.superseded_by IS NOT OLD.superseded_by
BEGIN
    INSERT INTO entity_versions (kind, entity_id, version)
        VALUES ('session-review', NEW.id, 1)
        ON CONFLICT (kind, entity_id) DO UPDATE SET version = version + 1;
END;
