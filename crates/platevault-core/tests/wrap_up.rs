// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! F4 Wrap up and Close (spec 065 PRJ-FR-14/15/25/30, PRJ-AC-15/21/27/31/
//! 34/43, 071 STO-FR-01/04/06/13/14; D-W43, D-W80, D-W97, D-W111, D-W112;
//! astro-plan-i1an5) on the Apply world: real files, a real catalog and a
//! stand-in OS Trash. Clean up and Trash retire only what the user reviewed
//! and ticked and never `Output/`; Close locks the Project with the
//! calibration its View used; Archive repoints the kept View and a stop while
//! Closing resumes to Archived; Duplicate takes the sessions' current pins.

#[path = "support/apply.rs"]
mod apply_support;
#[path = "support/cleanup.rs"]
mod cleanup_support;

use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use apply_support::{
    catalogued, corrected, digest, world, World, DARKS, HA, HA_GAIN_0, OIII, OIII_FLATS, PROJECT,
    SEP24, SEP28,
};
use cleanup_support::{NoTrashBelow, ScopedTrash};
use platevault_core::apply::Unattended;
use platevault_core::projects::SessionToAdd;
use platevault_core::wrap_up::ArchiveControl;
use platevault_core::*;
use uuid::Uuid;

fn bin(world: &World) -> Arc<ScopedTrash> {
    ScopedTrash::new(&world.temp.path().join("bin"))
}

fn kind(error: &LibraryError) -> String {
    error.code().as_str().into()
}

/// A file the user's tool wrote under the Project folder.
fn write(world: &World, relative: &str) -> std::path::PathBuf {
    let path = world.folder().join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, relative.as_bytes()).unwrap();
    path
}

/// Proceed through Clean up and Trash with nothing ticked.
async fn skip_to_archive(world: &World, trash: &Arc<ScopedTrash>) {
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: Vec::new(),
    };
    world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let request =
        TrashRequest { project_id: world.project, digest: review.digest, ticked: Vec::new() };
    world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
}

async fn revision(world: &World) -> u64 {
    world.library.wrap_up_status(world.project).await.unwrap().desired_revision
}

/// Stops the archive after `0` more durable steps.
struct StopAfter(AtomicUsize);

impl ArchiveControl for StopAfter {
    fn interrupted(&self) -> bool {
        let left = self.0.load(Ordering::SeqCst);
        self.0.store(left.saturating_sub(1), Ordering::SeqCst);
        left == 0
    }
}

/// Pause an active archive at its next durable-step boundary so status can be read concurrently.
struct GatedArchive {
    entered: mpsc::Sender<()>,
    resume: Mutex<mpsc::Receiver<()>>,
    pause: AtomicBool,
}

impl ArchiveControl for GatedArchive {
    fn interrupted(&self) -> bool {
        if self.pause.swap(false, Ordering::SeqCst) {
            self.entered.send(()).unwrap();
            self.resume.lock().unwrap().recv().unwrap();
        }
        false
    }
}

/// The empty, active `Archive-T7` captures location, canonical.
async fn archive_location(world: &World) -> (Location, std::path::PathBuf) {
    let root = world.temp.path().join("Archive-T7");
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let location = world
        .library
        .register_location(
            NativePath::from_path(&root),
            "Archive-T7".into(),
            LocationRole::Captures,
        )
        .await
        .unwrap();
    (location, root)
}

/// STO-FR-01/04, RES-FR-06: Clean up offers the View's copies ticked and
/// nothing of `Output/` or `Processing/`; only the confirmed row goes, to
/// the OS Trash after its original re-verifies, and everything else stays.
#[tokio::test]
async fn clean_up_retires_only_the_reviewed_rows_and_never_output() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let output = write(&world, "Output/NGC7000_final.xisf");
    let processing = write(&world, "Processing/WBPP/master/masterLight_Ha.xisf");
    let trash = bin(&world);

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert!(review.entries.len() > 1, "{review:#?}");
    assert!(review.entries.iter().all(|entry| entry.preselected), "Copies are ticked");
    assert!(review.entries.iter().all(|entry| entry.path.display().starts_with("View")));
    let request = |selected: Vec<NativePath>| CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected,
    };
    let stray = request(vec![NativePath::from_path(Path::new("Output/NGC7000_final.xisf"))]);
    let refused = world.library.clean_up(&stray, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input", "{refused}");

    let chosen = review.entries[0].path.clone();
    let report =
        world.library.clean_up(&request(vec![chosen.clone()]), trash.dyn_trash()).await.unwrap();
    assert_eq!(report.results.len(), 1, "{report:#?}");
    assert_eq!(report.results[0].outcome, CleanUpOutcome::Trashed);
    assert_eq!(
        (report.record.step, report.record.outcome),
        (WrapUpStep::CleanUp, WrapUpOutcome::Finished)
    );
    assert!(!report.view_removed);
    assert_eq!(trash.moved(), [world.folder().join(chosen.to_path_buf().unwrap())]);
    for entry in &review.entries[1..] {
        assert!(
            world.folder().join(entry.path.to_path_buf().unwrap()).exists(),
            "unticked rows stay"
        );
    }
    assert!(output.exists() && processing.exists(), "Output/ and Processing/ are never touched");
    assert!(world.light(HA[0]).exists(), "originals are never Clean up's");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.current, Some(WrapUpStep::Trash));
}
/// STO-FR-02: each Clean up row names the other open Projects that still
/// reference its original, by name, and the retained original the catalogue
/// records for it. A referenced copy is not preselected; a leftover, which
/// has no retained original on record, says so and never claims one.
#[tokio::test]
async fn clean_up_rows_name_other_project_references_and_retained_original_evidence() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let other = catalog
        .create_project(&ProjectInput {
            name: "Sadr region".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let expected = catalog.project_desired(other.id).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: ha,
        expected: None,
        decision_revision: world
            .catalog()
            .session(ha)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(ha).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.id, expected, &adds, None).await.unwrap();
    // A file the user left unticked at the next Apply becomes a leftover.
    fs::write(world.view().join("notes.txt"), b"my notes").unwrap();
    world.bump().await;
    let preview = world.preview().await;
    world.library.apply(&World::request(&preview), &Unattended).await.unwrap();

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    // Light names repeat across nights, so a row is found by its original.
    let row = |light: &str| {
        let found = review.entries.iter().find(|entry| match &entry.retained_original {
            RetainedOriginal::OnRecord { path, .. } => {
                world.light(light).ends_with(path.to_path_buf().unwrap())
            }
            RetainedOriginal::PlacedFrom { .. } | RetainedOriginal::Missing => false,
        });
        found.unwrap_or_else(|| panic!("{light} is no row: {review:#?}")).clone()
    };
    let held = row(HA[0]);
    assert_eq!(
        held.other_projects,
        [CleanUpReference { project_id: other.id, name: "Sadr region".into() }],
        "{review:#?}"
    );
    assert!(!held.preselected, "a copy another Project references is not ticked");
    let RetainedOriginal::OnRecord { path, sha256, size_bytes, .. } = &held.retained_original
    else {
        panic!("the HA copy's original is on record: {held:#?}");
    };
    assert!(matches!(held.kind, CleanUpEntryKind::Placed { .. }), "{held:#?}");
    assert!(world.light(HA[0]).ends_with(path.to_path_buf().unwrap()), "{path:?}");
    assert_eq!(*sha256, digest(&world.light(HA[0])));
    assert_eq!(*size_bytes, fs::metadata(world.light(HA[0])).unwrap().len());

    let free = row(OIII[0]);
    assert!(free.other_projects.is_empty(), "{free:#?}");
    assert!(free.preselected, "an unreferenced copy stays ticked");
    assert!(matches!(free.retained_original, RetainedOriginal::OnRecord { .. }), "{free:#?}");

    let leftover = review
        .entries
        .iter()
        .find(|entry| matches!(entry.kind, CleanUpEntryKind::Leftover { .. }))
        .unwrap_or_else(|| panic!("the unticked note is a leftover: {review:#?}"));
    assert_eq!(leftover.retained_original, RetainedOriginal::Missing, "{leftover:#?}");
    assert!(leftover.other_projects.is_empty() && !leftover.preselected);

    // The size shown is what the leftover holds now, not what Apply saw.
    let note = world.previous().join("notes.txt");
    fs::OpenOptions::new().append(true).open(&note).unwrap().write_all(b" and more").unwrap();
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let leftover = review
        .entries
        .iter()
        .find(|entry| matches!(entry.kind, CleanUpEntryKind::Leftover { .. }))
        .unwrap();
    assert_eq!(leftover.size_bytes, fs::metadata(&note).unwrap().len(), "{leftover:#?}");
    assert_eq!(leftover.size_bytes, 17);
}

/// A second open Project on `world`'s library with its target, rig and
/// processing location, as its own [`World`]: it holds sessions and Applies.
async fn other_project(world: &World, name: &str) -> World {
    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let other = catalog
        .create_project(&ProjectInput {
            name: name.into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let parent = serde_json::to_string(&NativePath::from_path(&world.parent)).unwrap();
    let mode = serde_json::to_value(ViewMode::Copies).unwrap().as_str().unwrap().to_owned();
    world
        .sql(
            "UPDATE projects SET processing_parent = ?2, view_mode = ?3 WHERE id = ?1",
            &[&other.id.to_string(), &parent, &mode],
        )
        .await;
    World {
        temp: tempfile::tempdir().unwrap(),
        db: world.db.clone(),
        library: Arc::clone(&world.library),
        captures: world.captures.clone(),
        calibration: world.calibration.clone(),
        parent: world.parent.clone(),
        project: other.id,
        group: Uuid::new_v4(),
        rig: world.rig,
    }
}

/// The Clean up row whose original on record is `original`.
fn row_of(review: &CleanUpReview, original: &Path) -> CleanUpEntry {
    let found = review.entries.iter().find(|entry| match &entry.retained_original {
        RetainedOriginal::OnRecord { path, .. } => original.ends_with(path.to_path_buf().unwrap()),
        RetainedOriginal::PlacedFrom { .. } | RetainedOriginal::Missing => false,
    });
    found.unwrap_or_else(|| panic!("{} is no row: {review:#?}", original.display())).clone()
}

/// STO-FR-02: a calibration copy another open Project's settled pin uses is
/// referenced and never preselected, though that Project holds neither the
/// frame's session nor a View; once its pin no longer uses it and its
/// next Apply retired the copy, the previous View it left for an unrelated
/// note no longer counts.
#[tokio::test]
async fn clean_up_counts_other_projects_pins_and_only_the_previous_entries_that_remain() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let other = other_project(&world, "Sadr region").await;
    let gain_0 = world.admissible(HA_GAIN_0).await.id;
    let expected = world.catalog().project_desired(other.project).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: gain_0,
        expected: None,
        decision_revision: world
            .catalog()
            .session(gain_0)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(gain_0).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.project, expected, &adds, None).await.unwrap();
    let sadr = [CleanUpReference { project_id: other.project, name: "Sadr region".into() }];

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let dark = row_of(&review, &world.calibration_file(DARKS[0]));
    assert_eq!(dark.other_projects, sadr, "its pin uses the dark: {dark:#?}");
    assert!(!dark.preselected, "a copy another Project's pin uses is not ticked");

    // Sadr region applies, leaves a note, stops using the darks and applies
    // again: Apply retires its verified dark copy; the note keeps its
    // previous View, whose manifest still names the dark.
    let report = other.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    // `World`'s folder helpers name the first Project's folder.
    let folder = other.parent.join("Sadr region");
    fs::write(folder.join("View").join("notes.txt"), b"my notes").unwrap();
    other.pin(gain_0, "dark", &PinState::Declined { origin: DeclineOrigin::User }).await;
    other.bump().await;
    let report = other.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(
        World::tree(&folder.join("View (previous)")),
        ["notes.txt"],
        "only the note is left"
    );

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let dark = row_of(&review, &world.calibration_file(DARKS[0]));
    assert!(dark.other_projects.is_empty(), "a retired previous entry is no reference: {dark:#?}");
    assert!(dark.preselected, "{dark:#?}");
}

/// Protection is judged per pin: while another Project's flat (or bias) is
/// unresolved, so the session is unsettled, as a regroup's successor can be,
/// its unchanged dark pin still references and protects the dark copy.
#[tokio::test]
async fn an_unresolved_pin_does_not_drop_the_protection_of_a_still_pinned_one() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let other = other_project(&world, "Sadr region").await;
    let gain_0 = world.admissible(HA_GAIN_0).await.id;
    let expected = world.catalog().project_desired(other.project).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: gain_0,
        expected: None,
        decision_revision: world
            .catalog()
            .session(gain_0)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(gain_0).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.project, expected, &adds, None).await.unwrap();
    let sadr = [CleanUpReference { project_id: other.project, name: "Sadr region".into() }];

    for kinds in [&["flat"][..], &["flat", "bias"][..]] {
        for kind in kinds {
            other.pin(gain_0, kind, &PinState::Unresolved).await;
        }
        let review = world
            .library
            .clean_up_review(world.project, cleanup_support::review_trash())
            .await
            .unwrap();
        let dark = row_of(&review, &world.calibration_file(DARKS[0]));
        assert_eq!(dark.other_projects, sadr, "{kinds:?} unresolved: {dark:#?}");
        assert!(!dark.preselected, "{kinds:?} unresolved: {dark:#?}");
    }
}

/// A leftover an earlier Apply placed (an edited copy) keeps its history:
/// the original it was placed from and the Projects that still reference
/// that original, distinct from a file the user added, and never claimed
/// to still match.
#[tokio::test]
async fn a_placed_leftover_names_the_original_it_was_placed_from() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let other = other_project(&world, "Sadr region").await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let expected = world.catalog().project_desired(other.project).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: ha,
        expected: None,
        decision_revision: world
            .catalog()
            .session(ha)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(ha).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.project, expected, &adds, None).await.unwrap();
    let placed = row_of(
        &world
            .library
            .clean_up_review(world.project, cleanup_support::review_trash())
            .await
            .unwrap(),
        &world.light(HA[0]),
    );
    let edited = placed.path.relative_path().unwrap();
    fs::write(world.folder().join(&edited), b"a tool rewrote this copy's header").unwrap();
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let changed = review
        .entries
        .iter()
        .find(|entry| {
            matches!(
                entry.kind,
                CleanUpEntryKind::Leftover { reason: PreviousItemReason::ChangedCopy }
            )
        })
        .unwrap_or_else(|| panic!("the edited copy is a leftover: {review:#?}"));
    let RetainedOriginal::PlacedFrom { path, sha256, size_bytes, .. } = &changed.retained_original
    else {
        panic!("the edited copy names its original: {changed:#?}");
    };
    assert!(world.light(HA[0]).ends_with(path.to_path_buf().unwrap()), "{path:?}");
    assert_eq!(*sha256, digest(&world.light(HA[0])));
    assert_eq!(*size_bytes, fs::metadata(world.light(HA[0])).unwrap().len());
    assert_eq!(
        changed.other_projects,
        [CleanUpReference { project_id: other.project, name: "Sadr region".into() }],
        "{changed:#?}"
    );
    assert!(!changed.preselected);
}

/// Clean up removes every View copy without changing originals or work output.
#[tokio::test]
async fn clean_up_removes_every_view_copy_without_changing_originals_output_or_processing() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let output = write(&world, "Output/NGC7000_final.xisf");
    let processing = write(&world, "Processing/WBPP/master/masterLight_Ha.xisf");
    let output_before = fs::read(&output).unwrap();
    let processing_before = fs::read(&processing).unwrap();
    let originals_before = [HA[0], OIII[0]].map(|path| fs::read(world.light(path)).unwrap());
    let trash = bin(&world);

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert!(!review.entries.is_empty(), "the View has copies to remove");
    assert!(review.entries.iter().all(|entry| entry.preselected), "every Copy is ticked");
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();

    assert_eq!(report.results.len(), review.entries.len(), "every View copy was handled");
    assert!(report.results.iter().all(|result| result.outcome == CleanUpOutcome::Trashed));
    assert!(report.view_removed, "the emptied View is removed");
    assert!(!world.view().exists());
    assert_eq!(fs::read(&output).unwrap(), output_before, "Output stays byte-identical");
    assert_eq!(
        fs::read(&processing).unwrap(),
        processing_before,
        "Processing stays byte-identical"
    );
    assert_eq!(
        [HA[0], OIII[0]].map(|path| fs::read(world.light(path)).unwrap()),
        originals_before,
        "originals stay byte-identical",
    );
}

/// An OS Trash whose first move leaves an entry that took the path out of
/// place at `stranded`, and that counts its moves.
struct StrandingTrash {
    stranded: std::path::PathBuf,
    calls: AtomicUsize,
}

impl platevault_core::custody::trash::OsTrash for StrandingTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), platevault_core::custody::trash::MoveRefused> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        std::fs::write(&self.stranded, b"stranger").unwrap();
        Err(platevault_core::custody::trash::MoveRefused::NotPutBack {
            at: self.stranded.clone(),
            detail: format!(
                "another entry took {} and could not be put back; last known at {}",
                entry.display(),
                self.stranded.display()
            ),
        })
    }
}

/// STO-FR-18: a Project Clean up whose first entry could not put back an
/// entry that took its path keeps that entry uncertain: the reason names the
/// last known path and claims no current place, and no later entry is asked
/// to move.
#[tokio::test]
async fn clean_up_keeps_an_entry_not_put_back_uncertain_and_stops() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let stranded = world.view().join("light_001.fits.platevault-returned-1");
    let trash = Arc::new(StrandingTrash { stranded: stranded.clone(), calls: AtomicUsize::new(0) });
    let review = world.library.clean_up_review(world.project, trash.clone()).await.unwrap();
    assert!(review.entries.len() > 1, "{review:#?}");
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };

    let report = world.library.clean_up(&request, trash.clone()).await.unwrap();

    assert_eq!(trash.calls.load(Ordering::SeqCst), 1, "{report:#?}");
    let [first, rest @ ..] = report.results.as_slice() else { panic!("{report:#?}") };
    let CleanUpOutcome::Uncertain { reason: failed } = &first.outcome else {
        panic!("an entry not put back is uncertain, never kept: {report:#?}");
    };
    let reasons: Vec<&ItemReason> = rest
        .iter()
        .map(|result| match &result.outcome {
            CleanUpOutcome::Kept { reason } => reason,
            other => panic!("{other:?}: {report:#?}"),
        })
        .collect();
    assert_eq!(failed.code, ReasonCode::PutBackFailed, "{report:#?}");
    assert_eq!(failed.now_at, None, "{report:#?}");
    assert!(failed.detail.ends_with(&stranded.display().to_string()), "{report:#?}");
    assert!(!reasons.is_empty() && reasons.iter().all(|reason| reason.code == ReasonCode::Stopped));
}

