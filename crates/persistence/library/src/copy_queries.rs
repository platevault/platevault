// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The D16 copy queries, as full assets and as copy briefs.

/// Each D16 copy query, read as full assets (`$full`) and as copy briefs
/// (`$brief`), so both readings select the same copies.
macro_rules! copy_queries {
    ($(#[$doc:meta])* $full:ident, $brief:ident, $tail:literal) => {
        $(#[$doc])*
        pub const $full: &str = asset_sql!(live $tail);
        $(#[$doc])*
        pub const $brief: &str = asset_sql!(brief live $tail);
    };
}

copy_queries!(
    /// Every recorded live copy, Missing included, of the given digests in Active
    /// locations: a retired copy is never joined to another (no decision transfers),
    /// and a Trashed copy never joins a live one (LIB-FR-18).
    COPIES_BY_DIGEST,
    BRIEFS_BY_DIGEST,
    "WHERE a.content_sha256 IN (SELECT value FROM json_each(?1)) \
     AND a.session_id IS NOT NULL AND l.lifecycle = 'active' \
     AND EXISTS (SELECT 1 FROM live_assets o JOIN locations ol ON ol.id = o.location_id \
                 WHERE o.content_sha256 = a.content_sha256 AND o.session_id IS NOT NULL \
                 AND o.location_id <> a.location_id AND ol.lifecycle = 'active') \
     ORDER BY a.location_id, a.id"
);

copy_queries!(
    /// The live copies with the given ids.
    ASSETS_BY_IDS,
    BRIEFS_BY_IDS,
    "WHERE a.id IN (SELECT value FROM json_each(?1))"
);
