-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The library-wide duplicate scans (LIB-AC-43): one row per scan an index or
-- an Import started, with its counters and, once settled, the extra copies it
-- found. The table is additive and idempotent, so a catalog of this schema
-- version gains it on open.

CREATE TABLE IF NOT EXISTS duplicate_scans (
    id TEXT PRIMARY KEY NOT NULL,
    trigger TEXT NOT NULL CHECK (trigger IN ('index', 'import')),
    state TEXT NOT NULL
        CHECK (state IN ('running', 'completed', 'partial', 'failed', 'interrupted')),
    candidates INTEGER NOT NULL DEFAULT 0 CHECK (candidates >= 0),
    verified INTEGER NOT NULL DEFAULT 0 CHECK (verified >= 0),
    copies INTEGER CHECK (copies >= 0),
    bytes INTEGER CHECK (bytes >= 0),
    started_at TEXT NOT NULL,
    settled_at TEXT,
    CHECK ((state = 'running') = (settled_at IS NULL))
) STRICT;

CREATE INDEX IF NOT EXISTS duplicate_scans_running ON duplicate_scans (id) WHERE state = 'running';
