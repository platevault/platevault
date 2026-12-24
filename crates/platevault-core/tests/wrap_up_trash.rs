// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Wrap up's Trash step from review to execution (spec 071 STO-FR-14/15/16,
//! STO-AC-18/19/21/23/28; astro_plan-qg7e8, astro_plan-ibho9) on the Apply
//! world: real files, a real catalog and a stand-in OS Trash.

#[path = "support/apply.rs"]
mod apply_support;
#[path = "support/cleanup.rs"]
mod cleanup_support;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use apply_support::{catalogued, world, World, HA, OIII};
use cleanup_support::ScopedTrash;
use platevault_core::apply::Unattended;
use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::projects::SessionToAdd;
use platevault_core::*;
use uuid::Uuid;

fn bin(world: &World) -> Arc<ScopedTrash> {
    ScopedTrash::new(&world.temp.path().join("bin"))
}

/// Proceed through Clean up with nothing ticked, so the Trash step opens.
async fn past_clean_up(world: &World) {
    let trash = bin(world);
    let review = world.library.clean_up_review(world.project, trash.dyn_trash()).await.unwrap();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: Vec::new(),
    };
    world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
}

fn group(review: &TrashReview, group: TrashGroup) -> &TrashGroupOffer {
    review.groups.iter().find(|offer| offer.group == group).unwrap()
}

/// A file the user's tool wrote under the Project folder.
fn write(world: &World, relative: &str, bytes: &[u8]) -> PathBuf {
    let path = world.folder().join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    path
}

fn len(path: &Path) -> u64 {
    fs::metadata(path).unwrap().len()
}

/// The size a candidate holding `path` is offered with.
fn offered_size(offer: &TrashGroupOffer, path: &Path) -> u64 {
    let native = NativePath::from_path(path);
    offer
        .items
        .iter()
        .find(|item| item.files.contains(&native))
        .unwrap_or_else(|| panic!("{} is not offered: {offer:#?}", path.display()))
        .size_bytes
}

/// The world at its Trash step with both sessions' frames Unusable.
async fn rejected_world() -> World {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    for light in [HA[0], OIII[0]] {
        let session = world.session_of(&world.captures, light).await;
        world.mark(&session, Quality::Unusable).await;
    }
    world.apply().await;
    past_clean_up(&world).await;
    world
}

/// STO-FR-14: the size offered is the expected reclaim. A rejected frame
/// another name outside the Trash set still holds adds nothing; two names
/// of one `Processing/` file that both move count its bytes once.
#[tokio::test]
async fn trash_size_excludes_bytes_another_hard_link_keeps() {
    let world = rejected_world().await;
    let outside = world.temp.path().join("Elsewhere/Light_001.fits");
    fs::create_dir_all(outside.parent().unwrap()).unwrap();
    fs::hard_link(world.light(HA[0]), &outside).unwrap();
    let wbpp = write(&world, "Processing/WBPP/registered/r_001.xisf", &[7; 4096]);
    let siril = world.folder().join("Processing/Siril/r_001.xisf");
    fs::create_dir_all(siril.parent().unwrap()).unwrap();
    fs::hard_link(&wbpp, &siril).unwrap();

    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();

    let rejected = group(&review, TrashGroup::RejectedFrames);
    assert_eq!(offered_size(rejected, &world.light(HA[0])), 0, "{rejected:#?}");
    assert_eq!(offered_size(rejected, &world.light(HA[1])), len(&world.light(HA[1])));
    let whole: u64 = [HA[1], OIII[0], OIII[1]].iter().map(|light| len(&world.light(light))).sum();
    assert_eq!(rejected.size_bytes, whole, "the linked frame adds nothing: {rejected:#?}");
    let processing = group(&review, TrashGroup::ProcessingFiles);
    assert_eq!(processing.items.len(), 2, "both names are offered: {processing:#?}");
    assert_eq!(processing.size_bytes, 4096, "one file's bytes count once: {processing:#?}");
}

/// A second open Project on `world`'s library with its target, rig and
/// processing location, as its own [`World`], holding `session`'s frames
/// and Applied, so its View places them.
async fn other_project(world: &World, name: &str, light: &str) -> World {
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
    let session = world.session_of(&world.captures, light).await.id;
    let expected = catalog.project_desired(other.id).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: session,
        expected: None,
        decision_revision: world
            .catalog()
            .session(session)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: catalog.session_current_target(session).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.id, expected, &adds, None).await.unwrap();
    let other = World {
        temp: tempfile::tempdir().unwrap(),
        db: world.db.clone(),
        library: Arc::clone(&world.library),
        captures: world.captures.clone(),
        calibration: world.calibration.clone(),
        parent: world.parent.clone(),
        project: other.id,
        group: Uuid::new_v4(),
        rig: world.rig,
    };
    let preview = other.preview().await;
    other.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    other
}