/// STO-FR-04 with PREP-FR-03: Clean up moves an isolated patched copy to the
/// OS Trash once it still differs from its re-verified original only by its
/// planned header cards; one a tool rewrote stays, named.
#[tokio::test]
async fn clean_up_trashes_a_patched_copy_only_while_it_holds_its_patch() {
    let world = corrected(ViewMode::Copies).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let row = |relative: &str| {
        let name = Path::new(relative).file_name().unwrap().to_string_lossy().into_owned();
        let found = review.entries.iter().find(|entry| entry.path.display().ends_with(&name));
        found.unwrap_or_else(|| panic!("{name} is no row: {review:#?}")).path.clone()
    };
    let (sep24, sep28) = (row(SEP24), row(SEP28));
    let at = |row: &NativePath| world.folder().join(row.to_path_buf().unwrap());
    let patched = String::from_utf8_lossy(&fs::read(at(&sep24)).unwrap()).into_owned();
    assert!(patched.contains("OBJECT  = 'NGC 7000'"), "the View holds the patched copy");
    // A tool rewrites the 28 Sep copy's first card in place, keeping its size.
    let mut rewritten = fs::read(at(&sep28)).unwrap();
    rewritten[..80].copy_from_slice(format!("{:<80}", "SIMPLE  = T / rewritten").as_bytes());
    fs::write(at(&sep28), &rewritten).unwrap();

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: vec![sep24.clone(), sep28.clone()],
    };
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    let outcome = |row: &NativePath| {
        report.results.iter().find(|result| result.path == *row).map(|result| &result.outcome)
    };
    assert_eq!(outcome(&sep24), Some(&CleanUpOutcome::Trashed), "{report:#?}");
    assert!(matches!(outcome(&sep28), Some(CleanUpOutcome::Kept { .. })), "{report:#?}");
    assert_eq!(trash.moved(), [at(&sep24)]);
    assert!(at(&sep28).exists(), "the rewritten copy stays");
}

/// STO-FR-04: a View link goes only after its no-follow check proves it is
/// still the link `PlateVault` placed to its original; a link the user
/// retargeted stays, named, and nothing is ever followed.
#[tokio::test]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn symlinks_are_deleted_after_their_no_follow_check() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert!(review.entries.iter().all(|entry| !entry.preselected), "Symlinks are unticked");
    let changed = world.folder().join(review.entries[0].path.to_path_buf().unwrap());
    let elsewhere = write(&world, "elsewhere.fits");
    fs::remove_file(&changed).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &changed).unwrap();

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    assert!(matches!(report.results[0].outcome, CleanUpOutcome::Kept { .. }), "{report:#?}");
    assert!(report.results[1..].iter().all(|result| result.outcome == CleanUpOutcome::Deleted));
    assert!(fs::symlink_metadata(&changed).is_ok() && elsewhere.exists());
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "a link is deleted, not trashed");
    assert!(!report.view_removed, "the kept link holds the View");
    assert!(world.light(HA[0]).exists() && world.light(OIII[0]).exists());
}

/// STO-FR-05, STO-AC-25: Clean up reports `done of total` once at zero and
/// after every confirmed row, kept rows included, ending at the total. Two
/// of the Symlinks View's links changed (one replaced by a regular file, one
/// retargeted): the rest are deleted, the two stay and are named, and nothing
/// goes to the OS Trash. The View here holds the Apply world's links, fewer
/// than the 40 of the acceptance example; the count is not special-cased.
#[tokio::test]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn clean_up_reports_progress_for_every_row_with_two_changed_links_kept() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let total = review.entries.len();
    assert!(total > 2, "{review:#?}");
    let replaced = world.folder().join(review.entries[0].path.to_path_buf().unwrap());
    let retargeted = world.folder().join(review.entries[1].path.to_path_buf().unwrap());
    let elsewhere = write(&world, "elsewhere.fits");
    fs::remove_file(&replaced).unwrap();
    fs::write(&replaced, b"a regular file where a link was").unwrap();
    fs::remove_file(&retargeted).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &retargeted).unwrap();

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let seen = Mutex::new(Vec::new());
    let report = world
        .library
        .clean_up_with_progress(&request, trash.dyn_trash(), &|done, of| {
            seen.lock().unwrap().push((done, of));
        })
        .await
        .unwrap();

    let total = u32::try_from(total).unwrap();
    let expected: Vec<(u32, u32)> = (0..=total).map(|done| (done, total)).collect();
    assert_eq!(*seen.lock().unwrap(), expected);
    let kept: Vec<&NativePath> = report
        .results
        .iter()
        .filter(|result| matches!(result.outcome, CleanUpOutcome::Kept { .. }))
        .map(|result| &result.path)
        .collect();
    assert_eq!(kept, [&review.entries[0].path, &review.entries[1].path]);
    assert_eq!(
        report.results.iter().filter(|r| r.outcome == CleanUpOutcome::Deleted).count(),
        usize::try_from(total).unwrap() - 2
    );
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "a link is deleted, not trashed");
    assert!(replaced.is_file() && fs::symlink_metadata(&retargeted).is_ok());
}

/// STO-FR-04, J27 S7: review reports Trash support per folder with movable
/// and blocked counts, and each row the evidence execution re-verifies: a
/// copy's identity and placed digest, and a link's identity and target.
#[tokio::test]
#[cfg(unix)] // Symlinks mode places links.
async fn clean_up_review_reports_trash_support_and_entry_evidence() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert_eq!(review.locations.len(), 1, "{review:#?}");
    let view = &review.locations[0];
    assert_eq!(view.folder, NativePath::from_path(Path::new("View")));
    assert_eq!(view.support, TrashSupport::Supported);
    assert_eq!((view.movable, view.blocked), (review.entries.len(), 0));
    for entry in &review.entries {
        assert_eq!(entry.action, CleanUpAction::Trash, "{entry:#?}");
        assert!(entry.evidence.identity.is_some(), "{entry:#?}");
        let RetainedOriginal::OnRecord { sha256, .. } = &entry.retained_original else {
            panic!("{entry:#?}")
        };
        assert_eq!(
            entry.evidence.sha256.as_ref(),
            Some(sha256),
            "an unpatched copy holds its original's bytes"
        );
        assert_eq!(entry.evidence.link_target, None);
    }
    assert_eq!(review.digest.len(), 64, "a SHA-256 of the review");

    let links = world_links().await;
    let review = links
        .library
        .clean_up_review(links.project, cleanup_support::review_trash())
        .await
        .unwrap();
    for entry in &review.entries {
        assert_eq!(entry.action, CleanUpAction::Delete, "a placed link is deleted");
        assert_eq!(entry.evidence.sha256, None, "a link holds no bytes");
        let RetainedOriginal::OnRecord { path, .. } = &entry.retained_original else {
            panic!("{entry:#?}")
        };
        assert_eq!(entry.evidence.link_target.as_ref(), Some(path), "{entry:#?}");
    }
}

async fn world_links() -> World {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    world
}

/// STO-FR-04/05, J27 S10: a View on a folder with no safe OS Trash blocks
/// every copy at review, before anything moves, and preselects none. Clean
/// up then moves nothing, asks the OS for nothing and keeps each copy,
/// naming why; there is no permanent-delete fallback.
#[tokio::test]
async fn clean_up_without_safe_trash_blocks_every_copy_before_it_moves() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let scratch = NoTrashBelow::new(&world.folder());
    let review = world.library.clean_up_review(world.project, scratch.dyn_trash()).await.unwrap();
    assert_ne!(review.entries.len(), 0);
    let view = &review.locations[0];
    assert!(matches!(view.support, TrashSupport::Unsupported { .. }), "{view:#?}");
    assert_eq!((view.movable, view.blocked), (0, review.entries.len()));
    for entry in &review.entries {
        let CleanUpAction::Blocked { reason } = &entry.action else { panic!("{entry:#?}") };
        assert_eq!(reason.code, ReasonCode::TrashUnsupported, "{entry:#?}");
        assert!(!entry.preselected, "a copy the Trash can't take is never ticked");
    }

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let report = world.library.clean_up(&request, scratch.dyn_trash()).await.unwrap();
    assert_eq!(scratch.asked.load(Ordering::SeqCst), 0, "the OS Trash is never asked");
    for (entry, result) in review.entries.iter().zip(&report.results) {
        let CleanUpOutcome::Kept { reason } = &result.outcome else { panic!("{report:#?}") };
        assert_eq!(reason.code, ReasonCode::TrashUnsupported);
        assert!(world.folder().join(entry.path.to_path_buf().unwrap()).exists(), "it stays");
    }
    assert!(!report.view_removed);
}

/// STO-FR-04: Clean up runs only the review the user saw. Once a row's
/// evidence or Trash support changes, the old review's digest no longer
/// matches and Clean up refuses it, moving nothing.
#[tokio::test]
async fn clean_up_refuses_a_review_whose_trash_support_changed() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world.library.clean_up_review(world.project, trash.dyn_trash()).await.unwrap();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: vec![review.entries[0].path.clone()],
    };
    let scratch = NoTrashBelow::new(&world.folder());
    let refused = world.library.clean_up(&request, scratch.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "conflict", "{refused}");
    let stale = CleanUpRequest { digest: "0".repeat(64), ..request.clone() };
    let refused = world.library.clean_up(&stale, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "conflict", "{refused}");
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "nothing moved");
    assert!(world.folder().join(review.entries[0].path.to_path_buf().unwrap()).exists());
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    assert_eq!(report.results[0].outcome, CleanUpOutcome::Trashed, "the matching review runs");
}

/// STO-FR-04/05: Clean up runs the review the user confirmed. A copy the
/// review blocked because its Trash couldn't take it stays, named, even
/// when the Trash comes back between the review and the move.
#[tokio::test]
async fn clean_up_keeps_a_blocked_copy_when_the_trash_returns_mid_run() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let probe = cleanup_support::TrashReturns::new(&world.temp.path().join("probe"), 1_000);
    let review = world.library.clean_up_review(world.project, probe.dyn_trash()).await.unwrap();
    let checks = 1_000 - probe.unsupported.load(Ordering::SeqCst);
    assert!(review
        .entries
        .iter()
        .all(|entry| matches!(entry.action, CleanUpAction::Blocked { .. })));
    // The run's own review sees no Trash; every check after it does.
    let trash = cleanup_support::TrashReturns::new(&world.temp.path().join("bin"), checks);
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    assert_eq!(trash.bin.moved(), Vec::<std::path::PathBuf>::new(), "{report:#?}");
    for (entry, result) in review.entries.iter().zip(&report.results) {
        let CleanUpOutcome::Kept { reason } = &result.outcome else { panic!("{report:#?}") };
        assert_eq!(reason.code, ReasonCode::TrashUnsupported, "{report:#?}");
        assert!(world.folder().join(entry.path.to_path_buf().unwrap()).exists(), "it stays");
    }
}

/// STO-FR-02/04: consent covers the other-Project warnings the user saw.
/// Once another open Project starts referencing a ticked copy's original,
/// the old review no longer matches and Clean up moves nothing.
#[tokio::test]
async fn clean_up_refuses_a_review_once_another_project_references_a_copy() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world.library.clean_up_review(world.project, trash.dyn_trash()).await.unwrap();
    let held = review
        .entries
        .iter()
        .find(|entry| match &entry.retained_original {
            RetainedOriginal::OnRecord { path, .. } => {
                world.light(HA[0]).ends_with(path.to_path_buf().unwrap())
            }
            RetainedOriginal::PlacedFrom { .. } | RetainedOriginal::Missing => false,
        })
        .unwrap_or_else(|| panic!("{review:#?}"));
    assert!(held.preselected && held.other_projects.is_empty(), "{held:#?}");

    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let other = catalog
        .create_project(&ProjectInput {
            name: "Sadr region".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let expected = catalog.project_desired(other.id).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: ha,
        expected: None,
        decision_revision: world
            .catalog()
            .session(ha)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(ha).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.id, expected, &adds, None).await.unwrap();

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: vec![held.path.clone()],
    };
    let refused = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "conflict", "{refused}");
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "nothing moved");
    assert!(world.folder().join(held.path.to_path_buf().unwrap()).exists());
}

/// Consent given for one Project never executes against another: two
/// Projects whose empty reviews share revision and generation still differ
/// in digest, so executing A's review for B conflicts and leaves B as it was.
#[tokio::test]
async fn clean_up_consent_for_one_project_conflicts_for_another() {
    let world = world(ViewMode::Copies).await;
    let trash = bin(&world);
    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let mut ids = Vec::new();
    for name in ["Twin A", "Twin B"] {
        let input = ProjectInput {
            name: name.into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        };
        ids.push(catalog.create_project(&input).await.unwrap().id);
    }
    let (a, b) = (ids[0], ids[1]);
    let review_a = world.library.clean_up_review(a, trash.dyn_trash()).await.unwrap();
    let review_b = world.library.clean_up_review(b, trash.dyn_trash()).await.unwrap();
    assert!(review_a.entries.is_empty() && review_b.entries.is_empty());
    assert_eq!(review_a.desired_revision, review_b.desired_revision);
    assert_eq!(review_a.generation, review_b.generation);
    let before = catalog.project_desired(b).await.unwrap().revision;

    let request = CleanUpRequest {
        project_id: b,
        desired_revision: review_a.desired_revision,
        generation: review_a.generation,
        digest: review_a.digest.clone(),
        selected: Vec::new(),
    };
    let refused = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "conflict", "{refused}");
    assert_eq!(catalog.project_desired(b).await.unwrap().revision, before);
    let again = world.library.clean_up_review(b, trash.dyn_trash()).await.unwrap();
    assert_eq!(again.digest, review_b.digest, "B's review is unchanged");
}

/// STO-FR-04/05: a copy Clean up could never prove, here one with no
/// identity recorded when it was written, is blocked at review, named,
/// unticked and never counted as movable.
#[tokio::test]
async fn clean_up_review_blocks_a_copy_it_can_never_prove() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let project = world.project.to_string();
    // A built View's entries are fixed; lift that guard to record the copy
    // as one written without an identity.
    world.sql("DROP TRIGGER view_manifest_entries_built_update", &[]).await;
    world
        .sql(
            "UPDATE view_manifest_entries SET entry = json_set(entry, '$.written', json('null')) \
             WHERE project_id = ?1 AND seq = \
             (SELECT MIN(seq) FROM view_manifest_entries WHERE project_id = ?1)",
            &[&project],
        )
        .await;
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let unproven: Vec<_> = review
        .entries
        .iter()
        .filter(|entry| matches!(entry.action, CleanUpAction::Blocked { .. }))
        .collect();
    assert_eq!(unproven.len(), 1, "{review:#?}");
    let CleanUpAction::Blocked { reason } = &unproven[0].action else { unreachable!() };
    assert_eq!(reason.code, ReasonCode::KeptCopyUnproven, "{reason:#?}");
    assert!(!unproven[0].preselected, "an unprovable copy is never ticked");
    let view = &review.locations[0];
    assert_eq!((view.movable, view.blocked), (review.entries.len() - 1, 1), "{view:#?}");
}

/// STO-AC-04: a copy whose original no longer verifies holds the last good
/// bytes, so review holds it back with why and never ticks it. Exactly one
/// row is blocked, with `KeptCopyUnproven`.
async fn assert_one_copy_held_back(world: &World) -> String {
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let held: Vec<_> = review
        .entries
        .iter()
        .filter(|entry| matches!(entry.action, CleanUpAction::Blocked { .. }))
        .collect();
    assert_eq!(held.len(), 1, "{review:#?}");
    let CleanUpAction::Blocked { reason } = &held[0].action else { unreachable!() };
    assert_eq!(reason.code, ReasonCode::KeptCopyUnproven, "{reason:#?}");
    assert!(!held[0].preselected, "a copy holding the last good bytes is never ticked");
    let view = &review.locations[0];
    assert_eq!((view.movable, view.blocked), (review.entries.len() - 1, 1), "{view:#?}");
    reason.detail.clone()
}

/// STO-AC-04: with every original intact, every copy is offered.
#[tokio::test]
async fn clean_up_review_offers_every_copy_while_originals_are_unchanged() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert!(review.entries.iter().all(|entry| entry.action == CleanUpAction::Trash), "{review:#?}");
}

/// STO-AC-04: a copy whose original was deleted on disk before review holds
/// the last bytes, so review holds it back with why and never ticks it.
#[tokio::test]
async fn clean_up_review_blocks_a_copy_whose_original_is_gone_from_disk() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    fs::remove_file(world.light(OIII[0])).unwrap();
    assert_one_copy_held_back(&world).await;
}

/// STO-AC-04: an original whose bytes changed but whose size and
/// modification time did not is not the original the copy was placed from,
/// so a size match is not enough: review holds the copy back.
#[tokio::test]
async fn clean_up_review_blocks_a_copy_whose_original_changed_at_the_same_size() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let path = world.light(OIII[0]);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut bytes = fs::read(&path).unwrap();
    let size = bytes.len();
    bytes[size / 2] ^= 0xFF;
    fs::write(&path, &bytes).unwrap();
    fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), bytes.len() as u64);
    assert_one_copy_held_back(&world).await;
}

/// STO-AC-04: an original review cannot read is unproven, not assumed fine.
#[cfg(unix)]
#[tokio::test]
async fn clean_up_review_blocks_a_copy_whose_original_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt;

    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let path = world.light(OIII[0]);
    let mode = fs::metadata(&path).unwrap().permissions().mode();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&path).is_ok() {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        eprintln!("skipped: this user reads a mode 000 file");
        return;
    }
    let detail = assert_one_copy_held_back(&world).await;
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    assert!(detail.contains("could not be verified"), "{detail}");
}

