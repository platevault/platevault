// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Accepting a frame-type suggestion (spec 053 FR-007, FR-009, FR-010,
//! astro_plan-u7ups.2): `apply_for_session` re-measures the chosen frames of
//! one session and records the accepted type as a catalog correction with
//! source `heuristic_suggestion` and the suggestion's confidence. A recorded
//! type is replaced only by an explicit choice, a type the measurement does
//! not propose is refused, a batch applies whole or not at all, and the user
//! can override an accepted type afterwards. Real files and a real catalog,
//! over the F4 Apply world; the files are never written.
#![cfg(unix)]

#[path = "support/apply.rs"]
mod apply_support;

use std::fs;

use apply_support::{catalogued, meta, World};
use platevault_core::frame_type_suggestion::{
    apply_for_session, suggest_for_session, FrameTypeChoice, RecordedImageType, SuggestedFrameType,
};
use platevault_core::*;
use platevault_pixels::fixtures::{quantize, write_fits, FitsImage};
use platevault_pixels::{SampleFormat, Scaling};
use uuid::Uuid;

const FLAT_LABELED_LIGHT: &str = "2026-11-01/F_001.fits";
const LOW_LABELED_LIGHT: &str = "2026-11-01/F_002.fits";
const UNLABELED_FLAT: &str = "2026-11-02/U_001.fits";
const BATCH_A: &str = "2026-11-05/B_001.fits";
const BATCH_B: &str = "2026-11-05/B_002.fits";
const BATCH_LOW: &str = "2026-11-05/B_003.fits";

/// A 400 x 300 16-bit FITS frame whose every pixel reads `level`.
fn frame_at(level: f64) -> Vec<u8> {
    let scaling = Scaling { zero: 32768.0, scale: 1.0 };
    let samples = quantize(&vec![level; 400 * 300], SampleFormat::I16, scaling);
    write_fits(&FitsImage {
        width: 400,
        height: 300,
        channels: 1,
        samples: &samples,
        scaling,
        blank: None,
        cards: &[],
    })
    .expect("a FITS frame")
}

fn unlabeled(exposure: f64, night: &str) -> CaptureMetadata {
    let mut metadata = meta("LIGHT", Some("L"), exposure, 100.0, night);
    metadata.image_type = None;
    metadata
}

/// Session 1: a flat measured on a frame labeled LIGHT, and a low frame
/// labeled LIGHT. Session 2: a flat with no IMAGETYP. Session 5: two flats
/// and a low frame, none labeled.
async fn world_with_frames() -> World {
    let world = catalogued(ViewMode::Symlinks).await;
    let labeled = meta("LIGHT", Some("L"), 300.0, 100.0, "2026-11-01");
    world
        .add_lights(&[
            (FLAT_LABELED_LIGHT.into(), labeled.clone(), frame_at(33_000.0)),
            (LOW_LABELED_LIGHT.into(), labeled, frame_at(400.0)),
            (UNLABELED_FLAT.into(), unlabeled(2.0, "2026-11-02"), frame_at(33_000.0)),
            (BATCH_A.into(), unlabeled(300.0, "2026-11-05"), frame_at(33_000.0)),
            (BATCH_B.into(), unlabeled(300.0, "2026-11-05"), frame_at(34_000.0)),
            (BATCH_LOW.into(), unlabeled(300.0, "2026-11-05"), frame_at(400.0)),
        ])
        .await;
    world
}

async fn asset_id(world: &World, path: &str) -> Uuid {
    world.asset_at(&world.captures, path).await.id
}

async fn session_id(world: &World, path: &str) -> Uuid {
    world.session_of(&world.captures, path).await.id
}

/// The frames at `paths` as a request names them: revision and fingerprint as read now.
async fn expected_of(world: &World, paths: &[&str]) -> Vec<ExpectedAsset> {
    let mut expected = Vec::new();
    for path in paths {
        let asset = world.asset_at(&world.captures, path).await;
        expected.push(ExpectedAsset {
            asset_id: asset.id,
            decision_revision: asset.decision_revision,
            fingerprint: asset.fingerprint,
        });
    }
    expected
}

fn choice(
    asset_id: Uuid,
    frame_type: SuggestedFrameType,
    replace_recorded: bool,
) -> FrameTypeChoice {
    FrameTypeChoice { asset_id, frame_type, replace_recorded }
}

/// A correction row: field, value, source, confidence.
type CorrectionRow = (String, String, String, Option<f64>);

fn none() -> Vec<CorrectionRow> {
    Vec::new()
}

/// Every correction row of the frame at `path`, oldest first:
/// field, value, source, confidence.
async fn corrections_of(world: &World, path: &str) -> Vec<CorrectionRow> {
    let asset = asset_id(world, path).await;
    let mut conn = world.conn().await;
    sqlx::query_as(
        "SELECT field, value, source, confidence FROM corrections WHERE asset_id = ?1 ORDER BY id",
    )
    .bind(asset.to_string())
    .fetch_all(&mut conn)
    .await
    .expect("the corrections")
}

