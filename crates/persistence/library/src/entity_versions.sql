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
