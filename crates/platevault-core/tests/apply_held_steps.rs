// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! F4 Apply's renames and removals checked by identity (spec 069
//! PREP-FR-06, PREP-AC-02, 071 STO-FR-10; review `review-3zacf-r3.md`
//! findings 2 to 4): an entry swapped in between a check and the rename or
//! removal it guards is never moved or removed, and one that can't go back
//! under its name is named in the report. Changes the tree at each step
//! with `apply::pacing`; run with `--features test-pacing`.
#![cfg(all(unix, feature = "test-pacing"))]

#[path = "support/apply.rs"]
mod apply_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use apply_support::{native, world, Recorder, World};
use platevault_core::apply::pacing::{on_removal, on_rename, Removal};
use platevault_core::apply::{ApplyControl, Unattended};
use platevault_core::*;

/// Whether the failures of `report` name `original`, a folder kept at its
/// name because it holds something (a report carries each failure's code
/// and path).
fn names_obstruction(report: &ApplyReport, original: &Path) -> bool {
    report.failures.iter().any(|failure| {
        failure.path.to_path_buf().is_ok_and(|path| path.ends_with(original))
            && failure.reason.code == ReasonCode::DestinationOccupied
    })
}

/// A hook that, at the check of the empty folder `relative` for removal,
/// puts a folder holding a file of its own in its place, so `rmdir` finds
/// it holding something.
fn swapped_in_holding_a_file(
    folder: PathBuf,
    relative: PathBuf,
    found: PathBuf,
) -> impl FnMut(Removal, &Path) + Send + 'static {
    let mut swapped = false;
    move |step, at| {
        if at != relative || step != Removal::Checked || std::mem::replace(&mut swapped, true) {
            return;
        }
        let name = folder.join(&relative);
        fs::rename(&name, &found).unwrap();
        fs::create_dir(&name).unwrap();
        fs::write(name.join("notes.txt"), b"theirs").unwrap();
    }
}

/// PREP-AC-02 (review r3 finding 4, r4 finding 5): clearing a
/// `View (building)/` an earlier Apply left, a folder found holding a file
/// in place of an emptied one stops Apply `BuildingNotCleared`, named; it is
/// kept at its name and never built over.
#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_building_cleanup_is_reported_and_stops_apply() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    // A build an interrupted Apply left, which the next Apply clears.
    let control = Recorder::default();
    *control.stop_at.lock().unwrap() = Some(ApplyPhase::BuildVerified);
    let preview = world.preview().await;
    let stopped = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(stopped.outcome, None, "{stopped:#?}");
    world.reopen().await;
    let relative = Path::new("View (building)/a/b").to_path_buf();
    fs::create_dir_all(world.folder().join(&relative)).unwrap();
    let preview = world.preview().await;
    let hook = swapped_in_holding_a_file(
        world.folder(),
        relative.clone(),
        world.temp.path().join("found"),
    );
    let hooked = on_removal(&world.folder(), hook);
    let report = world.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    drop(hooked);
    assert!(matches!(report.stop, Some(ApplyStop::BuildingNotCleared { .. })), "{report:#?}");
    assert!(names_obstruction(&report, &relative), "{:#?}", report.failures);
    assert_eq!(
        fs::read(world.folder().join(&relative).join("notes.txt")).unwrap(),
        b"theirs",
        "the folder put there stays at its name"
    );
}

/// Cancels once `View (building)/` is made.
#[derive(Default)]
struct CancelOnceBuilding(AtomicBool);

impl ApplyControl for CancelOnceBuilding {
    fn canceled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::Building {
            self.0.store(true, Ordering::SeqCst);
        }
        false
    }
}

/// PREP-AC-02 (review r3 finding 4, r4 finding 5): Cancel's cleanup of the
/// new `View (building)/` names a folder found holding a file in its place,
/// kept at its name.
#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_cancel_cleanup_is_reported() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let preview = world.preview().await;
    let relative = Path::new("View (building)").to_path_buf();
    let hook = swapped_in_holding_a_file(
        world.folder(),
        relative.clone(),
        world.temp.path().join("found"),
    );
    let hooked = on_removal(&world.folder(), hook);
    let control = CancelOnceBuilding::default();
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    drop(hooked);
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled), "{report:#?}");
    assert!(names_obstruction(&report, &relative), "{:#?}", report.failures);
}

/// PREP-FR-06 (review r3 finding 2, r4 finding 3): a folder put at `View/`
/// between Apply's check and the move aside is moved aside in the old
/// View's place; Apply finds `View (previous)/` is not the old View, moves
/// nothing back, since it can't tell whose it is, and stops unresolved,
/// naming both folders.
#[tokio::test(flavor = "multi_thread")]
async fn a_view_replaced_during_its_move_aside_is_kept_and_reported() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let theirs = world.temp.path().join("theirs");
    fs::create_dir(&theirs).unwrap();
    fs::write(theirs.join("theirs.txt"), b"theirs").unwrap();
    let preview = world.preview().await;
    let (view, ours) = (world.view(), world.temp.path().join("old View"));
    let hooked = on_rename(&world.folder(), move |from, to| {
        if from == Path::new("View") && to == Path::new("View (previous)") && !ours.exists() {
            fs::rename(&view, &ours).unwrap();
            fs::rename(&theirs, &view).unwrap();
        }
    });
    let ended = world.library.apply(&World::request(&preview), &Unattended).await;
    drop(hooked);
    assert_eq!(
        fs::read(world.previous().join("theirs.txt")).unwrap(),
        b"theirs",
        "the folder moved stays where it is, never moved again"
    );
    assert!(!world.view().exists(), "nothing is put at View/");
    let error = format!("{:?}", ended.expect_err("the Apply stops unresolved"));
    assert!(error.contains("View (previous)") && error.contains("moved back"), "{error}");
}