/// Close `world`'s Project without archiving, past Clean up and Trash.
async fn close(world: &World) {
    past_clean_up(world).await;
    let trash = bin(world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let request =
        TrashRequest { project_id: world.project, digest: review.digest, ticked: Vec::new() };
    world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
    let desired_revision =
        world.library.wrap_up_status(world.project).await.unwrap().desired_revision;
    let request = CloseRequest { project_id: world.project, desired_revision, archive: None };
    let report = world.library.close_project(&request, trash.dyn_trash(), &Unattended).await;
    assert_eq!(report.unwrap().lifecycle, ProjectLifecycle::Closed);
}

/// Close `world`'s Project with Archive to a new Captures location, moving
/// its sessions there and repointing its kept View; the location's root.
async fn archive(world: &World) -> PathBuf {
    past_clean_up(world).await;
    let trash = bin(world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let request =
        TrashRequest { project_id: world.project, digest: review.digest, ticked: Vec::new() };
    world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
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
    let review = world.library.wrap_up_archive_review(world.project, location.id).await.unwrap();
    let sessions: Vec<Uuid> = review.sessions.iter().map(|offer| offer.session_id).collect();
    assert!(!sessions.is_empty(), "{review:#?}");
    let desired_revision =
        world.library.wrap_up_status(world.project).await.unwrap().desired_revision;
    let request = CloseRequest {
        project_id: world.project,
        desired_revision,
        archive: Some(ArchiveSelection {
            destination: location.id,
            sessions,
            digest: review.digest,
            originals: platevault_core::ArchiveOriginals::Trash,
        }),
    };
    let report = world.library.close_project(&request, trash.dyn_trash(), &Unattended).await;
    assert_eq!(report.unwrap().lifecycle, ProjectLifecycle::Archived);
    root
}

/// STO-AC-18, PRJ-FR-15: the rejected-frames row offers the Unusable frames
/// a Closed or an Archived Project's kept View holds, and lists those an
/// open Project's View places as not selectable, naming that Project.
#[tokio::test]
async fn rejected_frames_in_an_open_view_are_refused_and_a_closed_kept_view_is_offered() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let _open = other_project(&world, "Sadr region", HA[0]).await;
    let closed = other_project(&world, "Pelican", OIII[0]).await;
    close(&closed).await;
    // Archive moves only sessions no open Project holds: this Project lets
    // go of the OIII session while Veil archives it, then takes it back.
    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let ha = world.session_of(&world.captures, HA[0]).await;
    let archived = other_project(&world, "Veil", OIII[0]).await;
    let ids = [world.project.to_string(), oiii.id.to_string()];
    for sql in [
        "DELETE FROM project_capture_copies WHERE project_id = ?1 AND capture_key IN \
         (SELECT capture_key FROM project_captures WHERE project_id = ?1 AND session_id = ?2)",
        "DELETE FROM project_captures WHERE project_id = ?1 AND session_id = ?2",
        "DELETE FROM project_sessions WHERE project_id = ?1 AND session_id = ?2",
    ] {
        world.sql(sql, &[&ids[0], &ids[1]]).await;
    }
    world.bump().await;
    world.apply().await;
    let archive_root = archive(&archived).await;
    let expected = world.catalog().project_desired(world.project).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: oiii.id,
        expected: None,
        decision_revision: world
            .catalog()
            .session(oiii.id)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.catalog().session_current_target(oiii.id).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(world.project, expected, &adds, None).await.unwrap();
    for session in [&ha, &oiii] {
        world.mark(session, Quality::Unusable).await;
    }
    world.apply().await;
    past_clean_up(&world).await;

    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();

    let rejected = group(&review, TrashGroup::RejectedFrames);
    let mut offered: Vec<&NativePath> =
        rejected.items.iter().flat_map(|item| &item.files).collect();
    offered.sort_by_key(|path| path.display());
    assert_eq!(offered.len(), OIII.len(), "{rejected:#?}");
    for path in offered {
        let path = path.to_path_buf().unwrap();
        assert!(path.starts_with(&archive_root), "the archived copy is offered: {rejected:#?}");
    }
    assert_eq!(rejected.refused.len(), 2, "{rejected:#?}");
    for refusal in &rejected.refused {
        assert_eq!(refusal.reason.code, ReasonCode::InProjectView, "{refusal:#?}");
        assert!(refusal.reason.detail.contains("Sadr region"), "{refusal:#?}");
        assert!(!refusal.reason.detail.contains("Pelican"), "{refusal:#?}");
        assert!(!refusal.reason.detail.contains("Veil"), "{refusal:#?}");
    }
}

/// Rewrite `path` in place with the same length, keeping its mtime.
fn rewrite_in_place(path: &Path) {
    let mut bytes = fs::read(path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(&bytes).unwrap();
    file.set_modified(modified).unwrap();
    file.sync_all().unwrap();
}

/// An OS Trash whose removal deletes `immediate` outright from the second
/// time it is asked about it: the review sees a Trash that keeps it, and
/// support changes before execution starts.
struct LateImmediate {
    inner: Arc<ScopedTrash>,
    immediate: PathBuf,
    asked: Mutex<BTreeMap<PathBuf, usize>>,
}

impl OsTrash for LateImmediate {
    fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
        let count = {
            let mut asked = self.asked.lock().unwrap();
            let count = asked.entry(entry.to_path_buf()).or_default();
            *count += 1;
            let seen = *count;
            drop(asked);
            seen
        };
        if entry == self.immediate && count > 1 {
            return TrashSupport::Unsupported {
                reason: TrashUnsupported::DeletesImmediately,
                detail: format!("removing {} deletes it immediately", entry.display()),
            };
        }
        self.inner.support(entry, size_bytes)
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), MoveRefused> {
        self.inner.move_to_trash(entry, reviewed)
    }
}

/// STO-AC-19, STO-FR-15: after the user approves the rejected frames, a
/// frame whose bytes changed with size and mtime kept and a frame on a
/// location whose removal has deleted immediately since the review are both
/// refused, named and left in place; the others go to the OS Trash and read
/// Trashed. The support change doesn't stop the batch.
#[tokio::test]
async fn approved_rejected_frames_that_drift_or_would_be_deleted_are_refused_at_the_move() {
    let world = rejected_world().await;
    let bin = bin(&world);
    let trash: Arc<dyn OsTrash> = Arc::new(LateImmediate {
        inner: Arc::clone(&bin),
        immediate: world.light(OIII[0]),
        asked: Mutex::new(BTreeMap::new()),
    });
    let review = world.library.trash_review(world.project, Arc::clone(&trash)).await.unwrap();
    assert_eq!(group(&review, TrashGroup::RejectedFrames).items.len(), 4, "{review:#?}");
    rewrite_in_place(&world.light(HA[0]));

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::RejectedFrames],
    };
    let report = world.library.wrap_up_trash(&request, trash).await.unwrap();

    let mut moved = report.moved.clone();
    moved.sort_by_key(NativePath::display);
    let expected: Vec<NativePath> =
        [HA[1], OIII[1]].iter().map(|light| NativePath::from_path(&world.light(light))).collect();
    assert_eq!(moved, expected, "{report:#?}");
    let reason = |light: &str| {
        let path = NativePath::from_path(&world.light(light));
        let refusal = report.refused.iter().find(|refusal| refusal.path == path);
        refusal.unwrap_or_else(|| panic!("{light} is not refused: {report:#?}")).reason.code
    };
    assert_eq!(reason(HA[0]), ReasonCode::SourceDrift);
    assert_eq!(reason(OIII[0]), ReasonCode::TrashUnsupported);
    assert_eq!(report.refused.len(), 2, "{report:#?}");
    for light in [HA[0], OIII[0]] {
        assert!(world.light(light).exists(), "{light} stays in place");
        let asset = world.asset_at(&world.captures, light).await;
        assert_ne!(asset.availability, Availability::Trashed, "{light}");
    }
    let mut binned = bin.moved();
    binned.sort();
    assert_eq!(binned, [world.light(HA[1]), world.light(OIII[1])], "nothing is deleted outright");
    for light in [HA[1], OIII[1]] {
        assert!(!world.light(light).exists(), "{light} went to the OS Trash");
        let asset = world.asset_at(&world.captures, light).await;
        assert_eq!(asset.availability, Availability::Trashed, "{light}");
    }
}

