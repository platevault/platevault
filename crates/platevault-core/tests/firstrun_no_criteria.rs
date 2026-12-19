// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! First run never waits for planning criteria (owner ruling 2026-12-10,
//! D-W175; 064 LIB-FR-31, LIB-AC-47): on a catalog that never saved
//! criteria, Start scan runs and setup finishes. Neither step writes
//! criteria: the catalog keeps only the library default it was seeded with
//! (revision 1, spec v4.1, D-W179) and no Project override.

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use platevault_core::library::Library;
use platevault_core::*;
use scan_support::{ScanWatch, PATIENCE};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, Row, SqliteConnection};
use std::path::Path;

/// Every stored criteria row: the library default rows, then the number of
/// Project override rows.
async fn stored_criteria(database: &Path) -> (Vec<(i64, f64, String, String, i64, i64)>, i64) {
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(database))
        .await
        .unwrap();
    let library = sqlx::query(
        "SELECT id, min_altitude_deg, darkness, moon, min_duration_minutes, revision \
         FROM library_plan_criteria ORDER BY id",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap()
    .iter()
    .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5)))
    .collect();
    let overrides: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_plan_criteria_override")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    (library, overrides)
}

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
    let database = temp.path().join("library.sqlite");
    let library = Library::open(&database, None).await.unwrap();
    let seeded = library.catalog().library_plan_criteria().await.unwrap().revision;
    assert_eq!(seeded, 1, "the catalog holds only the seeded criteria");
    let before = stored_criteria(&database).await;
    assert_eq!(before.0.len(), 1, "one library default row");
    assert_eq!(before.0[0].5, 1, "the library default is the seeded revision");
    assert_eq!(before.1, 0, "no Project override rows");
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
        library.catalog().library_plan_criteria().await.unwrap().revision,
        seeded,
        "neither step saved criteria"
    );
    assert_eq!(stored_criteria(&database).await, before, "neither step wrote criteria rows");
}
