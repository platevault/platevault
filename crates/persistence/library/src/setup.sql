-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The library's first-run setup state (064 LIB-FR-01, LIB-FR-27): how the
-- user last left setup, finished or deferred by Set up later. One row at
-- most; without it setup has not started. A new table, so `IF NOT EXISTS`
-- adds it to an existing catalog without a schema version bump.
CREATE TABLE IF NOT EXISTS library_setup (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL CHECK (state IN ('finished', 'deferred')),
    updated_at TEXT NOT NULL
) STRICT;