/// PRJ-FR-15, D-W43: the Trash step moves a row only when it is ticked.
/// Rejected frames stay while only the `Processing/` row is ticked, and
/// `Output/` is never offered.
#[tokio::test]
async fn trash_moves_a_row_only_when_it_is_ticked() {
    let world = world(ViewMode::Symlinks).await;
    let ha = world.session_of(&world.captures, HA[0]).await;
    world.apply().await;
    world.mark(&ha, Quality::Unusable).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: Vec::new(),
    };
    world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    let output = write(&world, "Output/NGC7000_final.xisf");
    let intermediate = write(&world, "Processing/WBPP/registered/Light_001_r.xisf");

    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let rejected = &review.groups[0];
    assert_eq!(rejected.group, TrashGroup::RejectedFrames);
    assert_eq!(rejected.items.len(), 2, "{review:#?}");
    let processing = &review.groups[1];
    let offered: Vec<&NativePath> = processing.items.iter().flat_map(|item| &item.files).collect();
    assert_eq!(offered, [&NativePath::from_path(&intermediate)], "Output/ is never offered");

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest.clone(),
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let report = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
    assert_eq!(report.moved, [NativePath::from_path(&intermediate)], "{report:#?}");
    assert_eq!(
        (report.record.step, report.record.outcome),
        (WrapUpStep::Trash, WrapUpOutcome::Finished)
    );
    assert!(world.light(HA[0]).exists() && world.light(HA[1]).exists(), "the unticked row stays");
    assert!(output.exists());
    let assets = world.library.catalog().session(ha.id).await.unwrap().assets;
    assert!(assets.iter().all(|asset| asset.availability != Availability::Trashed));
}

/// A Project whose `Processing/WBPP/master/` holds a generated flat master
/// the user adopted into the calibration library (`masters/masterFlat_Ha.fit`).
/// Returns the source in `Processing/` and its offer, read adopted.
/// Unix only, as are the tests that use it: master adoption refuses on any
/// other platform (`contained_write::require_supported`), since only Unix
/// syncs the folder after a no-replace install.
#[cfg(unix)]
async fn adopted_master() -> (World, std::path::PathBuf, ProcessingMasterOffer) {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let processing_root = world.folder().join("Processing");
    let source_relative = "WBPP/master/masterFlat_Ha.fit";
    let source = processing_root.join(source_relative);
    let mut metadata = apply_support::meta("FLAT", Some("Ha"), 2.0, 100.0, "2026-10-12");
    metadata.stack_count = Some(30);
    let bytes = apply_support::frame(
        source_relative,
        true,
        &["IMAGETYP= 'FLAT    '", "FILTER  = 'Ha      '", "STACKCNT=                   30"],
    );
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, &bytes).unwrap();
    let location = world
        .library
        .register_location(
            NativePath::from_path(&processing_root),
            "NGC 7000 Processing".into(),
            LocationRole::Results,
        )
        .await
        .unwrap();
    apply_support::scan_files(
        &world.library,
        &location,
        &processing_root,
        &[(source_relative.into(), metadata, bytes)],
    )
    .await;
    let asset = world
        .catalog()
        .location_assets(location.id)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display() == source_relative)
        .unwrap();
    let digest = apply_support::digest(&source);
    let offer = world
        .catalog()
        .offer_processing_master(
            world.project,
            &NativePath::from_path(Path::new("WBPP/master/masterFlat_Ha.fit")),
            &digest,
            &Classification {
                kind: InputKind::Flat,
                master: Some(MasterEvidence {
                    basis: MasterBasis::HeaderStackCount,
                    stack_count: Some(30),
                    detector: "test".into(),
                }),
            },
            None,
        )
        .await
        .unwrap()
        .unwrap();
    fs::create_dir_all(world.calibration.path.to_path_buf().unwrap().join("masters")).unwrap();
    let adoption = world
        .library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination {
                location_id: world.calibration.id,
                relative_path: NativePath::from_path(Path::new("masters/masterFlat_Ha.fit")),
            },
        )
        .await
        .unwrap();
    let adopted = world.library.calibration_adopt(adoption.id, adoption.revision).await.unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_eq!(offer.sha256, digest);
    let offer = world.catalog().processing_master_offer(offer.id).await.unwrap();
    assert_eq!(offer.state, MasterOfferState::Adopted);
    (world, source, offer)
}

/// [`adopted_master`] at the Trash step.
#[cfg(unix)]
async fn adopted_master_at_trash() -> (World, std::path::PathBuf) {
    let (world, source, _) = Box::pin(adopted_master()).await;
    let cleanup = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    world
        .library
        .clean_up(
            &CleanUpRequest {
                project_id: world.project,
                desired_revision: cleanup.desired_revision,
                generation: cleanup.generation,
                digest: cleanup.digest.clone(),
                selected: Vec::new(),
            },
            bin(&world).dyn_trash(),
        )
        .await
        .unwrap();
    (world, source)
}

/// CAL-FR-06: the Output step's Hide and Restore are for a generated offer
/// only; an adopted master's offer is neither hidden nor restored, and stays
/// adopted.
#[cfg(unix)]
#[tokio::test]
async fn an_adopted_master_offer_is_neither_hidden_nor_restored() {
    let (world, _, offer) = Box::pin(adopted_master()).await;

    let hidden = world.library.dismiss_processing_master(offer.id, &offer.sha256).await;
    assert_eq!(hidden.unwrap_err().code(), LibraryErrorCode::InvalidInput);
    let restored = world.library.restore_processing_master(offer.id, &offer.sha256).await;
    assert_eq!(restored.unwrap_err().code(), LibraryErrorCode::InvalidInput);
    let offer = world.catalog().processing_master_offer(offer.id).await.unwrap();
    assert_eq!(offer.state, MasterOfferState::Adopted);
}

/// The kept library copy of [`adopted_master_at_trash`].
#[cfg(unix)]
fn adopted_copy(world: &World) -> NativePath {
    NativePath::from_path(
        &world.calibration.path.to_path_buf().unwrap().join("masters/masterFlat_Ha.fit"),
    )
}

/// PRJ-AC-28, D-W70/D-W80/D-W97/D-W98: an adopted master's generated source
/// is listed as a verified duplicate of its retained Calibration copy.
#[tokio::test]
#[cfg(unix)] // Adopts a master, which only Unix supports.
async fn trash_offers_an_adopted_master_source_as_a_duplicate_and_never_output() {
    let (world, source) = Box::pin(adopted_master_at_trash()).await;
    let source_native = NativePath::from_path(&source);
    let output = write(&world, "Output/NGC7000_final.xisf");
    let registered = write(&world, "Processing/WBPP/registered/r_Ha_0001.xisf");
    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();
    let processing_group =
        review.groups.iter().find(|group| group.group == TrashGroup::ProcessingFiles).unwrap();
    let duplicate =
        processing_group.items.iter().find(|item| item.files == [source_native.clone()]).unwrap();
    assert_eq!(
        duplicate.kept,
        Some(adopted_copy(&world)),
        "processing group: {processing_group:#?}"
    );
    assert!(!review
        .groups
        .iter()
        .find(|group| group.group == TrashGroup::DuplicateCopies)
        .unwrap()
        .items
        .iter()
        .any(|item| item.files.contains(&source_native)));
    assert!(review.protected_masters.is_empty(), "adopted sources are not protected");
    assert!(output.exists());
    assert!(processing_group
        .items
        .iter()
        .all(|item| !item.files.iter().any(|path| path.display().contains("Output"))));
    let intermediate = processing_group
        .items
        .iter()
        .find(|item| item.files == [NativePath::from_path(&registered)])
        .unwrap();
    assert_eq!(intermediate.kept, None, "an intermediate names no kept copy");
    assert_eq!(processing_group.items.len(), 2, "the source counts in N: {review:#?}");
    let trash = bin(&world);
    let report = world
        .library
        .wrap_up_trash(
            &TrashRequest {
                project_id: world.project,
                digest: review.digest,
                ticked: vec![TrashGroup::ProcessingFiles],
            },
            trash.dyn_trash(),
        )
        .await
        .unwrap();
    assert_eq!(
        report.moved.len(),
        processing_group.items.len(),
        "all Processing files move under one confirmation: {report:#?}",
    );
    assert!(report.moved.contains(&source_native));
    assert!(!source.exists());
    assert!(!registered.exists());
    assert_eq!(fs::read(&output).unwrap(), b"Output/NGC7000_final.xisf");
    assert!(adopted_copy(&world).to_path_buf().unwrap().exists(), "the adopted copy stays");
}

/// wre19.5 review: two byte-identical copies of an offered master are both
/// kept out of Trash, wherever the single offer points.
#[tokio::test]
async fn trash_keeps_every_copy_of_an_offered_master() {
    let world = world(ViewMode::Copies).await;
    let first = write(&world, "Processing/WBPP/master/masterFlat_Ha.fit");
    let second = world.folder().join("Processing/WBPP/rerun/masterFlat_Ha.fit");
    fs::create_dir_all(second.parent().unwrap()).unwrap();
    fs::copy(&first, &second).unwrap();
    let classification = Classification {
        kind: InputKind::Flat,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(30),
            detector: "test".into(),
        }),
    };
    let digest = apply_support::digest(&first);
    for relative in ["WBPP/master/masterFlat_Ha.fit", "WBPP/rerun/masterFlat_Ha.fit"] {
        world
            .catalog()
            .offer_processing_master(
                world.project,
                &NativePath::from_path(Path::new(relative)),
                &digest,
                &classification,
                None,
            )
            .await
            .unwrap();
    }
    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();
    for path in [&first, &second] {
        let native = NativePath::from_path(path);
        assert!(review.protected_masters.contains(&native), "{native:?}: {review:#?}");
        assert!(
            !review
                .groups
                .iter()
                .any(|group| group.items.iter().any(|i| i.files.contains(&native))),
            "{native:?} is listed: {review:#?}"
        );
    }
}

/// PRJ-AC-28's verified duplicate is checked against the source's bytes: a
/// source rewritten after its master was adopted no longer duplicates the
/// kept copy, so it is refused by name, never offered without one.
#[tokio::test]
#[cfg(unix)] // Adopts a master, which only Unix supports.
async fn trash_refuses_an_adopted_master_source_rewritten_since_adoption() {
    let (world, source) = Box::pin(adopted_master_at_trash()).await;
    fs::OpenOptions::new().append(true).open(&source).unwrap().write_all(b"rewritten").unwrap();
    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();
    let processing_group =
        review.groups.iter().find(|group| group.group == TrashGroup::ProcessingFiles).unwrap();
    let source_native = NativePath::from_path(&source);
    assert!(processing_group.items.iter().all(|item| !item.files.contains(&source_native)));
    assert!(
        processing_group.refused.iter().any(|refusal| refusal.path == source_native
            && refusal.reason.code == ReasonCode::SourceDrift),
        "{processing_group:#?}"
    );
}

/// PRJ-FR-25, PRJ-AC-34, PRJ-AC-43: Close freezes the applied basis with the
/// calibration each night used and locks the Project: a later reassignment
/// leaves the snapshot alone, nothing applies, nothing reopens. Duplicate
/// takes the sessions' current pins, not the snapshot's.
#[tokio::test]
async fn close_locks_with_its_calibration_and_duplicate_takes_current_pins() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let installed =
        world.library.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();

    assert_eq!(report.lifecycle, ProjectLifecycle::Closed);
    assert_eq!(report.snapshot.applied_generation, Some(installed.generation));
    assert_eq!(report.snapshot.basis, installed.basis, "the snapshot is what the View used");
    let ha = world.session_of(&world.captures, HA[0]).await;
    let frozen_flat = |basis: &ProjectBasis| {
        basis
            .groups
            .iter()
            .flat_map(|group| &group.sessions)
            .find(|session| session.session_id == ha.id)
            .map(|session| session.calibration.flat.clone())
            .unwrap()
    };
    let before = frozen_flat(&report.snapshot.basis);

    world.pin(ha.id, "flat", &world.raw_set(OIII_FLATS[0], "2026-10-13").await).await;
    let snapshot = world.library.closed_snapshot(world.project).await.unwrap().unwrap();
    assert_eq!(snapshot, report.snapshot, "a reassignment never changes a Closed Project");
    let pending = world.library.catalog().project_pending_changes(world.project).await.unwrap();
    assert_eq!(pending, Vec::<PendingChange>::new(), "Library changes never touch it");
    let locked = world
        .library
        .apply_preview(world.project)
        .await
        .map_or(true, |preview| !preview.blockers.is_empty());
    assert!(locked, "a Closed Project takes no Apply");
    assert!(world.view().exists(), "the kept View stays");
    let reopen =
        world.library.reopen_wrap_up_step(world.project, WrapUpStep::Archive).await.unwrap_err();
    assert_eq!(kind(&reopen), "invalid_input");

    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let duplicate = world
        .library
        .duplicate_project(&DuplicateRequest {
            project_id: world.project,
            name: "NGC 7000 · 2".into(),
            sessions: vec![ha.id, oiii.id],
            goals: true,
            notes: true,
            settings: true,
        })
        .await
        .unwrap();
    let inputs = world.library.catalog().apply_inputs(duplicate.id).await.unwrap();
    assert!(inputs.installed.is_none(), "no View and no file until its first Apply");
    let now = frozen_flat(&inputs.basis);
    assert_ne!(now, before, "the duplicate uses the current pin");
    assert_eq!(frozen_flat(&snapshot.basis), before, "the original keeps its snapshot");
}

/// PRJ-FR-25, PRJ-AC-34: a Closed Project reads the goals recorded at Close.
/// A later Library rejection or calibration reassignment changes neither its
/// numbers nor its pending changes; an open Project stays live.
#[tokio::test]
async fn a_closed_project_reads_its_goals_frozen_at_close() {
    let world = world(ViewMode::Symlinks).await;
    let project = world.catalog().project(world.project).await.unwrap();
    let goals = [GoalInput {
        target_id: project.subjects[0].target_id,
        group_id: None,
        goal: GoalSpec::FrameCount {
            channel: Some("Ha".into()),
            goal_frames: 1_000,
            quality_bars: Vec::new(),
        },
    }];
    world.catalog().set_project_goals(project.id, project.revision, &goals).await.unwrap();
    world.apply().await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let frozen = report.snapshot.goals.clone();
    assert!(frozen[0].in_project.frames > 0, "{frozen:#?}");

    let ha = world.session_of(&world.captures, HA[0]).await;
    world.mark(&ha, Quality::Unusable).await;
    world.pin(ha.id, "flat", &world.raw_set(OIII_FLATS[0], "2026-10-13").await).await;

    let progress = world.library.project_progress(world.project).await.unwrap();
    assert_eq!(progress.goals, frozen, "a Closed Project keeps the goals of its Close");
    let pending = world.library.catalog().project_pending_changes(world.project).await.unwrap();
    assert_eq!(pending, Vec::<PendingChange>::new(), "Library changes never touch it");

    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let open = world
        .library
        .duplicate_project(&DuplicateRequest {
            project_id: world.project,
            name: "NGC 7000 · 2".into(),
            sessions: vec![ha.id, oiii.id],
            goals: true,
            notes: true,
            settings: true,
        })
        .await
        .unwrap();
    let live = world.library.project_progress(open.id).await.unwrap();
    assert!(
        live.goals[0].in_project.frames < frozen[0].in_project.frames,
        "an open Project counts live: {live:#?}"
    );
}

/// STO-FR-06/13, D-W111, PRJ-AC-31: Close with Archive moves the sessions'
/// files to the archive, repoints the kept View's links to the verified
/// copies and records it beside the frozen manifest; the snapshot, sessions
/// and Wrap up record stay. A stop while Closing leaves the Project locked
/// and Closing; the next start resumes it to Archived, never half-closed.
#[tokio::test]
async fn a_stopped_close_resumes_to_archived_with_its_kept_view_repointed() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    assert_eq!(review.sessions.len(), 2, "{review:#?}");
    assert!(review.sessions.iter().all(|offer| offer.kept_by.is_empty() && offer.hold.is_none()));
    assert_eq!(review.links.len(), 4, "every light link of the kept View is repointed");
    let sessions: Vec<Uuid> = review.sessions.iter().map(|offer| offer.session_id).collect();
    let desired = world.library.catalog().project_desired(world.project).await.unwrap();
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: Some(ArchiveSelection {
            destination: archive.id,
            sessions,
            digest: review.digest,
            originals: ArchiveOriginals::Trash,
        }),
    };
    let stop = StopAfter(AtomicUsize::new(9));
    let report = world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Closing, "{report:#?}");
    assert!(!report.archive.as_ref().unwrap().settled);
    let query = ProjectQuery { include_closed: true, ..ProjectQuery::default() };
    let id = world.project;
    let row = move |rows: Vec<ProjectRow>| rows.into_iter().find(|row| row.project.id == id);
    let closing = row(world.library.project_rows(&query).await.unwrap()).unwrap();
    assert_eq!(closing.project.lifecycle, ProjectLifecycle::Closing);
    assert_eq!(closing.work, None);
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(
        status.blocker,
        Some(WrapUpBlocker::NotOpen { lifecycle: ProjectLifecycle::Closing })
    );

    world.reopen().await;
    let stopped = world.library.project_close_status(world.project).await.unwrap().unwrap();
    assert_eq!(stopped, ProjectCloseStatus::Stopped { progress: report.archive.clone().unwrap() });
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    assert_eq!(settled.len(), 1);
    let progress = &settled[0];
    assert!(progress.settled, "{progress:#?}");
    assert!(progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));
    assert_eq!(progress.repointed_links.len(), 4);
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Archived);
    let archived = row(world.library.project_rows(&query).await.unwrap()).unwrap();
    assert_eq!(archived.project.lifecycle, ProjectLifecycle::Archived);
    assert_eq!(archived.work, None);
    let steps: Vec<_> = status.records.iter().map(|record| (record.step, record.outcome)).collect();
    assert_eq!(steps[2], (WrapUpStep::Archive, WrapUpOutcome::Finished));

    for link in &review.links {
        let path = link.link.to_path_buf().unwrap();
        assert!(reads_below(&path, &archive_root), "{} reads outside the archive", path.display());
        assert!(fs::read_link(&path).unwrap().exists());
    }
    assert!(!world.light(HA[0]).exists() && !world.light(OIII[0]).exists(), "originals retired");
    assert_eq!(trash.moved().len(), 4, "only the four originals went to the OS Trash");
    assert_eq!(
        world.library.closed_snapshot(world.project).await.unwrap().unwrap(),
        report.snapshot
    );
    let after = world.library.catalog().project_desired(world.project).await.unwrap();
    assert_eq!(after.sessions, desired.sessions, "archiving changes no Project's sessions");
}