/// STO-AC-21, D-W97/D-W98: the processing row offers every file below
/// `Processing/` across its tool folders and nothing of `Output/`; after the
/// user confirms, every offered file goes to the OS Trash and `Output/`
/// stays. (The adopted master's generated source is covered by
/// `wrap_up.rs::trash_offers_an_adopted_master_source_as_a_duplicate_and_never_output`.)
#[tokio::test]
async fn processing_row_counts_every_tool_folder_and_never_output() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    past_clean_up(&world).await;
    let tools: Vec<PathBuf> = [
        "Processing/WBPP/registered/r_001.xisf",
        "Processing/WBPP/registered/r_002.xisf",
        "Processing/WBPP/logs/run.log",
        "Processing/Siril/process/pp_001.fit",
        "Processing/Siril/process/pp_002.fit",
    ]
    .iter()
    .map(|relative| write(&world, relative, relative.as_bytes()))
    .collect();
    let results: Vec<PathBuf> = ["Output/NGC7000_final.xisf", "Output/NGC7000_final.jpg"]
        .iter()
        .map(|relative| write(&world, relative, relative.as_bytes()))
        .collect();
    let trash = bin(&world);

    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();

    let processing = group(&review, TrashGroup::ProcessingFiles);
    let mut offered: Vec<NativePath> =
        processing.items.iter().flat_map(|item| item.files.clone()).collect();
    offered.sort_by_key(NativePath::display);
    let mut expected: Vec<NativePath> =
        tools.iter().map(|path| NativePath::from_path(path)).collect();
    expected.sort_by_key(NativePath::display);
    assert_eq!(offered, expected, "{processing:#?}");
    assert_eq!(processing.size_bytes, tools.iter().map(|path| len(path)).sum::<u64>());

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let report = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();

    assert_eq!(report.moved.len(), tools.len(), "{report:#?}");
    assert!(report.refused.is_empty(), "{report:#?}");
    assert!(tools.iter().all(|path| !path.exists()));
    assert_eq!(trash.moved().len(), tools.len(), "nothing is deleted outright");
    assert!(results.iter().all(|path| path.exists()), "Output/ stays");
}

/// A second Captures location `Captures-B` holding byte-identical copies of
/// `lights`, registered after the world's and scanned in before the world's
/// sessions are held.
async fn second_location(world: &World, lights: &[&str]) -> (Location, PathBuf) {
    let root = world.temp.path().join("Captures-B");
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let location = world
        .library
        .register_location(
            NativePath::from_path(&root),
            "Captures-B".into(),
            LocationRole::Captures,
        )
        .await
        .unwrap();
    let metadata: BTreeMap<String, CaptureMetadata> = apply_support::lights().into_iter().collect();
    let files: Vec<(String, CaptureMetadata, Vec<u8>)> = lights
        .iter()
        .map(|light| {
            ((*light).to_owned(), metadata[*light].clone(), fs::read(world.light(light)).unwrap())
        })
        .collect();
    apply_support::scan_files(&world.library, &location, &root, &files).await;
    (location, root)
}

/// Hold the world's Ha and OIII sessions and Apply, then pass Clean up.
async fn held_at_trash(world: &World) {
    world.hold(HA[0]).await;
    world.hold(OIII[0]).await;
    world.apply().await;
    past_clean_up(world).await;
}
fn duplicate_of<'r>(offer: &'r TrashGroupOffer, path: &Path) -> Option<&'r TrashCandidate> {
    let native = NativePath::from_path(path);
    offer.items.iter().find(|item| item.files == [native.clone()])
}