async fn effective_type(world: &World, path: &str) -> Option<String> {
    world.asset_at(&world.captures, path).await.effective.image_type
}

fn is_refusal(error: &LibraryError) -> bool {
    matches!(error, LibraryError::InvalidInput(_) | LibraryError::InvalidField { .. })
}

/// FR-007, FR-010: an explicit accept writes the chosen type, recorded as a
/// `heuristic_suggestion` with the suggestion's persisted confidence; the
/// file is untouched, and a frame that was only inspected has no correction.
#[tokio::test]
async fn accepting_a_suggestion_records_heuristic_provenance_and_confidence() {
    let world = world_with_frames().await;
    assert_eq!(corrections_of(&world, UNLABELED_FLAT).await, none());
    let session = session_id(&world, UNLABELED_FLAT).await;
    let asset = asset_id(&world, UNLABELED_FLAT).await;
    let bytes = fs::read(world.light(UNLABELED_FLAT)).expect("the frame");

    let reply = apply_for_session(
        &world.library,
        session,
        &expected_of(&world, &[UNLABELED_FLAT]).await,
        &[choice(asset, SuggestedFrameType::Flat, false)],
    )
    .await
    .expect("accepted");
    assert_eq!(reply.outcome.assets[0].id, asset);

    assert_eq!(
        corrections_of(&world, UNLABELED_FLAT).await,
        [(
            "imageType".to_owned(),
            "\"Flat\"".to_owned(),
            "heuristic_suggestion".to_owned(),
            Some(0.9)
        )]
    );
    assert_eq!(effective_type(&world, UNLABELED_FLAT).await.as_deref(), Some("Flat"));
    assert_eq!(fs::read(world.light(UNLABELED_FLAT)).expect("the frame"), bytes, "the file");
}

/// FR-007: a frame that records a type is never replaced without the
/// explicit `replace_recorded`; a refusal changes nothing.
#[tokio::test]
async fn a_recorded_type_is_replaced_only_by_an_explicit_choice() {
    let world = world_with_frames().await;
    let session = session_id(&world, FLAT_LABELED_LIGHT).await;
    let asset = asset_id(&world, FLAT_LABELED_LIGHT).await;
    let expected = expected_of(&world, &[FLAT_LABELED_LIGHT, LOW_LABELED_LIGHT]).await;

    let refused = apply_for_session(
        &world.library,
        session,
        &expected,
        &[choice(asset, SuggestedFrameType::Flat, false)],
    )
    .await
    .err()
    .expect("refused");
    assert!(is_refusal(&refused), "{refused:?}");
    assert_eq!(corrections_of(&world, FLAT_LABELED_LIGHT).await, none());
    assert_eq!(effective_type(&world, FLAT_LABELED_LIGHT).await.as_deref(), Some("LIGHT"));

    apply_for_session(
        &world.library,
        session,
        &expected,
        &[choice(asset, SuggestedFrameType::Flat, true)],
    )
    .await
    .expect("replaced on purpose");
    let rows = corrections_of(&world, FLAT_LABELED_LIGHT).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].2.as_str(), rows[0].3), ("heuristic_suggestion", Some(0.9)));
    assert_eq!(effective_type(&world, FLAT_LABELED_LIGHT).await.as_deref(), Some("Flat"));
}

/// FR-004, FR-009: a batch of high-confidence flats and an explicit choice
/// among a low-confidence light-or-dark apply together, each with its own
/// confidence; a type the measurement does not propose refuses the whole
/// batch and writes nothing.
#[tokio::test]
async fn a_batch_records_each_confidence_and_a_bad_choice_writes_nothing() {
    let world = world_with_frames().await;
    let session = session_id(&world, BATCH_A).await;
    let (a, b, low) = (
        asset_id(&world, BATCH_A).await,
        asset_id(&world, BATCH_B).await,
        asset_id(&world, BATCH_LOW).await,
    );
    let expected = expected_of(&world, &[BATCH_A, BATCH_B, BATCH_LOW]).await;

    // The low frame is light or dark: a bias is not proposed.
    let refused = apply_for_session(
        &world.library,
        session,
        &expected,
        &[choice(a, SuggestedFrameType::Flat, false), choice(low, SuggestedFrameType::Bias, false)],
    )
    .await
    .err()
    .expect("refused");
    assert!(is_refusal(&refused), "{refused:?}");
    for path in [BATCH_A, BATCH_B, BATCH_LOW] {
        assert_eq!(corrections_of(&world, path).await, none(), "{path}");
    }

    apply_for_session(
        &world.library,
        session,
        &expected,
        &[
            choice(a, SuggestedFrameType::Flat, false),
            choice(b, SuggestedFrameType::Flat, false),
            choice(low, SuggestedFrameType::Dark, false),
        ],
    )
    .await
    .expect("applied");
    let heuristic = "heuristic_suggestion".to_owned();
    for (path, value, confidence) in
        [(BATCH_A, "\"Flat\"", 0.9), (BATCH_B, "\"Flat\"", 0.9), (BATCH_LOW, "\"Dark\"", 0.3)]
    {
        let rows = corrections_of(&world, path).await;
        let rows: Vec<_> = rows.into_iter().map(|row| (row.1, row.2, row.3)).collect();
        assert_eq!(rows, [(value.to_owned(), heuristic.clone(), Some(confidence))], "{path}");
    }
}

