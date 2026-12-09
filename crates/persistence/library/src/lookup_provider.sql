-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The Target lookup provider (spec 064 LIB-FR-13): whether online lookup is
-- on and which provider an explicit lookup asks, as shared-model
-- `LookupSettings` JSON. One row at most; without it the setting reads its
-- default (online off, CDS Sesame) at revision 0.
CREATE TABLE IF NOT EXISTS lookup_provider (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    settings TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;