/// D-W174: Archive keeping the originals copies and verifies each file,
/// moves its catalog record and every kept-View link to the copy, and
/// leaves the original where it is with its bytes; nothing goes to the OS
/// Trash. The choice is durable: a stop resumes it as Keep.
#[tokio::test]
async fn archive_keeping_originals_leaves_each_original_in_place() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let originals: Vec<(Uuid, std::path::PathBuf, Vec<u8>)> = review
        .sessions
        .iter()
        .flat_map(|offer| &offer.files)
        .map(|file| {
            let path = file.from.to_path_buf().unwrap();
            let bytes = fs::read(&path).unwrap();
            (file.asset_id, path, bytes)
        })
        .collect();
    assert_eq!(originals.len(), 4, "{review:#?}");
    let request = close_all_with(&world, &archive, &review, ArchiveOriginals::Keep).await;

    let stop = StopAfter(AtomicUsize::new(9));
    let report = world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Closing, "{report:#?}");
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    assert_eq!(settled.len(), 1);
    let progress = &settled[0];
    assert!(progress.settled, "{progress:#?}");
    assert!(progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));
    assert!(progress.moves.iter().all(|step| step.repointed && step.reason.is_none()));
    assert_eq!(progress.repointed_links.len(), 4);
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Archived);

    assert!(trash.moved().is_empty(), "no original went to the OS Trash");
    for (asset, path, bytes) in &originals {
        assert_eq!(&fs::read(path).unwrap(), bytes, "{} stays as it was", path.display());
        assert!(!catalogued_at_source(&world, *asset).await, "the record moved to the copy");
    }
    let archived = world.catalog().location_assets(archive.id).await.unwrap();
    for (asset, _, bytes) in &originals {
        let record = archived.iter().find(|record| record.id == *asset).expect("catalogued");
        let copy = archive_root.join(record.relative_path.relative_path().unwrap());
        assert_eq!(&fs::read(copy).unwrap(), bytes, "the archive copy holds the bytes");
    }
    for link in &review.links {
        let path = link.link.to_path_buf().unwrap();
        assert!(reads_below(&path, &archive_root), "{} reads outside the archive", path.display());
    }
}

/// D-W174: a Keep archive journals a Copy, which settles once each copy
/// verifies, before the archive moves the file's record. Activity reads the
/// archive too: the transfer stays Running while a file is still moving, and
/// a destination refused after its copy verified is reported with its
/// reason, never as a success. The original stays catalogued and in place.
#[tokio::test]
async fn a_keep_archive_refused_after_its_copy_verified_reports_it_in_activity() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all_with(&world, &archive, &review, ArchiveOriginals::Keep).await;
    // Stops with three files archived and the last copy not yet verified.
    let stop = StopAfter(AtomicUsize::new(21));
    let report = world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    let progress = report.archive.unwrap();
    let storage = progress.storage_operation_id;
    let last = progress.moves.last().unwrap().clone();
    assert_eq!(last.outcome, None, "{progress:#?}");
    assert!(!last.repointed);
    // The last copy verifies: the journal settles, its record has not moved.
    let operation = loop {
        let operation =
            world.library.step_storage_operation(storage, trash.dyn_trash()).await.unwrap();
        if operation.state == StorageOperationState::Settled {
            break operation;
        }
    };
    assert!(operation.items.iter().all(|item| item.outcome == Some(ItemOutcome::Copied)));
    let running = activity_row(&world, storage).await;
    assert_eq!(running.status, OperationStatus::Running, "{running:#?}");
    assert_eq!(running.settled_at, None);

    // The archive disk is replaced before the record moves to the copy.
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    assert!(progress.settled, "{progress:#?}");
    let (last, archived) = progress.moves.split_last().unwrap();
    assert!(archived.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::Blocked), "{last:#?}");
    assert_eq!(
        last.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationChanged)
    );
    assert!(!last.repointed);
    assert!(catalogued_at_source(&world, last.file.asset_id).await, "the record stays");
    assert!(last.file.from.to_path_buf().unwrap().exists(), "the original stays");
    assert!(trash.moved().is_empty(), "no original went to the OS Trash");

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert!(row.settled_at.is_some());
    assert_eq!(
        row.reasons,
        vec![
            "1 of 4 items were copied and verified, but the archive did not take them: their \
             record stays on the original"
                .to_string(),
            "The archive stopped at the archive folder: it changed or is not connected".to_string(),
        ]
    );
}

/// A Keep archive stopped at `stop` steps: its journal operation and the
/// last file's move, as the stop left them.
async fn stopped_keep_archive(
    world: &World,
    archive: &Location,
    trash: &Arc<ScopedTrash>,
    stop: usize,
) -> (ArchiveReview, ArchiveProgress) {
    skip_to_archive(world, trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all_with(world, archive, &review, ArchiveOriginals::Keep).await;
    let stop = StopAfter(AtomicUsize::new(stop));
    let report = world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Closing, "{report:#?}");
    (review, report.archive.unwrap())
}

/// Review 2b, B1: Activity reads a Keep archive Running until its Close
/// settles, not only its files: one read gives the journal, the moves and
/// the Project operation. A stop after the last file archived but before
/// Close settled stays Running; once it settles, the row ends at Close.
#[tokio::test]
async fn a_keep_archive_stays_running_until_its_close_settles() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with the last record moved and every link repointed.
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 23).await;
    let storage = progress.storage_operation_id;
    let last = progress.moves.last().unwrap();
    assert!(last.repointed && last.outcome.is_none(), "{progress:#?}");
    assert_eq!(progress.repointed_links.len(), 4);
    // The process stops between the last file's settle and Close's.
    let catalog = world.catalog();
    let journal = catalog.storage_operation(storage).await.unwrap();
    let journal = if journal.state == StorageOperationState::Settled {
        journal
    } else {
        catalog.settle_storage_operation(storage).await.unwrap()
    };
    catalog
        .settle_archive_move(storage, last.seq, ArchiveMoveOutcome::Archived, None, None, None)
        .await
        .unwrap();
    let running = activity_row(&world, storage).await;
    assert_eq!(running.status, OperationStatus::Running, "{running:#?}");
    assert_eq!(running.settled_at, None);

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    assert!(progress.settled, "{progress:#?}");
    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Succeeded, "{row:#?}");
    let at = |text: &str| {
        time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).unwrap()
    };
    assert!(
        at(row.settled_at.as_deref().unwrap()) > at(&journal.updated_at),
        "the row ends when Close settled, after the copy: {row:#?} {journal:#?}"
    );
}

/// Review 2b, B2: a Keep archive refused before the last copy verified
/// counts that file once, as not landed, and still says why: the archive
/// folder changed.
#[tokio::test]
async fn a_keep_archive_refused_before_its_copy_verified_says_why() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with three files archived and the last copy not yet verified.
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 21).await;
    let storage = progress.storage_operation_id;
    assert!(!progress.moves.last().unwrap().repointed, "{progress:#?}");
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::Blocked), "{last:#?}");
    assert_eq!(
        last.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationChanged)
    );
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    assert_eq!(journal.items.last().unwrap().outcome, Some(ItemOutcome::Blocked));

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            "1 of 4 items did not land",
            "The archive stopped at the archive folder: it changed or is not connected",
        ]
    );
}

/// Review 2b, B3: a kept View link changed outside the app is named as
/// the link, never as the archive folder, which is intact.
#[cfg(unix)] // The test replaces the link with std::os::unix::fs::symlink.
#[tokio::test]
async fn a_keep_archive_refused_at_a_changed_link_names_the_link() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with the last record moved and its link not yet repointed.
    let (review, progress) = stopped_keep_archive(&world, &archive, &trash, 22).await;
    let storage = progress.storage_operation_id;
    assert!(progress.moves.last().unwrap().repointed, "{progress:#?}");
    let pending: Vec<_> = review
        .links
        .iter()
        .filter(|link| !progress.repointed_links.iter().any(|done| done.link == link.link))
        .collect();
    let [pending] = pending.as_slice() else { panic!("{pending:#?} {progress:#?}") };
    // The same target, but not the link the View recorded.
    let path = pending.link.to_path_buf().unwrap();
    let target = fs::read_link(&path).unwrap();
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{last:#?}");
    assert_eq!(
        last.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationChanged)
    );

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            "1 of 4 items were archived, but a kept View link to them could not be repaired",
            "The archive stopped at a kept View link: it changed outside PlateVault",
        ]
    );
}

/// Review 2b, B3: a recovery whose archive folder check fails after the
/// record moved names the folder and counts no link as unrepaired: no link
/// refused the file.
#[tokio::test]
async fn a_keep_archive_folder_refused_after_its_record_moved_blames_no_link() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 22).await;
    let storage = progress.storage_operation_id;
    assert!(progress.moves.last().unwrap().repointed, "{progress:#?}");
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{last:#?}");
    assert_eq!(
        last.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationChanged)
    );

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            "1 of 4 items were moved to the archive copy, but the archive stopped before it \
             finished with them",
            "The archive stopped at the archive folder: it changed or is not connected",
        ]
    );
}

/// Review 3, B1: the process stops after the journal records a folder
/// refusal and before the move's outcome and subject land. Both commit in
/// one transaction, so the restart refuses the file at the archive folder
/// again, never as a copy that changed after it verified.
#[tokio::test]
async fn a_keep_archive_folder_refusal_survives_a_stop_between_its_records() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with three files archived and the last copy not yet verified.
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 21).await;
    let storage = progress.storage_operation_id;
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    let item = journal.items.last().unwrap();
    // Its copy is written, unverified: only the move's own record can say
    // the folder refused it.
    assert!(item.written.is_some() && item.outcome.is_none(), "{item:#?}");
    replace_folder(&archive_root);
    // The move's outcome cannot be written: the process stops there.
    world
        .sql(
            "CREATE TRIGGER stop_before_move_outcome BEFORE UPDATE ON archive_moves \
             WHEN NEW.outcome IS NOT NULL BEGIN SELECT RAISE(ABORT, 'stopped'); END",
            &[],
        )
        .await;
    world.reopen().await;
    let _stopped = world.library.recover_wrap_up(trash.dyn_trash()).await;
    world.sql("DROP TRIGGER stop_before_move_outcome", &[]).await;
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::Blocked), "{last:#?}");

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            "1 of 4 items did not land",
            "The archive stopped at the archive folder: it changed or is not connected",
        ]
    );
}

/// Review 3, B2: with the registered root intact, a regular file where a
/// required subfolder belongs refuses the file at the archive folder before
/// any byte is written; it never reads as a verified copy that changed.
#[tokio::test]
async fn a_keep_archive_with_an_obstructed_subfolder_blames_the_folder() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let files: Vec<&ArchiveFile> = review.sessions.iter().flat_map(|offer| &offer.files).collect();
    let folder = files.last().unwrap().to.to_path_buf().unwrap().parent().unwrap().to_path_buf();
    assert!(folder.starts_with(&archive_root) && folder != archive_root, "{folder:?}");
    let blocked =
        files.iter().filter(|file| file.to.to_path_buf().unwrap().starts_with(&folder)).count();
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    fs::write(&folder, b"not a folder").unwrap();
    let request = close_all_with(&world, &archive, &review, ArchiveOriginals::Keep).await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let progress = report.archive.unwrap();
    assert!(progress.settled, "{progress:#?}");
    let refused: Vec<_> = progress
        .moves
        .iter()
        .filter(|step| step.outcome == Some(ArchiveMoveOutcome::Blocked))
        .collect();
    assert_eq!(refused.len(), blocked, "{progress:#?}");
    assert!(refused.iter().all(|step| step.reason.as_ref().map(|reason| reason.code)
        == Some(ReasonCode::DestinationChanged)));

    let row = activity_row(&world, progress.storage_operation_id).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            format!("{blocked} of 4 items did not land"),
            "The archive stopped at the archive folder: it changed or is not connected".into(),
        ]
    );
}

/// Review 3, B3: Sessions > Archive has no Project operation, so a Keep
/// archive ends when its last move settled, not when its last copy
/// verified, even when a restart settles the moves later.
#[tokio::test]
async fn a_sessions_keep_archive_ends_when_its_last_move_settles() {
    let mut world = world(ViewMode::Symlinks).await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    // A Closed Project holds no session.
    skip_to_archive(&world, &trash).await;
    let close = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    world.library.close_project(&close, trash.dyn_trash(), &Unattended).await.unwrap();
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let review = world.library.sessions_archive_review(&[oiii], archive.id).await.unwrap();
    let selection = ArchiveSelection {
        destination: archive.id,
        sessions: vec![oiii],
        digest: review.digest.clone(),
        originals: ArchiveOriginals::Keep,
    };
    let stop = StopAfter(AtomicUsize::new(0));
    let progress =
        world.library.sessions_archive(&selection, trash.dyn_trash(), &stop).await.unwrap();
    let storage = progress.storage_operation_id;
    assert!(!progress.settled, "{progress:#?}");
    // Every copy verifies: the journal settles while every move is open.
    let journal = loop {
        let operation =
            world.library.step_storage_operation(storage, trash.dyn_trash()).await.unwrap();
        if operation.state == StorageOperationState::Settled {
            break operation;
        }
    };
    assert!(journal.items.iter().all(|item| item.outcome == Some(ItemOutcome::Copied)));
    let running = activity_row(&world, storage).await;
    assert_eq!(running.status, OperationStatus::Running, "{running:#?}");
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    assert!(progress.settled, "{progress:#?}");
    assert!(progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));
    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Succeeded, "{row:#?}");
    let at = |text: &str| {
        time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).unwrap()
    };
    assert!(
        at(row.settled_at.as_deref().unwrap()) > at(&journal.updated_at),
        "the row ends when the last move settled, after the copies: {row:#?} {journal:#?}"
    );
}

/// A Sessions > Archive Keep of OIII's two files under `control`; the
/// Project is Closed first, so it holds no session.
async fn sessions_keep_archive(
    world: &World,
    archive: &Location,
    trash: &Arc<ScopedTrash>,
    control: &dyn ArchiveControl,
) -> ArchiveProgress {
    skip_to_archive(world, trash).await;
    let close = CloseRequest {
        project_id: world.project,
        desired_revision: revision(world).await,
        archive: None,
    };
    world.library.close_project(&close, trash.dyn_trash(), &Unattended).await.unwrap();
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let review = world.library.sessions_archive_review(&[oiii], archive.id).await.unwrap();
    let selection = ArchiveSelection {
        destination: archive.id,
        sessions: vec![oiii],
        digest: review.digest.clone(),
        originals: ArchiveOriginals::Keep,
    };
    world.library.sessions_archive(&selection, trash.dyn_trash(), control).await.unwrap()
}

/// [`sessions_keep_archive`] stopped before its first step.
async fn stopped_sessions_keep_archive(
    world: &World,
    archive: &Location,
    trash: &Arc<ScopedTrash>,
) -> Uuid {
    let stop = StopAfter(AtomicUsize::new(0));
    let progress = sessions_keep_archive(world, archive, trash, &stop).await;
    assert!(!progress.settled, "{progress:#?}");
    progress.storage_operation_id
}

/// Review 4, B1: the archive root refuses every file of a Sessions > Archive
/// Keep, which has no Project operation. The last refusal settles the
/// storage operation in its own transaction, so a stop right after it never
/// leaves the operation Running with every file settled, and a restart
/// settles it with the folder's reason.
#[tokio::test]
async fn a_sessions_keep_archive_stopped_after_its_last_refusal_settles_on_restart() {
    let mut world = world(ViewMode::Symlinks).await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    let storage = stopped_sessions_keep_archive(&world, &archive, &trash).await;
    replace_folder(&archive_root);
    // The process stops once the last refusal commits, before anything else
    // settles the storage operation.
    world
        .sql(
            "CREATE TRIGGER stop_after_last_refusal BEFORE UPDATE ON storage_operations \
             WHEN NEW.state = 'settled' BEGIN SELECT RAISE(ABORT, 'stopped'); END",
            &[],
        )
        .await;
    world.reopen().await;
    let _stopped = world.library.recover_wrap_up(trash.dyn_trash()).await;
    let progress = world.catalog().archive_run(storage).await.unwrap();
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    assert!(
        progress.moves.iter().any(|step| step.outcome.is_none())
            || journal.state == StorageOperationState::Settled,
        "every file settled while the operation stayed Running: {progress:#?} {journal:#?}"
    );
    world.sql("DROP TRIGGER stop_after_last_refusal", &[]).await;
    world.reopen().await;
    world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    assert_eq!(journal.state, StorageOperationState::Settled, "{journal:#?}");

    let row = activity_row(&world, storage).await;
    assert_ne!(row.status, OperationStatus::Running, "{row:#?}");
    assert!(
        row.reasons.iter().any(|reason| reason
            == "The archive stopped at the archive folder: it changed or is not connected"),
        "{row:#?}"
    );
}

/// Review 4, B1: an archive an older build left with every file settled
/// and its storage operation Running resumes on restart and settles.
#[tokio::test]
async fn a_keep_archive_left_running_with_every_file_settled_settles_on_restart() {
    let mut world = world(ViewMode::Symlinks).await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    let storage = stopped_sessions_keep_archive(&world, &archive, &trash).await;
    replace_folder(&archive_root);
    world.reopen().await;
    world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    // What an older build left: the moves and items settled, the operation not.
    world
        .sql(
            "UPDATE storage_operations SET state = 'running' WHERE id = ?1",
            &[&storage.to_string()],
        )
        .await;
    assert_eq!(activity_row(&world, storage).await.status, OperationStatus::Running);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    assert_eq!(settled.len(), 1, "{settled:#?}");
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    assert_eq!(journal.state, StorageOperationState::Settled, "{journal:#?}");
    assert_ne!(activity_row(&world, storage).await.status, OperationStatus::Running);
}

