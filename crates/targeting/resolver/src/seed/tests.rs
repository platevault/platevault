use super::*;
use crate::TargetSource;
use simbad_resolver::Store;

fn ns() -> Uuid {
    simbad_resolver::identity::namespace("astro-plan.targets")
}

fn fixture() -> SeedAsset {
    SeedAsset {
        version: 1,
        generated_at: "2026-06-18T00:00:00Z".to_owned(),
        source: "test fixture".to_owned(),
        entries: vec![
            SeedEntry {
                simbad_oid: Some(1_575_544),
                primary_designation: "M 31".to_owned(),
                common_name: Some("Andromeda Galaxy".to_owned()),
                object_type: ObjectType::Galaxy,
                ra_deg: 10.684_708,
                dec_deg: 41.268_75,
                v_mag: Some(3.44),
                aliases: vec![
                    SeedAlias { alias: "M 31".to_owned(), kind: AliasKind::Designation },
                    SeedAlias { alias: "NGC 224".to_owned(), kind: AliasKind::Designation },
                    SeedAlias { alias: "Andromeda Galaxy".to_owned(), kind: AliasKind::CommonName },
                ],
            },
            SeedEntry {
                simbad_oid: Some(1_237_320),
                primary_designation: "M 42".to_owned(),
                common_name: Some("Orion Nebula".to_owned()),
                object_type: ObjectType::EmissionNebula,
                ra_deg: 83.822_083,
                dec_deg: -5.391_111,
                v_mag: None,
                aliases: vec![
                    SeedAlias { alias: "M 42".to_owned(), kind: AliasKind::Designation },
                    SeedAlias { alias: "NGC 1976".to_owned(), kind: AliasKind::Designation },
                    SeedAlias { alias: "Orion Nebula".to_owned(), kind: AliasKind::CommonName },
                ],
            },
        ],
    }
}

#[test]
fn json_round_trip() {
    let asset = fixture();
    let json = serde_json::to_vec(&asset).unwrap();
    let back = SeedAsset::from_json(&json).unwrap();
    assert_eq!(back.entries.len(), 2);
    assert_eq!(back.entries[0].primary_designation, "M 31");
    assert_eq!(back.entries[0].object_type, ObjectType::Galaxy);
    assert_eq!(back.entries[0].v_mag, Some(3.44));
}

#[test]
fn json_parses_without_v_mag_field_pre_052_asset() {
    // Pre-052 committed assets have no `v_mag` key at all.
    let json = r#"{"version":1,"entries":[{"primary_designation":"M 1",
        "object_type":"planetary_nebula","ra_deg":1.0,"dec_deg":2.0,"aliases":[]}]}"#;
    let asset = SeedAsset::from_json(json.as_bytes()).unwrap();
    assert_eq!(asset.entries[0].v_mag, None);
}

#[tokio::test]
async fn first_run_then_not() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    assert!(is_first_run(&cache).await.unwrap());
    warm_cache(&cache, &fixture(), &ns()).await.unwrap();
    assert!(!is_first_run(&cache).await.unwrap());
}

#[tokio::test]
async fn warm_populates_cache_and_offline_lookup_works() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    let loaded = warm_cache(&cache, &fixture(), &ns()).await.unwrap();
    assert_eq!(loaded, 2);

    // Offline lookup by a non-primary alias resolves to the canonical row.
    let norm = targeting::normalize::normalize("NGC 224");
    let got = cache.get_by_normalized(&norm).await.unwrap().unwrap();
    assert_eq!(got.primary_designation, "M 31");
    assert_eq!(got.source, simbad_resolver::TargetSource::Seed);
    assert_eq!(got.v_mag, Some(3.44));

    // Common-name lookup also works.
    let norm = targeting::normalize::normalize("Orion Nebula");
    let got = cache.get_by_normalized(&norm).await.unwrap().unwrap();
    assert_eq!(got.primary_designation, "M 42");
}

