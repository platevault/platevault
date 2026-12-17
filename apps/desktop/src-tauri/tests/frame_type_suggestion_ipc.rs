// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! IPC test for the frame-type suggestion of a session (spec 053 FR-001,
//! FR-006 to FR-008, FR-011, FR-012, astro_plan-u7ups): `suggest_frame_type`
//! measures each frame's sampled level, pairs the suggestion with the
//! recorded `IMAGETYP`, flags a strong contradiction, reports a frame it
//! cannot measure, and writes nothing.
//!
//! The handler runs through Tauri's mock runtime with JSON arguments, as the
//! webview sends them, over the F4 Apply world of `platevault_core`'s own
//! tests (its `tests/support`, included here, Unix-only like the core targets
//! that use it): real files and a real catalog.
#![cfg(unix)]

#[path = "../../../../crates/platevault-core/tests/support/apply.rs"]
mod apply_support;
mod support;

use std::fs;
use std::sync::Arc;

use apply_support::{catalogued, meta, scan_files, World};
use platevault_core::library::Library;
use platevault_core::{CaptureMetadata, LibraryErrorCode, LocationRole, NativePath, ViewMode};
use platevault_pixels::fixtures::{quantize, write_fits, FitsImage};
use platevault_pixels::{SampleFormat, Scaling};
use serde_json::{json, Value};
use support::{Ipc, NOT_FOUND};
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use uuid::Uuid;

const FLAT_LEVEL: &str = "2026-11-01/F_001.fits";
const LOW_LEVEL: &str = "2026-11-01/F_002.fits";
const NORMALIZED: &str = "2026-11-01/F_003.fits";
const BROKEN: &str = "2026-11-01/F_004.fits";
/// The only frame of the second session: no `IMAGETYP` at all.
const UNLABELED: &str = "2026-11-02/U_001.fits";
/// One session after the corrections below: three frames whose headers say
/// LIGHT, FLAT and nothing, all corrected to FLAT in the catalog.
const CORRECTED: &str = "2026-11-03/G_001.fits";
const KEPT: &str = "2026-11-03/G_002.fits";
const HEADERLESS: &str = "2026-11-03/G_003.fits";
/// A session whose frames sit in two locations.
const NATIVE: &str = "2026-11-04/H_001.fits";
const FOREIGN: &str = "2026-11-04/H_002.fits";

/// The mock shell over a world's library, with the suggestion command.
struct Shell {
    webview: WebviewWindow<MockRuntime>,
    _app: tauri::App<MockRuntime>,
}

impl Shell {
    fn new(library: &Arc<Library>) -> Self {
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![
                desktop_shell::commands::frame_type_suggestion::suggest_frame_type,
                desktop_shell::commands::frame_type_suggestion::apply_frame_type_suggestion,
            ])
            .build(mock_context(noop_assets()))
            .expect("build mock app");
        app.manage(Arc::clone(library));
        let webview = WebviewWindowBuilder::new(&app, "library", WebviewUrl::default())
            .build()
            .expect("library window");
        Self { webview, _app: app }
    }
}

impl Ipc for Shell {
    fn webview(&self) -> &WebviewWindow<MockRuntime> {
        &self.webview
    }
}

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

/// A float frame holding the normalized level `level`: a master or processed
/// frame, not a raw sub.
fn normalized_frame(level: f64) -> Vec<u8> {
    let samples = quantize(&vec![level; 400 * 300], SampleFormat::F32, Scaling::IDENTITY);
    write_fits(&FitsImage {
        width: 400,
        height: 300,
        channels: 1,
        samples: &samples,
        scaling: Scaling::IDENTITY,
        blank: None,
        cards: &[],
    })
    .expect("a FITS frame")
}

/// Session A: four lights labeled `LIGHT`, 300 s. Session B: one frame with
/// no `IMAGETYP`, 2 s.
fn extra_frames() -> Vec<(String, CaptureMetadata, Vec<u8>)> {
    let labeled = meta("LIGHT", Some("L"), 300.0, 100.0, "2026-11-01");
    let mut unlabeled = meta("LIGHT", Some("L"), 2.0, 100.0, "2026-11-02");
    unlabeled.image_type = None;
    vec![
        (FLAT_LEVEL.into(), labeled.clone(), frame_at(33_000.0)),
        (LOW_LEVEL.into(), labeled.clone(), frame_at(400.0)),
        (NORMALIZED.into(), labeled.clone(), normalized_frame(0.03)),
        (BROKEN.into(), labeled, b"not a fits file".to_vec()),
        (UNLABELED.into(), unlabeled, frame_at(33_000.0)),
    ]
}