/// Review 4, B2: the finish time is the latest settle by time, not by
/// RFC 3339 text, whose fractional precision varies: `.12Z` sorts after
/// `.123Z` as text.
#[tokio::test]
async fn a_sessions_keep_archive_ends_at_its_latest_settle_by_time() {
    let world = world(ViewMode::Symlinks).await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    let progress = sessions_keep_archive(&world, &archive, &trash, &Unattended).await;
    let storage = progress.storage_operation_id;
    assert!(progress.settled, "{progress:#?}");
    let [first, second] = progress.moves.as_slice() else { panic!("{progress:#?}") };
    let id = storage.to_string();
    let (first, second) = (first.seq.to_string(), second.seq.to_string());
    world
        .sql(
            "UPDATE archive_move_settlements SET settled_at = '2026-01-01T05:42:00.12Z' \
             WHERE storage_operation_id = ?1 AND seq = ?2",
            &[&id, &first],
        )
        .await;
    world
        .sql(
            "UPDATE archive_move_settlements SET settled_at = '2026-01-01T05:42:00.123Z' \
             WHERE storage_operation_id = ?1 AND seq = ?2",
            &[&id, &second],
        )
        .await;
    let row = activity_row(&world, storage).await;
    assert_eq!(row.settled_at.as_deref(), Some("2026-01-01T05:42:00.123Z"), "{row:#?}");
}

/// The Activity row of the storage operation `id`.
async fn activity_row(world: &World, id: Uuid) -> ActivityOperation {
    let rows = world.catalog().activity_operations(None, 0, 100).await.unwrap();
    rows.into_iter().find(|row| row.id == id).expect("the operation is listed")
}

/// The Activity rows that record a kept-View repoint.
async fn repoint_rows(world: &World) -> Vec<ActivityOperation> {
    let rows = world.catalog().activity_operations(None, 0, 100).await.unwrap();
    rows.into_iter().filter(|row| row.kind == ActivityKind::ViewRepoint).collect()
}

/// Each reviewed link, named by its path in `world`'s View, sorted.
fn view_names(world: &World, links: &[KeptViewLink]) -> Vec<String> {
    let view = world.view();
    let mut names: Vec<String> = links
        .iter()
        .map(|link| {
            let path = link.link.to_path_buf().unwrap();
            path.strip_prefix(&view).unwrap().display().to_string()
        })
        .collect();
    names.sort();
    names
}

/// The one repoint row records `world`'s Project and names each of `links`,
/// each now reading a copy at `archive`.
async fn assert_repoint_recorded(world: &World, archive: &Location, links: &[KeptViewLink]) {
    let rows = repoint_rows(world).await;
    let [row] = rows.as_slice() else { panic!("one repoint row: {rows:#?}") };
    assert_eq!(row.status, OperationStatus::Succeeded, "{row:#?}");
    assert!(row.settled_at.is_some(), "{row:#?}");
    let subject = row.subject.as_ref().expect("the row names the Project");
    assert_eq!((subject.kind.as_str(), subject.id), ("project", Some(world.project)));
    let name = world.catalog().project(world.project).await.unwrap().name;
    assert_eq!(subject.label, name);
    let mut named: Vec<String> = row.item_outcomes.iter().map(|item| item.item.clone()).collect();
    named.sort();
    assert_eq!(named, view_names(world, links), "each repointed link is named");
    for item in &row.item_outcomes {
        assert_eq!(item.outcome, ActivityItemOutcomeKind::Succeeded, "{item:#?}");
        assert_eq!(item.location_id, archive.id, "{item:#?}");
    }
}

/// STO-FR-06, STO-AC-27: Wrap up's Close with archive repoints the kept
/// View, and Activity records the repoint for the Project, naming each link.
#[tokio::test]
async fn close_with_archive_records_each_kept_view_repoint_in_activity() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    assert_eq!(review.links.len(), 4, "{review:#?}");
    let request = close_all(&world, &archive, &review).await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived, "{report:#?}");
    assert_repoint_recorded(&world, &archive, &review.links).await;
}

/// STO-FR-06/13, STO-AC-29: Sessions > Archive of a session only a Closed
/// Project holds repoints that Project's kept View, and Activity records the
/// repoint for it, naming each link.
#[tokio::test]
async fn sessions_archive_records_each_kept_view_repoint_in_activity() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let close = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    world.library.close_project(&close, trash.dyn_trash(), &Unattended).await.unwrap();
    assert!(repoint_rows(&world).await.is_empty(), "Close without archive repoints nothing");
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let review = world.library.sessions_archive_review(&[oiii], archive.id).await.unwrap();
    assert!(!review.links.is_empty(), "{review:#?}");
    let selection = ArchiveSelection {
        destination: archive.id,
        sessions: vec![oiii],
        digest: review.digest.clone(),
        originals: ArchiveOriginals::Trash,
    };
    let progress =
        world.library.sessions_archive(&selection, trash.dyn_trash(), &Unattended).await.unwrap();
    assert!(progress.settled, "{progress:#?}");
    assert_repoint_recorded(&world, &archive, &review.links).await;
}

/// D-W174: a request without `originals` trashes them, as before.
#[test]
fn an_archive_selection_without_originals_trashes_them() {
    let selection: ArchiveSelection = serde_json::from_value(serde_json::json!({
        "destination": Uuid::nil(),
        "sessions": [],
        "digest": "",
    }))
    .unwrap();
    assert_eq!(selection.originals, ArchiveOriginals::Trash);
}

/// STO-IMP-FR-07, D-W107, D-W129: `{target}` is the session's confirmed
/// Target. A different OBJECT stays an informational label.
#[tokio::test]
async fn archive_target_folder_uses_confirmed_target_not_object() {
    let world = world(ViewMode::Copies).await;
    world.correct(HA[0], &[("object", serde_json::json!("M31"))]).await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;

    let session = world.session_of(&world.captures, HA[0]).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let offer = review.sessions.iter().find(|offer| offer.session_id == session.id).unwrap();
    let file = offer
        .files
        .iter()
        .find(|file| file.from.to_path_buf().unwrap() == world.light(HA[0]))
        .unwrap();
    assert!(
        file.to
            .to_path_buf()
            .unwrap()
            .ends_with(Path::new("NGC 7000").join("Ha/2026-10-12/light/Light_001.fits")),
        "the confirmed Target, not the M31 OBJECT label, names the archive folder: {}",
        file.to.display()
    );
}

/// D-W129: a session without a confirmed Target archives with `{target}` left
/// out (STO-IMP-FR-07, ruling 2026-12-10), even when its OBJECT label names a
/// Target.
#[tokio::test]
async fn archive_unclassified_target_leaves_target_out_not_object() {
    let world = world(ViewMode::Copies).await;
    world.correct(OIII[0], &[("object", serde_json::json!("M31"))]).await;
    let session = world.session_of(&world.captures, OIII[0]).await;
    world
        .sql(
            "UPDATE associations SET state = 'unresolved', evidence = '[]' \
             WHERE session_id = ?1 AND kind = 'target'",
            &[&session.id.to_string()],
        )
        .await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;

    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let offer = review.sessions.iter().find(|offer| offer.session_id == session.id).unwrap();
    let file = offer
        .files
        .iter()
        .find(|file| file.from.to_path_buf().unwrap() == world.light(OIII[0]))
        .unwrap();
    assert!(
        file.to
            .to_path_buf()
            .unwrap()
            .ends_with(Path::new("Archive-T7").join("OIII/2026-10-13/light/Light_001.fits")),
        "an Unclassified session leaves {{target}} out, never its M31 OBJECT label: {}",
        file.to.display()
    );
}

/// STO-FR-13, record §8 line 203 (a session an open Project holds can't be
/// selected; the F4 form of the Done archive's holder refusal): the session
/// another open Project holds stays at its path, named by that Project, and
/// Close refuses to archive it with nothing changed. The session only this
/// Project holds archives, and Storage names the transfer as this Project's
/// Wrap up archive.
#[tokio::test]
async fn archive_refuses_a_session_another_open_project_holds() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let other = catalog
        .create_project(&ProjectInput {
            name: "Sadr region".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let expected = catalog.project_desired(other.id).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: ha,
        expected: None,
        decision_revision: world
            .catalog()
            .session(ha)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(ha).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.id, expected, &adds, None).await.unwrap();
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;

    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let offer = |id: Uuid| review.sessions.iter().find(|offer| offer.session_id == id).unwrap();
    assert_eq!(offer(ha).kept_by, ["Sadr region".to_owned()], "{review:#?}");
    assert!(offer(oiii).kept_by.is_empty() && offer(oiii).hold.is_none(), "{review:#?}");
    assert_eq!(review.empty_reason, None, "OIII can move");
    let close = |sessions: Vec<Uuid>, desired_revision: u64| CloseRequest {
        project_id: world.project,
        desired_revision,
        archive: Some(ArchiveSelection {
            destination: archive.id,
            sessions,
            digest: review.digest.clone(),
            originals: ArchiveOriginals::Trash,
        }),
    };

    let refused = world
        .library
        .close_project(
            &close(vec![ha, oiii], revision(&world).await),
            trash.dyn_trash(),
            &Unattended,
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&refused), "invalid_input", "{refused}");
    assert!(refused.to_string().contains("Sadr region holds it"), "{refused}");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Open);
    assert!(world.light(HA[0]).exists() && world.light(OIII[0]).exists(), "nothing moved");
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "nothing went to the OS Trash");

    let report = world
        .library
        .close_project(&close(vec![oiii], revision(&world).await), trash.dyn_trash(), &Unattended)
        .await
        .unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived, "{report:#?}");
    assert!(world.light(HA[0]).exists(), "the held session stays at its path");
    assert!(!world.light(OIII[0]).exists(), "the OIII original is retired");
    let overview = world.library.storage_overview().await.unwrap();
    let [transfer] = overview.transfers.as_slice() else {
        panic!("{:#?}", overview.transfers);
    };
    assert_eq!(
        transfer.archive,
        Some(persistence_library::ArchiveOwner::Project {
            project_id: world.project,
            project_name: PROJECT.into(),
        })
    );
    let root = NativePath::from_path(&archive_root);
    assert!(transfer
        .items
        .iter()
        .all(|item| item.destination.as_ref().is_some_and(|destination| destination.root == root)));
}

/// J12 S1/S2: Wrap up status names each lifecycle move and why Close can't
/// happen yet, and an archive review with nothing to move says why.
#[tokio::test]
async fn wrap_up_names_why_close_waits_and_why_an_archive_review_is_empty() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let close = |status: &WrapUpStatus| {
        status.transitions.iter().find(|edge| edge.to == ProjectLifecycle::Closed).cloned()
    };
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(
        close(&status).and_then(|edge| edge.refusal),
        Some(TransitionRefusal::StepOutstanding { step: WrapUpStep::CleanUp }),
        "{status:#?}"
    );
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    let edge = close(&status).unwrap();
    assert_eq!((edge.trigger, edge.refusal), (Some(TransitionTrigger::CloseProject), None));

    let (archive, _) = archive_location(&world).await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let kept = world.library.sessions_archive_review(&[ha], archive.id).await.unwrap();
    assert_eq!(
        kept.empty_reason,
        Some(ArchiveEmptyReason::NoneMovable { kept: 1, held: 0 }),
        "{kept:#?}"
    );

    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let empty = catalog
        .create_project(&ProjectInput {
            name: "Empty".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let review = world.library.wrap_up_archive_review(empty.id, archive.id).await.unwrap();
    assert!(review.sessions.is_empty(), "{review:#?}");
    assert_eq!(review.empty_reason, Some(ArchiveEmptyReason::NoSessions));
}

/// LIB-FR-18, LIB-AC-19 (astro_plan-efr8w): a frame trashed while a Closed or an
/// Archived Project held it is still listed by that Project's own member row,
/// marked Trashed; its sibling held frame is untouched. Both lifecycles close
/// through `close_project`.
#[tokio::test]
async fn a_frozen_project_lists_its_trashed_frame_marked_trashed() {
    for archive in [false, true] {
        let world = world(ViewMode::Symlinks).await;
        world.apply().await;
        let trash = bin(&world);
        skip_to_archive(&world, &trash).await;
        let request = if archive {
            let (location, _) = archive_location(&world).await;
            let review =
                world.library.wrap_up_archive_review(world.project, location.id).await.unwrap();
            close_all(&world, &location, &review).await
        } else {
            CloseRequest {
                project_id: world.project,
                desired_revision: revision(&world).await,
                archive: None,
            }
        };
        let report = world.library.close_project(&request, trash.dyn_trash(), &Unattended).await;
        let lifecycle = report.unwrap().lifecycle;
        let expected = if archive { ProjectLifecycle::Archived } else { ProjectLifecycle::Closed };
        assert_eq!(lifecycle, expected);

        let catalog = world.catalog();
        let (desired, before) =
            catalog.project_desired_and_held_frames(world.project).await.unwrap();
        let live: Vec<_> =
            before.iter().filter(|frame| frame.state == HeldFrameState::Resolved).collect();
        let [gone, kept, ..] = live.as_slice() else {
            panic!("archive={archive}: needs two live held frames: {before:#?}");
        };
        let sha256 = catalog
            .asset(gone.asset_id)
            .await
            .unwrap()
            .fingerprint
            .content_sha256
            .expect("a hashed frame");
        let frame = persistence_library::TrashedFrame { asset_id: gone.asset_id, sha256 };
        catalog.record_trashed(Uuid::new_v4(), &[frame]).await.unwrap();

        let (after_desired, after) =
            catalog.project_desired_and_held_frames(world.project).await.unwrap();
        assert_eq!(after_desired.captures, desired.captures, "archive={archive}: captures");
        let state = |id: Uuid| after.iter().find(|frame| frame.asset_id == id).map(|f| f.state);
        assert_eq!(state(gone.asset_id), Some(HeldFrameState::Trashed), "archive={archive}");
        assert_eq!(state(kept.asset_id), Some(HeldFrameState::Resolved), "archive={archive}");
        assert_eq!(after.len(), before.len(), "archive={archive}: still listed");
    }
}

/// Put a new, empty folder at `root`'s path, the old one moved beside it:
/// what a remount or a replaced folder leaves at a registered path.
fn replace_folder(root: &Path) {
    fs::rename(root, root.with_file_name("Archive-T7 (old)")).unwrap();
    fs::create_dir(root).unwrap();
}

/// Close with Archive of every reviewed session to `archive`, trashing the
/// originals.
async fn close_all(world: &World, archive: &Location, review: &ArchiveReview) -> CloseRequest {
    close_all_with(world, archive, review, ArchiveOriginals::Trash).await
}

/// Close with Archive of every reviewed session to `archive`.
async fn close_all_with(
    world: &World,
    archive: &Location,
    review: &ArchiveReview,
    originals: ArchiveOriginals,
) -> CloseRequest {
    CloseRequest {
        project_id: world.project,
        desired_revision: revision(world).await,
        archive: Some(ArchiveSelection {
            destination: archive.id,
            sessions: review.sessions.iter().map(|offer| offer.session_id).collect(),
            digest: review.digest.clone(),
            originals,
        }),
    }
}

/// Whether the catalog still records `asset` at the captures location.
async fn catalogued_at_source(world: &World, asset: Uuid) -> bool {
    let assets = world.catalog().location_assets(world.captures.id).await.unwrap();
    assets.iter().any(|record| record.id == asset)
}

/// Every kept-View link of the review still reads a captures original.
fn links_read_originals(world: &World, review: &ArchiveReview) {
    let captures = world.captures.path.to_path_buf().unwrap();
    for link in &review.links {
        let path = link.link.to_path_buf().unwrap();
        assert!(reads_below(&path, &captures), "{} reads outside captures", path.display());
    }
}

/// A Close/archive's read state is durable and includes its per-file report.
#[tokio::test]
async fn close_status_reads_durable_archive_progress_before_and_after_restart() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;

    let (entered, wait_for_release) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let gated = Arc::new(GatedArchive {
        entered,
        resume: Mutex::new(resume),
        pause: AtomicBool::new(true),
    });
    let library = Arc::clone(&world.library);
    let worker_trash = trash.clone();
    let worker_control = gated.clone();
    drop(gated);
    let close = thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(
            library.close_project(&request, worker_trash.dyn_trash(), worker_control.as_ref()),
        )
    });
    match wait_for_release.recv_timeout(Duration::from_secs(120)) {
        Ok(()) => {}
        // The gate is dropped only when close ended without reaching it: name why.
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let ended = close.join().expect("close thread panicked");
            panic!("close ended before the archive gate opened: {ended:#?}");
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            panic!(
                "archive never reached its first durable step in 120s; close finished: {}",
                close.is_finished()
            )
        }
    }

    let running = world.library.project_close_status(world.project).await.unwrap().unwrap();
    let ProjectCloseStatus::Running { progress } = running else { panic!("{running:#?}") };
    assert!(!progress.settled);
    assert_eq!(progress.moves.len(), 4);
    assert!(progress.moves.iter().all(|step| step.outcome.is_none()));

    release.send(()).unwrap();
    let report = close.join().unwrap().unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived);
    let settled = world.library.project_close_status(world.project).await.unwrap().unwrap();
    let ProjectCloseStatus::Settled { report } = settled else { panic!("{settled:#?}") };
    assert!(report.settled);
    assert_eq!(report.moves.len(), 4);
    assert!(report.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));

    // Reopening the Library must recover this report from the catalog/journal,
    // rather than the process-local archive run registry.
    world.reopen().await;
    let reopened = world.library.project_close_status(world.project).await.unwrap().unwrap();
    assert_eq!(reopened, ProjectCloseStatus::Settled { report });
}

/// Whether the link at `path` reads an entry below `root`, compared in the
/// form that names one entry exactly: Windows reports a target in its plain
/// spelling though the roots are canonical `\\?\` paths there.
fn reads_below(path: &Path, root: &Path) -> bool {
    let target = fs::read_link(path).unwrap();
    fs_pathsafe::long_path(&target).starts_with(fs_pathsafe::long_path(root))
}

