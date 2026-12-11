// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's first-run setup state in the catalog (064 LIB-FR-01,
//! LIB-FR-27; J18, J40 S1): a new catalog reads not started, each exit
//! moves it forward only, and the state survives reopening the catalog.

use std::path::Path;

use persistence_library::{Catalog, LocationRegistration};
use platevault_model::{
    FileIdentity, LibraryError, LocationRole, NativePath, PathSensitivity, SetupExit, SetupLeft,
    SetupState, VolumeIdentity, VolumeKind,
};

async fn catalog() -> (tempfile::TempDir, Catalog) {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    (dir, catalog)
}

/// Registers a real Captures folder under `dir`. The identity carries no file
/// id, so the fixture needs no platform-specific probe and runs on Windows too.
async fn add_captures(dir: &Path, catalog: &Catalog) {
    let root = dir.join("Captures");
    std::fs::create_dir_all(&root).unwrap();
    let volume = VolumeIdentity {
        filesystem: "apfs".into(),
        stable_id: Some("setup-state-volume".into()),
        file_ids_stable: false,
        case: PathSensitivity::Sensitive,
        normalization: PathSensitivity::Sensitive,
    };
    catalog
        .register_location(&LocationRegistration {
            name: "Captures".into(),
            path: NativePath::from_path(&root),
            role: LocationRole::Captures,
            identity: FileIdentity { volume, file_id: None },
            volume_kind: VolumeKind::Local,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_new_catalog_has_not_started_setup() {
    let (_dir, catalog) = catalog().await;
    assert_eq!(catalog.setup_state().await.unwrap(), SetupState::NotStarted);
}

#[tokio::test]
async fn finishing_setup_finishes_it() {
    let (dir, catalog) = catalog().await;
    add_captures(dir.path(), &catalog).await;
    let left = catalog.leave_setup(SetupExit::Finish).await.unwrap();
    assert_eq!(left, SetupLeft { state: SetupState::Finished, first_exit: true });
    assert_eq!(catalog.setup_state().await.unwrap(), SetupState::Finished);
}

#[tokio::test]
async fn set_up_later_defers_setup_and_a_later_finish_finishes_it() {
    let (dir, catalog) = catalog().await;
    add_captures(dir.path(), &catalog).await;
    let deferred = catalog.leave_setup(SetupExit::Defer).await.unwrap();
    assert_eq!(deferred, SetupLeft { state: SetupState::Deferred, first_exit: true });
    assert_eq!(catalog.setup_state().await.unwrap(), SetupState::Deferred);
    let finished = catalog.leave_setup(SetupExit::Finish).await.unwrap();
    assert_eq!(
        finished,
        SetupLeft { state: SetupState::Finished, first_exit: false },
        "only the first exit counts"
    );
    assert_eq!(catalog.setup_state().await.unwrap(), SetupState::Finished);
}

#[tokio::test]
async fn set_up_later_never_undoes_a_finished_setup() {
    let (dir, catalog) = catalog().await;
    add_captures(dir.path(), &catalog).await;
    catalog.leave_setup(SetupExit::Finish).await.unwrap();
    let again = catalog.leave_setup(SetupExit::Defer).await.unwrap();
    assert_eq!(again, SetupLeft { state: SetupState::Finished, first_exit: false });
    assert_eq!(catalog.setup_state().await.unwrap(), SetupState::Finished);
}

#[tokio::test]
async fn the_setup_state_survives_reopening_the_catalog() {
    for (exit, expected) in
        [(SetupExit::Finish, SetupState::Finished), (SetupExit::Defer, SetupState::Deferred)]
    {
        let (dir, catalog) = catalog().await;
        add_captures(dir.path(), &catalog).await;
        catalog.leave_setup(exit).await.unwrap();
        drop(catalog);
        let reopened = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        assert_eq!(reopened.setup_state().await.unwrap(), expected);
    }
}

/// 064 LIB-FR-01: Finish needs an active Captures location; Set up later never does.
#[tokio::test]
async fn finish_is_refused_without_captures_until_one_is_added_and_defer_stays_open() {
    let (dir, catalog) = catalog().await;
    let refused = catalog.leave_setup(SetupExit::Finish).await.unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "got {refused:?}");
    assert_eq!(catalog.setup_state().await.unwrap(), SetupState::NotStarted, "nothing recorded");

    let deferred = catalog.leave_setup(SetupExit::Defer).await.unwrap();
    assert_eq!(deferred, SetupLeft { state: SetupState::Deferred, first_exit: true });
    let still = catalog.leave_setup(SetupExit::Finish).await.unwrap_err();
    assert!(matches!(still, LibraryError::InvalidInput(_)), "got {still:?}");
    assert_eq!(catalog.setup_state().await.unwrap(), SetupState::Deferred);

    add_captures(dir.path(), &catalog).await;
    let finished = catalog.leave_setup(SetupExit::Finish).await.unwrap();
    assert_eq!(finished.state, SetupState::Finished);
}
