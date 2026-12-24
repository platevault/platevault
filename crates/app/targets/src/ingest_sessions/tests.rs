// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use time::UtcOffset;

fn meta_imagetyp(t: &str) -> RawFileMetadata {
    RawFileMetadata { image_typ: Some(t.to_owned()), ..RawFileMetadata::default() }
}

/// Records whether the observing-night date underflow is reachable from a
/// header. `Iso8601::DEFAULT` needs the `time` crate's `large-dates`
/// feature to accept a signed expanded year, and the workspace does not
/// enable it, so `Date::MIN`'s year cannot arrive through `DATE-OBS`. If
/// this assertion ever fails the underflow is header-reachable.
#[test]
fn a_minimum_date_header_is_not_parsed_as_that_year() {
    let parsed = parse_date_obs(Some("-9999-01-01T00:00:00"));
    assert_ne!(parsed.year(), -9999, "DATE-OBS reached sessions::observing_night as Date::MIN");
}

#[test]
fn is_light_recognizes_variants() {
    assert!(is_light_frame(&meta_imagetyp("Light Frame")));
    assert!(is_light_frame(&meta_imagetyp("LIGHT")));
    assert!(is_light_frame(&meta_imagetyp("Science")));
    assert!(!is_light_frame(&meta_imagetyp("Dark")));
    assert!(!is_light_frame(&meta_imagetyp("Flat Frame")));
    assert!(!is_light_frame(&meta_imagetyp("Bias")));
    assert!(!is_light_frame(&RawFileMetadata::default()));
}

#[test]
fn binning_combines_axes() {
    let m = RawFileMetadata {
        x_binning: Some("1".to_owned()),
        y_binning: Some("1".to_owned()),
        ..RawFileMetadata::default()
    };
    assert_eq!(binning_of(&m), "1x1");
    let m = RawFileMetadata { x_binning: Some("1".to_owned()), ..RawFileMetadata::default() };
    assert_eq!(binning_of(&m), "1");
}

#[test]
fn date_obs_parses_no_offset_as_utc() {
    let dt = parse_date_obs(Some("2026-03-15T21:00:00"));
    assert_eq!(dt.offset(), UtcOffset::UTC);
    assert_eq!(dt.year(), 2026);
}

#[test]
fn date_obs_with_an_offset_past_23_hours_is_garbled() {
    for raw in ["2026-03-15T21:00:00+25:00", "2026-03-15T21:00:00-24:00"] {
        let dt = parse_date_obs(Some(raw));
        assert_eq!(dt.offset(), UtcOffset::UTC, "{raw}");
        assert_ne!(dt.date(), time::macros::date!(2026 - 03 - 15), "{raw}");
    }
    let dt = parse_date_obs(Some("2026-03-15T21:00:00+23:59"));
    assert_eq!(dt.offset().whole_minutes(), 23 * 60 + 59);
}

#[test]
fn session_key_uses_utc_fallback() {
    let m = RawFileMetadata {
        filter: Some("Ha".to_owned()),
        x_binning: Some("1".to_owned()),
        y_binning: Some("1".to_owned()),
        gain: Some("100".to_owned()),
        date_obs: Some("2026-03-15T21:00:00".to_owned()),
        ..RawFileMetadata::default()
    };
    let (key, has_loc) = derive_session_key("M 31", &m, None);
    assert!(!has_loc, "UTC fallback marks observer location absent");
    assert_eq!(key, "M 31|Ha|1x1|100|2026-03-15");
}

#[test]
fn session_key_uses_the_site_zone_not_utc() {
    // 15:00Z Dec 22 = 02:00 Dec 23 in Sydney (+11): UTC would name the 22nd
    // here but the 21st for 02:00Z; both belong to the Sydney night of Dec 22.
    let frame = |at: &str| RawFileMetadata {
        filter: Some("Ha".to_owned()),
        x_binning: Some("1".to_owned()),
        y_binning: Some("1".to_owned()),
        gain: Some("100".to_owned()),
        date_obs: Some(at.to_owned()),
        ..RawFileMetadata::default()
    };
    let zone = Some("Australia/Sydney");
    let (late, has_loc) = derive_session_key("M 31", &frame("2026-12-22T15:00:00"), zone);
    let (early, _) = derive_session_key("M 31", &frame("2026-12-22T02:00:00"), zone);
    assert!(has_loc);
    assert_eq!(late, "M 31|Ha|1x1|100|2026-12-22");
    assert_eq!(early, late, "one imaging night, one key");
}

