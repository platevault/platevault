// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Bundled-seed loader: warms the persistent redb resolve cache at first run
//! (spec 035 T016/R3; retargeted to redb by spec 052 P1 D2/D4/T012).
//!
//! Loads the bundled seed index (popular catalogue objects: the Messier
//! catalogue, the Caldwell objects, and a slice of NGC/IC) into the shared
//! [`crate::simbad::ResolveCache`] with `source = seed`. Seed rows are
//! superseded by `resolved`/`user-override` entries per the source-precedence
//! rules the crate's own [`simbad_resolver::Cache::upsert`] enforces, so this
//! load is safe to re-run.
//!
//! The redb cache is a **reproducible projection** (constitution §V) — it is
//! never the durable record. `canonical_target` in SQLite stays durable and is
//! written ONLY at an in-use commit ([`crate::cache::upsert_resolved`]); this
//! module also lazily copies any EXISTING durable rows into the cache
//! ([`warm_from_canonical_target`]) so targets adopted by a prior app version
//! (or a different machine sharing the SQLite file) still participate in
//! typeahead/search.
//!
//! # Asset format
//!
//! The committed asset (`assets/seed/seed.json`) is a JSON document:
//!
//! ```json
//! {
//!   "version": 1,
//!   "generated_at": "2026-06-18T00:00:00Z",
//!   "source": "SIMBAD TAP (CDS) + OpenNGC",
//!   "entries": [
//!     {
//!       "simbad_oid": 1575544,
//!       "primary_designation": "M 31",
//!       "common_name": "Andromeda Galaxy",
//!       "object_type": "galaxy",
//!       "ra_deg": 10.6847083,
//!       "dec_deg": 41.26875,
//!       "v_mag": 3.44,
//!       "aliases": [
//!         { "alias": "M 31", "kind": "designation" },
//!         { "alias": "NGC 224", "kind": "designation" },
//!         { "alias": "Andromeda Galaxy", "kind": "common_name" }
//!       ]
//!     }
//!   ]
//! }
//! ```
//!
//! `v_mag` is optional (`#[serde(default)]`) since not every SIMBAD object
//! carries `allfluxes.V` photometry (galaxies and pure nebulae are frequently
//! `None`; see `bundled_asset_has_v_mag_coverage` for the measured
//! per-object-type split). The committed asset was regenerated after the
//! seed-builder V-magnitude fix (spec 052 P1 T003, #684) landed — see #696.
//!
//! The asset is built once, offline, by the `seed-builder` tool; see
//! `crates/tools/seed-builder`.

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

use simbad_resolver::{Cache, CacheError};

use crate::{AliasKind, ObjectType, TargetSource};

/// The bundled seed asset shipped at `assets/seed/seed.json` and embedded into
/// the binary via [`bundled`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SeedAsset {
    /// Asset schema version (currently `1`).
    pub version: u32,
    /// RFC-3339 timestamp recording when the asset was generated.
    #[serde(default)]
    pub generated_at: String,
    /// Human-readable provenance string (e.g. data sources used).
    #[serde(default)]
    pub source: String,
    /// The seeded objects.
    pub entries: Vec<SeedEntry>,
}

/// One seeded canonical object plus its aliases.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SeedEntry {
    /// SIMBAD physical-object id (the dedup key) when known.
    #[serde(default)]
    pub simbad_oid: Option<i64>,
    /// Canonical display designation (e.g. `M 31`).
    pub primary_designation: String,
    /// Curated common name (SIMBAD `NAME …`) when one exists.
    #[serde(default)]
    pub common_name: Option<String>,
    /// Closed object-type enum (snake_case wire value).
    pub object_type: ObjectType,
    /// ICRS J2000 right ascension in decimal degrees.
    pub ra_deg: f64,
    /// ICRS J2000 declination in decimal degrees.
    pub dec_deg: f64,
    /// Johnson V-band apparent magnitude, when the seed-builder pull found V
    /// photometry (spec 052 P1 T003). `#[serde(default)]` so entries written by
    /// the pre-052 seed-builder still parse (as `None`).
    #[serde(default)]
    pub v_mag: Option<f64>,
    /// All designations + common names for this object (the typeahead surface).
    pub aliases: Vec<SeedAlias>,
}

/// A seed alias (the normalized form is derived at load time).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SeedAlias {
    /// Verbatim designation or common name.
    pub alias: String,
    /// Whether this alias is a designation or a curated common name.
    pub kind: AliasKind,
}

