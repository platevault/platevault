// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! IPC test for Restore of a hidden adopted master (spec 068 CAL-FR-16/19/25,
//! 1dhpb): `calibration_restore_master` matches the sessions that wait at
//! once, and leaves every pin as it was; the session already pinned is told
//! of the restored master through `calibration_better_matches` instead.
//!
//! The handlers run through Tauri's mock runtime with JSON arguments, as the
//! webview sends them, over the F4 Apply world of `platevault_core`'s own
//! tests (its `tests/support`, included here, Unix-only like the core targets
//! that use it): real files, a real catalog and the real calibration rules.
#![cfg(unix)]

#[path = "../../../../crates/platevault-core/tests/support/apply.rs"]
mod apply_support;
mod support;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use apply_support::{calibration_frames, catalogued, lights, meta, scan, scan_files, World, HA};
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::{
    AdoptionDestination, AdoptionSource, BetterMatch, CaptureMetadata, ExpectedAsset,
    ExpectedSession, InputKind, InputRef, LocationRole, NativePath, PinState, ViewMode,
};
use serde_json::{json, Value};
use support::Ipc;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use uuid::Uuid;

/// A master dark the Ha and OIII lights of Oct 2026 and the late light both
/// take: 300 s at gain 100, stacked from 30 frames on 1 Mar 2027.
const SOURCE: &str = "stacks/master_dark_300s.fits";
const DESTINATION: &str = "masters/MasterDark_300s.fits";
/// A Ha light more than the 365-day window after the 300 s raw darks of
/// 12 Oct 2026: they are only suggested to it, so it waits for a dark.
const LATE: &str = "2027-10-20/Light_001.fits";

/// The mock shell over a world's library, with the calibration commands.
struct Shell {
    webview: WebviewWindow<MockRuntime>,
    _app: tauri::App<MockRuntime>,
}