/// What a frame's record holds: its applicable quality, the sessions and
/// Projects its copies belong to, and how many copies are online. A
/// membership names its owner only: a Project holding the moved copy is
/// repointed to the kept one.
#[derive(Debug)]
#[cfg(unix)]
struct FrameRecord {
    quality: ApplicableQuality,
    memberships: Vec<Uuid>,
    available: usize,
}

/// The record of the frame whose original is the Captures copy at `light`.
#[cfg(unix)]
async fn frame_record(world: &World, light: &str) -> FrameRecord {
    let original = world.asset_at(&world.captures, light).await.id;
    let basis = world.catalog().trash_basis(world.project).await.unwrap();
    let frame = basis
        .frames
        .iter()
        .find(|frame| frame.copies.iter().any(|copy| copy.id == original))
        .unwrap_or_else(|| panic!("{light} has no frame: {:#?}", basis.frames));
    let session = world.session_of(&world.captures, light).await.id;
    let (_, held) = world.catalog().project_desired_and_held_frames(world.project).await.unwrap();
    let mut memberships: Vec<Uuid> =
        held.iter().filter(|held| held.capture_key == frame.key).map(|_| world.project).collect();
    memberships.push(session);
    memberships.sort();
    FrameRecord {
        quality: frame.quality,
        memberships,
        available: frame
            .copies
            .iter()
            .filter(|copy| copy.availability == Availability::Available)
            .count(),
    }
}

/// STO-AC-23, D-W74: each extra copy is offered naming the kept copy it
/// relies on. A copy whose bytes changed with size and mtime kept, and one
/// whose kept copy can no longer be read, are refused at the move and left;
/// the third goes to the OS Trash and its frame keeps its record with one
/// copy fewer.
#[cfg(unix)] // An unreadable file needs Unix permissions.
#[tokio::test]
async fn approved_duplicate_copies_refuse_drift_and_an_unreadable_kept_copy() {
    use std::os::unix::fs::PermissionsExt as _;

    let world = catalogued(ViewMode::Symlinks).await;
    let lights = [HA[0], HA[1], OIII[0]];
    let (location, root) = second_location(&world, &lights).await;
    held_at_trash(&world).await;
    let trash = bin(&world);

    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();

    let duplicates = group(&review, TrashGroup::DuplicateCopies);
    assert_eq!(duplicates.items.len(), 3, "{duplicates:#?}");
    for light in lights {
        let extra = duplicate_of(duplicates, &root.join(light))
            .unwrap_or_else(|| panic!("{light} is not offered: {duplicates:#?}"));
        assert_eq!(extra.kept, Some(NativePath::from_path(&world.light(light))), "{extra:#?}");
    }
    assert!(!duplicates.preselected);
    rewrite_in_place(&root.join(HA[0]));
    let kept = world.light(HA[1]);
    fs::set_permissions(&kept, fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads a file whatever its mode: there the kept copy stays
    // readable, so only the surviving frame's record is checked.
    let unreadable = fs::File::open(&kept).is_err();

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::DuplicateCopies],
    };
    let before = frame_record(&world, OIII[0]).await;
    let report = world.library.wrap_up_trash(&request, trash.dyn_trash()).await;
    fs::set_permissions(&kept, fs::Permissions::from_mode(0o644)).unwrap();
    let report = report.unwrap();

    let after = frame_record(&world, OIII[0]).await;
    assert_eq!(after.quality, before.quality, "the frame keeps its quality");
    assert_eq!(after.memberships, before.memberships, "the frame keeps its memberships");
    assert_eq!(after.available, before.available - 1, "one copy fewer: {after:#?}");
    let moved = NativePath::from_path(&root.join(OIII[0]));
    if !unreadable {
        assert!(report.moved.contains(&moved), "{report:#?}");
        return;
    }
    assert_eq!(report.moved, [moved], "{report:#?}");
    assert_eq!(report.refused.len(), 2, "{report:#?}");
    let reason = |path: &Path| {
        let native = NativePath::from_path(path);
        let refusal = report.refused.iter().find(|refusal| refusal.path == native);
        refusal.unwrap_or_else(|| panic!("{} is not refused: {report:#?}", path.display()))
    };
    assert_eq!(reason(&root.join(HA[0])).reason.code, ReasonCode::SourceDrift);
    let unproven = reason(&root.join(HA[1]));
    assert_eq!(unproven.reason.code, ReasonCode::KeptCopyUnproven, "{unproven:#?}");
    assert!(unproven.reason.detail.contains(&*kept.to_string_lossy()), "{unproven:#?}");
    assert!(root.join(HA[0]).exists() && root.join(HA[1]).exists());
    assert_eq!(trash.moved(), [root.join(OIII[0])], "nothing is deleted outright");
    let moved = world.asset_at(&location, OIII[0]).await;
    assert_eq!(moved.availability, Availability::Trashed);
    let original = world.asset_at(&world.captures, OIII[0]).await;
    assert_eq!(original.availability, Availability::Available, "the frame keeps its record");
}