/// The session's reply row for the frame at `path`.
async fn row_of(world: &World, reply: &Value, path: &str) -> Value {
    let asset = world.asset_at(&world.captures, path).await.id;
    reply["frames"]
        .as_array()
        .expect("frames")
        .iter()
        .find(|row| row["assetId"] == json!(asset))
        .unwrap_or_else(|| panic!("a row for {path}: {reply}"))
        .clone()
}

/// FR-001, FR-006 to FR-008, FR-011, FR-012: one call per session returns
/// each frame's measured suggestion beside its recorded `IMAGETYP`.
#[test]
fn suggesting_a_sessions_frame_types_flags_a_mislabelled_flat_and_writes_nothing() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    tauri::async_runtime::block_on(world.add_lights(&extra_frames()));
    let shell = Shell::new(&world.library);
    let (labeled, unlabeled) = tauri::async_runtime::block_on(async {
        (
            world.session_of(&world.captures, FLAT_LEVEL).await.id,
            world.session_of(&world.captures, UNLABELED).await.id,
        )
    });
    let before = tauri::async_runtime::block_on(async {
        let detail = world.catalog().session(labeled).await.expect("the session");
        let files: Vec<Vec<u8>> = [FLAT_LEVEL, LOW_LEVEL, NORMALIZED, BROKEN]
            .iter()
            .map(|path| fs::read(world.light(path)).expect("the frame"))
            .collect();
        (serde_json::to_value(&detail).expect("the session as JSON"), files)
    });

    let reply = shell.call("suggest_frame_type", &json!({ "sessionId": labeled }));
    assert_eq!(reply["sessionId"], json!(labeled));
    assert_eq!(reply["frames"].as_array().expect("frames").len(), 4, "{reply}");

    tauri::async_runtime::block_on(async {
        // A flat measured on a frame labeled LIGHT: flagged, never re-typed.
        let flat = row_of(&world, &reply, FLAT_LEVEL).await;
        assert_eq!(flat["imagetyp"], json!({ "kind": "known", "frameType": "light" }));
        let suggestion = &flat["suggestion"];
        assert_eq!(suggestion["kind"], "suggested", "{flat}");
        assert_eq!(suggestion["candidates"], json!(["flat"]));
        assert_eq!(suggestion["confidence"], "high");
        assert_eq!(suggestion["disagreesWithImagetyp"], true, "{flat}");
        assert_eq!(suggestion["preselect"], true);
        assert!(
            suggestion["reason"].as_str().is_some_and(|reason| reason.contains("flat")),
            "the reason names the measurement: {flat}"
        );

        // A dark low level at 300 s: light or dark, low confidence, no flag.
        let low = row_of(&world, &reply, LOW_LEVEL).await;
        assert_eq!(low["suggestion"]["candidates"], json!(["light", "dark"]), "{low}");
        assert_eq!(low["suggestion"]["confidence"], "low");
        assert_eq!(low["suggestion"]["preselect"], false);
        assert_eq!(low["suggestion"]["disagreesWithImagetyp"], false);

        // Normalized data is a master: no raw type, and no flag against LIGHT.
        let master = row_of(&world, &reply, NORMALIZED).await;
        assert_eq!(master["suggestion"]["masterOrProcessed"], true, "{master}");
        assert_eq!(master["suggestion"]["candidates"], json!([]));
        assert_eq!(master["suggestion"]["disagreesWithImagetyp"], false);

        // An unreadable frame is reported, not typed.
        let broken = row_of(&world, &reply, BROKEN).await;
        assert_eq!(broken["suggestion"]["kind"], "could_not_measure", "{broken}");
        assert!(
            broken["suggestion"]["reason"].as_str().is_some_and(|reason| !reason.is_empty()),
            "{broken}"
        );
    });

    // A frame with no IMAGETYP has nothing to contradict.
    let reply = shell.call("suggest_frame_type", &json!({ "sessionId": unlabeled }));
    tauri::async_runtime::block_on(async {
        let flat = row_of(&world, &reply, UNLABELED).await;
        assert_eq!(flat["imagetyp"], json!({ "kind": "absent" }));
        assert_eq!(flat["suggestion"]["candidates"], json!(["flat"]), "{flat}");
        assert_eq!(flat["suggestion"]["disagreesWithImagetyp"], false);
        assert_eq!(flat["suggestion"]["preselect"], true);
    });

    // Inspection writes nothing: the catalog record and the files are as they were.
    tauri::async_runtime::block_on(async {
        let detail = world.catalog().session(labeled).await.expect("the session");
        assert_eq!(serde_json::to_value(&detail).expect("JSON"), before.0, "the catalog");
        for (path, bytes) in [FLAT_LEVEL, LOW_LEVEL, NORMALIZED, BROKEN].iter().zip(&before.1) {
            assert_eq!(&fs::read(world.light(path)).expect("the frame"), bytes, "{path}");
        }
    });
}

