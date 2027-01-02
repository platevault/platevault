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
        _reviewed: &dyn Fn(&std::path::Path) -> bool,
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

#[cfg(unix)]
async fn world_links() -> World {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    world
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
            LocationRole::Captures,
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

/// The kept library copy of [`adopted_master_at_trash`].
#[cfg(unix)]
fn adopted_copy(world: &World) -> NativePath {
    NativePath::from_path(
        &world.calibration.path.to_path_buf().unwrap().join("masters/masterFlat_Ha.fit"),
    )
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

/// Whether the link at `path` reads an entry below `root`, compared in the
/// form that names one entry exactly: Windows reports a target in its plain
/// spelling though the roots are canonical `\\?\` paths there.
fn reads_below(path: &Path, root: &Path) -> bool {
    let target = fs::read_link(path).unwrap();
    fs_pathsafe::long_path(&target).starts_with(fs_pathsafe::long_path(root))
}

fn retry_of(progress: &ArchiveProgress, step: &ArchiveMove) -> ArchiveRetryRequest {
    ArchiveRetryRequest {
        storage_operation_id: progress.storage_operation_id,
        seq: step.seq,
        item_revision: step.item_revision,
    }
}

/// An OS Trash that dies as the first original is about to move: the
/// journal holds that file in `Retiring`, its source still in place.
#[cfg(unix)]
struct DiesAtRetire;

#[cfg(unix)]
impl platevault_core::custody::trash::OsTrash for DiesAtRetire {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        _entry: &Path,
        _reviewed: &dyn Fn(&std::path::Path) -> bool,
    ) -> Result<(), platevault_core::custody::trash::MoveRefused> {
        panic!("the app stopped during the move")
    }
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

/// Records each launch; a kept View opens only through links that read
/// where the archive moved the originals.
#[derive(Default)]
#[cfg(unix)]
struct Launches(Mutex<usize>);

#[cfg(unix)]
impl platevault_core::handoff::ViewLauncher for Launches {
    fn launch(&self, _: &platevault_core::handoff::ViewLaunch) -> Result<(), String> {
        *self.0.lock().unwrap() += 1;
        Ok(())
    }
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
#[cfg(unix)]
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
            // The template paths below use `/`; Windows displays `\`.
            laid_out.insert(relative.display().to_string().replace('\\', "/"));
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

#[path = "wrap_up/part_01.rs"]
mod part_01;

#[path = "wrap_up/part_02.rs"]
mod part_02;

#[path = "wrap_up/part_03.rs"]
mod part_03;

#[path = "wrap_up/part_04.rs"]
mod part_04;