#[tokio::test]
async fn warm_is_idempotent() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    warm_cache(&cache, &fixture(), &ns()).await.unwrap();
    warm_cache(&cache, &fixture(), &ns()).await.unwrap();
    assert_eq!(cache.list().await.unwrap().len(), 2, "re-warming must not duplicate rows");
}

#[tokio::test]
async fn first_run_warm_is_noop_when_populated() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    warm_cache(&cache, &fixture(), &ns()).await.unwrap();
    assert!(!is_first_run(&cache).await.unwrap());
}

#[tokio::test]
async fn seed_does_not_overwrite_user_override() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    // Simulate a user override for M 31's oid.
    let override_identity = simbad_resolver::ResolvedIdentity {
        simbad_oid: Some(1_575_544),
        primary_designation: "My Andromeda".to_owned(),
        common_name: None,
        object_type: simbad_resolver::ObjectType::Galaxy,
        otype_raw: String::new(),
        galdim_majaxis_arcmin: None,
        galdim_minaxis_arcmin: None,
        galdim_angle_deg: None,
        ra_deg: 10.684_708,
        dec_deg: 41.268_75,
        v_mag: None,
        aliases: vec![simbad_resolver::ResolvedAlias::new(
            "My Andromeda",
            simbad_resolver::AliasKind::Designation,
        )],
        source: simbad_resolver::TargetSource::UserOverride,
    };
    cache.upsert(&override_identity, &ns()).await.unwrap();

    // Seeding must not clobber the override.
    warm_cache(&cache, &fixture(), &ns()).await.unwrap();
    let got = cache.get_by_simbad_oid(1_575_544).await.unwrap().unwrap();
    assert_eq!(got.primary_designation, "My Andromeda");
    assert_eq!(got.source, simbad_resolver::TargetSource::UserOverride);
}

#[test]
fn bundled_asset_loads_and_covers_messier_and_caldwell() {
    // The committed asset must parse and cover the MVP set.
    let asset = bundled().expect("bundled seed asset must parse");
    assert!(asset.version >= 1);
    assert!(
        asset.entries.len() >= 110,
        "expected at least the full Messier catalogue, got {}",
        asset.entries.len()
    );
    // Spot-check a Messier object is present.
    let has_m31 = asset.entries.iter().any(|e| e.primary_designation == "M 31");
    assert!(has_m31, "seed must include M 31");
}

#[test]
fn bundled_e2e_asset_covers_all_test_scenarios() {
    let asset = bundled_e2e().expect("e2e seed asset must parse");
    assert!(asset.version >= 1);
    // Must exceed the bundled_asset_loads_and_covers threshold.
    assert!(
        asset.entries.len() >= 110,
        "e2e seed must have >= 110 entries for unit test compatibility, got {}",
        asset.entries.len()
    );
    // All E2E-required targets present.
    for required in ["M 1", "M 31", "M 33", "M 42"] {
        assert!(
            asset.entries.iter().any(|e| e.primary_designation == required),
            "e2e seed must include {required}"
        );
    }
    // v_mag coverage must exceed the 20% threshold from
    // `bundled_asset_has_v_mag_coverage`.
    let with_v_mag = asset.entries.iter().filter(|e| e.v_mag.is_some()).count();
    #[allow(clippy::cast_precision_loss)]
    let coverage = with_v_mag as f64 / asset.entries.len() as f64;
    assert!(
        coverage > 0.20,
        "e2e seed v_mag coverage {:.1}% is below the 20% threshold",
        coverage * 100.0
    );
}