/// STO-AC-28, D-W116: of three byte-identical copies, two in the
/// earliest-registered Captures location and one in a later one, the copy
/// catalogued first is kept, though the later twin's path sorts first; the other two are offered and nothing moves at
/// review.
#[tokio::test]
async fn a_tie_in_one_location_keeps_the_copy_catalogued_first() {
    let world = catalogued(ViewMode::Symlinks).await;
    let (_, root) = second_location(&world, &[HA[0]]).await;
    let captures = world.captures.path.to_path_buf().unwrap();
    let twin = "2026-10-12/Aa/Light_001.fits";
    let mut files: Vec<(String, CaptureMetadata, Vec<u8>)> = apply_support::lights()
        .into_iter()
        .map(|(relative, metadata)| {
            let bytes = fs::read(captures.join(&relative)).unwrap();
            (relative, metadata, bytes)
        })
        .collect();
    let ha = files[0].clone();
    files.push((twin.to_owned(), ha.1, ha.2));
    apply_support::scan_files(&world.library, &world.captures, &captures, &files).await;
    held_at_trash(&world).await;

    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();

    let duplicates = group(&review, TrashGroup::DuplicateCopies);
    let kept = NativePath::from_path(&world.light(HA[0]));
    for extra in [captures.join(twin), root.join(HA[0])] {
        let offered = duplicate_of(duplicates, &extra)
            .unwrap_or_else(|| panic!("{} is not offered: {duplicates:#?}", extra.display()));
        assert_eq!(offered.kept.as_ref(), Some(&kept), "{offered:#?}");
    }
    assert!(duplicate_of(duplicates, &world.light(HA[0])).is_none(), "{duplicates:#?}");
    assert!(!duplicates.preselected);
    assert!(
        captures.join(twin).exists() && root.join(HA[0]).exists() && world.light(HA[0]).exists()
    );
}

/// STO-FR-14/15: the size shown is read from the disk, so a frame removed
/// after the review shows a different size, but the consent still holds:
/// the missing frame is refused by name and the other approved frames move.
#[tokio::test]
async fn a_frame_gone_since_review_is_refused_and_the_others_still_move() {
    let world = rejected_world().await;
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    fs::remove_file(world.light(OIII[1])).unwrap();

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::RejectedFrames],
    };
    let report = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();

    let gone = NativePath::from_path(&world.light(OIII[1]));
    assert!(report.refused.iter().any(|refusal| refusal.path == gone), "{report:#?}");
    assert_eq!(report.moved.len(), 3, "{report:#?}");
    assert_eq!(trash.moved().len(), 3);
}

/// STO-FR-15: a `Processing/` file a tool rewrites between review and
/// confirmation is not moved under the old consent, even when it grew; the
/// request is stale and nothing moves.
#[tokio::test]
async fn a_processing_file_rewritten_since_review_stales_the_consent() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    past_clean_up(&world).await;
    let file = write(&world, "Processing/WBPP/registered/r_001.xisf", b"first run");
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    fs::write(&file, b"second run, more bytes").unwrap();

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let result = world.library.wrap_up_trash(&request, trash.dyn_trash()).await;

    assert_eq!(result.unwrap_err().code(), LibraryErrorCode::Conflict);
    assert_eq!(fs::read(&file).unwrap(), b"second run, more bytes");
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
}

/// Every approved `Processing/` file that changed or went is named in the
/// refusal with its path and why, and nothing moves, not even the sibling
/// that did not change.
#[tokio::test]
async fn every_approved_file_changed_or_gone_is_named_and_nothing_moves() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    past_clean_up(&world).await;
    let first = write(&world, "Processing/WBPP/a.xisf", b"first run");
    let second = write(&world, "Processing/WBPP/b.xisf", b"second run");
    let gone = write(&world, "Processing/WBPP/c.xisf", b"third run");
    let kept = write(&world, "Processing/WBPP/d.xisf", b"fourth run");
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    fs::write(&first, b"first run, rewritten").unwrap();
    fs::write(&second, b"second run, rewritten").unwrap();
    fs::remove_file(&gone).unwrap();

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let error = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap_err();

    let response = error.response(None, None);
    assert_eq!(response.code, LibraryErrorCode::Conflict);
    let named: BTreeMap<PathBuf, ReasonCode> = response
        .refused
        .iter()
        .map(|item| (item.path.to_path_buf().unwrap(), item.reason.code))
        .collect();
    assert_eq!(
        named,
        BTreeMap::from([
            (first.clone(), ReasonCode::SourceDrift),
            (second.clone(), ReasonCode::SourceDrift),
            (gone, ReasonCode::SourceUnavailable),
        ])
    );
    assert!(kept.exists());
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
}

/// A `Processing/` file still on disk but no longer eligible, rewritten to
/// the bytes of an offered master, is refused as changed, never as gone.
#[tokio::test]
async fn an_approved_file_rewritten_to_protected_bytes_is_changed_not_gone() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    past_clean_up(&world).await;
    let master = write(&world, "Processing/WBPP/master/masterFlat_Ha.fit", b"master bytes");
    let file = write(&world, "Processing/WBPP/a.xisf", b"first run");
    let classification = Classification {
        kind: InputKind::Flat,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(30),
            detector: "test".into(),
        }),
    };
    world
        .catalog()
        .offer_processing_master(
            world.project,
            &NativePath::from_path(Path::new("WBPP/master/masterFlat_Ha.fit")),
            &apply_support::digest(&master),
            &classification,
            None,
        )
        .await
        .unwrap();
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let native = NativePath::from_path(&file);
    assert!(
        group(&review, TrashGroup::ProcessingFiles).items.iter().any(|i| i.files.contains(&native)),
        "{review:#?}"
    );
    fs::write(&file, b"master bytes").unwrap();

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let error = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap_err();

    let response = error.response(None, None);
    let named: Vec<(NativePath, ReasonCode)> =
        response.refused.iter().map(|item| (item.path.clone(), item.reason.code)).collect();
    assert_eq!(named, [(native, ReasonCode::SourceDrift)], "{response:#?}");
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
}

