// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use persistence_core::Database;
use persistence_inbox::repositories::inbox::{InsertInboxItem, UpsertFileMetadata};
use targeting_resolver::simbad::{ResolveCache, SimbadConfig};

async fn test_db() -> persistence_core::Database {
    persistence_core::test_support::setup_db().await
}

#[allow(clippy::too_many_arguments)]
async fn seed_item(
    db: &Database,
    item_id: &str,
    ra: Option<f64>,
    dec: Option<f64>,
    wcs_ra: Option<f64>,
    wcs_dec: Option<f64>,
    focal: Option<f64>,
    pixel: Option<f64>,
    naxis: Option<i64>,
) {
    let relative_path = format!("lights-{item_id}");
    let relative_file_path = format!("{relative_path}/light_001.fits");
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: &relative_path,
            file_count: 1,
            content_signature: Some("sig"),
            lane: "fits",
        },
    )
    .await
    .unwrap();
    repo::upsert_inbox_file_metadata(
        db.pool(),
        &UpsertFileMetadata {
            inbox_item_id: item_id,
            relative_file_path: &relative_file_path,
            ra_deg: ra,
            dec_deg: dec,
            wcs_ra_deg: wcs_ra,
            wcs_dec_deg: wcs_dec,
            focal_length_mm: focal,
            pixel_size_um: pixel,
            naxis1: naxis,
            naxis2: naxis,
            ..Default::default()
        },
    )
    .await
    .unwrap();
}

fn row(
    ra: Option<f64>,
    dec: Option<f64>,
    wcs_ra: Option<f64>,
    wcs_dec: Option<f64>,
) -> InboxPointingRow {
    InboxPointingRow {
        relative_file_path: "f.fits".to_owned(),
        ra_deg: ra,
        dec_deg: dec,
        focal_length_mm: None,
        pixel_size_um: None,
        naxis1: None,
        naxis2: None,
        rotator_angle_deg: None,
        sky_rotation_deg: None,
        object: None,
        wcs_ra_deg: wcs_ra,
        wcs_dec_deg: wcs_dec,
        wcs_rotation_deg: None,
    }
}

/// A minimal [`ConeCandidate`] for `confidence_for`/`primary_index`
/// tests: `designation` doubles as a stand-in for both the primary
/// designation and its sole alias (unused by these two pure functions,
/// but required to build a well-formed identity).
fn cone_candidate(
    designation: &str,
    object_type: simbad_resolver::ObjectType,
    otype_raw: &str,
    separation_deg: f64,
) -> ConeCandidate {
    ConeCandidate {
        identity: simbad_resolver::ResolvedIdentity {
            simbad_oid: None,
            primary_designation: designation.to_owned(),
            common_name: None,
            object_type,
            otype_raw: otype_raw.to_owned(),
            galdim_majaxis_arcmin: None,
            galdim_minaxis_arcmin: None,
            galdim_angle_deg: None,
            ra_deg: 0.0,
            dec_deg: 0.0,
            v_mag: None,
            aliases: vec![simbad_resolver::ResolvedAlias::new(
                designation,
                simbad_resolver::AliasKind::Designation,
            )],
            source: simbad_resolver::TargetSource::Resolved,
        },
        separation_deg,
    }
}

// ── confidence_for (FR-014, SC-005) ──────────────────────────────────────

#[test]
fn wcs_primary_non_excluded_is_high() {
    // High is the only tier `assemble_suggestion` marks `preselected`.
    assert_eq!(confidence_for(PointingSource::Wcs, true, false), ConeSearchConfidence::High);
}

#[test]
fn mount_primary_is_medium_never_preselected() {
    // SC-005: a mount-only frameset must never reach High/preselected,
    // even for the nearest non-excluded (primary) candidate.
    assert_eq!(confidence_for(PointingSource::Mount, true, false), ConeSearchConfidence::Medium);
}

#[test]
fn wcs_non_primary_is_medium() {
    assert_eq!(confidence_for(PointingSource::Wcs, false, false), ConeSearchConfidence::Medium);
}

#[test]
fn mount_non_primary_is_low() {
    assert_eq!(confidence_for(PointingSource::Mount, false, false), ConeSearchConfidence::Low);
}

#[test]
fn excluded_is_always_low_regardless_of_source_or_primacy() {
    assert_eq!(confidence_for(PointingSource::Wcs, true, true), ConeSearchConfidence::Low);
    assert_eq!(confidence_for(PointingSource::Mount, true, true), ConeSearchConfidence::Low);
}

