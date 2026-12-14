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

/// Whether the failures of `report` name both `original`, the name an entry
/// found in its place couldn't go back to, and the hidden name that entry
/// is kept under beside it (a report carries each failure's code and path).
fn names_obstruction(report: &ApplyReport, original: &Path) -> bool {
    let paths: Vec<PathBuf> =
        report.failures.iter().filter_map(|failure| failure.path.to_path_buf().ok()).collect();
    let parent = original.parent().unwrap_or_else(|| Path::new(""));
    let named = paths.iter().any(|path| {
        path.ends_with(original)
            && failure_code(report, path) == Some(ReasonCode::DestinationOccupied)
    });
    let kept = paths.iter().any(|path| {
        path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(".pv-clearing-"))
            && path.parent().is_some_and(|folder| folder.ends_with(parent))
            && failure_code(report, path) == Some(ReasonCode::DestinationChanged)
    });
    named && kept
}

fn failure_code(report: &ApplyReport, path: &Path) -> Option<ReasonCode> {
    report
        .failures
        .iter()
        .find(|failure| failure.path.to_path_buf().is_ok_and(|at| at == path))
        .map(|failure| failure.reason.code)
}

/// A hook that, at the removal of `relative`, swaps `theirs` in after the
/// check and takes the name back after the move, so `theirs` can't go back.
fn blocked_put_back(
    folder: PathBuf,
    relative: PathBuf,
    theirs: PathBuf,
    found: PathBuf,
) -> impl FnMut(Removal, &Path) + Send + 'static {
    let mut steps = 0;
    move |step, at| {
        if at != relative {
            return;
        }
        steps += 1;
        let name = folder.join(&relative);
        match (steps, step) {
            (1, Removal::Checked) => {
                fs::rename(&name, &found).unwrap();
                fs::rename(&theirs, &name).unwrap();
            }
            (2, Removal::Moved) => fs::create_dir(&name).unwrap(),
            _ => {}
        }
    }
}

/// PREP-AC-02 (review r3 finding 4): clearing a `View (building)/` an
/// earlier Apply left, a folder swapped in that can't go back under its
/// name stops Apply `BuildingNotCleared`, naming where it was and where it
/// is kept; it is never built over.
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
    let theirs = world.temp.path().join("theirs");
    fs::create_dir(&theirs).unwrap();
    let preview = world.preview().await;
    let hook =
        blocked_put_back(world.folder(), relative.clone(), theirs, world.temp.path().join("found"));
    let hooked = on_removal(&world.folder(), hook);
    let report = world.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    drop(hooked);
    assert!(matches!(report.stop, Some(ApplyStop::BuildingNotCleared { .. })), "{report:#?}");
    assert!(names_obstruction(&report, &relative), "{:#?}", report.failures);
    let kept = fs::read_dir(world.building().join("a"))
        .unwrap()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().starts_with(".pv-clearing-"));
    assert!(kept, "the folder swapped in stays under its hidden name");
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

/// PREP-AC-02 (review r3 finding 4): Cancel's cleanup of the new
/// `View (building)/` names a folder swapped in that can't go back under
/// its name, where it was and where it is kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_cancel_cleanup_is_reported() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let theirs = world.temp.path().join("theirs");
    fs::create_dir(&theirs).unwrap();
    let preview = world.preview().await;
    let relative = Path::new("View (building)").to_path_buf();
    let hook =
        blocked_put_back(world.folder(), relative.clone(), theirs, world.temp.path().join("found"));
    let hooked = on_removal(&world.folder(), hook);
    let control = CancelOnceBuilding::default();
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    drop(hooked);
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled), "{report:#?}");
    assert!(names_obstruction(&report, &relative), "{:#?}", report.failures);
}

/// PREP-FR-06 (review r3 finding 2): a folder put at `View/` after Apply's
/// check and before the old View moves aside is never moved aside: it is
/// back under `View/`, and Apply stops `ViewReplaced`.
#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_view_is_never_moved_aside() {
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
    let report = world.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    drop(hooked);
    assert_eq!(
        fs::read(world.view().join("theirs.txt")).unwrap(),
        b"theirs",
        "the folder put at View/ stays there"
    );
    assert!(!world.previous().exists(), "nothing was moved aside");
    assert_eq!(report.stop, Some(ApplyStop::ViewReplaced), "{report:#?}");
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