/// A duplicate copy whose plan changed since review is refused with its own
/// id and path, not the Project folder.
#[tokio::test]
async fn a_changed_duplicate_is_refused_with_its_id_and_path() {
    let world = catalogued(ViewMode::Symlinks).await;
    let (location, root) = second_location(&world, &[OIII[0]]).await;
    held_at_trash(&world).await;
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let keeper = world.asset_at(&world.captures, OIII[0]).await;
    let extra = world.asset_at(&location, OIII[0]).await;
    world
        .sql(
            "UPDATE assets SET fingerprint = json_set(fingerprint, '$.identity.fileId', \
             'refreshed') WHERE id = ?1",
            &[&keeper.id.to_string()],
        )
        .await;

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::DuplicateCopies],
    };
    let error = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap_err();

    let response = error.response(None, None);
    let named: Vec<(Option<Uuid>, NativePath, ReasonCode)> = response
        .refused
        .iter()
        .map(|item| (item.id, item.path.clone(), item.reason.code))
        .collect();
    assert_eq!(
        named,
        [(Some(extra.id), NativePath::from_path(&root.join(OIII[0])), ReasonCode::SourceDrift)],
        "{response:#?}"
    );
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
}

/// STO-FR-04/15: the consent covers only the ticked rows. A `Processing/`
/// file rewritten in place, size and mtime kept, after the review stales
/// nothing when only the rejected frames were ticked: they all move.
#[tokio::test]
async fn a_change_to_an_unticked_row_does_not_stop_the_ticked_one() {
    let world = rejected_world().await;
    let log = write(&world, "Processing/WBPP/logs/run.log", b"first run");
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    assert_eq!(group(&review, TrashGroup::RejectedFrames).items.len(), 4, "{review:#?}");
    rewrite_in_place(&log);

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::RejectedFrames],
    };
    let report = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();

    assert_eq!(report.moved.len(), 4, "{report:#?}");
    assert!(report.refused.is_empty(), "{report:#?}");
    assert!(log.exists(), "the unticked row moves nothing");
}

/// STO-FR-15/16: the consent binds the kept copy's identity, not only its
/// path. A rescan that refreshes the kept copy's recorded file ID under an
/// unchanged path is a new review: the duplicates row is stale.
#[tokio::test]
async fn a_kept_copy_whose_identity_changed_since_review_stales_the_consent() {
    let world = catalogued(ViewMode::Symlinks).await;
    second_location(&world, &[OIII[0]]).await;
    held_at_trash(&world).await;
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let duplicates = group(&review, TrashGroup::DuplicateCopies);
    assert_eq!(duplicates.items.len(), 1, "{duplicates:#?}");
    let keeper = world.asset_at(&world.captures, OIII[0]).await;
    world
        .sql(
            "UPDATE assets SET fingerprint = json_set(fingerprint, '$.identity.fileId', \
             'refreshed') WHERE id = ?1",
            &[&keeper.id.to_string()],
        )
        .await;
    let refreshed = world.asset_at(&world.captures, OIII[0]).await;
    assert_eq!(refreshed.fingerprint.identity.file_id.as_deref(), Some("refreshed"));
    assert_eq!(refreshed.relative_path, keeper.relative_path);

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest.clone(),
        ticked: vec![TrashGroup::DuplicateCopies],
    };
    let result = world.library.wrap_up_trash(&request, trash.dyn_trash()).await;

    assert_eq!(result.unwrap_err().code(), LibraryErrorCode::Conflict);
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
    let again = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    assert_ne!(again.digest, review.digest);
}

/// An OS Trash that won't keep `refused`: the review lists it as refused.
struct Refuses {
    inner: Arc<ScopedTrash>,
    refused: PathBuf,
}

impl OsTrash for Refuses {
    fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
        if entry == self.refused {
            return TrashSupport::Unsupported {
                reason: TrashUnsupported::DeletesImmediately,
                detail: format!("removing {} deletes it immediately", entry.display()),
            };
        }
        self.inner.support(entry, size_bytes)
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), MoveRefused> {
        self.inner.move_to_trash(entry, reviewed)
    }
}

/// STO-FR-15: the consent covers only the offered items. A `Processing/`
/// file the review refused, rewritten in place afterwards, never stops the
/// approved file beside it from moving, and is itself left in place.
#[tokio::test]
async fn a_refused_file_changed_since_review_does_not_block_an_approved_move() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    past_clean_up(&world).await;
    let output = write(&world, "Processing/WBPP/registered/r_001.xisf", b"registered frame");
    let log = write(&world, "Processing/WBPP/logs/run.log", b"first run");
    let bin = bin(&world);
    let trash: Arc<dyn OsTrash> =
        Arc::new(Refuses { inner: Arc::clone(&bin), refused: log.clone() });
    let review = world.library.trash_review(world.project, Arc::clone(&trash)).await.unwrap();
    let processing = group(&review, TrashGroup::ProcessingFiles);
    assert_eq!(processing.items.len(), 1, "{processing:#?}");
    assert_eq!(processing.refused.len(), 1, "{processing:#?}");
    rewrite_in_place(&log);

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let report = world.library.wrap_up_trash(&request, trash).await.unwrap();

    assert_eq!(report.moved, [NativePath::from_path(&output)], "{report:#?}");
    assert_eq!(bin.moved(), std::slice::from_ref(&output));
    assert!(log.exists(), "the refused log stays");
}

