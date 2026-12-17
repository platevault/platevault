// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Acceptance tests for the built Apply's refusals and its patched copies
//! (spec 069 PREP-AC-06, PREP-AC-09, PREP-AC-13, PREP-AC-28, PREP-AC-34,
//! PREP-FR-19; astro_plan-q9jg6), over a real catalog and real files:
//! - two sessions' filter corrections patch only copies, never an original;
//! - a stored processing location that is gone is named, never replaced;
//! - an unsettled calibration blocks the sheet and no quality decision moves;
//! - in Symlinks mode a flat set used on two nights is linked from each night;
//! - while an Apply holds the Project, a second Apply, Wrap up and Archive
//!   are refused and name it.

#[path = "support/apply.rs"]
mod apply_support;
#[path = "support/cleanup.rs"]
mod cleanup_support;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use apply_support::{
    catalogued, digest, hard_links, reads_below, world, Gate, World, HA, HA_FLATS, HA_GAIN_0, OIII,
    PATIENCE, SEP24, SEP28,
};
use cleanup_support::ScopedTrash;
use platevault_core::apply::Unattended;
use platevault_core::*;
use serde_json::json;
use uuid::Uuid;

/// Every light's quality and decision revision in the sessions holding `paths`.
async fn decisions(world: &World, paths: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for path in paths {
        let session = world.session_of(&world.captures, path).await;
        let mut assets = world.catalog().session(session.id).await.unwrap().assets;
        assets.sort_by_key(|asset| asset.id);
        found.extend(
            assets.iter().map(|asset| {
                format!("{} {:?} {}", asset.id, asset.quality, asset.decision_revision)
            }),
        );
    }
    found
}

fn header_has(path: &Path, card: &str) -> bool {
    fs::read(path).unwrap().chunks(80).take_while(|chunk| !chunk.starts_with(b"END")).any(|chunk| {
        String::from_utf8_lossy(chunk).trim_end().replace(' ', "") == card.replace(' ', "")
    })
}

/// PREP-AC-06: two held sessions whose filter the user corrected, each to a
/// value that differs from its header. The sheet lists both; after Apply only
/// the patched copies carry the corrected filter, the originals keep their
/// bytes and nothing symlinked to an original is patched.
#[tokio::test]
async fn two_sessions_filter_corrections_patch_only_copies() {
    let world = catalogued(ViewMode::Symlinks).await;
    world.add_lights(&[apply_support::sep24_frame(), apply_support::sep28_frame()]).await;
    world.correct(SEP24, &[("filter", json!("Sii"))]).await;
    world.correct(SEP28, &[("filter", json!("Hb"))]).await;
    world.hold(SEP24).await;
    world.hold(SEP28).await;
    let originals = [world.light(SEP24), world.light(SEP28)];
    let before: Vec<String> = originals.iter().map(|path| digest(path)).collect();
    let sep24 = world.session_of(&world.captures, SEP24).await.id;
    let sep28 = world.session_of(&world.captures, SEP28).await.id;
    assert_ne!(sep24, sep28, "two sessions");

    let sheet = world.preview().await;
    assert_eq!(sheet.blockers, [], "{sheet:#?}");
    let mut listed: Vec<(Option<Uuid>, &str, Option<&str>, Option<&str>)> = sheet
        .corrected
        .iter()
        .map(|value| {
            (
                value.session_id,
                value.field.as_str(),
                value.header.as_deref(),
                value.corrected.as_deref(),
            )
        })
        .collect();
    listed.sort_unstable_by_key(|row| row.2);
    assert_eq!(
        listed,
        [
            (Some(sep24), "filter", Some("Ha"), Some("Sii")),
            (Some(sep28), "filter", Some("OIII"), Some("Hb"))
        ],
        "each change is bound to its own session: {sheet:#?}"
    );

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.corrected_values, 2, "{report:#?}");
    assert_eq!(report.patched_copies, 2, "{report:#?}");
    assert_eq!(report.corrected, sheet.corrected);

    let tree = World::tree(&world.view());
    let mut patched = Vec::new();
    for entry in &tree {
        let path = world.view().join(entry);
        let metadata = fs::symlink_metadata(&path).unwrap();
        if metadata.file_type().is_symlink() {
            let source = fs::canonicalize(&path).unwrap();
            assert!(
                originals.iter().all(|original| fs::canonicalize(original).unwrap() != source),
                "{entry} links a corrected original"
            );
            assert!(
                !header_has(&source, "FILTER='Sii'") && !header_has(&source, "FILTER='Hb'"),
                "{entry} reads a patched original"
            );
        } else {
            patched.push(path);
        }
    }
    assert_eq!(patched.len(), 2, "only the corrected frames are copies: {tree:#?}");
    for (light, filter, other) in [(SEP24, "Sii", "Hb"), (SEP28, "Hb", "Sii")] {
        let name = Path::new(light).file_name().unwrap().to_string_lossy().into_owned();
        let copy = patched
            .iter()
            .find(|copy| copy.file_name().unwrap().to_string_lossy() == name)
            .unwrap_or_else(|| panic!("{name} is not a copy: {patched:#?}"));
        assert!(header_has(copy, &format!("FILTER='{filter}'")), "{name} carries {filter}");
        assert!(!header_has(copy, &format!("FILTER='{other}'")), "{name} never carries {other}");
    }
    for (original, digested) in originals.iter().zip(&before) {
        assert_eq!(&digest(original), digested, "the original keeps its bytes");
        assert!(!header_has(original, "FILTER='Sii'") && !header_has(original, "FILTER='Hb'"));
    }
    for copy in &patched {
        assert_eq!(hard_links(copy), 1, "a patched copy is never a hard link");
    }
}