/// The row of the reply for the asset `id`.
fn row_for(reply: &Value, id: Uuid) -> Value {
    reply["frames"]
        .as_array()
        .expect("frames")
        .iter()
        .find(|row| row["assetId"] == json!(id))
        .unwrap_or_else(|| panic!("a row for {id}: {reply}"))
        .clone()
}

/// FR-008: the recorded `IMAGETYP` is the header's, never a catalog
/// correction. Three frames corrected to FLAT share one session; each row
/// still reports what its header says, and the flag compares that.
#[test]
fn the_recorded_imagetyp_is_the_header_and_not_a_catalog_correction() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    let mut headerless = meta("LIGHT", Some("L"), 5.0, 100.0, "2026-11-03");
    headerless.image_type = None;
    let frames = vec![
        (
            CORRECTED.to_owned(),
            meta("LIGHT", Some("L"), 5.0, 100.0, "2026-11-03"),
            frame_at(33_000.0),
        ),
        (KEPT.to_owned(), meta("FLAT", Some("L"), 5.0, 100.0, "2026-11-03"), frame_at(33_000.0)),
        (HEADERLESS.to_owned(), headerless, frame_at(33_000.0)),
    ];
    let shell = Shell::new(&world.library);
    let (session, assets) = tauri::async_runtime::block_on(async {
        world.add_lights(&frames).await;
        world.correct(CORRECTED, &[("imageType", json!("FLAT"))]).await;
        world.correct(HEADERLESS, &[("imageType", json!("FLAT"))]).await;
        let mut assets = Vec::new();
        for path in [CORRECTED, KEPT, HEADERLESS] {
            assets.push(world.asset_at(&world.captures, path).await);
        }
        (world.session_of(&world.captures, KEPT).await.id, assets)
    });
    assert_eq!(
        assets.iter().map(|asset| asset.effective.image_type.clone()).collect::<Vec<_>>(),
        [Some("FLAT".into()), Some("FLAT".into()), Some("FLAT".into())],
        "the corrections reached the effective metadata"
    );

    let reply = shell.call("suggest_frame_type", &json!({ "sessionId": session }));
    assert_eq!(reply["frames"].as_array().expect("frames").len(), 3, "one session: {reply}");

    // Header LIGHT, corrected to FLAT, measured flat: still flagged.
    let corrected = row_for(&reply, assets[0].id);
    assert_eq!(corrected["imagetyp"], json!({ "kind": "known", "frameType": "light" }));
    assert_eq!(corrected["suggestion"]["candidates"], json!(["flat"]), "{corrected}");
    assert_eq!(corrected["suggestion"]["disagreesWithImagetyp"], true, "{corrected}");

    // Header FLAT, measured flat: recorded flat, no flag.
    let kept = row_for(&reply, assets[1].id);
    assert_eq!(kept["imagetyp"], json!({ "kind": "known", "frameType": "flat" }));
    assert_eq!(kept["suggestion"]["disagreesWithImagetyp"], false, "{kept}");

    // No header, corrected to FLAT: still absent, nothing to contradict.
    let headerless = row_for(&reply, assets[2].id);
    assert_eq!(headerless["imagetyp"], json!({ "kind": "absent" }), "{headerless}");
    assert_eq!(headerless["suggestion"]["disagreesWithImagetyp"], false, "{headerless}");
}