/// STO-FR-15: execution rechecks only the approved paths. A folder holding
/// only the refused log, unreadable at execution, never fails the batch or
/// stops the approved output beside it from moving.
#[cfg(unix)] // An unreadable folder needs Unix permissions.
#[tokio::test]
async fn an_unreadable_folder_of_a_refused_file_does_not_block_an_approved_move() {
    use std::os::unix::fs::PermissionsExt as _;

    /// Restores the folder's mode however the test ends.
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    past_clean_up(&world).await;
    let output = write(&world, "Processing/WBPP/registered/r_001.xisf", b"registered frame");
    let log = write(&world, "Processing/WBPP/logs/run.log", b"first run");
    let bin = bin(&world);
    let trash: Arc<dyn OsTrash> =
        Arc::new(Refuses { inner: Arc::clone(&bin), refused: log.clone() });
    let review = world.library.trash_review(world.project, Arc::clone(&trash)).await.unwrap();
    let processing = group(&review, TrashGroup::ProcessingFiles);
    assert_eq!(processing.items.len(), 1, "{processing:#?}");
    assert_eq!(processing.refused.len(), 1, "{processing:#?}");

    let folder = log.parent().unwrap().to_path_buf();
    let _restore = Restore(folder.clone());
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads any folder whatever its mode: the probe needs a real denial.
    if fs::read_dir(&folder).is_ok() {
        return;
    }

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let report = world.library.wrap_up_trash(&request, trash).await.unwrap();

    assert_eq!(report.moved, [NativePath::from_path(&output)], "{report:#?}");
    assert_eq!(bin.moved(), std::slice::from_ref(&output));
}

/// STO-FR-15: execution lists no folder. An approved file whose folder can
/// be crossed but not listed (`-wx`) at execution is still reached by its
/// reviewed path, rechecked and moved.
#[cfg(unix)] // A folder that can't be listed needs Unix permissions.
#[tokio::test]
async fn an_approved_file_in_a_folder_that_cannot_be_listed_still_moves() {
    use std::os::unix::fs::PermissionsExt as _;

    /// Restores the folder's mode however the test ends.
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    past_clean_up(&world).await;
    let output = write(&world, "Processing/WBPP/registered/r_001.xisf", b"registered frame");
    let bin = bin(&world);
    let review = world.library.trash_review(world.project, bin.dyn_trash()).await.unwrap();
    let processing = group(&review, TrashGroup::ProcessingFiles);
    assert_eq!(processing.items.len(), 1, "{processing:#?}");

    let folder = output.parent().unwrap().to_path_buf();
    let _restore = Restore(folder.clone());
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o300)).unwrap();
    // Root lists any folder whatever its mode: the probe needs a real denial.
    if fs::read_dir(&folder).is_ok() {
        return;
    }

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let report = world.library.wrap_up_trash(&request, bin.dyn_trash()).await.unwrap();

    assert_eq!(report.moved, [NativePath::from_path(&output)], "{report:#?}");
    assert_eq!(bin.moved(), std::slice::from_ref(&output));
}

/// STO-FR-15: the digest binds which items the review offered. A digest
/// whose offered-item mask was damaged is refused before anything is
/// journaled, moved or recorded.
#[tokio::test]
async fn a_damaged_offer_mask_is_refused_before_anything_moves() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    past_clean_up(&world).await;
    let files = [
        write(&world, "Processing/WBPP/registered/r_001.xisf", b"first"),
        write(&world, "Processing/WBPP/registered/r_002.xisf", b"second"),
    ];
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    assert_eq!(group(&review, TrashGroup::ProcessingFiles).items.len(), 2, "{review:#?}");
    // Each row's part is `<hash>:<mask>[:...]`; drop one offered item.
    let damaged: Vec<String> = review
        .digest
        .split('.')
        .map(|part| {
            let mut fields: Vec<String> = part.split(':').map(str::to_owned).collect();
            if fields[1] == "03" {
                fields[1] = "02".into();
            }
            fields.join(":")
        })
        .collect();
    let damaged = damaged.join(".");
    assert_ne!(damaged, review.digest, "the processing mask was found");

    let request = TrashRequest {
        project_id: world.project,
        digest: damaged,
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let result = world.library.wrap_up_trash(&request, trash.dyn_trash()).await;

    assert_eq!(result.unwrap_err().code(), LibraryErrorCode::Conflict);
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
    assert!(files.iter().all(|file| file.exists()));
    let again = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    assert_eq!(again.digest, review.digest, "nothing was recorded or moved");
}