// ── primary_index (FR-015) ────────────────────────────────────────────────

#[test]
fn nearest_non_excluded_wins() {
    let candidates = vec![
        cone_candidate("HD 1", simbad_resolver::ObjectType::Other, "*", 0.01), // excluded, nearest
        cone_candidate("M 31", simbad_resolver::ObjectType::Galaxy, "G", 0.5),
        cone_candidate("M 33", simbad_resolver::ObjectType::Galaxy, "G", 1.0),
    ];
    let in_field = vec![0, 1, 2];
    let primary = primary_index(&candidates, &in_field);
    assert_eq!(primary, Some(1), "the excluded nearest candidate must never become primary");
}

#[test]
fn excluded_candidates_never_become_primary_even_if_only_candidate() {
    let candidates =
        vec![cone_candidate("HD 1", simbad_resolver::ObjectType::DoubleStar, "**", 0.01)];
    assert_eq!(primary_index(&candidates, &[0]), None);
}

#[test]
fn prominence_breaks_separation_ties() {
    // Equal separation: the NGC-tier candidate must win over the niche one.
    let candidates = vec![
        cone_candidate("vdB 1", simbad_resolver::ObjectType::ReflectionNebula, "RNe", 0.3),
        cone_candidate("NGC 1", simbad_resolver::ObjectType::Galaxy, "G", 0.3),
    ];
    let primary = primary_index(&candidates, &[0, 1]);
    assert_eq!(primary, Some(1), "NGC-tier must win the separation tie over niche");
}

#[test]
fn nan_separation_never_wins_the_primary_pick_or_depends_on_input_order() {
    // `separation_deg` is copied straight off the resolver response and is
    // never finiteness-checked, so a NaN reaches `primary_index`. Under a
    // `partial_cmp(..).unwrap_or(Equal)` comparator every pair compares
    // equal and `min_by` returns whichever candidate came first.
    // Both candidates share a prominence tier, so the separation
    // comparator is the only thing that can decide the pick.
    let candidates = vec![
        cone_candidate("NGC 1", simbad_resolver::ObjectType::Galaxy, "G", f64::NAN),
        cone_candidate("NGC 2", simbad_resolver::ObjectType::Galaxy, "G", 0.5),
    ];
    assert_eq!(primary_index(&candidates, &[0, 1]), Some(1));
    assert_eq!(
        primary_index(&candidates, &[1, 0]),
        Some(1),
        "the finite-separation candidate must win regardless of input order"
    );

    // A sign-NEGATIVE NaN is what x86-64 produces for an invalid operation,
    // and `total_cmp` alone sorts it below -inf.
    let negative_nan = vec![
        cone_candidate("NGC 1", simbad_resolver::ObjectType::Galaxy, "G", -f64::NAN),
        cone_candidate("NGC 2", simbad_resolver::ObjectType::Galaxy, "G", 0.5),
    ];
    assert_eq!(primary_index(&negative_nan, &[0, 1]), Some(1));
    assert_eq!(primary_index(&negative_nan, &[1, 0]), Some(1));
}

#[test]
fn empty_in_field_has_no_primary() {
    let candidates = vec![cone_candidate("M 31", simbad_resolver::ObjectType::Galaxy, "G", 0.1)];
    assert_eq!(primary_index(&candidates, &[]), None);
}

// ── derive_pointing / pick_tier (FR-012) ─────────────────────────────────

#[test]
fn wcs_pointing_takes_precedence_over_mount() {
    let rows = vec![row(Some(1.0), Some(2.0), Some(10.68), Some(41.27))];
    let p = derive_pointing(&rows).unwrap();
    assert_eq!(p.source, PointingSource::Wcs);
    assert!((p.ra_deg - 10.68).abs() < 1e-9);
}

#[test]
fn mount_pointing_used_when_no_wcs() {
    let rows = vec![row(Some(10.68), Some(41.27), None, None)];
    let p = derive_pointing(&rows).unwrap();
    assert_eq!(p.source, PointingSource::Mount);
}

#[test]
fn no_pointing_when_neither_source_present() {
    let rows = vec![row(None, None, None, None)];
    assert!(derive_pointing(&rows).is_none());
}