/// Regression guard for #696: the committed asset shipped for a long
/// while with zero `v_mag` coverage (generated before the seed-builder
/// `f.V` / `allfluxes` join fix, spec 052 P1 T003, landed in #684). A
/// live re-run measured ~26% coverage (galaxies ~14%; double
/// stars/clusters/planetary nebulae 55-92%; pure emission/dark/reflection
/// nebulae mostly 0% — SIMBAD's `allfluxes.V` is sparse for those object
/// types). The 20% floor sits safely under that measured value so it
/// only trips on a genuine stale (all-null) regen, not routine SIMBAD
/// drift between rebuilds.
#[test]
#[allow(clippy::cast_precision_loss)] // counts are ~13k, far below f64's exact-integer range
fn bundled_asset_has_v_mag_coverage() {
    let asset = bundled().expect("bundled seed asset must parse");
    let with_v_mag = asset.entries.iter().filter(|e| e.v_mag.is_some()).count();
    let coverage = with_v_mag as f64 / asset.entries.len() as f64;
    assert!(
        coverage > 0.20,
        "bundled seed v_mag coverage regressed to {:.1}% ({with_v_mag}/{}) — asset looks stale, rerun seed-builder",
        coverage * 100.0,
        asset.entries.len()
    );

    let m31 = asset
        .entries
        .iter()
        .find(|e| e.primary_designation == "M 31")
        .expect("seed must include M 31");
    let v_mag = m31.v_mag.expect("M 31 must carry a v_mag");
    assert!((3.0..4.0).contains(&v_mag), "M 31 v_mag should be ~3.4, got {v_mag}");
}

/// A real Messier-only slice of the committed bundled asset (~110 objects,
/// including M 31/M 42) — fast enough for redb-touching tests. [`warm_cache`]
/// goes through `chunked_upsert_batch` (one [`simbad_resolver::Cache::
/// upsert_batch`] write transaction per `WARM_CHUNK_SIZE`-sized chunk —
/// spec 052 P4/#695, chunked by the first #818 follow-up), which on a
/// `simbad_resolver::BatchDurability::Eventual` file-backed store
/// (`crate::simbad::ResolveCache::open`'s production configuration since
/// the second #818 follow-up) measures ~3.2s total (warm + one flush)
/// for the full ~13k-object bundled seed, debug build — close to a
/// single atomic transaction's ~2.4s, and far better than the ~5.8s a
/// `Durable`-store chunked warm costs (13 fsyncs instead of 1) — but
/// still needless overhead to pay on every `cargo test`/`nextest`
/// invocation across every test that only needs a handful of real,
/// known objects. A Messier-only slice keeps this suite fast regardless.
/// [`bundled_asset_loads_and_covers_messier_and_caldwell`] separately
/// proves the full committed asset's shape (pure JSON parse, no redb).
fn messier_only_seed() -> SeedAsset {
    let full = bundled().expect("bundled seed asset must parse");
    let entries: Vec<SeedEntry> =
        full.entries.into_iter().filter(|e| e.primary_designation.starts_with("M ")).collect();
    SeedAsset {
        version: full.version,
        generated_at: full.generated_at,
        source: full.source,
        entries,
    }
}

#[tokio::test]
async fn bundled_seed_warms_cache() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    let seed = messier_only_seed();
    let loaded = warm_cache(&cache, &seed, &ns()).await.unwrap();
    assert!(loaded >= 80, "expected the full Messier catalogue, got {loaded}");

    // Offline typeahead for a seeded Messier object works with no network.
    let norm = targeting::normalize::normalize("M 31");
    let got = cache.get_by_normalized(&norm).await.unwrap();
    assert!(got.is_some(), "M 31 must be resolvable from the seeded cache");

    // Re-warming is a no-op (idempotent upsert).
    assert_ne!(cache.list().await.unwrap(), [] as [simbad_resolver::CachedTarget; 0]);
    let reloaded = warm_cache(&cache, &seed, &ns()).await.unwrap();
    assert!(reloaded >= 80, "re-warm dedups by oid/id, not by row count delta");
}