/// STO-FR-15: a rejected frame kept in two locations, of which only the
/// second copy's recorded identity changed since review, is refused naming
/// that copy, not the first, and nothing moves.
#[tokio::test]
async fn a_rejected_frame_refusal_names_the_copy_that_changed() {
    let world = catalogued(ViewMode::Symlinks).await;
    let (location, root) = second_location(&world, &[OIII[0]]).await;
    world.hold(HA[0]).await;
    world.hold(OIII[0]).await;
    world.apply().await;
    for light in [HA[0], OIII[0]] {
        let session = world.session_of(&world.captures, light).await;
        world.mark(&session, Quality::Unusable).await;
    }
    world.apply().await;
    past_clean_up(&world).await;
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let rejected = group(&review, TrashGroup::RejectedFrames);
    let frame = rejected
        .items
        .iter()
        .find(|item| item.files.contains(&NativePath::from_path(&root.join(OIII[0]))))
        .unwrap_or_else(|| panic!("no two-copy frame: {rejected:#?}"));
    assert_eq!(frame.files.len(), 2, "{frame:#?}");
    let frame_id = frame.id;
    // The copy the refusal lists second, whichever location that is.
    let second = frame.files[1].to_path_buf().unwrap();
    let at = if second.starts_with(&root) { &location } else { &world.captures };
    let changed = world.asset_at(at, OIII[0]).await;
    world
        .sql(
            "UPDATE assets SET fingerprint = json_set(fingerprint, '$.identity.fileId', \
             'refreshed') WHERE id = ?1",
            &[&changed.id.to_string()],
        )
        .await;

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::RejectedFrames],
    };
    let error = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap_err();

    let response = error.response(None, None);
    let named: Vec<(Option<Uuid>, NativePath, ReasonCode)> = response
        .refused
        .iter()
        .map(|item| (item.id, item.path.clone(), item.reason.code))
        .collect();
    assert_eq!(
        named,
        [(frame_id, NativePath::from_path(&second), ReasonCode::SourceDrift)],
        "{response:#?}"
    );
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
}

/// STO-FR-15: a rejected frame whose `Captures-B` copy lost its stored
/// content digest since review drops out of the plan whole; the refusal
/// still names that copy alone, checked against its own consented digest
/// row, and nothing moves.
#[tokio::test]
async fn a_rejected_frame_that_drops_out_of_the_plan_names_only_the_failing_copy() {
    // Which copy's capture keys the frame varies between worlds; only a frame
    // keyed by the `Captures-B` copy loses its row, so set up until it is.
    for _ in 0..32 {
        let world = catalogued(ViewMode::Symlinks).await;
        let (location, root) = second_location(&world, &[OIII[0]]).await;
        world.hold(HA[0]).await;
        world.hold(OIII[0]).await;
        world.apply().await;
        for light in [HA[0], OIII[0]] {
            let session = world.session_of(&world.captures, light).await;
            world.mark(&session, Quality::Unusable).await;
        }
        world.apply().await;
        past_clean_up(&world).await;
        let trash = bin(&world);
        let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
        let rejected = group(&review, TrashGroup::RejectedFrames);
        let frame = rejected
            .items
            .iter()
            .find(|item| item.files.contains(&NativePath::from_path(&root.join(OIII[0]))))
            .unwrap_or_else(|| panic!("no two-copy frame: {rejected:#?}"));
        assert_eq!(frame.files.len(), 2, "{frame:#?}");
        let frame_id = frame.id;
        let second = root.join(OIII[0]);
        let changed = world.asset_at(&location, OIII[0]).await;
        world
            .sql(
                "UPDATE assets SET fingerprint = json_remove(fingerprint, '$.contentSha256') \
                 WHERE id = ?1",
                &[&changed.id.to_string()],
            )
            .await;
        let now = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
        if group(&now, TrashGroup::RejectedFrames).items.iter().any(|item| item.id == frame_id) {
            continue;
        }

        let request = TrashRequest {
            project_id: world.project,
            digest: review.digest,
            ticked: vec![TrashGroup::RejectedFrames],
        };
        let error = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap_err();

        let response = error.response(None, None);
        let named: Vec<(Option<Uuid>, NativePath, ReasonCode)> = response
            .refused
            .iter()
            .map(|item| (item.id, item.path.clone(), item.reason.code))
            .collect();
        assert_eq!(
            named,
            [(frame_id, NativePath::from_path(&second), ReasonCode::SourceDrift)],
            "{response:#?}"
        );
        assert_eq!(trash.moved(), Vec::<PathBuf>::new());
        return;
    }
    panic!("the frame's row never dropped out of the plan");
}

/// STO-FR-15: an approved `Processing/` file whose folder can no longer be
/// searched (`-rw`) is still there: it is refused as unreachable, never as
/// gone, and nothing moves.
#[cfg(unix)] // A folder that can't be searched needs Unix permissions.
#[tokio::test]
async fn an_approved_file_behind_an_unsearchable_folder_is_not_gone() {
    use std::os::unix::fs::PermissionsExt as _;

    /// Restores the folder's mode however the test ends.
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    past_clean_up(&world).await;
    let output = write(&world, "Processing/WBPP/registered/r_001.xisf", b"registered frame");
    let bin = bin(&world);
    let review = world.library.trash_review(world.project, bin.dyn_trash()).await.unwrap();
    assert_eq!(group(&review, TrashGroup::ProcessingFiles).items.len(), 1, "{review:#?}");

    let folder = output.parent().unwrap().to_path_buf();
    let _restore = Restore(folder.clone());
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o600)).unwrap();
    // Root crosses any folder whatever its mode: the probe needs a real denial.
    if fs::symlink_metadata(&output).is_ok() {
        return;
    }

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let result = world.library.wrap_up_trash(&request, bin.dyn_trash()).await;

    let response = match result {
        Ok(report) => panic!("an unreachable file moved: {report:#?}"),
        Err(error) => error.response(None, None),
    };
    assert_eq!(response.refused.len(), 1, "{response:#?}");
    let refusal = &response.refused[0];
    assert_eq!(refusal.path, NativePath::from_path(&output), "{response:#?}");
    assert!(!refusal.reason.detail.contains("gone"), "{response:#?}");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(output.exists());
    assert_eq!(bin.moved(), Vec::<PathBuf>::new());
}