#[test]
fn subs_disagreeing_beyond_tolerance_falls_through_to_none() {
    // Two files whose WCS centres are far apart (>> tolerance) and whose
    // mount pointing also disagrees ⇒ no reliable pointing at all.
    let rows = vec![
        row(Some(10.0), Some(10.0), Some(10.68), Some(41.27)),
        row(Some(200.0), Some(-40.0), Some(150.0), Some(-30.0)),
    ];
    assert!(derive_pointing(&rows).is_none());
}

#[test]
fn subs_within_tolerance_still_resolve() {
    let rows = vec![
        row(None, None, Some(10.684_708), Some(41.268_75)),
        row(None, None, Some(10.684_9), Some(41.269_0)),
    ];
    let p = derive_pointing(&rows).unwrap();
    assert_eq!(p.source, PointingSource::Wcs);
}

// ── suggest: no pointing / offline gating ────────────────────────────────

#[tokio::test]
async fn suggest_with_no_pointing_returns_empty_suggestions_no_network() {
    let db = test_db().await;
    seed_item(&db, "item-none", None, None, None, None, None, None, None).await;
    // Deliberately no resolver call is possible to observe here — the
    // function must short-circuit before ever touching the resolver.
    let cache = ResolveCache::in_memory().unwrap();
    let resolver =
        targeting_resolver::simbad::SimbadResolver::new(&SimbadConfig::default(), &cache, false)
            .unwrap();
    let resp = suggest(db.pool(), &resolver, "item-none", ConeSearchReason::Ingest).await.unwrap();
    assert_eq!(resp.pointing.source, PointingSource::None);
    assert_eq!(resp.suggestions, [] as [contracts_core::cone_search::ConeSearchSuggestion; 0]);
}

#[tokio::test]
async fn suggest_is_offline_gated_when_pointing_present() {
    let db = test_db().await;
    seed_item(&db, "item-wcs", None, None, Some(10.684_708), Some(41.268_75), None, None, None)
        .await;
    let cache = ResolveCache::in_memory().unwrap();
    let resolver =
        targeting_resolver::simbad::SimbadResolver::new(&SimbadConfig::default(), &cache, false)
            .unwrap();
    let err =
        suggest(db.pool(), &resolver, "item-wcs", ConeSearchReason::Ingest).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ResolveOffline);
}

#[tokio::test]
async fn suggest_unknown_frameset_is_not_found() {
    let db = test_db().await;
    let cache = ResolveCache::in_memory().unwrap();
    let resolver =
        targeting_resolver::simbad::SimbadResolver::new(&SimbadConfig::default(), &cache, false)
            .unwrap();
    let err = suggest(db.pool(), &resolver, "nope", ConeSearchReason::Ingest).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::FramesetNotFound);
}

// ── confirm (FR-016, SC-006) ──────────────────────────────────────────────

fn m31_identity() -> simbad_resolver::ResolvedIdentity {
    simbad_resolver::ResolvedIdentity {
        simbad_oid: Some(1_575_544),
        primary_designation: "M 31".to_owned(),
        common_name: Some("Andromeda Galaxy".to_owned()),
        object_type: simbad_resolver::ObjectType::Galaxy,
        otype_raw: "G".to_owned(),
        galdim_majaxis_arcmin: None,
        galdim_minaxis_arcmin: None,
        galdim_angle_deg: None,
        ra_deg: 10.684_708,
        dec_deg: 41.268_75,
        v_mag: Some(3.44),
        aliases: vec![simbad_resolver::ResolvedAlias::new(
            "M 31",
            simbad_resolver::AliasKind::Designation,
        )],
        source: simbad_resolver::TargetSource::Resolved,
    }
}

async fn seeded_cache_with_m31() -> simbad_resolver::RedbCache {
    let store = simbad_resolver::Store::in_memory().unwrap();
    let cache = store.cache();
    let ns = simbad_resolver::identity::namespace("astro-plan.targets");
    simbad_resolver::Cache::upsert(&cache, &m31_identity(), &ns).await.unwrap();
    cache
}