/// A location whose root this host cannot decode degrades its own frames to
/// could-not-measure and leaves the session's other frames measured.
#[test]
fn a_root_with_a_foreign_path_encoding_degrades_only_its_frames() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    let labeled = || meta("LIGHT", Some("L"), 300.0, 100.0, "2026-11-04");
    let shell = Shell::new(&world.library);
    let (session, native, foreign) = tauri::async_runtime::block_on(async {
        world.add_lights(&[(NATIVE.to_owned(), labeled(), frame_at(33_000.0))]).await;
        let root = world.temp.path().join("Foreign");
        fs::create_dir_all(&root).expect("the second root");
        let root = fs::canonicalize(root).expect("canonical");
        let location = world
            .library
            .register_location(
                NativePath::from_path(&root),
                "Foreign".into(),
                LocationRole::Captures,
            )
            .await
            .expect("register");
        scan_files(
            &world.library,
            &location,
            &root,
            &[(FOREIGN.to_owned(), labeled(), frame_at(33_000.0))],
        )
        .await;
        // The catalog keeps the other OS's UTF-16 encoding of the root.
        let mut key = vec![1_u8];
        for unit in "C:\\Foreign".encode_utf16() {
            key.extend_from_slice(&unit.to_le_bytes());
        }
        let mut conn = world.conn().await;
        sqlx::query("UPDATE locations SET path_key = ?1 WHERE id = ?2")
            .bind(key)
            .bind(location.id.to_string())
            .execute(&mut conn)
            .await
            .expect("re-encode the root");
        (
            world.session_of(&world.captures, NATIVE).await.id,
            world.asset_at(&world.captures, NATIVE).await.id,
            world.asset_at(&location, FOREIGN).await.id,
        )
    });

    let reply = shell.call("suggest_frame_type", &json!({ "sessionId": session }));
    assert_eq!(reply["frames"].as_array().expect("frames").len(), 2, "{reply}");
    let good = row_for(&reply, native);
    assert_eq!(good["suggestion"]["kind"], "suggested", "{good}");
    assert_eq!(good["suggestion"]["candidates"], json!(["flat"]));
    let bad = row_for(&reply, foreign);
    assert_eq!(bad["suggestion"]["kind"], "could_not_measure", "{bad}");
    assert!(bad["suggestion"]["reason"].as_str().is_some_and(|reason| !reason.is_empty()), "{bad}");
}

/// An unknown session is a refusal naming it.
#[test]
fn suggesting_for_an_unknown_session_refuses_with_not_found() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    let shell = Shell::new(&world.library);
    let unknown = Uuid::new_v4();
    shell.refuses("suggest_frame_type", &json!({ "sessionId": unknown }), NOT_FOUND, unknown);
}

// ---- apply_frame_type_suggestion (spec 053 FR-007, FR-009, FR-010) ----

const BATCH_A: &str = "2026-11-05/B_001.fits";
const BATCH_B: &str = "2026-11-05/B_002.fits";
const BATCH_LOW: &str = "2026-11-05/B_003.fits";

/// The frames at `paths` as a request names them: their revision and fingerprint as read now.
async fn expected_of(world: &World, paths: &[&str]) -> Value {
    let mut expected = Vec::new();
    for path in paths {
        let asset = world.asset_at(&world.captures, path).await;
        expected.push(json!({
            "assetId": asset.id,
            "decisionRevision": asset.decision_revision,
            "fingerprint": asset.fingerprint,
        }));
    }
    Value::Array(expected)
}

/// Every correction row of the frame at `path`, oldest first: field, value, source, confidence.
async fn corrections_of(world: &World, path: &str) -> Vec<(String, String, String, Option<f64>)> {
    let asset = world.asset_at(&world.captures, path).await.id;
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

/// FR-007, FR-010: an explicit accept writes the chosen type, recorded as a
/// `heuristic_suggestion` with the suggestion's persisted confidence; the file
/// is untouched, and a frame that was only inspected has no correction.
#[test]
fn accepting_a_suggestion_records_heuristic_provenance_and_confidence() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    tauri::async_runtime::block_on(world.add_lights(&extra_frames()));
    let shell = Shell::new(&world.library);
    let (session, expected, bytes) = tauri::async_runtime::block_on(async {
        assert!(corrections_of(&world, UNLABELED).await.is_empty(), "inspection wrote nothing");
        (
            world.session_of(&world.captures, UNLABELED).await.id,
            expected_of(&world, &[UNLABELED]).await,
            fs::read(world.light(UNLABELED)).expect("the frame"),
        )
    });
    let asset = tauri::async_runtime::block_on(world.asset_at(&world.captures, UNLABELED)).id;

    let reply = shell.call(
        "apply_frame_type_suggestion",
        &json!({
            "sessionId": session,
            "expected": expected,
            "choices": [{ "assetId": asset, "frameType": "flat" }],
        }),
    );
    assert_eq!(reply["assets"][0]["id"], json!(asset), "{reply}");

    tauri::async_runtime::block_on(async {
        assert_eq!(
            corrections_of(&world, UNLABELED).await,
            [(
                "imageType".to_owned(),
                "\"Flat\"".to_owned(),
                "heuristic_suggestion".to_owned(),
                Some(0.9)
            )]
        );
        assert_eq!(effective_type(&world, UNLABELED).await.as_deref(), Some("Flat"));
        assert_eq!(fs::read(world.light(UNLABELED)).expect("the frame"), bytes, "the file");
    });
}