/// STO-FR-06/07 (C5): a folder replaced at the destination's path is not
/// the registered location. Close refuses the reviewed archive before
/// anything is written, and a fresh review holds every session on it.
#[tokio::test]
async fn archive_refuses_a_destination_folder_replaced_at_its_path() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    assert!(review.sessions.iter().all(|offer| offer.hold.is_none()), "{review:#?}");
    assert_eq!(review.destination_refusal, None);
    let check = &review.destination_check;
    assert_eq!(check.identity_matches, Some(true), "{check:#?}");
    assert_eq!(check.writability, Writability::Writable);
    assert!(check.free_bytes.is_some_and(|free| free > 0), "{check:#?}");
    replace_folder(&archive_root);

    let request = close_all(&world, &archive, &review).await;
    let refused =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap_err();
    assert!(matches!(refused, LibraryError::Conflict { .. }), "{refused}");
    assert_eq!(World::tree(&archive_root), Vec::<String>::new(), "nothing is written");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Open);
    assert!(world.light(HA[0]).exists() && world.light(OIII[0]).exists(), "nothing moved");
    links_read_originals(&world, &review);

    let again = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let refusal = again.destination_refusal.as_ref().expect("the destination refuses");
    assert_eq!(refusal.code, ReasonCode::DestinationChanged, "{again:#?}");
    assert_eq!(again.destination_check.identity_matches, Some(false));
    assert_eq!(again.destination_check.free_bytes, None, "an impostor's free space is not read");
    assert!(again.sessions.iter().all(|offer| offer.hold.is_none()), "{again:#?}");
    assert!(again.links.is_empty(), "nothing is repointed: {again:#?}");
}

/// STO-FR-06 (astro_plan-rdq5a): an online destination that can't be
/// written names its own refusal; a session's naming error stays that
/// session's hold, and Close refuses before anything moves.
#[cfg(unix)]
#[tokio::test]
async fn archive_review_names_an_unwritable_destination_beside_a_naming_error() {
    use std::os::unix::fs::PermissionsExt as _;
    let world = world(ViewMode::Copies).await;
    let named = world.session_of(&world.captures, OIII[0]).await.id;
    let asset = world.asset_at(&world.captures, OIII[0]).await.id.to_string();
    // A frame with no frame-type header can't be laid out by a template.
    world
        .sql(
            "UPDATE assets SET effective = json_remove(effective, '$.imageType') WHERE id = ?1",
            &[&asset],
        )
        .await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    fs::set_permissions(&archive_root, fs::Permissions::from_mode(0o555)).unwrap();
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await;
    let request = match &review {
        Ok(review) => Some(close_all(&world, &archive, review).await),
        Err(_) => None,
    };
    let refused = match &request {
        Some(request) => {
            Some(world.library.close_project(request, trash.dyn_trash(), &Unattended).await)
        }
        None => None,
    };
    fs::set_permissions(&archive_root, fs::Permissions::from_mode(0o755)).unwrap();
    let review = review.unwrap();

    let refusal = review.destination_refusal.as_ref().expect("the destination refuses");
    assert_eq!(refusal.code, ReasonCode::WriteFailed, "{review:#?}");
    assert!(refusal.detail.contains("not writable"), "{refusal:#?}");
    assert_eq!(review.destination_check.identity_matches, Some(true));
    assert!(
        matches!(review.destination_check.writability, Writability::NotWritable { .. }),
        "{review:#?}"
    );
    for offer in &review.sessions {
        if offer.session_id == named {
            let hold = offer.hold.as_ref().expect("the naming error holds its session");
            assert!(hold.detail.starts_with("naming: "), "{hold:#?}");
        } else {
            assert_eq!(offer.hold, None, "the destination's refusal is not a session hold");
        }
    }
    let refused = refused.unwrap().unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused}");
    assert_eq!(World::tree(&archive_root), Vec::<String>::new(), "nothing is written");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Open);
}

/// A frame whose value the template refuses holds only its own session; the
/// other sessions of the review stay offered.
#[tokio::test]
async fn archive_review_holds_only_the_session_whose_frame_the_template_refuses() {
    let world = world(ViewMode::Copies).await;
    let refused = world.session_of(&world.captures, OIII[0]).await.id;
    let asset = world.asset_at(&world.captures, OIII[0]).await.id.to_string();
    world
        .sql(
            "UPDATE assets SET effective = json_set(effective, '$.filter', 'CON') WHERE id = ?1",
            &[&asset],
        )
        .await;
    let (archive, _root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;

    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();

    for offer in &review.sessions {
        if offer.session_id == refused {
            let hold = offer.hold.as_ref().expect("the refused frame holds its session");
            assert!(hold.detail.starts_with("naming: "), "{hold:#?}");
        } else {
            assert_eq!(offer.hold, None, "{offer:#?}");
        }
    }
}

/// STO-FR-06/07 (C5): the destination root is checked again before each
/// write. A folder replaced while Close was stopped receives nothing: every
/// file is Blocked with its source catalogued and its links unchanged, and
/// the Project closes without an archive.
#[tokio::test]
async fn a_resumed_archive_writes_nothing_into_a_replaced_destination_folder() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let stop = StopAfter(AtomicUsize::new(1));
    let report = world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Closing, "{report:#?}");
    assert_eq!(World::tree(&archive_root), Vec::<String>::new(), "stopped before any write");
    replace_folder(&archive_root);

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    assert!(progress.settled, "{progress:#?}");
    for step in &progress.moves {
        assert_eq!(step.outcome, Some(ArchiveMoveOutcome::Blocked), "{step:#?}");
        assert_eq!(
            step.reason.as_ref().map(|reason| reason.code),
            Some(ReasonCode::DestinationChanged)
        );
        assert!(!step.repointed);
        assert!(catalogued_at_source(&world, step.file.asset_id).await, "{step:#?}");
    }
    assert_eq!(World::tree(&archive_root), Vec::<String>::new(), "nothing is written");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Closed);
    assert!(world.light(HA[0]).exists() && world.light(OIII[0]).exists(), "originals stay");
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new());
    links_read_originals(&world, &review);
}

/// STO-FR-06/07 (C6): the archive copy is hashed again through a handle
/// proven to be it before its record or any kept-View link moves. A copy
/// changed in place after its verification is refused: the original stays
/// catalogued and at its path, and every link still reads it.
#[tokio::test]
async fn a_copy_changed_after_its_verification_moves_no_record_or_link() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    // Stops with the first file installed, before its verification.
    let installed = StopAfter(AtomicUsize::new(3));
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &installed).await.unwrap();
    let progress = report.archive.unwrap();
    let first = progress.moves[0].clone();
    let operation = world
        .library
        .step_storage_operation(progress.storage_operation_id, trash.dyn_trash())
        .await
        .unwrap();
    let item = operation.items.iter().find(|item| item.seq == first.seq).unwrap();
    assert_eq!(item.phase, ItemPhase::DestinationVerified, "{item:#?}");
    // The verified copy is rewritten in place: same file, same size.
    let copy = first.file.to.to_path_buf().unwrap();
    let mut bytes = fs::read(&copy).unwrap();
    bytes[0] ^= 0xFF;
    fs::OpenOptions::new().write(true).open(&copy).unwrap().write_all(&bytes).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let step = progress.moves.iter().find(|step| step.seq == first.seq).unwrap();
    assert_eq!(step.outcome, Some(ArchiveMoveOutcome::Blocked), "{step:#?}");
    assert_eq!(
        step.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationMismatch)
    );
    assert!(!step.repointed, "the record never moved to the changed copy");
    assert!(catalogued_at_source(&world, step.file.asset_id).await, "{step:#?}");
    assert!(first.file.from.to_path_buf().unwrap().exists(), "the original stays");
    let captures = world.captures.path.to_path_buf().unwrap();
    for link in review.links.iter().filter(|link| link.asset_id == step.file.asset_id) {
        let path = link.link.to_path_buf().unwrap();
        assert!(reads_below(&path, &captures), "{} was repointed", link.link.display());
    }
    assert!(
        !progress.repointed_links.iter().any(|link| link.asset_id == step.file.asset_id),
        "{progress:#?}"
    );
}

/// STO-FR-07/08, D06 (J28 S5-S9a): the progress names each file's journal
/// phase, each kept-View link's state and the expected and observed
/// reclaim; a blocked file retries alone from its verified copy, checked
/// again, while every other file keeps its outcome.
#[tokio::test]
async fn a_blocked_archive_file_retries_alone_from_its_recorded_phase() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let installed = StopAfter(AtomicUsize::new(3));
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &installed).await.unwrap();
    let progress = report.archive.unwrap();
    let expected: u64 = progress.moves.iter().map(|step| step.file.size_bytes).sum();
    assert_eq!(progress.expected_reclaim_bytes, expected, "{progress:#?}");
    assert_eq!(progress.trashed_bytes, 0, "nothing retired yet");
    let first = progress.moves[0].clone();
    assert_eq!(first.phase, ItemPhase::Installed, "{first:#?}");
    assert!(!first.destination_verified && !first.retryable, "{first:#?}");
    assert!(
        first.references.iter().all(|reference| reference.state == ArchiveReferenceState::Pending),
        "{first:#?}"
    );
    world
        .library
        .step_storage_operation(progress.storage_operation_id, trash.dyn_trash())
        .await
        .unwrap();
    let copy = first.file.to.to_path_buf().unwrap();
    let original = fs::read(&copy).unwrap();
    let mut bytes = original.clone();
    bytes[0] ^= 0xFF;
    fs::OpenOptions::new().write(true).open(&copy).unwrap().write_all(&bytes).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let blocked = progress.moves.iter().find(|step| step.seq == first.seq).unwrap().clone();
    assert_eq!(blocked.outcome, Some(ArchiveMoveOutcome::Blocked), "{blocked:#?}");
    assert_eq!(blocked.phase, ItemPhase::Settled);
    assert!(blocked.destination_verified && blocked.retryable, "{blocked:#?}");
    assert!(
        blocked
            .references
            .iter()
            .all(|reference| reference.state == ArchiveReferenceState::Blocked),
        "{blocked:#?}"
    );
    let others: Vec<_> = progress.moves.iter().filter(|step| step.seq != first.seq).collect();
    assert!(
        others.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)),
        "{progress:#?}"
    );
    assert!(others.iter().all(|step| step
        .references
        .iter()
        .all(|reference| { reference.state == ArchiveReferenceState::Completed })));
    let retired: u64 = others.iter().map(|step| step.file.size_bytes).sum();
    assert_eq!(progress.trashed_bytes, retired, "{progress:#?}");

    let retry = ArchiveRetryRequest {
        storage_operation_id: progress.storage_operation_id,
        seq: blocked.seq,
        item_revision: blocked.item_revision,
    };
    // Still changed: the retry checks the copy again and blocks again.
    let again =
        world.library.retry_archive_move(&retry, trash.dyn_trash(), &Unattended).await.unwrap();
    let step = again.moves.iter().find(|step| step.seq == blocked.seq).unwrap().clone();
    assert_eq!(step.outcome, Some(ArchiveMoveOutcome::Blocked), "{step:#?}");
    assert!(!step.repointed && first.file.from.to_path_buf().unwrap().exists());
    let stale =
        world.library.retry_archive_move(&retry, trash.dyn_trash(), &Unattended).await.unwrap_err();
    assert!(matches!(stale, LibraryError::Conflict { .. }), "{stale}");

    fs::OpenOptions::new().write(true).open(&copy).unwrap().write_all(&original).unwrap();
    let retry = ArchiveRetryRequest { item_revision: step.item_revision, ..retry };
    let done =
        world.library.retry_archive_move(&retry, trash.dyn_trash(), &Unattended).await.unwrap();
    assert!(done.settled, "{done:#?}");
    assert!(
        done.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)),
        "{done:#?}"
    );
    assert_eq!(done.trashed_bytes, done.expected_reclaim_bytes);
    assert!(!first.file.from.to_path_buf().unwrap().exists(), "the original retired");
    let archived = done.moves.iter().find(|step| step.seq == blocked.seq).unwrap();
    assert!(!archived.retryable);
    assert!(archived.references.iter().all(|r| r.state == ArchiveReferenceState::Completed));
    for link in review.links.iter().filter(|link| link.asset_id == archived.file.asset_id) {
        let path = link.link.to_path_buf().unwrap();
        assert!(!reads_below(&path, &world.captures.path.to_path_buf().unwrap()), "{path:?}");
    }
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Archived);
    let refused = world
        .library
        .retry_archive_move(
            &ArchiveRetryRequest { item_revision: archived.item_revision, ..retry },
            trash.dyn_trash(),
            &Unattended,
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused}");
}

fn retry_of(progress: &ArchiveProgress, step: &ArchiveMove) -> ArchiveRetryRequest {
    ArchiveRetryRequest {
        storage_operation_id: progress.storage_operation_id,
        seq: step.seq,
        item_revision: step.item_revision,
    }
}

/// STO-FR-07 (J28 S9a): a retry checks every kept-View link of its file
/// first, a link an earlier run repointed too. One changed since to read
/// the original again refuses the retry, and the original stays.
#[tokio::test]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_retry_refuses_while_a_repointed_link_reads_the_original_again() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    // Stops with the first file's record and links repointed, its original
    // not yet retired.
    let linked = StopAfter(AtomicUsize::new(5));
    let report = world.library.close_project(&request, trash.dyn_trash(), &linked).await.unwrap();
    let first = report.archive.unwrap().moves[0].clone();
    assert!(first.repointed && first.outcome.is_none(), "{first:#?}");
    replace_folder(&archive_root);

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let retained = progress.moves.iter().find(|step| step.seq == first.seq).unwrap();
    assert_eq!(retained.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{retained:#?}");
    assert!(retained.retryable, "{retained:#?}");
    fs::remove_dir(&archive_root).unwrap();
    fs::rename(archive_root.with_file_name("Archive-T7 (old)"), &archive_root).unwrap();
    let original = first.file.from.to_path_buf().unwrap();
    let link = review.links.iter().find(|link| link.asset_id == first.file.asset_id).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();

    let refused = world
        .library
        .retry_archive_move(&retry_of(progress, retained), trash.dyn_trash(), &Unattended)
        .await
        .unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused}");
    assert!(original.exists(), "the original stays");
    assert!(!trash.moved().contains(&original), "{:?}", trash.moved());
}

/// STO-FR-07 (J28 S9a), first run: a link repointed in this run and then
/// changed to read the original again keeps the source when the archive
/// resumes, whichever target the link recorded before.
#[tokio::test]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_link_changed_after_its_repoint_keeps_the_source_on_resume() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let linked = StopAfter(AtomicUsize::new(5));
    let report = world.library.close_project(&request, trash.dyn_trash(), &linked).await.unwrap();
    let first = report.archive.unwrap().moves[0].clone();
    assert!(first.repointed && first.outcome.is_none(), "{first:#?}");
    let original = first.file.from.to_path_buf().unwrap();
    let link = review.links.iter().find(|link| link.asset_id == first.file.asset_id).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == first.seq).unwrap();
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    assert!(original.exists(), "the original stays");
    assert!(!trash.moved().contains(&original), "{:?}", trash.moved());
}

/// An OS Trash that dies as the first original is about to move: the
/// journal holds that file in `Retiring`, its source still in place.
struct DiesAtRetire;

impl platevault_core::custody::trash::OsTrash for DiesAtRetire {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        _entry: &Path,
        _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), platevault_core::custody::trash::MoveRefused> {
        panic!("the app stopped during the move")
    }
}

/// STO-FR-07 (J28 S9a), recovery: a source whose retirement was requested
/// (`Retiring`) checks every link again before its second Trash attempt. A
/// link changed while the app was down keeps the source in place.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_link_changed_while_retiring_keeps_the_source_on_recovery() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let dies: Arc<dyn platevault_core::custody::trash::OsTrash> = Arc::new(DiesAtRetire);
    assert!(world.library.close_project(&request, dies, &Unattended).await.is_err());
    let storage = world.library.catalog().unsettled_storage_operations().await.unwrap();
    let item = storage.iter().flat_map(|operation| operation.items.iter()).next().unwrap();
    assert_eq!(item.phase, ItemPhase::Retiring, "{storage:#?}");
    let original = item.source.path.to_path_buf().unwrap();
    let seq = item.seq;
    assert!(original.exists());
    let asset = world.library.catalog().archive_run(storage[0].id).await.unwrap().moves[0].asset_id;
    let link = review.links.iter().find(|link| link.asset_id == asset).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == seq).unwrap();
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    assert!(original.exists(), "the original stays");
    assert!(!trash.moved().contains(&original), "{:?}", trash.moved());
}

/// A link refused at the retirement's final check is the one progress and
/// Activity point to: its reference reads blocked, not as the completed
/// repoint it once was, and Activity counts the file as archived with an
/// unrepaired link, not as a copy that could not be verified.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_link_refused_at_retirement_is_named_in_progress_and_activity() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let dies: Arc<dyn platevault_core::custody::trash::OsTrash> = Arc::new(DiesAtRetire);
    assert!(world.library.close_project(&request, dies, &Unattended).await.is_err());
    let storage = world.library.catalog().unsettled_storage_operations().await.unwrap();
    let item = storage.iter().flat_map(|operation| operation.items.iter()).next().unwrap();
    assert_eq!(item.phase, ItemPhase::Retiring, "{storage:#?}");
    let (original, seq, id) = (item.source.path.to_path_buf().unwrap(), item.seq, storage[0].id);
    let asset = world.library.catalog().archive_run(id).await.unwrap().moves[0].asset_id;
    let link = review.links.iter().find(|link| link.asset_id == asset).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == seq).unwrap();
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    let [reference] = kept.references.as_slice() else { panic!("{kept:#?}") };
    assert_eq!(reference.state, ArchiveReferenceState::Blocked, "{kept:#?}");

    let row = activity_row(&world, id).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        ["1 of 4 items were archived, but a kept View link to them could not be repaired"]
    );
}

/// Corrupts every copy under the archive root just before the step that
/// verifies the first file (the 4th check), then stops at the 5th, before
/// the next file starts.
struct BlockFirstThenStop {
    calls: AtomicUsize,
    root: std::path::PathBuf,
}

impl ArchiveControl for BlockFirstThenStop {
    fn interrupted(&self) -> bool {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == 4 {
            for file in World::tree(&self.root) {
                let path = self.root.join(file);
                let mut bytes = fs::read(&path).unwrap();
                bytes[0] ^= 0xFF;
                fs::write(&path, bytes).unwrap();
            }
        }
        call == 5
    }
}