/// Reproduces the real production path: `suggest()` cache-warms every
/// candidate it returns (`assemble_suggestion` → `resolver.warm_cache`),
/// so a candidate the user has NEVER separately searched/typed (unlike
/// `seeded_cache_with_m31`'s manual pre-seed) is still confirmable
/// afterwards — `promote_by_id` requires the id to be cache-resident.
#[tokio::test]
async fn confirm_succeeds_for_a_never_seeded_candidate_after_suggest_warms_the_cache() {
    let db = test_db().await;
    seed_item(&db, "item-fresh", None, None, None, None, None, None, None).await;
    let resolve_cache = ResolveCache::in_memory().unwrap();
    let resolver = SimbadResolver::new(&SimbadConfig::default(), &resolve_cache, false).unwrap();

    let candidate = ConeCandidate { identity: m31_identity(), separation_deg: 0.02 };
    let _ = assemble_suggestion(db.pool(), &resolver, &candidate, PointingSource::Wcs, true).await;

    let req = ConeSearchConfirmRequest {
        frameset_id: "item-fresh".to_owned(),
        candidate: contracts_core::cone_search::ConeSearchConfirmCandidate {
            canonical_target_id: None,
            primary_designation: "M 31".to_owned(),
            simbad_oid: Some(1_575_544),
        },
    };
    let resp = confirm(db.pool(), &resolve_cache.cache(), &req).await.unwrap();
    assert!(resp.created, "the cache-warmed candidate must be confirmable");
}

/// FR-007/OQ-1: when the SAME physical object was already cached under a
/// DIFFERENT alias (a prior typeahead search for "NGC 224"), confirming a
/// cone-search hit that resolved as "M 31" must reuse that existing id —
/// never derive a second, mismatched id from the "M 31" designation.
#[tokio::test]
async fn confirm_reuses_existing_oid_cached_id_even_under_a_different_designation() {
    let db = test_db().await;
    seed_item(&db, "item-alias", None, None, None, None, None, None, None).await;
    let resolve_cache = ResolveCache::in_memory().unwrap();
    let ns = simbad_resolver::identity::namespace("astro-plan.targets");
    // Pre-cache the object under its NGC alias (as if from an earlier,
    // unrelated typeahead search) — a DIFFERENT primary_designation than
    // the cone-search hit will carry below.
    let ngc_identity = simbad_resolver::ResolvedIdentity {
        primary_designation: "NGC 224".to_owned(),
        ..m31_identity()
    };
    simbad_resolver::Cache::upsert(&resolve_cache.cache(), &ngc_identity, &ns).await.unwrap();
    let expected_id = simbad_resolver::Cache::get_by_simbad_oid(&resolve_cache.cache(), 1_575_544)
        .await
        .unwrap()
        .unwrap()
        .id;

    // Cone-search resolved the object as "M 31" (a different designation
    // than the cached "NGC 224"); a naive designation-derived id would
    // NOT equal `expected_id`.
    let naive_id = targeting::identity::target_id_from_designation("M 31");
    assert_ne!(naive_id, expected_id, "the test must exercise a genuine alias mismatch");

    let req = ConeSearchConfirmRequest {
        frameset_id: "item-alias".to_owned(),
        candidate: contracts_core::cone_search::ConeSearchConfirmCandidate {
            canonical_target_id: None,
            primary_designation: "M 31".to_owned(),
            simbad_oid: Some(1_575_544),
        },
    };
    let resp = confirm(db.pool(), &resolve_cache.cache(), &req).await.unwrap();
    assert_eq!(
        resp.canonical_target_id,
        expected_id.to_string(),
        "must reuse the oid-cached id, not a fresh designation-derived one"
    );
}