// ── T075/FR-052: target propagation to linked projects ────────────────────

use persistence_plans::repositories::projects::InsertProject;

async fn test_db() -> persistence_core::Database {
    persistence_core::test_support::setup_db().await
}

/// Insert a minimal `canonical_target` row (same shape used elsewhere in the
/// workspace, e.g. `project_setup::seed_canonical_target`).
async fn seed_canonical_target(pool: &SqlitePool, id: &str, designation: &str) {
    sqlx::query(
        "INSERT INTO canonical_target
            (id, simbad_oid, primary_designation, object_type, ra_deg, dec_deg, source, resolved_at)
         VALUES (?, NULL, ?, 'galaxy', 10.68, 41.27, 'resolved', '2026-01-01T00:00:00Z')",
    )
    .bind(id)
    .bind(designation)
    .execute(pool)
    .await
    .unwrap();
}

/// Insert a minimal `library_root` row so `acquisition_session.root_id`'s
/// FK (migration 0021) is satisfiable in tests that pass a `root_id` to
/// `upsert_session`.
async fn seed_library_root(pool: &SqlitePool, id: &str) {
    sqlx::query(
        "INSERT INTO library_root (id, label, current_path, kind, state, created_at)
         VALUES (?, ?, ?, 'local', 'active', '2026-01-01T00:00:00Z')",
    )
    .bind(id)
    .bind(id)
    .bind(format!("/tmp/{id}"))
    .execute(pool)
    .await
    .unwrap();
}