impl Shell {
    fn new(library: &Arc<Library>) -> Self {
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![
                desktop_shell::commands::session_calibration::calibration_hide_master,
                desktop_shell::commands::session_calibration::calibration_restore_master,
                desktop_shell::commands::session_calibration::calibration_better_matches,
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

fn master_dark() -> CaptureMetadata {
    let mut metadata = meta("DARK", None, 300.0, 100.0, "2027-03-01");
    metadata.stack_count = Some(30);
    metadata.set_temperature_c = Some(-10.0);
    metadata
}

/// The late light records its set temperature, as the master dark does.
fn late_light() -> CaptureMetadata {
    let mut metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2027-10-20");
    metadata.set_temperature_c = Some(-10.0);
    metadata
}

/// Each frame with the bytes it holds on disk, so a rescan finds it unchanged.
fn on_disk(
    root: &Path,
    frames: Vec<(String, CaptureMetadata)>,
) -> Vec<(String, CaptureMetadata, Vec<u8>)> {
    frames
        .into_iter()
        .map(|(relative, metadata)| {
            let bytes = fs::read(root.join(&relative)).expect("the scanned frame");
            (relative, metadata, bytes)
        })
        .collect()
}

fn root(location: &platevault_core::Location) -> std::path::PathBuf {
    location.path.to_path_buf().expect("a native root")
}

async fn dark_of(world: &World, session: Uuid) -> PinState {
    world
        .catalog()
        .session_calibration(session, InventoryProbe::default())
        .await
        .expect("calibration")
        .calibration
        .dark
}

/// Adopt the master dark from a Results location into the Calibration
/// location and index its copy there. Returns the master's id.
async fn adopt_master_dark(world: &World) -> Uuid {
    let library = &world.library;
    let stacks = world.temp.path().join("Work/Stacks");
    fs::create_dir_all(&stacks).unwrap();
    let stacks = fs::canonicalize(stacks).unwrap();
    let results = library
        .register_location(NativePath::from_path(&stacks), "Stacks".into(), LocationRole::Captures)
        .await
        .expect("register Results");
    scan(library, &results, &stacks, &[(SOURCE.into(), master_dark())]).await;
    let source = world.asset_at(&results, SOURCE).await;
    let calibration_root = root(&world.calibration);
    fs::create_dir_all(calibration_root.join("masters")).unwrap();
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: source.id,
                expected: ExpectedAsset {
                    asset_id: source.id,
                    decision_revision: source.decision_revision,
                    fingerprint: source.fingerprint.clone(),
                },
            },
            &AdoptionDestination {
                location_id: world.calibration.id,
                relative_path: NativePath::from_path(Path::new(DESTINATION)),
            },
        )
        .await
        .expect("review the adoption");
    let operation =
        library.calibration_adopt(review.id, review.revision).await.expect("adopt the master");
    let master = operation.master_id.expect("the adoption completed");
    let mut frames = calibration_frames();
    frames.push((DESTINATION.into(), master_dark()));
    scan_files(library, &world.calibration, &calibration_root, &on_disk(&calibration_root, frames))
        .await;
    master
}

/// 1dhpb review, CAL-FR-16/19/25: Restore through IPC matches the session
/// waiting for a dark to the restored master at once; the Ha session pinned
/// to the raw darks keeps its pin, and the restored master is its better
/// match.
#[test]
fn restoring_a_hidden_master_over_ipc_matches_the_waiting_and_keeps_each_pin() {
    let world = tauri::async_runtime::block_on(catalogued(ViewMode::Symlinks));
    let library = Arc::clone(&world.library);
    let shell = Shell::new(&library);
    let master = tauri::async_runtime::block_on(async {
        library.match_pending_calibration().await.expect("match");
        // The world's frames record no set temperature, so the raw darks are
        // only suggested to the Ha lights; the user confirms them.
        let ha = world.session_of(&world.captures, HA[0]).await.id;
        let generation = world
            .catalog()
            .session_calibration(ha, InventoryProbe::default())
            .await
            .expect("calibration")
            .calibration
            .generation;
        world
            .catalog()
            .confirm_calibration(ha, InputKind::Dark, generation, InventoryProbe::default())
            .await
            .expect("confirm the raw darks");
        let pin = dark_of(&world, ha).await;
        assert!(
            matches!(&pin, PinState::Pinned { target, .. }
                if matches!(target.input, InputRef::RawSet { .. })),
            "the Ha lights take the raw darks: {pin:?}"
        );
        Box::pin(adopt_master_dark(&world)).await
    });

    let released = shell.call("calibration_hide_master", &json!({ "masterId": master }));
    assert_eq!(released, json!([]), "no session used it yet");

    // The late light arrives while the master is hidden: it only gets a
    // suggestion, the raw darks outside the window.
    let (ha, ha_pin, late) = tauri::async_runtime::block_on(async {
        let captures_root = root(&world.captures);
        let mut files = on_disk(&captures_root, lights());
        files.push((LATE.into(), late_light(), LATE.as_bytes().to_vec()));
        scan_files(&library, &world.captures, &captures_root, &files).await;
        let late = world.session_of(&world.captures, LATE).await;
        let expected = ExpectedSession {
            session_id: late.id,
            grouping_revision: late.grouping_revision,
            decision_revision: late.decision_revision,
        };
        world.catalog().confirm_equipment(&[expected], world.rig).await.expect("rig");
        library.match_pending_calibration().await.expect("match");
        let waiting = dark_of(&world, late.id).await;
        assert!(
            matches!(&waiting, PinState::Suggested { target, .. }
                if matches!(target.input, InputRef::RawSet { .. })),
            "the late light waits for a dark: {waiting:?}"
        );
        // A rescan may regroup: the Ha session is read again.
        let ha = world.session_of(&world.captures, HA[0]).await.id;
        (ha, dark_of(&world, ha).await, late.id)
    });

    assert_eq!(
        shell.call("calibration_restore_master", &json!({ "masterId": master })),
        Value::Null
    );

    tauri::async_runtime::block_on(async {
        let matched = dark_of(&world, late).await;
        assert!(
            matches!(&matched, PinState::Pinned { target, .. }
                if matches!(target.input, InputRef::Master { master_id, .. } if master_id == master)),
            "Restore matched the waiting light to the master, with no later scan: {matched:?}"
        );
        assert_eq!(dark_of(&world, ha).await, ha_pin, "the Ha pin stays");
    });
    let better: Vec<BetterMatch> =
        serde_json::from_value(shell.call("calibration_better_matches", &json!({})))
            .expect("the reply's shape");
    let hint = better
        .iter()
        .find(|hint| hint.session_id == ha && hint.kind == InputKind::Dark)
        .unwrap_or_else(|| panic!("a better-match hint for the Ha darks: {better:#?}"));
    let PinState::Pinned { target, .. } = &ha_pin else { unreachable!() };
    assert_eq!(hint.pinned, target.input, "the hint names the pin it would replace");
    assert!(
        hint.better.iter().any(|offer| matches!(offer.target.input,
            InputRef::Master { master_id, .. } if master_id == master)),
        "the hint names the restored master: {hint:#?}"
    );
    assert!(
        better.iter().all(|hint| hint.session_id != late),
        "the late light took the master itself: {better:#?}"
    );
}
