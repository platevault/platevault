// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! First run never waits for planning criteria (owner ruling 2026-12-10,
//! D-W175; 064 LIB-FR-31, LIB-AC-47): on a catalog that never saved
//! criteria, Start scan runs and setup finishes.

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use platevault_core::library::Library;
use platevault_core::*;
use scan_support::{ScanWatch, PATIENCE};

#[tokio::test]
async fn start_scan_and_finish_setup_need_no_saved_criteria() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    support::fits(
        &root.join("light.fits"),
        &[("IMAGETYP", "'LIGHT'"), ("EXPTIME", "300"), ("DATE-OBS", "'2026-09-18T22:00:00Z'")],
    )
    .unwrap();
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    let criteria = library.catalog().home_criteria().await.unwrap();
    assert_eq!(criteria.revision, 0, "the catalog never saved criteria");
    assert_eq!(library.setup_state().await.unwrap(), SetupState::NotStarted);

    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    let watch = ScanWatch::new(&library);
    let started = library.start_scan(location.id, None).await.unwrap();
    assert_eq!(started.state, ScanState::Running);
    let finished = watch.terminal(started.id, PATIENCE).await;
    assert_eq!(finished.state, ScanState::Completed);

    let left = library.leave_setup(SetupExit::Finish).await.unwrap();
    assert_eq!(left.state, SetupState::Finished);
    assert!(left.first_exit);
    assert_eq!(
        library.catalog().home_criteria().await.unwrap().revision,
        0,
        "neither step saved criteria"
    );
}
