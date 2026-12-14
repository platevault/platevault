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

use apply_support::{catalogued, meta, World};
use platevault_core::library::Library;
use platevault_core::{CaptureMetadata, ViewMode};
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

/// An unknown session is a refusal naming it.
#[test]
fn suggesting_for_an_unknown_session_refuses_with_not_found() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    let shell = Shell::new(&world.library);
    let unknown = Uuid::new_v4();
    shell.refuses("suggest_frame_type", &json!({ "sessionId": unknown }), NOT_FOUND, unknown);
}