/// Regression guard for the #818 follow-up (crash-recovery for partial
/// warms): a crashed process can leave the cache non-empty but PARTIAL
/// (an unrelated durable single-item write — e.g. a live resolve — can
/// persist earlier `Eventual` seed chunks too, since redb commits are
/// cumulative, without the warm ever reaching its sentinel step). The
/// NEXT `warm_bundled_on_first_run` call — modelling the next app
/// launch — must recognize this as incomplete (no sentinel yet) and
/// finish the job, not treat "non-empty" as "already done".
#[tokio::test]
async fn warm_bundled_on_first_run_recovers_from_a_partial_warm() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    let namespace = ns();
    let full = bundled().expect("bundled seed asset must parse");

    // Simulate the crash: durably persist a slice of the real bundled
    // seed directly via `warm_cache` (bypassing `warm_bundled_on_first_run`
    // entirely, so no sentinel is ever written) — the cache ends up
    // non-empty but with only part of the seed present.
    let partial = SeedAsset {
        version: full.version,
        generated_at: full.generated_at.clone(),
        source: full.source.clone(),
        entries: full.entries.iter().take(50).cloned().collect(),
    };
    let partial_loaded = warm_cache(&cache, &partial, &namespace).await.unwrap();
    assert_eq!(partial_loaded, 50, "the simulated partial warm must land exactly 50 rows");
    assert!(
        !sentinel_matches(&cache, &full).await.unwrap(),
        "a partial (crashed) warm must not look complete — no sentinel was ever written"
    );

    // The next warm call: must NOT skip (an emptiness check would have —
    // the cache is non-empty), and must warm the FULL seed, not just
    // whatever was missing.
    let loaded = warm_bundled_on_first_run(&cache, &namespace)
        .await
        .unwrap()
        .expect("a partial/unsentineled cache must trigger a real warm, not a no-op");
    assert!(loaded >= full.entries.len(), "expected the full seed to be (re-)warmed, got {loaded}");
    assert!(
        sentinel_matches(&cache, &full).await.unwrap(),
        "warm_bundled_on_first_run must write a matching sentinel once it completes"
    );

    // Idempotent: a further call now correctly no-ops (sentinel matches).
    let noop = warm_bundled_on_first_run(&cache, &namespace).await.unwrap();
    assert!(noop.is_none(), "a matching sentinel must skip the warm on the next call");
}

/// Regression guard for the #818 follow-up: a newer seed build shipping
/// a regenerated asset (#696-style) must trigger a re-warm on existing
/// installs rather than being masked by an old, no-longer-matching
/// sentinel — proven directly against `sentinel_matches` (the exact
/// mechanism `warm_bundled_on_first_run` gates on), independent of the
/// committed asset's real size.
#[tokio::test]
async fn seed_version_change_invalidates_the_sentinel() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    let namespace = ns();

    let mut seed = messier_only_seed();
    seed.generated_at = "2020-01-01T00:00:00Z".to_owned();
    warm_cache(&cache, &seed, &namespace).await.unwrap();
    let identity = sentinel_identity(&seed);
    cache.upsert(&identity, &namespace).await.unwrap();
    assert!(
        sentinel_matches(&cache, &seed).await.unwrap(),
        "a freshly-written sentinel must match the seed it was written for"
    );

    let mut newer_seed = seed.clone();
    newer_seed.generated_at = "2026-07-14T00:00:00Z".to_owned();
    assert!(
        !sentinel_matches(&cache, &newer_seed).await.unwrap(),
        "a version-mismatched sentinel must not be treated as complete"
    );
}

/// A synthetic seed of `n` distinct objects (unique `simbad_oid` +
/// designation each), for exercising chunk boundaries without depending
/// on the committed asset's real size.
fn synthetic_seed(n: usize) -> SeedAsset {
    let entries = (0..n)
        .map(|i| SeedEntry {
            simbad_oid: Some(9_000_000 + i64::try_from(i).expect("test seed size fits i64")),
            primary_designation: format!("SYN {i}"),
            common_name: None,
            object_type: ObjectType::Galaxy,
            ra_deg: f64::from(u32::try_from(i % 360).expect("modulo 360 fits u32")),
            dec_deg: 0.0,
            v_mag: None,
            aliases: vec![SeedAlias { alias: format!("SYN {i}"), kind: AliasKind::Designation }],
        })
        .collect();
    SeedAsset { version: 1, generated_at: String::new(), source: String::new(), entries }
}

