-- Copyright (C) 2024-2026 Sjors Robroek
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Frame review thumbnails (spec 067 PIX-FR-12, D-W40): display-only decodes,
-- each bound to the SHA-256 of the bytes it was decoded from and the
-- observation those bytes were read under. Only the latest bytes of an asset
-- stay cached. Rows are re-derivable (Tier 2) and never change an asset,
-- digest, quality, session or measurement row.

CREATE TABLE IF NOT EXISTS frame_thumbnails (
    asset_id TEXT NOT NULL REFERENCES assets (id),
    sha256 TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    stretch TEXT NOT NULL,
    plane INTEGER NOT NULL CHECK (plane >= 0),
    level INTEGER NOT NULL CHECK (level BETWEEN 0 AND 8),
    width INTEGER NOT NULL CHECK (width > 0),
    height INTEGER NOT NULL CHECK (height > 0),
    channels INTEGER NOT NULL CHECK (channels IN (1, 3)),
    -- 8-bit samples, interleaved when channels is 3: width * height * channels.
    data BLOB NOT NULL,
    -- One code per output pixel; NULL when every code is 0.
    masks BLOB,
    -- The render pipeline version (PIX-FR-30): an older one is decoded again.
    pipeline INTEGER NOT NULL CHECK (pipeline > 0),
    decoded_at TEXT NOT NULL,
    PRIMARY KEY (asset_id, sha256)
) STRICT;