async fn seed_project(pool: &SqlitePool, id: &str) {
    repo_projects::insert_project(
        pool,
        &InsertProject {
            id,
            name: id,
            tool: "PixInsight",
            lifecycle: "setup_incomplete",
            path: &format!("projects/{id}"),
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();
}

async fn link_project_to_session(pool: &SqlitePool, project_id: &str, session_id: &str) {
    repo_projects::insert_project_source(
        pool,
        &repo_projects::InsertProjectSource {
            id: &domain_core::ids::new_id(),
            project_id,
            inventory_session_id: session_id,
            name_snapshot: "",
            frames_snapshot: 0,
            filter_snapshot: "",
            exposure_snapshot: "",
            linked_at: "2026-01-01T00:00:00Z",
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn propagate_updates_linked_project_canonical_target() {
    let db = test_db().await;
    seed_canonical_target(db.pool(), "target-1", "M 31").await;
    seed_project(db.pool(), "proj-1").await;
    link_project_to_session(db.pool(), "proj-1", "session-1").await;

    propagate_target_to_projects(db.pool(), "session-1", "target-1").await.unwrap();

    let got = repo_projects::get_project_canonical_target_id(db.pool(), "proj-1").await.unwrap();
    assert_eq!(got.as_deref(), Some("target-1"));
}

#[tokio::test]
async fn propagate_never_overwrites_an_existing_project_target() {
    let db = test_db().await;
    seed_canonical_target(db.pool(), "target-old", "M 42").await;
    seed_canonical_target(db.pool(), "target-new", "M 31").await;
    seed_project(db.pool(), "proj-1").await;
    // Project already carries a target — manually picked at project
    // creation (spec-035 gap #1) or from an earlier propagation. Either
    // way, propagation is first-write-wins: it must not clobber it.
    repo_projects::set_project_canonical_target_id(db.pool(), "proj-1", "target-old")
        .await
        .unwrap();
    link_project_to_session(db.pool(), "proj-1", "session-1").await;

    propagate_target_to_projects(db.pool(), "session-1", "target-new").await.unwrap();

    let got = repo_projects::get_project_canonical_target_id(db.pool(), "proj-1").await.unwrap();
    assert_eq!(got.as_deref(), Some("target-old"), "existing target must not be overwritten");
}

#[tokio::test]
async fn propagate_with_no_linked_project_is_a_noop() {
    let db = test_db().await;
    seed_canonical_target(db.pool(), "target-1", "M 31").await;

    // No project_sources row for "session-lonely" — must not error or panic.
    propagate_target_to_projects(db.pool(), "session-lonely", "target-1").await.unwrap();
}

#[tokio::test]
async fn upsert_session_insert_branch_with_no_linked_project_does_not_error() {
    let db = test_db().await;
    seed_canonical_target(db.pool(), "target-1", "M 31").await;
    seed_library_root(db.pool(), "root-1").await;

    // A brand-new session (INSERT branch of upsert_session) resolves a
    // target immediately; `project_sources` cannot yet reference this
    // session's id (a project can only link an *existing* session in the
    // real UI flow), so there is no linked project. The INSERT-branch
    // propagation call must be a safe no-op, not a panic/error.
    upsert_session(db.pool(), "sk-1", false, Some("target-1"), "image-1", "root-1").await.unwrap();

    let (canonical_target_id,): (Option<String>,) = sqlx::query_as(
        "SELECT canonical_target_id FROM acquisition_session WHERE session_key = 'sk-1'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(canonical_target_id.as_deref(), Some("target-1"));
}

/// Regression test for #470 round 6: `acquisition_session.root_id`
/// (migration 0021) was never written by real ingest — `upsert_session`'s
/// INSERT/UPDATE statements simply omitted the column, and the
/// `update_acquisition_session_root_id` repo fn that existed specifically
/// to set it (T036/FR-012) was never called from anywhere. Every
/// downstream reader that assumes `root_id` is populated
/// (`app_core_projects::source_view_generate`) got sqlx's silent
/// NULL-into-`String` coercion to `""` instead, and failed with a
/// confusing `no_link_kind`/"source root  could not be resolved" (double
/// space) rather than a clear error.
///
/// Registers the root through the REAL `roots.register` repo path
/// (`persistence_lifecycle::repositories::first_run::register_source`) — a
/// `registered_sources` row, NOT a hand-seeded `library_root` row — and
/// mirrors it via the same `ensure_library_root` (R9) call the real
/// `ingest_light_frame` pipeline makes, so this test exercises the actual
/// production root-resolution path rather than a `library_root`-only
/// fixture shortcut that would mask the same gap the backend unit test
/// for `source_view_generate` originally did.
#[tokio::test]
async fn upsert_session_persists_root_id_from_a_really_registered_source() {
    let db = test_db().await;

    let register_req = domain_core::first_run::RegisterSourceRequest {
        kind: domain_core::first_run::SourceKind::LightFrames,
        path: "/tmp/e2e-lights".to_owned(),
        kind_subtype: None,
        scan_depth: domain_core::first_run::ScanDepth::Recursive,
        organization_state: domain_core::first_run::OrganizationState::Organized,
    };
    let registered =
        persistence_lifecycle::repositories::first_run::register_source(db.pool(), &register_req)
            .await
            .unwrap();

    // R9: the same mirroring `ingest_light_frame` performs before ever
    // calling `upsert_session` — real users hit this via the applied
    // plan's `to_root_id`, which is a `registered_sources` id.
    let mirrored_path = ensure_library_root(db.pool(), &registered.source_id).await.unwrap();
    assert_eq!(mirrored_path.as_deref(), Some("/tmp/e2e-lights"));

    upsert_session(db.pool(), "sk-root-real", false, None, "image-1", &registered.source_id)
        .await
        .unwrap();

    let (root_id,): (String,) =
        sqlx::query_as("SELECT root_id FROM acquisition_session WHERE session_key = ?")
            .bind("sk-root-real")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(
        root_id, registered.source_id,
        "acquisition_session.root_id must be set to the real registered source id, not left \
         empty/unset"
    );
}

#[tokio::test]
async fn upsert_session_backfill_branch_propagates_when_project_prelinked() {
    let db = test_db().await;
    seed_canonical_target(db.pool(), "target-1", "M 31").await;
    seed_project(db.pool(), "proj-1").await;
    seed_library_root(db.pool(), "root-1").await;

    // First frame arrives with no resolvable target — session created NULL.
    upsert_session(db.pool(), "sk-2", false, None, "image-1", "root-1").await.unwrap();
    let (session_id,): (String,) =
        sqlx::query_as("SELECT id FROM acquisition_session WHERE session_key = 'sk-2'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    link_project_to_session(db.pool(), "proj-1", &session_id).await;

    // Second frame in the same session resolves — back-fill branch runs and
    // must propagate to the now-linked project.
    upsert_session(db.pool(), "sk-2", false, Some("target-1"), "image-2", "root-1").await.unwrap();

    let got = repo_projects::get_project_canonical_target_id(db.pool(), "proj-1").await.unwrap();
    assert_eq!(got.as_deref(), Some("target-1"));
}

#[tokio::test]
async fn backfill_session_targets_propagates_to_linked_project() {
    let db = test_db().await;
    seed_canonical_target(db.pool(), "target-1", "M 31").await;
    seed_project(db.pool(), "proj-1").await;

    // `ingest_resolution.image_id` FKs to `file_record(id)`, which itself
    // FKs to `library_root(id)` — seed both minimally so the resolved-row
    // insert below satisfies the constraints.
    sqlx::query(
        "INSERT INTO library_root (id, label, current_path, kind, state, created_at)
         VALUES ('root-1', 'root-1', '/tmp/root-1', 'local', 'active', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO file_record
            (id, root_id, relative_path, size_bytes, mtime, state, first_seen_at, last_seen_at)
         VALUES ('image-1', 'root-1', 'lights/light_001.fits', 0, '2026-01-01T00:00:00Z',
                 'classified', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    // A session with an unresolved (NULL) target, one frame.
    upsert_session(db.pool(), "sk-3", false, None, "image-1", "root-1").await.unwrap();
    let (session_id,): (String,) =
        sqlx::query_as("SELECT id FROM acquisition_session WHERE session_key = 'sk-3'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    link_project_to_session(db.pool(), "proj-1", &session_id).await;

    // The frame resolves later (background drain) — insert a `resolved`
    // ingest_resolution row for it.
    sqlx::query(
        "INSERT INTO ingest_resolution (id, image_id, state, target_id, object_raw, attempts)
         VALUES (?, 'image-1', 'resolved', 'target-1', 'M 31', 1)",
    )
    .bind(domain_core::ids::new_id())
    .execute(db.pool())
    .await
    .unwrap();

    let linked = backfill_session_targets(db.pool()).await.unwrap();
    assert_eq!(linked, 1);

    let got = repo_projects::get_project_canonical_target_id(db.pool(), "proj-1").await.unwrap();
    assert_eq!(got.as_deref(), Some("target-1"));
}

// ── backfill_session_geometry (F-Framing-5) ────────────────────────────────

#[tokio::test]
async fn backfill_session_geometry_populates_from_first_frame() {
    let db = test_db().await;
    seed_library_root(db.pool(), "root-geo").await;
    let session_id =
        upsert_session(db.pool(), "sk-geo-1", false, None, "image-1", "root-geo").await.unwrap();

    let meta = RawFileMetadata {
        telescop: Some("RASA 8".to_owned()),
        instrume: Some("ASI2600MM".to_owned()),
        focal_length_mm: Some(400.0),
        ra_deg: Some(83.633),
        dec_deg: Some(22.0145),
        rotator_angle_deg: Some(1.5),
        ..RawFileMetadata::default()
    };
    backfill_session_geometry(db.pool(), &session_id, &meta).await.unwrap();

    let geo = framing_repo::get_session_geometry(db.pool(), &session_id).await.unwrap().unwrap();
    assert_eq!(geo.pointing_ra_deg, Some(83.633));
    assert_eq!(geo.pointing_dec_deg, Some(22.0145));
    assert_eq!(geo.rotation_deg, Some(1.5));
    assert_eq!(geo.optic_train_key.as_deref(), Some("rasa 8|asi2600mm|400"));
}

/// Q16 null semantics: a later frame's missing header data must never
/// regress an already-known geometry field to NULL (mirrors
/// `upsert_session`'s `root_id` COALESCE precedent).
#[tokio::test]
async fn backfill_session_geometry_never_regresses_a_known_field_to_null() {
    let db = test_db().await;
    seed_library_root(db.pool(), "root-geo2").await;
    let session_id =
        upsert_session(db.pool(), "sk-geo-2", false, None, "image-1", "root-geo2").await.unwrap();

    let complete = RawFileMetadata {
        telescop: Some("RASA 8".to_owned()),
        instrume: Some("ASI2600MM".to_owned()),
        focal_length_mm: Some(400.0),
        ra_deg: Some(83.633),
        dec_deg: Some(22.0145),
        rotator_angle_deg: Some(1.5),
        ..RawFileMetadata::default()
    };
    backfill_session_geometry(db.pool(), &session_id, &complete).await.unwrap();

    // A second frame in the same session with a blank header.
    let empty = RawFileMetadata::default();
    backfill_session_geometry(db.pool(), &session_id, &empty).await.unwrap();

    let geo = framing_repo::get_session_geometry(db.pool(), &session_id).await.unwrap().unwrap();
    assert_eq!(geo.pointing_ra_deg, Some(83.633), "known RA must not regress to NULL");
    assert_eq!(geo.optic_train_key.as_deref(), Some("rasa 8|asi2600mm|400"));
}

// ── bind_chosen_framing (F-Framing-10) ──────────────────────────────────────

async fn seed_project_row(pool: &SqlitePool, id: &str) {
    repo_projects::insert_project(
        pool,
        &repo_projects::InsertProject {
            id,
            name: id,
            tool: "PixInsight",
            lifecycle: "ready",
            path: &format!("projects/{id}"),
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();
}

async fn seed_framing_row(pool: &SqlitePool, id: &str, project_id: &str) {
    framing_repo::insert_framing(
        pool,
        &framing_repo::InsertFraming {
            id,
            project_id,
            target_id: None,
            optic_train_key: "rasa 8|asi2600mm|400",
            pointing_ra_deg: 83.633,
            pointing_dec_deg: 22.0145,
            rotation_deg: 0.0,
            tolerance_pointing: 0.1,
            tolerance_rotation_deg: 3.0,
            clustering: "suggested",
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn bind_chosen_framing_adds_the_session_when_the_plan_has_a_pick() {
    let db = test_db().await;
    seed_project_row(db.pool(), "proj-bind").await;
    seed_framing_row(db.pool(), "framing-bind", "proj-bind").await;
    plans_repo::insert_plan(
        db.pool(),
        &plans_repo::InsertPlan {
            id: "plan-bind",
            title: "test",
            origin: "inbox",
            origin_path: None,
            plan_type: "split",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();
    plans_repo::set_chosen_framing_id(db.pool(), "plan-bind", "framing-bind").await.unwrap();

    seed_library_root(db.pool(), "root-bind").await;
    let session_id =
        upsert_session(db.pool(), "sk-bind", false, None, "image-1", "root-bind").await.unwrap();

    bind_chosen_framing(db.pool(), "plan-bind", &session_id).await.unwrap();

    assert_eq!(
        framing_repo::get_framing_id_for_session(db.pool(), &session_id).await.unwrap(),
        Some("framing-bind".to_owned())
    );
}

#[tokio::test]
async fn bind_chosen_framing_is_a_noop_when_the_plan_has_no_pick() {
    let db = test_db().await;
    plans_repo::insert_plan(
        db.pool(),
        &plans_repo::InsertPlan {
            id: "plan-nopick",
            title: "test",
            origin: "inbox",
            origin_path: None,
            plan_type: "split",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();
    seed_library_root(db.pool(), "root-nopick").await;
    let session_id = upsert_session(db.pool(), "sk-nopick", false, None, "image-1", "root-nopick")
        .await
        .unwrap();

    bind_chosen_framing(db.pool(), "plan-nopick", &session_id).await.unwrap();

    assert_eq!(
        framing_repo::get_framing_id_for_session(db.pool(), &session_id).await.unwrap(),
        None
    );
}