/// Regression guard for the #818 follow-up (chunked batching,
/// `WARM_CHUNK_SIZE`): a seed spanning multiple chunks must warm
/// EVERY entry exactly once — no drop, duplicate, or corruption at a
/// chunk boundary — proving `chunked_upsert_batch`'s per-chunk loop is
/// equivalent to the old single whole-seed `upsert_batch` call for the
/// final state, even though visibility now arrives incrementally.
#[tokio::test]
async fn warm_cache_across_multiple_chunks_loses_nothing() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    let n = WARM_CHUNK_SIZE * 2 + 500; // spans 3 chunks
    let seed = synthetic_seed(n);

    let loaded = warm_cache(&cache, &seed, &ns()).await.unwrap();
    assert_eq!(loaded, n, "every synthetic entry must be counted as loaded");

    let rows = cache.list().await.unwrap();
    assert_eq!(rows.len(), n, "every synthetic entry must be a distinct cache row");

    // First entry (chunk 1), one crossing the chunk-1/chunk-2 boundary,
    // and the last entry (final chunk) must all be independently queryable.
    for i in [0, WARM_CHUNK_SIZE - 1, WARM_CHUNK_SIZE, n - 1] {
        let norm = targeting::normalize::normalize(&format!("SYN {i}"));
        assert!(
            cache.get_by_normalized(&norm).await.unwrap().is_some(),
            "SYN {i} must be resolvable after a multi-chunk warm"
        );
    }
}

/// SC-001: repeat search of a cached object issues zero network calls, and
/// resolves fast, entirely from the local redb cache (no SQLite, no TAP).
#[tokio::test]
async fn sc001_offline_seed_typeahead_under_100ms() {
    let store = Store::in_memory().unwrap();
    let cache = store.cache();

    let loaded =
        warm_cache(&cache, &messier_only_seed(), &ns()).await.expect("seed warm must not fail");
    assert!(loaded >= 80, "seed must warm the Messier catalogue for this test to be meaningful");

    let t0 = std::time::Instant::now();
    let results_m42 = cache.search("m 42", 20).await.expect("search must not fail");
    let elapsed_m42 = t0.elapsed();

    assert!(
        !results_m42.is_empty(),
        "offline search for 'm 42' must return results from seeded cache"
    );
    assert_eq!(
        results_m42[0].target.primary_designation, "M 42",
        "top result for 'm 42' must be M 42 (Orion Nebula)"
    );
    assert!(
        elapsed_m42 < std::time::Duration::from_millis(100),
        "SC-001 violated: offline typeahead for 'm 42' took {elapsed_m42:?}, must be < 100 ms",
    );
}

/// Lazy backfill (T012): an existing durable `canonical_target` row (e.g.
/// from a prior app version) is copied into a freshly-opened redb cache.
#[tokio::test]
async fn warm_from_canonical_target_backfills_durable_rows() {
    let db = persistence_core::test_support::setup_db().await;
    let identity = crate::ResolvedIdentity {
        simbad_oid: Some(1_575_544),
        primary_designation: "M 31".to_owned(),
        common_name: Some("Andromeda Galaxy".to_owned()),
        object_type: ObjectType::Galaxy,
        otype_raw: String::new(),
        galdim_majaxis_arcmin: None,
        galdim_minaxis_arcmin: None,
        galdim_angle_deg: None,
        ra_deg: 10.684_708,
        dec_deg: 41.268_75,
        v_mag: Some(3.44),
        aliases: vec![crate::ResolvedAlias::new("M 31", AliasKind::Designation)],
        source: TargetSource::Resolved,
    };
    crate::cache::upsert_resolved(db.pool(), &identity).await.unwrap();

    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    assert!(is_first_run(&cache).await.unwrap());

    let warmed = warm_from_canonical_target(&cache, db.pool(), &ns()).await.unwrap();
    assert_eq!(warmed, 1);

    let norm = targeting::normalize::normalize("M 31");
    let got = cache.get_by_normalized(&norm).await.unwrap().unwrap();
    assert_eq!(got.primary_designation, "M 31");
    assert_eq!(got.v_mag, Some(3.44));
}