/// FR-007: a frame that records a type is never replaced without the
/// explicit `replaceRecorded`; a refusal changes nothing.
#[test]
fn a_recorded_type_is_replaced_only_by_an_explicit_choice() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    tauri::async_runtime::block_on(world.add_lights(&extra_frames()));
    let shell = Shell::new(&world.library);
    let (session, asset) = tauri::async_runtime::block_on(async {
        (
            world.session_of(&world.captures, FLAT_LEVEL).await.id,
            world.asset_at(&world.captures, FLAT_LEVEL).await.id,
        )
    });
    let request = |replace: bool| {
        let expected =
            tauri::async_runtime::block_on(expected_of(&world, &[FLAT_LEVEL, LOW_LEVEL]));
        json!({
            "sessionId": session,
            "expected": expected,
            "choices": [{ "assetId": asset, "frameType": "flat", "replaceRecorded": replace }],
        })
    };

    let refusal =
        shell.invoke("apply_frame_type_suggestion", &request(false)).expect_err("refused");
    assert_eq!(refusal["code"], json!(LibraryErrorCode::InvalidInput), "{refusal}");
    tauri::async_runtime::block_on(async {
        assert!(corrections_of(&world, FLAT_LEVEL).await.is_empty());
        assert_eq!(effective_type(&world, FLAT_LEVEL).await.as_deref(), Some("LIGHT"));
    });

    shell.call("apply_frame_type_suggestion", &request(true));
    tauri::async_runtime::block_on(async {
        let rows = corrections_of(&world, FLAT_LEVEL).await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!((rows[0].2.as_str(), rows[0].3), ("heuristic_suggestion", Some(0.9)));
        assert_eq!(effective_type(&world, FLAT_LEVEL).await.as_deref(), Some("Flat"));
    });
}

/// FR-004, FR-009: a batch of high-confidence flats and an explicit choice
/// among a low-confidence light-or-dark apply together, each with its own
/// confidence; a choice the measurement does not propose refuses the whole
/// batch and writes nothing.
#[test]
fn a_batch_records_each_confidence_and_a_bad_choice_writes_nothing() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    let mut unlabeled = meta("LIGHT", Some("L"), 300.0, 100.0, "2026-11-05");
    unlabeled.image_type = None;
    tauri::async_runtime::block_on(world.add_lights(&[
        (BATCH_A.to_owned(), unlabeled.clone(), frame_at(33_000.0)),
        (BATCH_B.to_owned(), unlabeled.clone(), frame_at(34_000.0)),
        (BATCH_LOW.to_owned(), unlabeled, frame_at(400.0)),
    ]));
    let shell = Shell::new(&world.library);
    let (session, a, b, low) = tauri::async_runtime::block_on(async {
        (
            world.session_of(&world.captures, BATCH_A).await.id,
            world.asset_at(&world.captures, BATCH_A).await.id,
            world.asset_at(&world.captures, BATCH_B).await.id,
            world.asset_at(&world.captures, BATCH_LOW).await.id,
        )
    });
    let expected =
        tauri::async_runtime::block_on(expected_of(&world, &[BATCH_A, BATCH_B, BATCH_LOW]));

    // The low frame is light or dark: a bias is not proposed.
    let refusal = shell
        .invoke(
            "apply_frame_type_suggestion",
            &json!({
                "sessionId": session,
                "expected": expected,
                "choices": [
                    { "assetId": a, "frameType": "flat" },
                    { "assetId": low, "frameType": "bias" },
                ],
            }),
        )
        .expect_err("refused");
    assert_eq!(refusal["code"], json!(LibraryErrorCode::InvalidInput), "{refusal}");
    tauri::async_runtime::block_on(async {
        for path in [BATCH_A, BATCH_B, BATCH_LOW] {
            assert!(corrections_of(&world, path).await.is_empty(), "{path}");
        }
    });

    shell.call(
        "apply_frame_type_suggestion",
        &json!({
            "sessionId": session,
            "expected": expected,
            "choices": [
                { "assetId": a, "frameType": "flat" },
                { "assetId": b, "frameType": "flat" },
                { "assetId": low, "frameType": "dark" },
            ],
        }),
    );
    tauri::async_runtime::block_on(async {
        let source = |rows: Vec<(String, String, String, Option<f64>)>| {
            rows.into_iter().map(|row| (row.1, row.2, row.3)).collect::<Vec<_>>()
        };
        let heuristic = "heuristic_suggestion".to_owned();
        assert_eq!(
            source(corrections_of(&world, BATCH_A).await),
            [("\"Flat\"".to_owned(), heuristic.clone(), Some(0.9))]
        );
        assert_eq!(
            source(corrections_of(&world, BATCH_B).await),
            [("\"Flat\"".to_owned(), heuristic.clone(), Some(0.9))]
        );
        assert_eq!(
            source(corrections_of(&world, BATCH_LOW).await),
            [("\"Dark\"".to_owned(), heuristic, Some(0.3))]
        );
    });
}