/// The user can override an accepted suggestion: a later manual correction
/// wins, is recorded as `manual_override`, and the accepted one stays in the
/// history.
#[tokio::test]
async fn a_manual_correction_overrides_an_accepted_suggestion() {
    let world = world_with_frames().await;
    let session = session_id(&world, UNLABELED_FLAT).await;
    let asset = asset_id(&world, UNLABELED_FLAT).await;
    apply_for_session(
        &world.library,
        session,
        &expected_of(&world, &[UNLABELED_FLAT]).await,
        &[choice(asset, SuggestedFrameType::Flat, false)],
    )
    .await
    .expect("accepted");

    world.correct(UNLABELED_FLAT, &[("imageType", serde_json::json!("LIGHT"))]).await;
    let rows = corrections_of(&world, UNLABELED_FLAT).await;
    let provenance: Vec<(&str, Option<f64>)> =
        rows.iter().map(|row| (row.2.as_str(), row.3)).collect();
    assert_eq!(provenance, [("heuristic_suggestion", Some(0.9)), ("manual_override", None)]);
    assert_eq!(effective_type(&world, UNLABELED_FLAT).await.as_deref(), Some("LIGHT"));
}

/// An empty choice, a frame outside the session, a frame chosen twice and an
/// unknown session are each refused, and nothing is written.
#[tokio::test]
async fn an_empty_stray_or_repeated_choice_is_refused() {
    let world = world_with_frames().await;
    let session = session_id(&world, BATCH_A).await;
    let (a, stray) = (asset_id(&world, BATCH_A).await, asset_id(&world, UNLABELED_FLAT).await);
    let expected = expected_of(&world, &[BATCH_A]).await;
    let flat = |asset| choice(asset, SuggestedFrameType::Flat, false);
    for choices in [vec![], vec![flat(stray)], vec![flat(a), flat(a)]] {
        let refused = apply_for_session(&world.library, session, &expected, &choices)
            .await
            .err()
            .expect("refused");
        assert!(is_refusal(&refused), "{choices:?}: {refused:?}");
    }
    for path in [BATCH_A, UNLABELED_FLAT] {
        assert_eq!(corrections_of(&world, path).await, none(), "{path}");
    }
    let unknown = apply_for_session(&world.library, Uuid::new_v4(), &[], &[flat(a)])
        .await
        .err()
        .expect("refused");
    assert!(matches!(unknown, LibraryError::NotFound(_)), "{unknown:?}");
}

/// An accept through a session a regroup replaced is a conflict naming its
/// successors, even when the chosen frames now sit in different ones; nothing
/// is written.
#[tokio::test]
async fn an_accept_through_a_superseded_session_is_a_conflict() {
    let world = world_with_frames().await;
    let predecessor = session_id(&world, BATCH_A).await;
    world.correct(BATCH_B, &[("filter", serde_json::json!("OIII"))]).await;
    assert_ne!(session_id(&world, BATCH_A).await, predecessor, "the session was replaced");
    assert_ne!(session_id(&world, BATCH_B).await, session_id(&world, BATCH_A).await);
    let (a, b) = (asset_id(&world, BATCH_A).await, asset_id(&world, BATCH_B).await);

    let refused = apply_for_session(
        &world.library,
        predecessor,
        &expected_of(&world, &[BATCH_A, BATCH_B]).await,
        &[choice(a, SuggestedFrameType::Flat, false), choice(b, SuggestedFrameType::Flat, false)],
    )
    .await
    .err()
    .expect("refused");
    assert!(
        matches!(refused, LibraryError::Conflict { ref successors, .. } if successors.len() == 2),
        "{refused:?}"
    );
    for path in [BATCH_A, BATCH_B] {
        assert_eq!(
            corrections_of(&world, path).await.len(),
            usize::from(path == BATCH_B),
            "{path}"
        );
    }
}

/// The row names the type the catalog records now, normalised as the write
/// path reads it, apart from the header's own `IMAGETYP`.
#[tokio::test]
async fn a_row_reports_the_normalised_effective_type_apart_from_the_header() {
    let world = world_with_frames().await;
    world.correct(UNLABELED_FLAT, &[("imageType", serde_json::json!("Flat Frame"))]).await;
    let session = session_id(&world, UNLABELED_FLAT).await;
    let asset = asset_id(&world, UNLABELED_FLAT).await;

    let report = suggest_for_session(&world.library, session).await.expect("suggested");
    let row = report.frames.iter().find(|row| row.asset_id == asset).expect("the frame");
    assert_eq!(row.imagetyp, RecordedImageType::Absent);
    assert_eq!(row.recorded, RecordedImageType::Known { frame_type: "flat".to_owned() });
}