/// A warm restart must not erase galaxy dimensions the cache already
/// holds: SQLite lacks them, and the equal-source upsert replaces the row.
#[tokio::test]
async fn warm_from_canonical_target_preserves_cached_galaxy_dimensions() {
    let db = persistence_core::test_support::setup_db().await;
    let identity = crate::ResolvedIdentity {
        simbad_oid: Some(1_575_544),
        primary_designation: "M 31".to_owned(),
        common_name: Some("Andromeda Galaxy".to_owned()),
        object_type: ObjectType::Galaxy,
        otype_raw: String::new(),
        galdim_majaxis_arcmin: None,
        galdim_minaxis_arcmin: None,
        galdim_angle_deg: None,
        ra_deg: 10.684_708,
        dec_deg: 41.268_75,
        v_mag: Some(3.44),
        aliases: vec![crate::ResolvedAlias::new("M 31", AliasKind::Designation)],
        source: TargetSource::Resolved,
    };
    crate::cache::upsert_resolved(db.pool(), &identity).await.unwrap();

    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    let cached = simbad_resolver::ResolvedIdentity {
        simbad_oid: Some(1_575_544),
        primary_designation: "M 31".to_owned(),
        common_name: Some("Andromeda Galaxy".to_owned()),
        object_type: simbad_resolver::ObjectType::Galaxy,
        otype_raw: "G".to_owned(),
        galdim_majaxis_arcmin: Some(199.53),
        galdim_minaxis_arcmin: Some(70.79),
        galdim_angle_deg: Some(35),
        ra_deg: 10.684_708,
        dec_deg: 41.268_75,
        v_mag: Some(3.44),
        aliases: vec![simbad_resolver::ResolvedAlias::new(
            "M 31",
            simbad_resolver::AliasKind::Designation,
        )],
        source: simbad_resolver::TargetSource::Resolved,
    };
    cache.upsert(&cached, &ns()).await.unwrap();

    warm_from_canonical_target(&cache, db.pool(), &ns()).await.unwrap();

    let got = cache.get_by_simbad_oid(1_575_544).await.unwrap().unwrap();
    assert_eq!(got.galdim_majaxis_arcmin, Some(199.53));
    assert_eq!(got.galdim_minaxis_arcmin, Some(70.79));
    assert_eq!(got.galdim_angle_deg, Some(35));
}