/// PREP-AC-09: the stored processing location is gone. The sheet names it,
/// Apply refuses, and no other location (a sibling folder, the temp root) is
/// used in its place.
#[tokio::test]
async fn a_missing_stored_location_is_named_and_never_replaced() {
    let world = world(ViewMode::Symlinks).await;
    let decoy = world.temp.path().join("Work/Elsewhere");
    fs::create_dir_all(&decoy).unwrap();
    fs::remove_dir_all(&world.parent).unwrap();

    let sheet = world.preview().await;
    let unavailable: Vec<&ApplyBlocker> = sheet
        .blockers
        .iter()
        .filter(|blocker| matches!(blocker, ApplyBlocker::ProcessingLocationUnavailable { .. }))
        .collect();
    let [ApplyBlocker::ProcessingLocationUnavailable { path, .. }] = unavailable.as_slice() else {
        panic!("{:#?}", sheet.blockers);
    };
    assert_eq!(path, &NativePath::from_path(&world.parent));

    world.library.apply(&World::request(&sheet), &Unattended).await.unwrap_err();
    assert!(!world.parent.exists(), "the missing location is not recreated");
    assert_eq!(fs::read_dir(&decoy).unwrap().count(), 0, "no other location is used");
    let found = World::tree(world.temp.path());
    assert!(
        !found.iter().any(|entry| entry.contains("NIGHT_") || entry.contains("View")),
        "no View is built anywhere: {found:#?}"
    );
    let stored = world.preview().await.project_folder;
    assert_eq!(stored, None, "the sheet offers no folder in another location");
}

/// PREP-AC-13: a held session whose calibration is unsettled blocks the
/// sheet, naming the session and the kind, and Apply changes no quality
/// decision.
#[tokio::test]
async fn an_unsettled_calibration_blocks_the_sheet_and_changes_no_quality() {
    let world = world(ViewMode::Symlinks).await;
    let ha = world.session_of(&world.captures, HA[0]).await;
    world.pin(ha.id, "flat", &PinState::Unresolved).await;
    world.bump().await;
    let before = decisions(&world, &[HA[0], OIII[0]]).await;

    let sheet = world.preview().await;
    assert!(
        sheet.blockers.contains(&ApplyBlocker::CalibrationUnsettled {
            session_id: ha.id,
            kinds: vec![InputKind::Flat]
        }),
        "{:#?}",
        sheet.blockers
    );
    world.library.apply(&World::request(&sheet), &Unattended).await.unwrap_err();
    assert!(!world.view().exists(), "nothing is built");
    assert_eq!(decisions(&world, &[HA[0], OIII[0]]).await, before, "no quality decision moved");
}

