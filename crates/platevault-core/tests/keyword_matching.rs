// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The file-name keyword rules in the workflow settings reach the metadata
//! extractors: saving installs them, opening the library installs the saved
//! ones, and an Undo of the save installs the ones it restored (bead
//! astro_plan-19e13, F-12). Its own test binary: the active rules are
//! process-wide.

use std::path::Path;

use metadata_core::keyword_matching::{active, set_active};
use metadata_core::RawFileMetadata;
use platevault_core::library::Library;
use platevault_core::{KeywordMatching, MatchField, WorkflowSettings};

fn edited() -> KeywordMatching {
    KeywordMatching::default().with_keys(MatchField::Gain, &["GAIN", "ISO"])
}

fn read(name: &str) -> RawFileMetadata {
    metadata_core::with_path_keywords(RawFileMetadata::default(), Path::new(name))
}

#[tokio::test]
async fn saved_keyword_rules_reach_the_extractors_on_save_open_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("library.sqlite");
    let library = Library::open(&db, None).await.unwrap();
    assert_eq!(*active(), KeywordMatching::default());
    assert_eq!(read("dark_ISO-800.fits").gain, None, "seeded rules do not know ISO");

    // Save: the new rules apply to the next file read.
    let settings = WorkflowSettings { keyword_matching: edited(), ..WorkflowSettings::default() };
    let saved = library.save_workflow_settings(0, &settings).await.unwrap();
    assert_eq!(*active(), edited());
    assert_eq!(read("dark_ISO-800.fits").gain.as_deref(), Some("800"));

    // Open: a new process starts from the defaults and loads the saved rules.
    drop(library);
    set_active(KeywordMatching::default()).unwrap();
    let library = Library::open(&db, None).await.unwrap();
    assert_eq!(*active(), edited(), "opening installs the stored rules");

    // Read: the Settings page's read installs them too.
    set_active(KeywordMatching::default()).unwrap();
    library.workflow_settings().await.unwrap();
    assert_eq!(*active(), edited());

    // Undo of a save puts the earlier rules back.
    let attempt = persistence_library::SettingsAttempt {
        action: "workflow_settings_save".into(),
        subject_id: None,
        label: "Workflow settings".into(),
        retry: None,
    };
    let (token, _) = library
        .save_workflow_settings_undoable(saved.revision, &WorkflowSettings::default(), &attempt)
        .await
        .unwrap();
    assert_eq!(*active(), KeywordMatching::default());
    library.undo(&token.expect("a save is undoable")).await.unwrap();
    assert_eq!(*active(), edited(), "Undo re-reads the restored rules");
    set_active(KeywordMatching::default()).unwrap();
}