/// STO-FR-10 (review r3 finding 3): an old copy replaced after retirement
/// checked it, and before its removal, is never deleted: the file put at
/// its name stays, named as a leftover.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_copy_replaced_after_its_check_is_never_deleted() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let preview = world.preview().await;
    let replaced: Arc<Mutex<Option<PathBuf>>> = Arc::default();
    let (folder, found, seen) =
        (world.folder(), world.temp.path().join("found"), Arc::clone(&replaced));
    let hooked = on_removal(&world.folder(), move |step, at| {
        let path = folder.join(at);
        let mut seen = seen.lock().unwrap();
        if step == Removal::Checked
            && seen.is_none()
            && at.starts_with("View (previous)")
            && fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
        {
            fs::rename(&path, &found).unwrap();
            fs::write(&path, b"theirs").unwrap();
            *seen = Some(at.to_path_buf());
        }
    });
    let report = world.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    drop(hooked);
    let at = replaced.lock().unwrap().clone().expect("an old copy was checked for removal");
    assert_eq!(fs::read(world.folder().join(&at)).unwrap(), b"theirs", "the file put there stays");
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(
        report.leftovers.iter().any(|item| item.path == native(&wire_of(&at))),
        "{:#?}",
        report.leftovers
    );
}

/// `path`'s wire text: `/` between its names.
fn wire_of(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// A hook that, at the first check of a file below `below` for removal,
/// calls `change` on that file, and records which file it was.
fn at_first_file_check(
    folder: PathBuf,
    below: &'static str,
    seen: Arc<Mutex<Option<PathBuf>>>,
    change: fn(&Path),
) -> impl FnMut(Removal, &Path) + Send + 'static {
    move |step, at| {
        let path = folder.join(at);
        let mut seen = seen.lock().unwrap();
        if step == Removal::Checked
            && seen.is_none()
            && at.starts_with(below)
            && fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
        {
            change(&path);
            *seen = Some(at.to_path_buf());
        }
    }
}

/// STO-FR-10 (review r4 finding 2): an old copy written in place, the same
/// file, after retirement checked it and before its removal, is never
/// deleted: it stays with the bytes written, named as a leftover.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_copy_edited_in_place_during_retirement_is_never_deleted() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let preview = world.preview().await;
    let edited: Arc<Mutex<Option<PathBuf>>> = Arc::default();
    let append = |path: &Path| {
        use std::io::Write as _;
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(b" an edit").unwrap();
    };
    let hook = at_first_file_check(world.folder(), "View (previous)", Arc::clone(&edited), append);
    let hooked = on_removal(&world.folder(), hook);
    let report = world.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    drop(hooked);
    let at = edited.lock().unwrap().clone().expect("an old copy was checked for removal");
    let kept = fs::read(world.folder().join(&at)).expect("the edited copy stays");
    assert!(kept.ends_with(b" an edit"), "with the bytes written");
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(
        report.leftovers.iter().any(|item| item.path == native(&wire_of(&at))),
        "{:#?}",
        report.leftovers
    );
}

/// PREP-FR-06 (review r4 finding 1): a file put in place of one of this
/// Project's own while a `View (building)/` an earlier Apply left is
/// cleared is never removed; Apply stops `BuildingNotCleared`.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_replaced_during_building_cleanup_is_never_removed() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let control = Recorder::default();
    *control.stop_at.lock().unwrap() = Some(ApplyPhase::BuildVerified);
    let preview = world.preview().await;
    let stopped = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(stopped.outcome, None, "{stopped:#?}");
    world.reopen().await;
    let preview = world.preview().await;
    let replaced: Arc<Mutex<Option<PathBuf>>> = Arc::default();
    let replace = |path: &Path| {
        fs::rename(path, path.with_extension("found")).unwrap();
        fs::write(path, b"theirs").unwrap();
    };
    let hook =
        at_first_file_check(world.folder(), "View (building)", Arc::clone(&replaced), replace);
    let hooked = on_removal(&world.folder(), hook);
    let ended = world.library.apply(&World::request(&preview), &Unattended).await;
    drop(hooked);
    let at = replaced.lock().unwrap().clone().expect("a file was checked for removal");
    assert_eq!(fs::read(world.folder().join(&at)).unwrap(), b"theirs", "the file put there stays");
    let report = ended.unwrap();
    assert!(matches!(report.stop, Some(ApplyStop::BuildingNotCleared { .. })), "{report:#?}");
}