/// PREP-AC-34: a night pinned to flats taken on another night. In Symlinks
/// mode each night folder links to the one original flat set.
#[tokio::test]
async fn a_flat_set_used_on_two_nights_is_linked_from_each_night_folder() {
    let world = catalogued(ViewMode::Symlinks).await;
    world.hold(HA[0]).await;
    world.hold(HA_GAIN_0).await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

    let calibration = world.calibration.path.to_path_buf().unwrap();
    let nights = [
        world.view().join("NIGHT_2026-10-12/Flats/Ha_GAIN_100"),
        world.view().join("NIGHT_2026-10-14/Flats/Ha_GAIN_0"),
    ];
    let originals: Vec<_> = HA_FLATS
        .iter()
        .map(|flat| fs::canonicalize(world.calibration_file(flat)).unwrap())
        .collect();
    for night in &nights {
        let mut linked: Vec<_> = fs::read_dir(night)
            .unwrap_or_else(|error| panic!("{}: {error}", night.display()))
            .map(|entry| entry.unwrap().path())
            .collect();
        linked.sort();
        assert_eq!(linked.len(), HA_FLATS.len(), "{}", night.display());
        for link in &linked {
            assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink(), "{link:?}");
            assert!(reads_below(link, &calibration), "{link:?} reads an original");
            assert!(originals.contains(&fs::canonicalize(link).unwrap()), "{link:?}");
        }
        let mut targets: Vec<_> =
            linked.iter().map(|link| fs::canonicalize(link).unwrap()).collect();
        targets.sort();
        let mut expected = originals.clone();
        expected.sort();
        assert_eq!(targets, expected, "{} links the whole set", night.display());
    }
}

/// Apply paused at its first checkpoint, so it holds the Project's
/// reservation; returns the operation, the releaser and the gate's arrival.
async fn running(world: &World) -> (Uuid, std::sync::mpsc::Sender<()>) {
    let preview = world.preview().await;
    let (gate, arrived, release) = Gate::at(ApplyPhase::SourcesVerified);
    let started =
        world.library.start_apply(&World::request(&preview), Arc::new(gate)).await.unwrap();
    let ApplyStatus::Running { progress, .. } = started else { panic!("{started:#?}") };
    tokio::task::block_in_place(|| arrived.recv_timeout(PATIENCE)).expect("the Apply runs on");
    (progress.operation_id, release)
}

/// PREP-AC-28: while a real Apply holds the reservation, a second Apply is
/// refused naming it and Wrap up does not open, naming Apply.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_apply_and_wrap_up_are_refused_while_an_apply_runs() {
    let world = world(ViewMode::Symlinks).await;
    let (operation, release) = running(&world).await;

    let sheet = world.preview().await;
    assert!(
        sheet.blockers.contains(&ApplyBlocker::OperationRunning {
            operation_id: operation,
            kind: ProjectOperationKind::Apply
        }),
        "{:#?}",
        sheet.blockers
    );
    let refused = world.library.apply(&World::request(&sheet), &Unattended).await.unwrap_err();
    assert!(
        matches!(refused, LibraryError::InvalidInput(ref message) if message.contains(&operation.to_string())),
        "{refused:#?}"
    );

    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(
        status.blocker,
        Some(WrapUpBlocker::OperationRunning { kind: ProjectOperationKind::Apply })
    );
    let trash = ScopedTrash::new(&world.temp.path().join("bin"));
    let review = world.library.clean_up_review(world.project, trash.dyn_trash()).await.unwrap();
    let started = CleanUpRequest {
        project_id: world.project,
        desired_revision: status.desired_revision,
        generation: None,
        digest: review.digest,
        selected: Vec::new(),
    };
    let error = world.library.clean_up(&started, trash.dyn_trash()).await.unwrap_err();
    assert!(
        matches!(error, LibraryError::InvalidInput(ref message) if message.contains("Apply")),
        "{error:#?}"
    );

    release.send(()).unwrap();
    let report = world.settled(operation).await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
}

/// PREP-FR-19: Archive, the last Wrap up step, is refused while an Apply
/// runs on the Project, naming Apply, and records nothing.
#[tokio::test(flavor = "multi_thread")]
async fn archive_during_apply_is_refused_naming_apply() {
    let world = world(ViewMode::Symlinks).await;
    let trash = ScopedTrash::new(&world.temp.path().join("bin"));
    let review = world.library.clean_up_review(world.project, trash.dyn_trash()).await.unwrap();
    let clean = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest,
        selected: Vec::new(),
    };
    world.library.clean_up(&clean, trash.dyn_trash()).await.unwrap();
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let request =
        TrashRequest { project_id: world.project, digest: review.digest, ticked: Vec::new() };
    world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
    let revision = world.library.wrap_up_status(world.project).await.unwrap().desired_revision;

    let (operation, release) = running(&world).await;
    let close =
        CloseRequest { project_id: world.project, desired_revision: revision, archive: None };
    let error =
        world.library.close_project(&close, trash.dyn_trash(), &Unattended).await.unwrap_err();
    assert!(
        matches!(error, LibraryError::InvalidInput(ref message) if message.contains("Apply")),
        "{error:#?}"
    );
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Open, "the Project stays open");
    assert!(
        status.records.iter().all(|record| record.step != WrapUpStep::Archive),
        "Archive recorded nothing: {status:#?}"
    );

    release.send(()).unwrap();
    world.settled(operation).await;
}