/// The user can override an accepted suggestion: a later manual correction
/// wins, is recorded as `manual_override`, and the accepted one stays in the
/// history.
#[test]
fn a_manual_correction_overrides_an_accepted_suggestion() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    tauri::async_runtime::block_on(world.add_lights(&extra_frames()));
    let shell = Shell::new(&world.library);
    let (session, asset, expected) = tauri::async_runtime::block_on(async {
        (
            world.session_of(&world.captures, UNLABELED).await.id,
            world.asset_at(&world.captures, UNLABELED).await.id,
            expected_of(&world, &[UNLABELED]).await,
        )
    });
    shell.call(
        "apply_frame_type_suggestion",
        &json!({
            "sessionId": session,
            "expected": expected,
            "choices": [{ "assetId": asset, "frameType": "flat" }],
        }),
    );

    tauri::async_runtime::block_on(async {
        world.correct(UNLABELED, &[("imageType", json!("LIGHT"))]).await;
        let rows = corrections_of(&world, UNLABELED).await;
        let provenance: Vec<(&str, Option<f64>)> =
            rows.iter().map(|row| (row.2.as_str(), row.3)).collect();
        assert_eq!(provenance, [("heuristic_suggestion", Some(0.9)), ("manual_override", None)]);
        assert_eq!(effective_type(&world, UNLABELED).await.as_deref(), Some("LIGHT"));
    });
}

/// A frame that already records the suggested type, a frame outside the
/// session and an empty choice are each refused.
#[test]
fn an_empty_stray_or_redundant_choice_is_refused() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    tauri::async_runtime::block_on(world.add_lights(&extra_frames()));
    let shell = Shell::new(&world.library);
    let (session, other, expected) = tauri::async_runtime::block_on(async {
        (
            world.session_of(&world.captures, FLAT_LEVEL).await.id,
            world.asset_at(&world.captures, UNLABELED).await.id,
            expected_of(&world, &[FLAT_LEVEL]).await,
        )
    });
    let asset = tauri::async_runtime::block_on(world.asset_at(&world.captures, FLAT_LEVEL)).id;
    for choices in [
        json!([]),
        json!([{ "assetId": other, "frameType": "flat" }]),
        json!([{ "assetId": asset, "frameType": "flat" }, { "assetId": asset, "frameType": "flat", "replaceRecorded": true }]),
    ] {
        let refusal = shell
            .invoke(
                "apply_frame_type_suggestion",
                &json!({ "sessionId": session, "expected": expected, "choices": choices }),
            )
            .expect_err("refused");
        assert_eq!(refusal["code"], json!(LibraryErrorCode::InvalidInput), "{choices}: {refusal}");
    }
    tauri::async_runtime::block_on(async {
        assert!(corrections_of(&world, FLAT_LEVEL).await.is_empty());
        assert!(corrections_of(&world, UNLABELED).await.is_empty());
    });
    let unknown = Uuid::new_v4();
    shell.refuses(
        "apply_frame_type_suggestion",
        &json!({ "sessionId": unknown, "expected": [], "choices": [{ "assetId": asset, "frameType": "flat" }] }),
        NOT_FOUND,
        unknown,
    );
}