/// Errors raised while loading the bundled seed.
#[derive(Debug, thiserror::Error)]
pub enum SeedError {
    /// The seed JSON could not be parsed.
    #[error("failed to parse seed asset: {0}")]
    Parse(#[from] serde_json::Error),
    /// A cache write failed.
    #[error(transparent)]
    Cache(#[from] CacheError),
    /// A query against the durable `canonical_target` table failed (used only
    /// by [`warm_from_canonical_target`]'s lazy backfill).
    #[error(transparent)]
    Sqlite(#[from] crate::cache::CacheError),
}

impl SeedEntry {
    /// Convert a seed entry into a crate [`simbad_resolver::ResolvedIdentity`]
    /// with `source = seed`, ready for [`simbad_resolver::Cache::upsert`].
    fn to_crate_identity(&self) -> simbad_resolver::ResolvedIdentity {
        let aliases: Vec<simbad_resolver::ResolvedAlias> = self
            .aliases
            .iter()
            .map(|a| {
                simbad_resolver::ResolvedAlias::new(a.alias.clone(), to_crate_alias_kind(a.kind))
            })
            .collect();
        simbad_resolver::ResolvedIdentity {
            simbad_oid: self.simbad_oid,
            primary_designation: self.primary_designation.clone(),
            common_name: self.common_name.clone(),
            object_type: to_crate_object_type(self.object_type),
            otype_raw: String::new(),
            galdim_majaxis_arcmin: None,
            galdim_minaxis_arcmin: None,
            galdim_angle_deg: None,
            ra_deg: self.ra_deg,
            dec_deg: self.dec_deg,
            v_mag: self.v_mag,
            aliases,
            source: simbad_resolver::TargetSource::Seed,
        }
    }
}

fn to_crate_alias_kind(k: AliasKind) -> simbad_resolver::AliasKind {
    match k {
        AliasKind::Designation => simbad_resolver::AliasKind::Designation,
        AliasKind::CommonName => simbad_resolver::AliasKind::CommonName,
        AliasKind::User => simbad_resolver::AliasKind::User,
    }
}

fn to_crate_object_type(o: ObjectType) -> simbad_resolver::ObjectType {
    simbad_resolver::ObjectType::from_wire(o.as_wire())
}

fn to_crate_source(s: TargetSource) -> simbad_resolver::TargetSource {
    match s {
        TargetSource::Seed => simbad_resolver::TargetSource::Seed,
        TargetSource::Resolved => simbad_resolver::TargetSource::Resolved,
        TargetSource::UserOverride => simbad_resolver::TargetSource::UserOverride,
    }
}

impl SeedAsset {
    /// Parse a [`SeedAsset`] from raw JSON bytes.
    ///
    /// # Errors
    ///
    /// Returns [`SeedError::Parse`] if the bytes are not a valid seed document.
    pub fn from_json(bytes: &[u8]) -> Result<Self, SeedError> {
        Ok(serde_json::from_slice(bytes)?)
    }
}

/// The seed asset compiled into the binary from `assets/seed/seed.json`.
///
/// # Errors
///
/// Returns [`SeedError::Parse`] if the embedded asset is malformed (a build-time
/// guarantee in practice, since the asset is committed and tested).
pub fn bundled() -> Result<SeedAsset, SeedError> {
    // spec 042 (T250): this crate moved one level deeper (crates/targeting →
    // crates/targeting/resolver), so the repo-root `assets/seed/seed.json` is
    // now three `..` hops up instead of two.
    const RAW: &[u8] =
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../assets/seed/seed.json"));
    SeedAsset::from_json(RAW)
}

/// Stripped E2E seed (~200 entries vs ~13k in the full seed) compiled from
/// `assets/seed/seed-e2e.json`. Contains all Messier objects plus a
/// coordinate/type-diverse NGC/IC/other subset that covers every E2E test
/// scenario without the ~2.5s warm cost of the full 13k-row seed.
///
/// Used by the E2E pre-warm harness (`crates/e2e-tests`) to build a cache
/// file once per shard job, then copy it into each instance's appdata.
///
/// # Errors
///
/// Returns [`SeedError::Parse`] if the embedded asset is malformed.
pub fn bundled_e2e() -> Result<SeedAsset, SeedError> {
    const RAW: &[u8] =
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../assets/seed/seed-e2e.json"));
    SeedAsset::from_json(RAW)
}

/// Whether the redb cache is empty (first run — spec 052 P1 D2/T012).
///
/// An empty cache means neither the bundled seed nor any durable
/// `canonical_target` row has been warmed into it yet. The warm itself is
/// idempotent (upsert dedups), so this is an optimization, not a correctness
/// requirement.
///
/// NOT used by [`warm_bundled_on_first_run`] (see the warm-complete sentinel
/// below) — emptiness is unreliable there: a durable single-item write (a
/// user search mid-warm, since [`Cache::upsert`] always stays durable even
/// against an [`simbad_resolver::BatchDurability::Eventual`] store) can
/// persist earlier `Eventual` seed chunks too (redb commits are cumulative),
/// so a crash mid-warm can leave a non-empty but PARTIAL cache — this check
/// would then see "not empty" and skip the re-warm forever (#818 follow-up).
/// Still useful on its own (kept for `warm_cache`'s callers and the
/// `canonical_target` backfill, which has no version concept to gate on).
///
/// # Errors
///
/// Returns [`SeedError::Cache`] on a cache backend failure.
pub async fn is_first_run(cache: &dyn Cache) -> Result<bool, SeedError> {
    Ok(cache.list().await?.is_empty())
}

/// Reserved, never-real `simbad_oid` for the warm-complete sentinel row
/// below — real SIMBAD physical-object ids are always positive, so a
/// negative value can never collide with an actual resolved/seeded object.
const SENTINEL_SIMBAD_OID: i64 = -1;

/// Whether `simbad_oid` identifies the warm-complete sentinel row (see
/// `sentinel_identity`) rather than a real cached target. The bundled seed
/// is stored in the SAME `Cache`-backed store any typeahead/cone-search
/// query reads from (the crate exposes no separate metadata table), so any
/// app-facing surface that reads broadly from the cache (`target.search`'s
/// `cache.search`, in particular) MUST filter this out explicitly — a
/// reserved designation string alone is not a structural guarantee against a
/// fuzzy/substring match.
#[must_use]
pub fn is_warm_sentinel(simbad_oid: Option<i64>) -> bool {
    simbad_oid == Some(SENTINEL_SIMBAD_OID)
}

/// Reserved designation for the warm-complete sentinel row. The crate has no
/// metadata table separate from the target/alias store it already exposes
/// via [`Cache`] (confirmed against `simbad-resolver` 0.3.2's public API), so
/// the sentinel lives as an ordinary row in that same store instead — but
/// always looked up and deduped by [`SENTINEL_SIMBAD_OID`] (`simbad_oid`
/// takes precedence over a designation-derived id in the crate's own
/// dedup — see `simbad-resolver`'s `upsert_within`), so this string's exact
/// spelling is not a correctness requirement, only a debugging aid; the
/// leading `∅` plus spaces make it visually obvious in a redb dump or log
/// line that this is not a real catalogue designation.
const SENTINEL_DESIGNATION: &str = "\u{2205} ALM SEED WARM SENTINEL";

/// Build the warm-complete sentinel row for `seed`, carrying its
/// `generated_at` in `common_name` as the version key (spec 052 P4/#818
/// follow-up — "prefer a content hash or that timestamp"; the timestamp is
/// simpler and the seed-builder tool already bumps it on every regen, so a
/// hash would only guard against a same-timestamp-different-content mistake
/// that tool doesn't make).
fn sentinel_identity(seed: &SeedAsset) -> simbad_resolver::ResolvedIdentity {
    simbad_resolver::ResolvedIdentity {
        simbad_oid: Some(SENTINEL_SIMBAD_OID),
        primary_designation: SENTINEL_DESIGNATION.to_owned(),
        common_name: Some(seed.generated_at.clone()),
        object_type: simbad_resolver::ObjectType::Other,
        otype_raw: String::new(),
        galdim_majaxis_arcmin: None,
        galdim_minaxis_arcmin: None,
        galdim_angle_deg: None,
        ra_deg: 0.0,
        dec_deg: 0.0,
        v_mag: None,
        aliases: vec![simbad_resolver::ResolvedAlias::new(
            SENTINEL_DESIGNATION,
            simbad_resolver::AliasKind::Designation,
        )],
        source: simbad_resolver::TargetSource::Seed,
    }
}

/// Whether the cache already holds a warm-complete sentinel matching `seed`'s
/// `generated_at` — i.e. the bundled seed warm can be skipped. `false` for
/// both "never warmed" (no sentinel) and "warmed a since-superseded seed
/// version" (sentinel present, `generated_at` differs, e.g. after #696-style
/// regenerated-asset ships in a new app build) — either way
/// [`warm_bundled_on_first_run`] must (re-)run, which is safe: the warm is
/// idempotent (upsert dedups).
///
/// # Errors
///
/// Returns [`SeedError::Cache`] on a cache backend failure.
async fn sentinel_matches(cache: &dyn Cache, seed: &SeedAsset) -> Result<bool, SeedError> {
    Ok(cache
        .get_by_simbad_oid(SENTINEL_SIMBAD_OID)
        .await?
        .is_some_and(|row| row.common_name.as_deref() == Some(seed.generated_at.as_str())))
}

/// Chunk size for `chunked_upsert_batch` (spec 052 P4/#818 follow-up): one
/// write transaction for the WHOLE seed leaves nothing visible to a reader
/// until it all commits, so a `target.search` query racing a multi-second
/// warm can miss an object the seed does contain simply because its part of
/// the batch hasn't committed yet. Chunking restores incremental
/// visibility — each chunk's rows become searchable the moment ITS
/// transaction commits — while keeping nearly all of batching's fsync
/// savings (~13 write transactions for the full ~13k-object bundled seed,
/// instead of 1 atomic transaction or ~13k per-entry ones pre-#695).
const WARM_CHUNK_SIZE: usize = 1000;

/// Upsert `identities` in `WARM_CHUNK_SIZE`-sized slices, one
/// [`Cache::upsert_batch`] write transaction per chunk, summing the loaded
/// count across chunks. Shared by [`warm_cache`] and
/// [`warm_from_canonical_target`], which both build a full identity list up
/// front and then need this exact chunk-and-count upsert.
async fn chunked_upsert_batch(
    cache: &dyn Cache,
    identities: &[simbad_resolver::ResolvedIdentity],
    namespace: &Uuid,
) -> Result<usize, SeedError> {
    let mut loaded = 0usize;
    for chunk in identities.chunks(WARM_CHUNK_SIZE) {
        let results = cache.upsert_batch(chunk, namespace).await?;
        loaded += results
            .iter()
            .filter(|(_, outcome)| {
                !matches!(outcome, simbad_resolver::UpsertOutcome::SkippedUserOverride)
            })
            .count();
    }
    Ok(loaded)
}

/// Warm the redb cache from a seed asset, writing rows with `source = seed`.
///
/// Entries are upserted via `chunked_upsert_batch` (one
/// [`simbad_resolver::Cache::upsert_batch`] write transaction per
/// `WARM_CHUNK_SIZE`-sized chunk, rather than one per entry — spec 052
/// P4/#695 — or one atomic transaction for the whole seed, which left
/// nothing visible until it all committed — #818 follow-up), so the warm is
/// idempotent: re-running it dedups by `simbad_oid` (or the
/// designation-derived id) and never overwrites a sticky `user-override`
/// row. Returns the number of entries that resulted in a new or refreshed
/// cache row.
///
/// `namespace` MUST be the same id-namespace the production facade uses
/// ([`crate::simbad`]'s `"astro-plan.targets"` seed) so warmed ids match the
/// ids a later in-use promotion writes to SQLite.
///
/// This unconditionally warms `seed`; call [`is_first_run`] first if you only
/// want to seed an empty cache.
///
/// # Errors
///
/// Returns [`SeedError::Cache`] if a cache write fails.
pub async fn warm_cache(
    cache: &dyn Cache,
    seed: &SeedAsset,
    namespace: &Uuid,
) -> Result<usize, SeedError> {
    let identities: Vec<simbad_resolver::ResolvedIdentity> =
        seed.entries.iter().map(SeedEntry::to_crate_identity).collect();
    chunked_upsert_batch(cache, &identities, namespace).await
}

/// Warm the redb cache from the bundled seed **only when it isn't already
/// warmed for this exact seed version**.
///
/// Gated on the warm-complete sentinel (`sentinel_matches`), not cache
/// emptiness (spec 052 P4/#818 follow-up) — a crash partway through a
/// chunked `Eventual` warm can leave a non-empty but partial cache (see
/// [`is_first_run`]'s doc comment), which an emptiness check would mistake
/// for "already done" forever. The sentinel also carries the seed's
/// `generated_at`, so a newer app build shipping a regenerated asset
/// (#696-style) re-warms existing installs instead of leaving them stuck on
/// the version they first launched with.
///
/// Returns `Some(count)` of warmed entries when a warm happened (first run,
/// a prior partial/crashed warm, or a seed version bump), or `None` when the
/// cache already matches the current bundled seed (no-op).
///
/// # Errors
///
/// Returns [`SeedError`] on a malformed embedded asset or a cache failure.
pub async fn warm_bundled_on_first_run(
    cache: &dyn Cache,
    namespace: &Uuid,
) -> Result<Option<usize>, SeedError> {
    let seed = bundled()?;
    if sentinel_matches(cache, &seed).await? {
        return Ok(None);
    }
    let loaded = warm_cache(cache, &seed, namespace).await?;
    // Sentinel written LAST, via a single-item `Cache::upsert` (always
    // durable regardless of the store's bulk `BatchDurability` — see
    // `simbad-resolver` 0.3.2's `BatchDurability` doc comment): this one
    // commit persists itself AND every prior `Eventual` chunk from
    // `warm_cache` above (redb commits are cumulative), so "sentinel
    // present and matching" is only ever true once the whole seed warm it
    // attests to is itself durably on disk.
    let identity = sentinel_identity(&seed);
    cache.upsert(&identity, namespace).await?;
    Ok(Some(loaded))
}

/// Lazily copy every durable `canonical_target` row into the redb cache
/// (spec 052 P1 T012 — "warm ... lazily from existing canonical_target
/// rows"), so targets already adopted (in a prior app version, or a shared
/// SQLite file) participate in typeahead/search without waiting for a
/// re-resolve. A no-op when SQLite holds no rows. Idempotent (upsert dedups);
/// safe to call on every startup.
///
/// # Errors
///
/// Returns [`SeedError::Sqlite`] on a SQLite read failure, or
/// [`SeedError::Cache`] on a cache write failure.
pub async fn warm_from_canonical_target(
    cache: &dyn Cache,
    pool: &SqlitePool,
    namespace: &Uuid,
) -> Result<usize, SeedError> {
    let rows = crate::cache::list_all(pool).await?;
    let mut identities = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(durable) = crate::cache::get_by_id(pool, row.id).await? else { continue };
        // SQLite does not store galaxy dimensions, and an equal-source upsert
        // replaces the whole redb row; carry any dimensions the cache already
        // holds for this target so a warm restart never erases them. Look up
        // by OID, then fall back to the designation id, the same fallback the
        // redb upsert uses to pick the row it replaces. The fallback row must
        // not name a different object: when both OIDs are known and differ
        // (the designation was reassigned), carry no dimensions.
        let by_oid = match durable.simbad_oid {
            Some(oid) => cache.get_by_simbad_oid(oid).await?,
            None => None,
        };
        let existing = if let Some(e) = by_oid {
            Some(e)
        } else {
            let id = simbad_resolver::identity::target_id_from_designation(
                namespace,
                &durable.primary_designation,
            );
            cache.get_by_id(id).await?.filter(|e| match (e.simbad_oid, durable.simbad_oid) {
                (Some(cached), Some(want)) => cached == want,
                _ => true,
            })
        };
        let (galdim_majaxis_arcmin, galdim_minaxis_arcmin, galdim_angle_deg) = existing
            .map_or((None, None, None), |e| {
                (e.galdim_majaxis_arcmin, e.galdim_minaxis_arcmin, e.galdim_angle_deg)
            });
        identities.push(simbad_resolver::ResolvedIdentity {
            simbad_oid: durable.simbad_oid,
            primary_designation: durable.primary_designation,
            common_name: durable
                .aliases
                .iter()
                .find(|a| a.kind == AliasKind::CommonName)
                .map(|a| a.alias.clone()),
            object_type: to_crate_object_type(durable.object_type),
            otype_raw: String::new(),
            galdim_majaxis_arcmin,
            galdim_minaxis_arcmin,
            galdim_angle_deg,
            ra_deg: durable.ra_deg,
            dec_deg: durable.dec_deg,
            v_mag: row.magnitude,
            aliases: durable
                .aliases
                .into_iter()
                .map(|a| simbad_resolver::ResolvedAlias::new(a.alias, to_crate_alias_kind(a.kind)))
                .collect(),
            source: to_crate_source(durable.source),
        });
    }
    chunked_upsert_batch(cache, &identities, namespace).await
}

#[cfg(test)]
mod tests;