/// STO-FR-08 (D06): a retry moves only the file it names. A file not yet
/// started when the archive stopped keeps its phase, revision and source.
#[tokio::test]
async fn a_retry_leaves_a_file_not_yet_started_untouched() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let control = BlockFirstThenStop { calls: AtomicUsize::new(0), root: archive_root };
    let report = world.library.close_project(&request, trash.dyn_trash(), &control).await.unwrap();
    let progress = report.archive.unwrap();
    let blocked = progress.moves[0].clone();
    assert_eq!(blocked.outcome, Some(ArchiveMoveOutcome::Blocked), "{progress:#?}");
    assert!(blocked.retryable, "{blocked:#?}");
    let sibling = progress.moves[1].clone();
    assert_eq!(sibling.outcome, None, "{sibling:#?}");

    let after = world
        .library
        .retry_archive_move(&retry_of(&progress, &blocked), trash.dyn_trash(), &Unattended)
        .await
        .unwrap();
    let still = after.moves.iter().find(|step| step.seq == sibling.seq).unwrap();
    assert_eq!(
        (still.outcome, still.phase, still.item_revision, still.repointed),
        (None, sibling.phase, sibling.item_revision, false),
        "{still:#?}"
    );
    assert!(!after.settled, "{after:#?}");
    assert!(sibling.file.from.to_path_buf().unwrap().exists(), "its original stays");
    assert!(catalogued_at_source(&world, sibling.file.asset_id).await);
}

/// STO-FR-07 (J28 S5): an original moved to the OS Trash still takes its
/// space, so it counts as trashed, never as observed reclaim.
#[tokio::test]
async fn originals_moved_to_the_trash_are_not_counted_as_reclaimed() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let progress = report.archive.unwrap();
    assert!(
        progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)),
        "{progress:#?}"
    );
    assert_ne!(trash.moved(), Vec::<std::path::PathBuf>::new());
    let wire = serde_json::to_value(&progress).unwrap();
    assert_eq!(wire["observedReclaimBytes"], serde_json::Value::Null, "{wire}");
    assert_eq!(wire["trashedBytes"], serde_json::json!(progress.expected_reclaim_bytes), "{wire}");
}

/// STO-FR-08, J28 S6-S7: an archive that verified no copy before its
/// destination went away closes its Project, which can't become Archived.
/// Its blocked files offer no retry, and a retry of one is refused.
#[tokio::test]
async fn a_project_closed_with_every_file_blocked_offers_no_retry() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let stop = StopAfter(AtomicUsize::new(1));
    world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    replace_folder(&archive_root);

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Closed);
    assert!(
        progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Blocked)),
        "{progress:#?}"
    );
    assert!(progress.moves.iter().all(|step| !step.retryable), "{progress:#?}");
    let refused = world
        .library
        .retry_archive_move(&retry_of(progress, &progress.moves[0]), trash.dyn_trash(), &Unattended)
        .await
        .unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused}");
}

/// Records each launch; a kept View opens only through links that read
/// where the archive moved the originals.
#[derive(Default)]
struct Launches(Mutex<usize>);

impl platevault_core::handoff::ViewLauncher for Launches {
    fn launch(&self, _: &platevault_core::handoff::ViewLaunch) -> Result<(), String> {
        *self.0.lock().unwrap() += 1;
        Ok(())
    }
}

/// PREP-FR-10, D-W111: Archive records a new link identity, target and
/// digest beside the frozen manifest. Open verifies each kept link against
/// that record: the repointed View opens, and a link replaced since the
/// repoint is refused.
#[cfg(unix)]
#[tokio::test]
async fn a_repointed_kept_view_opens_and_a_link_replaced_since_does_not() {
    use std::os::unix::fs::PermissionsExt as _;
    let world = world(ViewMode::Symlinks).await;
    let program = world.temp.path().join("siril");
    fs::write(&program, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let profile = world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Siril".into(),
            kind: ProfileKind::Generic,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence {
                input_behavior: InputBehavior::ReadOnly,
                proofs: vec![CapabilityProof {
                    capability: Capability::Input,
                    evidence: "opens View/ read-only".into(),
                }],
                ..CapabilityEvidence::default()
            },
        })
        .await
        .unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived, "{report:#?}");
    let launches = Launches::default();

    world.library.open_view(world.project, &launches).await.unwrap();
    assert_eq!(*launches.0.lock().unwrap(), 1, "the repointed View opens");

    // A link put in its place after the repoint has another identity.
    let link = review.links[0].link.to_path_buf().unwrap();
    let target = fs::read_link(&link).unwrap();
    assert!(reads_below(&link, &archive_root));
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let refused = world.library.open_view(world.project, &launches).await.unwrap_err();
    assert_eq!(kind(&refused), "identity_conflict", "{refused:?}");
    assert_eq!(*launches.0.lock().unwrap(), 1, "nothing more launched");
}

/// An Open that has verified the View starts its process before Clean up can
/// reserve the Project and remove an input from under it: Clean up waits for
/// the launch, then removes what was ticked.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clean_up_waits_until_a_pending_open_has_started_its_process() {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    struct Gate {
        entered: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl platevault_core::handoff::ViewLauncher for Gate {
        fn launch(&self, _: &platevault_core::handoff::ViewLaunch) -> Result<(), String> {
            self.entered.send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
            Ok(())
        }
    }

    let world = world(ViewMode::Copies).await;
    let program = world.temp.path().join("siril");
    fs::write(&program, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let profile = world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Siril".into(),
            kind: ProfileKind::Generic,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence {
                input_behavior: InputBehavior::ReadOnly,
                proofs: vec![CapabilityProof {
                    capability: Capability::Input,
                    evidence: "opens View/ read-only".into(),
                }],
                ..CapabilityEvidence::default()
            },
        })
        .await
        .unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
    world.apply().await;
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let chosen = review.entries[0].path.clone();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: vec![chosen.clone()],
    };

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let gate = Arc::new(Gate { entered: entered_tx, release: Mutex::new(release_rx) });
    let library = Arc::clone(&world.library);
    let project = world.project;
    let open = tokio::spawn(async move { library.open_view(project, gate.as_ref()).await });
    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap()).await.unwrap();

    let library = Arc::clone(&world.library);
    let dyn_trash = trash.dyn_trash();
    let mut clean_up =
        tokio::spawn(async move { library.clean_up(&request, dyn_trash).await.map(drop) });
    let early = tokio::time::timeout(Duration::from_millis(400), &mut clean_up).await;
    assert!(early.is_err(), "Clean up ran while a verified Open was still starting: {early:?}");
    assert!(world.folder().join(chosen.to_path_buf().unwrap()).exists(), "the input is kept");

    release_tx.send(()).unwrap();
    open.await.unwrap().unwrap();
    clean_up.await.unwrap().unwrap();
    assert_eq!(trash.moved(), [world.folder().join(chosen.to_path_buf().unwrap())]);
}

/// STO-FR-06: the archive's own record says what the archived copy must hold,
/// and Open checks against it, not against Apply's digest: a copy the record
/// vouches for opens even when its digest differs from Apply's, and one that
/// no longer matches its record is refused.
#[cfg(unix)]
#[tokio::test]
async fn a_repointed_link_is_checked_against_the_archive_record_not_the_apply_digest() {
    use sha2::{Digest as _, Sha256};
    use std::os::unix::fs::PermissionsExt as _;
    let world = world(ViewMode::Symlinks).await;
    let program = world.temp.path().join("siril");
    fs::write(&program, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let profile = world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Siril".into(),
            kind: ProfileKind::Generic,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence {
                input_behavior: InputBehavior::ReadOnly,
                proofs: vec![CapabilityProof {
                    capability: Capability::Input,
                    evidence: "opens View/ read-only".into(),
                }],
                ..CapabilityEvidence::default()
            },
        })
        .await
        .unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let launches = Launches::default();
    world.library.open_view(world.project, &launches).await.unwrap();

    // The archived copy changes and the archive's record is the one that says so.
    let link = review.links[0].link.to_path_buf().unwrap();
    let archived = fs::canonicalize(&link).unwrap();
    let mut bytes = fs::read(&archived).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    let modified = fs::metadata(&archived).unwrap().modified().unwrap();
    fs::write(&archived, &bytes).unwrap();
    fs::File::options().write(true).open(&archived).unwrap().set_modified(modified).unwrap();
    let refused = world.library.open_view(world.project, &launches).await.unwrap_err();
    assert_eq!(kind(&refused), "identity_conflict", "bytes the record doesn't vouch for");

    let digest = format!("{:x}", Sha256::digest(&bytes));
    world.sql("DROP TRIGGER view_entry_repoints_kept_update", &[]).await;
    let seq = review.links[0].seq.to_string();
    world
        .sql(
            "UPDATE view_entry_repoints SET sha256 = ?1 WHERE seq = CAST(?2 AS INTEGER)",
            &[&digest, &seq],
        )
        .await;
    world.library.open_view(world.project, &launches).await.unwrap();
    assert_eq!(*launches.0.lock().unwrap(), 2, "the record's digest, not Apply's, decides");
}

/// A group the last installed View recorded still refers to its camera,
/// telescope and reducer after Clean up retired that View and the Project
/// removed the group: Close freezes that View's basis, so deleting any of the
/// records is refused, Close still succeeds, and every id its snapshot froze
/// resolves.
#[tokio::test]
async fn close_freezes_records_a_retired_view_named_so_their_delete_is_refused() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let camera = Camera {
        id: Uuid::new_v4(),
        model: "ASI183MM".into(),
        alias: None,
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    };
    let camera = catalog.save_cameras(&[camera]).await.unwrap().remove(0);
    let telescope = Telescope {
        id: Uuid::new_v4(),
        name: "Esprit 100".into(),
        focal_length_mm: Some(550.0),
        revision: 0,
    };
    let telescope = catalog.save_telescope(&telescope).await.unwrap();
    let reducer = Reducer { id: Uuid::new_v4(), name: "0.8x".into(), factor: 0.8, revision: 0 };
    let reducer = catalog.save_reducer(&reducer).await.unwrap();
    let group = persistence_library::NewGroup {
        id: Uuid::new_v4(),
        rig_id: world.rig,
        name: GroupName::new("Esprit nights").unwrap(),
        origin: GroupOrigin::User,
        optics: OpticsSignature::new(
            Some(camera.id),
            Some(telescope.id),
            Some(550.0),
            Some(reducer.id),
        )
        .unwrap(),
        framing: None,
    };
    catalog.create_project_group(world.project, revision(&world).await, &group, &[]).await.unwrap();
    world.apply().await;

    // Clean up removes the whole View, which retires its manifest.
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    assert!(world.library.clean_up(&request, trash.dyn_trash()).await.unwrap().view_removed);
    catalog.remove_project_group(world.project, revision(&world).await, group.id).await.unwrap();

    let error = catalog.delete_telescope(telescope.id, telescope.revision).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error:?}");
    assert!(error.to_string().contains("telescope Esprit 100 is used by 1 Project(s)"), "{error}");
    let error = catalog.delete_reducer(reducer.id, reducer.revision).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error:?}");
    assert!(error.to_string().contains("reducer 0.8x is used by 1 Project(s)"), "{error}");
    let error = catalog.delete_camera(camera.id, camera.revision).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error:?}");
    assert!(error.to_string().contains("camera ASI183MM is used by 1 Project(s)"), "{error}");

    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let request =
        TrashRequest { project_id: world.project, digest: review.digest, ticked: Vec::new() };
    world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let frozen = report.snapshot.basis.groups.iter().find(|held| held.id == group.id).unwrap();
    assert_eq!(frozen.optics, group.optics, "Close froze the retired View's group");
    catalog.camera(camera.id).await.unwrap();
    assert!(catalog.telescopes().await.unwrap().iter().any(|t| t.id == telescope.id));
    assert!(catalog.reducers().await.unwrap().iter().any(|r| r.id == reducer.id));
}

/// A Keep archive's copies settle `Copied` as soon as they verify, so the
/// journal's Copy items are its evidence that each destination verified. A
/// folder replaced and restored after the last record moved leaves that
/// evidence, and the file's unfinished link work resumes on a retry, which
/// never retires a source.
#[tokio::test]
#[cfg(unix)] // The test replaces the archive folder.
async fn a_keep_archive_resumes_its_verified_copies_after_the_folder_reconnects() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with every copy verified, the last record moved and its link not
    // yet repointed.
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 22).await;
    assert!(progress.moves.last().unwrap().repointed, "{progress:#?}");
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap().clone();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{last:#?}");
    assert!(progress.moves.iter().all(|step| step.destination_verified), "{progress:#?}");
    assert!(last.retryable, "{last:#?}");
    assert_eq!(progress.expected_reclaim_bytes, 0, "a kept original reclaims nothing");

    fs::remove_dir(&archive_root).unwrap();
    fs::rename(archive_root.with_file_name("Archive-T7 (old)"), &archive_root).unwrap();
    let after = world
        .library
        .retry_archive_move(&retry_of(progress, &last), trash.dyn_trash(), &Unattended)
        .await
        .unwrap();
    let done = after.moves.last().unwrap();
    assert_eq!(done.outcome, Some(ArchiveMoveOutcome::Archived), "{done:#?}");
    assert!(
        done.references.iter().all(|reference| reference.state == ArchiveReferenceState::Completed),
        "{done:#?}"
    );
    assert!(after.settled, "{after:#?}");
    assert!(trash.moved().is_empty(), "{:?}", trash.moved());
    for step in &after.moves {
        assert!(step.file.from.to_path_buf().unwrap().exists(), "the original stays");
    }
}

/// A Keep archive's final link check reads the records as the swaps just
/// left them, in the same invocation: a link whose recorded identity no
/// longer matches keeps the file and is the reference progress blocks.
/// (The identity is changed by a trigger on the repoint record, since
/// nothing runs between a swap and the check.)
#[tokio::test]
#[cfg(unix)] // The test installs a trigger on the repoint records.
async fn a_keep_archive_checks_a_fresh_swap_against_the_records_the_swap_wrote() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all_with(&world, &archive, &review, ArchiveOriginals::Keep).await;
    world.sql("DROP TRIGGER IF EXISTS view_entry_repoints_kept_update", &[]).await;
    world
        .sql(
            "CREATE TRIGGER pv_test_link_replaced_after_swap AFTER INSERT ON view_entry_repoints \
             BEGIN UPDATE view_entry_repoints \
             SET link_identity = json_set(link_identity, '$.fileId', 'replaced') \
             WHERE rowid = NEW.rowid; END",
            &[],
        )
        .await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let progress = report.archive.unwrap();
    let first = progress.moves.first().unwrap();
    assert_eq!(first.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{progress:#?}");
    let [reference] = first.references.as_slice() else { panic!("{first:#?}") };
    assert_eq!(reference.state, ArchiveReferenceState::Blocked, "{first:#?}");
    assert!(trash.moved().is_empty(), "{:?}", trash.moved());
}

/// A restart between the journal settling a refused retirement and the
/// move's settlement still settles the move refused at the changed link:
/// the original stays, the reference reads Blocked and Activity names the
/// kept View link. (A trigger fails the move's settlement once, standing in
/// for the stop between the two writes.)
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_restart_between_the_journal_and_the_move_keeps_the_refused_link() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let dies: Arc<dyn platevault_core::custody::trash::OsTrash> = Arc::new(DiesAtRetire);
    assert!(world.library.close_project(&request, dies, &Unattended).await.is_err());
    let storage = world.library.catalog().unsettled_storage_operations().await.unwrap();
    let item = storage.iter().flat_map(|operation| operation.items.iter()).next().unwrap();
    assert_eq!(item.phase, ItemPhase::Retiring, "{storage:#?}");
    let (original, seq, id) = (item.source.path.to_path_buf().unwrap(), item.seq, storage[0].id);
    let asset = world.library.catalog().archive_run(id).await.unwrap().moves[0].asset_id;
    let link = review.links.iter().find(|link| link.asset_id == asset).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();
    world
        .sql(
            "CREATE TRIGGER pv_test_stop_before_settlement BEFORE INSERT ON \
             archive_move_settlements BEGIN SELECT RAISE(ABORT, 'stopped'); END",
            &[],
        )
        .await;

    world.reopen().await;
    assert!(world.library.recover_wrap_up(trash.dyn_trash()).await.is_err());
    let journal = world.catalog().storage_operation(id).await.unwrap();
    let held = journal.items.iter().find(|item| item.seq == seq).unwrap();
    assert_eq!(held.outcome, Some(ItemOutcome::Blocked), "the journal settled first: {held:#?}");
    world.sql("DROP TRIGGER pv_test_stop_before_settlement", &[]).await;

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == seq).unwrap();
    assert!(original.exists(), "the original stays");
    assert!(!trash.moved().contains(&original), "{:?}", trash.moved());
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    let [reference] = kept.references.as_slice() else { panic!("{kept:#?}") };
    assert_eq!(reference.state, ArchiveReferenceState::Blocked, "{kept:#?}");
    let row = activity_row(&world, id).await;
    assert_eq!(
        row.reasons,
        ["1 of 4 items were archived, but a kept View link to them could not be repaired"]
    );
}

/// A Keep retry that settles blocked again (the archive folder is still
/// unavailable) is a new attempt: the request made before it conflicts, one
/// with the new revision succeeds, and no original goes to Trash.
#[tokio::test]
#[cfg(unix)] // The test replaces the archive folder.
async fn a_failed_keep_retry_retires_the_request_it_answered() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 22).await;
    assert!(progress.moves.last().unwrap().repointed, "{progress:#?}");
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap().clone();
    assert!(last.retryable, "{last:#?}");
    let old = retry_of(progress, &last);

    let failed =
        world.library.retry_archive_move(&old, trash.dyn_trash(), &Unattended).await.unwrap();
    let again = failed.moves.last().unwrap().clone();
    assert_ne!(again.outcome, Some(ArchiveMoveOutcome::Archived), "{again:#?}");
    assert!(again.retryable, "{again:#?}");
    assert_ne!(again.item_revision, last.item_revision, "{again:#?}");

    fs::remove_dir(&archive_root).unwrap();
    fs::rename(archive_root.with_file_name("Archive-T7 (old)"), &archive_root).unwrap();
    let replayed =
        world.library.retry_archive_move(&old, trash.dyn_trash(), &Unattended).await.unwrap_err();
    assert!(matches!(replayed, LibraryError::Conflict { .. }), "{replayed}");
    let after = world
        .library
        .retry_archive_move(&retry_of(&failed, &again), trash.dyn_trash(), &Unattended)
        .await
        .unwrap();
    let done = after.moves.last().unwrap();
    assert_eq!(done.outcome, Some(ArchiveMoveOutcome::Archived), "{done:#?}");
    assert!(trash.moved().is_empty(), "{:?}", trash.moved());
}

