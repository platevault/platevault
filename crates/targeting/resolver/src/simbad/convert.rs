// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Boundary conversions (crate facade outcomes ⇄ astro-plan types).
//!
//! The resolver domain types (`ResolvedIdentity`, `ResolveError`, …) are the
//! published crate's own, so only facade outcomes and the redb cache read
//! model need mapping.

use crate::ResolveError;

/// Map a facade [`simbad_resolver::UnresolvedReason`] to a [`ResolveError`],
/// preserving the exact grouping every existing caller already
/// matches on (`target_resolve::resolve`'s `Network|Timeout|Disabled` →
/// `"offline"`, `NotFound|Parse` → `"unknown"`, `Ambiguous` → `"ambiguous"`).
/// `Ambiguous`'s `count` is not carried by the facade's reason — `0` is a safe
/// placeholder, matched only structurally downstream, never displayed.
pub(super) fn from_unresolved_reason(
    query: String,
    reason: simbad_resolver::UnresolvedReason,
) -> ResolveError {
    match reason {
        simbad_resolver::UnresolvedReason::Offline => ResolveError::Network(query),
        simbad_resolver::UnresolvedReason::Unknown => ResolveError::NotFound(query),
        simbad_resolver::UnresolvedReason::Ambiguous => ResolveError::Ambiguous { query, count: 0 },
    }
}

/// Map a facade-level [`simbad_resolver::Error`] (cache/queue backend
/// failure — NOT a normal not-found/ambiguous/offline outcome, those are
/// [`simbad_resolver::Resolution::Unresolved`]) to a [`ResolveError`].
/// Treated as transient/offline: a local cache hiccup should degrade
/// gracefully, never crash `target.resolve`.
pub(super) fn from_facade_error(e: &simbad_resolver::Error) -> ResolveError {
    ResolveError::Network(e.to_string())
}

/// Map a cache-backend-only error (cache open/init) to a [`ResolveError`].
pub(super) fn from_cache_error(e: &simbad_resolver::CacheError) -> ResolveError {
    ResolveError::Network(e.to_string())
}

/// Convert a crate-side [`simbad_resolver::CachedTarget`] (redb cache read
/// model) to astro-plan's local `cache::CachedTarget` shape, for the
/// `target.search` typeahead path (spec 052 P1 D1: search reads the shared
/// redb cache via [`super::resolver::SimbadResolver::search`], not SQLite).
///
/// `display_alias` is always `None`: it is a SQLite-only, user-owned field
/// (FR-012) with no redb-cache equivalent — a pure search hit is, by
/// definition, not yet an adopted/in-use target.
#[must_use]
pub fn from_crate_cached_target(t: simbad_resolver::CachedTarget) -> crate::cache::CachedTarget {
    crate::cache::CachedTarget {
        id: t.id,
        simbad_oid: t.simbad_oid,
        primary_designation: t.primary_designation,
        display_alias: None,
        object_type: t.object_type,
        ra_deg: t.ra_deg,
        dec_deg: t.dec_deg,
        source: t.source,
        resolved_at: t.resolved_at,
        aliases: t.aliases,
    }
}

/// Convert a crate-side [`simbad_resolver::SearchHit`] to astro-plan's local
/// `cache::SearchHit`.
#[must_use]
pub fn from_crate_search_hit(h: simbad_resolver::SearchHit) -> crate::cache::SearchHit {
    crate::cache::SearchHit {
        target: from_crate_cached_target(h.target),
        matched_alias: h.matched_alias,
        rank: h.rank,
    }
}
