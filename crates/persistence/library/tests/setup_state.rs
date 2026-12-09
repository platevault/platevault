// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's first-run setup state in the catalog (064 LIB-FR-01,
//! LIB-FR-27; J18, J40 S1): a new catalog reads not started, each exit
//! moves it forward only, and the state survives reopening the catalog.

use persistence_library::Catalog;
use platevault_model::{SetupExit, SetupLeft, SetupState};

async fn catalog() -> (tempfile::TempDir, Catalog) {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    (dir, catalog)
}

#[tokio::test]
async fn a_new_catalog_has_not_started_setup() {
    let (_dir, catalog) = catalog().await;
    assert_eq!(catalog.setup_state().await.unwrap(), SetupState::NotStarted);
}

#[tokio::test]
async fn finishing_setup_finishes_it() {
    let (_dir, catalog) = catalog().await;
    let left = catalog.leave_setup(SetupExit::Finish).await.unwrap();
    assert_eq!(left, SetupLeft { state: SetupState::Finished, first_exit: true });
    assert_eq!(catalog.setup_state().await.unwrap(), SetupState::Finished);
}

#[tokio::test]
async fn set_up_later_defers_setup_and_a_later_finish_finishes_it() {
    let (_dir, catalog) = catalog().await;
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
    let (_dir, catalog) = catalog().await;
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
        catalog.leave_setup(exit).await.unwrap();
        drop(catalog);
        let reopened = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        assert_eq!(reopened.setup_state().await.unwrap(), expected);
    }
}