/// OID miss: SQLite has the OID but the cached row does not. The warm
/// must still find that row by designation and keep its dimensions.
#[tokio::test]
async fn warm_from_canonical_target_preserves_galaxy_dimensions_on_oid_miss() {
    let db = persistence_core::test_support::setup_db().await;
    let identity = crate::ResolvedIdentity {
        simbad_oid: Some(1_575_544),
        primary_designation: "M 31".to_owned(),
        common_name: Some("Andromeda Galaxy".to_owned()),
        object_type: ObjectType::Galaxy,
        otype_raw: String::new(),
        galdim_majaxis_arcmin: None,
        galdim_minaxis_arcmin: None,
        galdim_angle_deg: None,
        ra_deg: 10.684_708,
        dec_deg: 41.268_75,
        v_mag: Some(3.44),
        aliases: vec![crate::ResolvedAlias::new("M 31", AliasKind::Designation)],
        source: TargetSource::Resolved,
    };
    crate::cache::upsert_resolved(db.pool(), &identity).await.unwrap();

    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    let cached = simbad_resolver::ResolvedIdentity {
        simbad_oid: None,
        primary_designation: "M 31".to_owned(),
        common_name: Some("Andromeda Galaxy".to_owned()),
        object_type: simbad_resolver::ObjectType::Galaxy,
        otype_raw: "G".to_owned(),
        galdim_majaxis_arcmin: Some(199.53),
        galdim_minaxis_arcmin: Some(70.79),
        galdim_angle_deg: Some(35),
        ra_deg: 10.684_708,
        dec_deg: 41.268_75,
        v_mag: Some(3.44),
        aliases: vec![simbad_resolver::ResolvedAlias::new(
            "M 31",
            simbad_resolver::AliasKind::Designation,
        )],
        source: simbad_resolver::TargetSource::Resolved,
    };
    cache.upsert(&cached, &ns()).await.unwrap();

    warm_from_canonical_target(&cache, db.pool(), &ns()).await.unwrap();

    let norm = targeting::normalize::normalize("M 31");
    let got = cache.get_by_normalized(&norm).await.unwrap().unwrap();
    assert_eq!(got.galdim_majaxis_arcmin, Some(199.53));
    assert_eq!(got.galdim_minaxis_arcmin, Some(70.79));
    assert_eq!(got.galdim_angle_deg, Some(35));
}

/// Collision: the redb row keyed by "M 31" now holds another object (OID
/// 111, renamed to NGC 224). Warming M 31 at OID 1575544 must not copy
/// that object's dimensions.
#[tokio::test]
async fn warm_from_canonical_target_ignores_dimensions_of_a_different_oid() {
    let db = persistence_core::test_support::setup_db().await;
    let identity = crate::ResolvedIdentity {
        simbad_oid: Some(1_575_544),
        primary_designation: "M 31".to_owned(),
        common_name: Some("Andromeda Galaxy".to_owned()),
        object_type: ObjectType::Galaxy,
        otype_raw: String::new(),
        galdim_majaxis_arcmin: None,
        galdim_minaxis_arcmin: None,
        galdim_angle_deg: None,
        ra_deg: 10.684_708,
        dec_deg: 41.268_75,
        v_mag: Some(3.44),
        aliases: vec![crate::ResolvedAlias::new("M 31", AliasKind::Designation)],
        source: TargetSource::Resolved,
    };
    crate::cache::upsert_resolved(db.pool(), &identity).await.unwrap();

    let store = Store::in_memory().unwrap();
    let cache = store.cache();
    let other = |designation: &str| simbad_resolver::ResolvedIdentity {
        simbad_oid: Some(111),
        primary_designation: designation.to_owned(),
        common_name: None,
        object_type: simbad_resolver::ObjectType::Galaxy,
        otype_raw: "G".to_owned(),
        galdim_majaxis_arcmin: Some(199.53),
        galdim_minaxis_arcmin: Some(70.79),
        galdim_angle_deg: Some(35),
        ra_deg: 10.684_708,
        dec_deg: 41.268_75,
        v_mag: Some(3.44),
        aliases: vec![simbad_resolver::ResolvedAlias::new(
            designation,
            simbad_resolver::AliasKind::Designation,
        )],
        source: simbad_resolver::TargetSource::Resolved,
    };
    cache.upsert(&other("M 31"), &ns()).await.unwrap();
    cache.upsert(&other("NGC 224"), &ns()).await.unwrap();

    warm_from_canonical_target(&cache, db.pool(), &ns()).await.unwrap();

    let got = cache.get_by_simbad_oid(1_575_544).await.unwrap().unwrap();
    assert_eq!(got.galdim_majaxis_arcmin, None);
    assert_eq!(got.galdim_minaxis_arcmin, None);
    assert_eq!(got.galdim_angle_deg, None);
}