#[tokio::test]
async fn confirm_writes_exactly_one_canonical_target_row() {
    let db = test_db().await;
    seed_item(&db, "item-confirm", None, None, None, None, None, None, None).await;
    let cache = seeded_cache_with_m31().await;

    let req = ConeSearchConfirmRequest {
        frameset_id: "item-confirm".to_owned(),
        candidate: contracts_core::cone_search::ConeSearchConfirmCandidate {
            canonical_target_id: None,
            primary_designation: "M 31".to_owned(),
            simbad_oid: Some(1_575_544),
        },
    };
    let resp = confirm(db.pool(), &cache, &req).await.unwrap();
    assert!(resp.created);
    assert!(resp.linked);

    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM canonical_target").fetch_one(db.pool()).await.unwrap();
    assert_eq!(count, 1, "confirm must write exactly one canonical_target row");

    // Confirming again (idempotent) must not create a second row.
    let resp2 = confirm(db.pool(), &cache, &req).await.unwrap();
    assert!(!resp2.created, "second confirm reuses the existing dedup match");
    let (count2,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM canonical_target").fetch_one(db.pool()).await.unwrap();
    assert_eq!(count2, 1);
}

/// #1294: confirming a cone-search match must clear the `target`
/// mandatory-attribute gate the Inbox UI reads via
/// `metadata::get_inbox_item_metadata` — not just write the durable
/// `canonical_target` link. Before the fix, `get_inbox_item_metadata`
/// read `inbox_file_metadata.object` directly and never saw the `target`
/// override `confirm` writes at cone_search.rs:509-540, so the frameset
/// kept reporting its target as missing until an unrelated reclassify
/// happened to re-run the override rebuild.
#[tokio::test]
async fn confirm_clears_the_target_mandatory_gate_for_the_confirmed_frameset() {
    let db = test_db().await;
    let item_id = "item-1294";
    seed_item(&db, item_id, None, None, None, None, None, None, None).await;

    // Wire the item into a source group (as classify normally does) so
    // confirm's best-effort override write (cone_search.rs:509-540) has
    // somewhere to land, and classify the sole file as a light frame with
    // the other mandatory attributes present so `target` is isolated as
    // the only variable.
    sqlx::query(
        "INSERT INTO inbox_source_groups \
         (id, root_id, relative_path, discovered_at, last_scanned_at, child_count) \
         VALUES ('sg-1294', 'root-1', 'lights-item-1294', \
                 '2025-10-10T20:00:00Z', '2025-10-10T20:00:00Z', 1)",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE inbox_items SET source_group_id = 'sg-1294' WHERE id = ?")
        .bind(item_id)
        .execute(db.pool())
        .await
        .unwrap();
    let relative_file_path = format!("lights-{item_id}/light_001.fits");
    repo::insert_evidence(
        db.pool(),
        &repo::InsertEvidence {
            id: "ev-1294",
            inbox_item_id: item_id,
            relative_file_path: &relative_file_path,
            frame_type: Some("light"),
            evidence_source: "imagetyp_header",
            raw_value: Some("Light Frame"),
            unclassified: false,
            manual_override: None,
            is_master: false,
            master_detector: None,
        },
    )
    .await
    .unwrap();
    repo::upsert_inbox_file_metadata(
        db.pool(),
        &UpsertFileMetadata {
            inbox_item_id: item_id,
            relative_file_path: &relative_file_path,
            filter: Some("Ha"),
            exposure_s: Some(300.0),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let files_before = crate::metadata::get_inbox_item_metadata(db.pool(), item_id).await.unwrap();
    assert!(
        files_before[0].missing_mandatory.iter().any(|k| k == "target"),
        "sanity: target starts out missing"
    );

    let cache = seeded_cache_with_m31().await;
    let req = ConeSearchConfirmRequest {
        frameset_id: item_id.to_owned(),
        candidate: contracts_core::cone_search::ConeSearchConfirmCandidate {
            canonical_target_id: None,
            primary_designation: "M 31".to_owned(),
            simbad_oid: Some(1_575_544),
        },
    };
    confirm(db.pool(), &cache, &req).await.unwrap();

    let files_after = crate::metadata::get_inbox_item_metadata(db.pool(), item_id).await.unwrap();
    assert!(
        !files_after[0].missing_mandatory.iter().any(|k| k == "target"),
        "confirming the cone-search match must clear the target mandatory gate"
    );
    assert_eq!(
        files_after[0].object.as_deref(),
        Some("M 31"),
        "the confirmed designation must become the effective OBJECT"
    );
}

#[tokio::test]
async fn confirm_unresolvable_candidate_is_candidate_invalid() {
    let db = test_db().await;
    seed_item(&db, "item-bad", None, None, None, None, None, None, None).await;
    let cache = simbad_resolver::Store::in_memory().unwrap().cache();

    let req = ConeSearchConfirmRequest {
        frameset_id: "item-bad".to_owned(),
        candidate: contracts_core::cone_search::ConeSearchConfirmCandidate {
            canonical_target_id: None,
            primary_designation: "Totally Unknown".to_owned(),
            simbad_oid: None,
        },
    };
    let err = confirm(db.pool(), &cache, &req).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::CandidateInvalid);
}

#[tokio::test]
async fn confirm_unknown_frameset_is_not_found() {
    let db = test_db().await;
    let cache = seeded_cache_with_m31().await;
    let req = ConeSearchConfirmRequest {
        frameset_id: "nope".to_owned(),
        candidate: contracts_core::cone_search::ConeSearchConfirmCandidate {
            canonical_target_id: None,
            primary_designation: "M 31".to_owned(),
            simbad_oid: Some(1_575_544),
        },
    };
    let err = confirm(db.pool(), &cache, &req).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::FramesetNotFound);
}