/// What a recovery finds after a retirement attempt refused a kept View link
/// but the journal did not settle it: the item still `Retiring`, one
/// refusal row, the link repaired since (its original symlink put back).
#[cfg(unix)]
struct RefusedAtRetiring {
    world: apply_support::World,
    trash: Arc<ScopedTrash>,
    original: std::path::PathBuf,
    storage: Uuid,
    seq: u32,
}

#[cfg(unix)]
async fn refused_at_retiring_then_repaired() -> RefusedAtRetiring {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let dies: Arc<dyn platevault_core::custody::trash::OsTrash> = Arc::new(DiesAtRetire);
    assert!(world.library.close_project(&request, dies, &Unattended).await.is_err());
    let storage = world.library.catalog().unsettled_storage_operations().await.unwrap();
    let item = storage.iter().flat_map(|operation| operation.items.iter()).next().unwrap();
    assert_eq!(item.phase, ItemPhase::Retiring, "{storage:#?}");
    let (original, seq, id) = (item.source.path.to_path_buf().unwrap(), item.seq, storage[0].id);
    let asset = world.library.catalog().archive_run(id).await.unwrap().moves[0].asset_id;
    let link = review.links.iter().find(|link| link.asset_id == asset).unwrap();
    let link = link.link.to_path_buf().unwrap();
    // The recorded symlink moves aside, so its identity can be put back.
    let aside = link.with_file_name("recorded-link");
    fs::rename(&link, &aside).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();
    journal_stops_after_the_refusal(&mut world, &trash, id, seq).await;
    fs::remove_file(&link).unwrap();
    fs::rename(&aside, &link).unwrap();
    RefusedAtRetiring { world, trash, original, storage: id, seq }
}

/// A recovery whose journal settlement fails once, after the link check
/// refused: the refusal row is the only trace and the item stays `Retiring`.
async fn journal_stops_after_the_refusal(
    world: &mut World,
    trash: &Arc<ScopedTrash>,
    id: Uuid,
    seq: u32,
) {
    world
        .sql(
            "CREATE TRIGGER pv_test_journal_stops BEFORE UPDATE ON storage_items \
             WHEN NEW.phase = 'settled' BEGIN SELECT RAISE(ABORT, 'stopped'); END",
            &[],
        )
        .await;
    world.reopen().await;
    assert!(world.library.recover_wrap_up(trash.dyn_trash()).await.is_err());
    let journal = world.catalog().storage_operation(id).await.unwrap();
    let held = journal.items.iter().find(|item| item.seq == seq).unwrap();
    assert_eq!(held.phase, ItemPhase::Retiring, "{held:#?}");
    let rows = world.library.catalog().archive_run(id).await.unwrap().refused_links.len();
    assert_eq!(rows, 1, "one refusal row");
    world.sql("DROP TRIGGER pv_test_journal_stops", &[]).await;
}

/// A recovery attempt that settles for another reason than the link leaves
/// no link evidence from the attempt before: Trash unsupported for the
/// source keeps it, the reference stays Completed and Activity does not
/// blame the repaired link.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_repaired_link_is_not_blamed_for_a_trash_failure_after_a_restart() {
    let mut state = refused_at_retiring_then_repaired().await;
    let unsupported = cleanup_support::NoTrashBelow::new(state.original.parent().unwrap());
    state.world.reopen().await;
    let settled = state.world.library.recover_wrap_up(unsupported.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == state.seq).unwrap();
    assert!(state.original.exists(), "the original stays");
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    assert_eq!(
        kept.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::TrashUnsupported),
        "{kept:#?}"
    );
    let [reference] = kept.references.as_slice() else { panic!("{kept:#?}") };
    assert_eq!(reference.state, ArchiveReferenceState::Completed, "{kept:#?}");
    let row = activity_row(&state.world, state.storage).await;
    assert!(
        row.reasons.iter().all(|reason| !reason.contains("View link")),
        "Activity does not blame the link: {row:#?}"
    );
}

/// A recovery attempt with the link repaired and the Trash available
/// retires the source and leaves no refusal evidence.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_repaired_link_archives_after_a_restart_and_leaves_no_refusal() {
    let mut state = refused_at_retiring_then_repaired().await;
    state.world.reopen().await;
    let settled = state.world.library.recover_wrap_up(state.trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let done = progress.moves.iter().find(|step| step.seq == state.seq).unwrap();
    assert_eq!(done.outcome, Some(ArchiveMoveOutcome::Archived), "{done:#?}");
    assert!(!state.original.exists(), "the original went to Trash");
    let run = state.world.library.catalog().archive_run(state.storage).await.unwrap();
    assert!(run.refused_links.is_empty(), "{:?}", run.refused_links);
}

/// STO-AC-17: S1, S3 and S4 landed at their template paths and the catalog
/// records exactly those; S2 stays at its original path.
fn check_transfer(
    review: &ArchiveReview,
    [s1, s2, s3, s4]: [Uuid; 4],
    archived: &[Asset],
    archive_root: &Path,
) {
    let offer = |id: Uuid| review.sessions.iter().find(|offer| offer.session_id == id).unwrap();
    let mut expected = BTreeSet::new();
    let mut laid_out = BTreeSet::new();
    for moving in [s1, s3, s4] {
        for file in &offer(moving).files {
            let to = file.to.to_path_buf().unwrap();
            let relative = to
                .strip_prefix(archive_root)
                .unwrap_or_else(|_| panic!("{} lands outside the archive", to.display()));
            assert!(to.exists(), "{} was transferred", to.display());
            let record = archived.iter().find(|record| record.id == file.asset_id).unwrap();
            assert_eq!(
                archive_root.join(record.relative_path.relative_path().unwrap()),
                to,
                "the catalog records the planned destination of {}",
                relative.display()
            );
            laid_out.insert(relative.display().to_string());
            expected.insert(file.asset_id);
        }
    }
    let templated: BTreeSet<String> = [
        "NGC 7000/Ha/2026-10-12/light/Light_001.fits",
        "NGC 7000/Ha/2026-10-12/light/Light_002.fits",
        "NGC 7000/Sii/2026-10-12/light/J23_24Sep_Light_001.fits",
        "NGC 7000/Ha/2026-10-14/light/Ha_001.fits",
    ]
    .map(str::to_owned)
    .into();
    assert_eq!(laid_out, templated, "S1, S3 and S4 land at their template paths");
    assert!(expected.len() >= 3, "S1, S3 and S4 each moved files: {expected:#?}");
    let recorded: BTreeSet<Uuid> = archived.iter().map(|record| record.id).collect();
    assert_eq!(recorded, expected, "the archive holds exactly the moved sessions' files");
    for file in &offer(s2).files {
        assert!(file.from.to_path_buf().unwrap().exists(), "S2 stays at its original path");
        assert!(!recorded.contains(&file.asset_id), "S2 is not in the archive");
    }
}

/// A Project's held copies: equal lists are equal totals.
async fn held_of(world: &World, project: Uuid) -> Vec<HeldFrame> {
    world.library.project_inputs(project).await.unwrap().held_frames
}

/// A Project's desired state as text, minus nothing: equal text is equal state.
async fn desired_of(world: &World, project: Uuid) -> String {
    format!("{:#?}", world.library.catalog().project_desired(project).await.unwrap())
}

/// STO-AC-17 (D-W26, D-W20, D-W46, D-W94, D-W97, D-W111, D-W120): Project A
/// holds S1 to S4. Open B also holds S2; open C only has S3 as a suggestion;
/// Archived E holds S4. Only B's hold keeps a session at its path, named in
/// the review; S1, S3 and S4 move, A reads Closing until the transfer
/// settles and then Archived, and B's and E's sessions stay as they were.
#[tokio::test]
async fn archive_moves_suggested_and_archived_held_sessions_and_leaves_the_open_holder_alone() {
    let mut world = catalogued(ViewMode::Symlinks).await;
    world.add_lights(&[apply_support::sep24_frame()]).await;
    world.correct(SEP24, &[("filter", serde_json::json!("Sii"))]).await;
    let s1 = world.hold(HA[0]).await;
    let s2 = world.hold(OIII[0]).await;
    let s3 = world.hold(SEP24).await;
    let add = |project: Uuid, session: Uuid| {
        let library = Arc::clone(&world.library);
        async move {
            let expected = library.catalog().project_desired(project).await.unwrap().revision;
            let target_id =
                library.catalog().session_current_target(session).await.unwrap().unwrap();
            let adds = [SessionToAdd {
                session_id: session,
                expected: None,
                decision_revision: library
                    .catalog()
                    .session(session)
                    .await
                    .unwrap()
                    .summary
                    .session
                    .decision_revision,
                target_id,
            }];
            library.add_project_sessions(project, expected, &adds, None).await.unwrap();
        }
    };
    let e = other_project(&world, "E").await;
    let s4 = e.admissible(HA_GAIN_0).await.id;
    add(e.project, s4).await;
    e.apply().await;

    let b = other_project(&world, "B").await;
    add(b.project, s2).await;
    let c = other_project(&world, "C").await;

    // E reaches Archived through its own Close, which moved S4 to E's archive.
    let (e_archive, e_root) = archive_location(&e).await;
    let e_trash = bin(&e);
    skip_to_archive(&e, &e_trash).await;
    let e_review = e.library.wrap_up_archive_review(e.project, e_archive.id).await.unwrap();
    let close_e = close_all_with(&e, &e_archive, &e_review, ArchiveOriginals::Trash).await;
    let closed = e.library.close_project(&close_e, e_trash.dyn_trash(), &Unattended).await.unwrap();
    assert_eq!(closed.lifecycle, ProjectLifecycle::Archived, "{closed:#?}");
    add(world.project, s4).await;
    world.apply().await;
    let (b_before, c_before) =
        (desired_of(&world, b.project).await, desired_of(&world, c.project).await);
    let e_before = desired_of(&world, e.project).await;

    let b_held = held_of(&world, b.project).await;
    assert_eq!(b_held.len(), 2, "B starts holding both S2 frames: {b_held:#?}");
    let c_inputs = world.library.project_inputs(c.project).await.unwrap();
    assert!(
        c_inputs.suggestions.iter().any(|suggestion| suggestion.session_id == s3),
        "C suggests S3: {:#?}",
        c_inputs.suggestions
    );
    assert!(
        c_inputs.desired.sessions.iter().all(|member| member.session_id != s3),
        "S3 is not a member of C"
    );

    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let offer = |id: Uuid| review.sessions.iter().find(|offer| offer.session_id == id).unwrap();
    assert_eq!(offer(s2).kept_by, ["B".to_owned()], "{review:#?}");
    for moving in [s1, s3, s4] {
        assert!(offer(moving).kept_by.is_empty(), "{:#?}", offer(moving));
    }

    let close = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: Some(ArchiveSelection {
            destination: archive.id,
            sessions: vec![s1, s3, s4],
            digest: review.digest.clone(),
            originals: ArchiveOriginals::Trash,
        }),
    };
    let stop = StopAfter(AtomicUsize::new(2));
    let report = world.library.close_project(&close, trash.dyn_trash(), &stop).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Closing, "{report:#?}");
    world.reopen().await;
    world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Archived);

    assert!(world.light(OIII[0]).exists(), "S2 stays at its path");
    for moved in [HA[0], SEP24] {
        assert!(!world.light(moved).exists(), "{moved} moved to the archive");
    }
    let archived = world.catalog().location_assets(archive.id).await.unwrap();
    check_transfer(&review, [s1, s2, s3, s4], &archived, &archive_root);
    assert_eq!(held_of(&world, b.project).await, b_held, "B's held totals are unchanged");
    let held_by_e = world.catalog().location_assets(e_archive.id).await.unwrap();
    assert!(held_by_e.is_empty(), "S4 left E's archive for A's: {held_by_e:#?}");
    assert!(!e_root.join(HA_GAIN_0).exists());
    assert_eq!(desired_of(&world, b.project).await, b_before, "B's sessions are unchanged");
    assert_eq!(desired_of(&world, c.project).await, c_before, "C is unchanged");
    assert_eq!(desired_of(&world, e.project).await, e_before, "E keeps its sessions");
    let e_status = world.library.wrap_up_status(e.project).await.unwrap();
    assert_eq!(e_status.lifecycle, ProjectLifecycle::Archived);
}

/// STO-AC-07 (D-W3, D-W96, D-W100): a completed archive whose destination
/// later disconnects leaves the Archived Project's membership and held
/// frames unchanged, and its duplicate's Apply lists every original as
/// offline and changes nothing.
#[tokio::test]
async fn an_archive_taken_offline_keeps_membership_and_its_duplicate_lists_offline_originals() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let close = close_all_with(&world, &archive, &review, ArchiveOriginals::Trash).await;
    let report = world.library.close_project(&close, trash.dyn_trash(), &Unattended).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived, "{report:#?}");
    let members = |inputs: &platevault_core::projects::ProjectInputs| {
        format!("{:#?}|{:#?}", inputs.desired.sessions, inputs.desired.captures)
    };
    let before = world.library.project_inputs(world.project).await.unwrap();

    let originals: BTreeSet<(String, Uuid)> = world
        .catalog()
        .location_assets(archive.id)
        .await
        .unwrap()
        .iter()
        .map(|record| {
            let path = archive_root.join(record.relative_path.relative_path().unwrap());
            (path.display().to_string(), archive.id)
        })
        .collect();
    assert_eq!(originals.len(), 4, "four distinct archived originals: {originals:#?}");

    let away = archive_root.with_file_name("Archive-T7 (unmounted)");
    fs::rename(&archive_root, &away).unwrap();
    // The failed access is what a scan records for the disconnected root.
    world
        .catalog()
        .mark_location_unavailable(archive.id, Availability::Offline, "the archive drive is gone")
        .await
        .unwrap();
    let locations = world.library.list_locations().await.unwrap();
    let archived = locations.iter().find(|location| location.id == archive.id).unwrap();
    assert_eq!(archived.availability, Availability::Offline, "the archived inputs read Offline");
    let assets = world.catalog().location_assets(archive.id).await.unwrap();
    assert_eq!(assets.len(), 4, "the archive's records stay: {assets:#?}");
    for asset in &assets {
        assert_eq!(asset.availability, Availability::Offline, "offline file: {asset:#?}");
    }
    let after = world.library.project_inputs(world.project).await.unwrap();
    assert_eq!(members(&after), members(&before), "membership is unchanged");
    assert_eq!(after.held_frames, before.held_frames, "totals are unchanged");
    assert_eq!(after.held_frames.len(), 4, "{:#?}", after.held_frames);

    let duplicate = world
        .library
        .duplicate_project(&DuplicateRequest {
            project_id: world.project,
            name: "NGC 7000 · 2".into(),
            sessions: vec![ha, oiii],
            goals: true,
            notes: true,
            settings: true,
        })
        .await
        .unwrap();
    let preview = world.library.apply_preview(duplicate.id).await.unwrap();
    let blocked: BTreeSet<(String, Uuid)> = preview
        .blockers
        .iter()
        .filter_map(|blocker| match blocker {
            ApplyBlocker::OriginalOffline { path, location_id } => {
                Some((path.to_path_buf().unwrap().display().to_string(), *location_id))
            }
            _ => None,
        })
        .collect();
    let offline = preview
        .blockers
        .iter()
        .filter(|blocker| matches!(blocker, ApplyBlocker::OriginalOffline { .. }))
        .count();
    assert_eq!(offline, 4, "{:#?}", preview.blockers);
    assert_eq!(blocked, originals, "the duplicate lists the four archived originals");
    let copy = world.library.project_inputs(duplicate.id).await.unwrap();
    let member_ids: BTreeSet<Uuid> =
        copy.desired.sessions.iter().map(|member| member.session_id).collect();
    assert_eq!(member_ids, BTreeSet::from([ha, oiii]), "the duplicate holds both sessions");
    assert_eq!(copy.held_frames.len(), after.held_frames.len(), "the duplicate's totals");
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(
        matches!(refused, LibraryError::InvalidInput(ref message) if message.contains("offline")),
        "{refused}"
    );
    let inputs = world.library.catalog().apply_inputs(duplicate.id).await.unwrap();
    assert!(inputs.installed.is_none(), "the duplicate's Apply changed nothing");
    fs::rename(&away, &archive_root).unwrap();
}

/// PRJ-FR-14, PRJ-AC-21: an open Project with pending changes is held back at
/// the catalog, not only in the UI: Wrap up's blocker counts them, its reason
/// reads "Apply or discard N changes first", and Close is refused.
#[tokio::test]
async fn pending_changes_block_wrap_up_and_close() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await;
    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let desired = world.catalog().project_desired(world.project).await.unwrap();
    world
        .catalog()
        .remove_project_sessions(world.project, desired.revision, &[ha.id, oiii.id])
        .await
        .unwrap();
    // Discarding the group's removal leaves the two session removals.
    let group = world
        .catalog()
        .project_pending_changes(world.project)
        .await
        .unwrap()
        .into_iter()
        .find(|change| matches!(change, PendingChange::GroupRemoved { .. }))
        .expect("the emptied group's removal is pending");
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().discard_project_change(world.project, revision, &group).await.unwrap();

    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.blocker, Some(WrapUpBlocker::PendingChanges { count: 2 }), "{status:#?}");
    assert_eq!(status.lifecycle, ProjectLifecycle::Open);
    let trash = bin(&world);
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: status.desired_revision,
        archive: None,
    };
    let refused =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input", "{refused}");
    let after = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(after.lifecycle, ProjectLifecycle::Open, "the Project stays open");
}
