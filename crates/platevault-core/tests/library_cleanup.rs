// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's clean-ups outside any Project (spec 071 STO-FR-18, D-W156;
//! LIB-FR-22; astro-plan-du4tr): Sessions › Duplicates and the Unusable
//! clean-up. The user confirms a reviewed list; execution re-verifies each
//! copy and the kept copy it relies on; files go to the OS Trash only.

#[path = "support/apply.rs"]
mod apply_support;
#[path = "support/cleanup.rs"]
mod cleanup_support;
#[path = "support/storage_overview.rs"]
mod overview_support;
#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use apply_support::{catalogued, world, World, DARKS, HA, HA_GAIN_0};
use cleanup_support::ScopedTrash;
use overview_support::{append, register};
use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::library::Library;
use platevault_core::*;
use uuid::Uuid;

/// One light frame copied byte for byte into Captures locations `Disk A`,
/// `Disk B` and `Disk C`, registered in that order.
struct Copies {
    library: Arc<Library>,
    paths: [PathBuf; 3],
    assets: [Uuid; 3],
    temp: tempfile::TempDir,
}

async fn copies() -> Copies {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let library = Library::open(&root.join("library.sqlite"), None).await.unwrap();
    let fields = [
        ("IMAGETYP", "'LIGHT'"),
        ("FILTER", "'Ha'"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-08-02T23:10:00'"),
    ];
    let paths =
        ["Disk A", "Disk B", "Disk C"].map(|name| root.join(name).join("M31/light_001.fits"));
    fs::create_dir_all(paths[0].parent().unwrap()).unwrap();
    support::fits(&paths[0], &fields).unwrap();
    let mut assets = Vec::new();
    for (name, path) in ["Disk A", "Disk B", "Disk C"].into_iter().zip(&paths) {
        if path != &paths[0] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::copy(&paths[0], path).unwrap();
        }
        let location = register(&library, &root.join(name), name).await;
        scan_support::scan_to_end(&library, location.id).await;
        let found = library.catalog().location_assets(location.id).await.unwrap();
        assets.push(found[0].id);
    }
    Copies { library, paths, assets: assets.try_into().unwrap(), temp }
}

fn bin(root: &Path) -> Arc<ScopedTrash> {
    ScopedTrash::new(&root.join("bin"))
}

fn pick(group: TrashGroup, id: Uuid) -> LibraryCleanupPick {
    LibraryCleanupPick { group, id }
}

fn duplicates(review: &LibraryCleanupReview) -> &TrashGroupOffer {
    review.groups.iter().find(|group| group.group == TrashGroup::DuplicateCopies).unwrap()
}

fn rejected(review: &LibraryCleanupReview) -> &TrashGroupOffer {
    review.groups.iter().find(|group| group.group == TrashGroup::RejectedFrames).unwrap()
}

fn request(
    review: &LibraryCleanupReview,
    selected: Vec<LibraryCleanupPick>,
) -> LibraryCleanupRequest {
    LibraryCleanupRequest { digest: review.digest.clone(), selected }
}

/// STO-AC-28, STO-FR-18: the review names the kept copy the keeper rule
/// picks (the earliest-registered Captures location) for each extra copy,
/// preselects nothing, and moves, records and changes nothing.
#[tokio::test]
async fn duplicates_review_names_the_kept_copy_and_changes_nothing() {
    let world = copies().await;
    let root = world.temp.path();
    let trash = bin(root);
    let before = World::tree(root);

    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    let offer = duplicates(&review);
    let mut extras: Vec<Uuid> = offer.items.iter().filter_map(|item| item.id).collect();
    extras.sort();
    let mut expected = [world.assets[1], world.assets[2]];
    expected.sort();
    assert_eq!(extras, expected, "{review:#?}");
    for item in &offer.items {
        assert_eq!(item.kept, Some(NativePath::from_path(&world.paths[0])), "{item:?}");
    }
    assert!(!offer.preselected && offer.refused.is_empty(), "{offer:#?}");
    assert_eq!(trash.moved().len(), 0);
    assert_eq!(World::tree(root), before);
    assert_eq!(world.library.catalog().unsettled_storage_operations().await.unwrap().len(), 0);
    assert_eq!(world.library.catalog().live_duplicate_copies().await.unwrap().len(), 3);
}

/// STO-AC-23: only the confirmed copy moves; its record stays Trashed and
/// the other extra copy and the kept copy stay.
#[tokio::test]
async fn confirming_moves_only_the_selected_copy_and_marks_it_trashed() {
    let world = copies().await;
    let trash = bin(world.temp.path());
    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    let report = world
        .library
        .library_cleanup(
            &request(&review, vec![pick(TrashGroup::DuplicateCopies, world.assets[2])]),
            trash.dyn_trash(),
        )
        .await
        .unwrap();

    assert_eq!(report.moved, [NativePath::from_path(&world.paths[2])], "{report:#?}");
    assert_eq!(report.refused.len(), 0);
    assert!(world.paths[0].exists() && world.paths[1].exists() && !world.paths[2].exists());
    let moved = world.library.catalog().asset(world.assets[2]).await.unwrap();
    assert_eq!(moved.availability, Availability::Trashed);
    let kept = world.library.catalog().asset(world.assets[0]).await.unwrap();
    assert_eq!(kept.availability, Availability::Available);
    assert_eq!(world.library.catalog().unsettled_storage_operations().await.unwrap().len(), 0);
    let again = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    let extras: Vec<Uuid> = duplicates(&again).items.iter().filter_map(|item| item.id).collect();
    assert_eq!(extras, [world.assets[1]], "a Trashed copy is no candidate");
}

/// STO-FR-18: a confirmation of a review that moved, or of an item the
/// review never offered, refuses and moves nothing.
#[tokio::test]
async fn a_stale_review_or_an_unoffered_item_moves_nothing() {
    let world = copies().await;
    let trash = bin(world.temp.path());
    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    // The kept copy cannot be a pick: it was not offered.
    let kept = request(&review, vec![pick(TrashGroup::DuplicateCopies, world.assets[0])]);
    let error = world.library.library_cleanup(&kept, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(error.code().as_str(), "invalid_input", "{error:?}");

    // A frame key is not a copy id: the pick names its row.
    let wrong = request(&review, vec![pick(TrashGroup::RejectedFrames, world.assets[1])]);
    assert!(world.library.library_cleanup(&wrong, trash.dyn_trash()).await.is_err());

    // The catalog moves between review and confirmation.
    let stale = request(&review, vec![pick(TrashGroup::DuplicateCopies, world.assets[1])]);
    fs::write(&world.paths[2], b"another file").unwrap();
    scan_support::scan_to_end(&world.library, {
        let locations = world.library.catalog().list_locations().await.unwrap();
        locations.iter().find(|location| location.name == "Disk C").unwrap().id
    })
    .await;
    let error = world.library.library_cleanup(&stale, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(error.code().as_str(), "conflict", "{error:?}");
    assert_eq!(trash.moved().len(), 0);
    assert!(world.paths[1].exists());
}

/// STO-AC-23: a copy whose bytes changed (size and mtime kept) after the
/// review is refused with its reason and left; the other copy still moves.
#[tokio::test]
async fn a_copy_changed_after_review_is_refused_and_the_other_moves() {
    let world = copies().await;
    let trash = bin(world.temp.path());
    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    let ticked = vec![
        pick(TrashGroup::DuplicateCopies, world.assets[1]),
        pick(TrashGroup::DuplicateCopies, world.assets[2]),
    ];
    append(&world.paths[1]);

    let report =
        world.library.library_cleanup(&request(&review, ticked), trash.dyn_trash()).await.unwrap();

    assert_eq!(report.moved, [NativePath::from_path(&world.paths[2])], "{report:#?}");
    assert_eq!(report.refused.len(), 1, "{report:#?}");
    assert_eq!(report.refused[0].path, NativePath::from_path(&world.paths[1]));
    assert_eq!(report.refused[0].reason.code, ReasonCode::SourceDrift);
    assert!(world.paths[1].exists());
    assert_eq!(world.library.catalog().unsettled_storage_operations().await.unwrap().len(), 0);
    let left = world.library.catalog().asset(world.assets[1]).await.unwrap();
    assert_ne!(left.availability, Availability::Trashed);
}

/// STO-AC-23: a kept copy that can't be re-verified refuses every copy that
/// relies on it; nothing moves.
#[tokio::test]
async fn an_unreadable_kept_copy_refuses_the_copies_that_rely_on_it() {
    let world = copies().await;
    let trash = bin(world.temp.path());
    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    let ticked = vec![
        pick(TrashGroup::DuplicateCopies, world.assets[1]),
        pick(TrashGroup::DuplicateCopies, world.assets[2]),
    ];
    fs::remove_file(&world.paths[0]).unwrap();

    let report =
        world.library.library_cleanup(&request(&review, ticked), trash.dyn_trash()).await.unwrap();

    assert!(report.moved.is_empty(), "{report:#?}");
    assert_eq!(report.refused.len(), 2, "{report:#?}");
    assert!(world.paths[1].exists() && world.paths[2].exists());
    assert_eq!(trash.moved().len(), 0);
}

/// A copy whose volume has no usable OS Trash is listed refused at review,
/// not offered.
#[tokio::test]
async fn a_copy_with_no_usable_trash_is_listed_refused() {
    struct NoTrash;
    impl OsTrash for NoTrash {
        fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
            TrashSupport::Unsupported {
                reason: TrashUnsupported::NoTrash,
                detail: "no Trash".into(),
            }
        }
        fn move_to_trash(
            &self,
            _entry: &Path,
            _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
        ) -> Result<(), MoveRefused> {
            Err("never".into())
        }
    }
    let world = copies().await;

    let review = world.library.library_cleanup_review(Arc::new(NoTrash)).await.unwrap();

    let offer = duplicates(&review);
    assert!(offer.items.is_empty(), "{offer:#?}");
    assert_eq!(offer.refused.len(), 2, "{offer:#?}");
    assert!(offer.refused.iter().all(|r| r.reason.code == ReasonCode::TrashUnsupported));
}

/// STO-FR-18: an extra copy the View of an open Project places is refused
/// with its reason and never selectable.
#[tokio::test]
#[cfg(unix)] // The fixture builds a Symlinks View, which only Unix supports here.
async fn a_copy_an_open_project_view_places_is_refused() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    // The Apply fixtures record no content digest; a scan hashes the copies.
    scan_support::scan_to_end(&world.library, world.captures.id).await;
    let second = {
        let root = world.temp.path().join("Astro-T7/Captures-2");
        fs::create_dir_all(root.join("2026-10-12")).unwrap();
        fs::copy(world.light(HA[0]), root.join(HA[0])).unwrap();
        let location = register(&world.library, &root, "Captures 2").await;
        scan_support::scan_to_end(&world.library, location.id).await;
        world.library.catalog().location_assets(location.id).await.unwrap().remove(0)
    };
    // A scan hashes only candidates of one session; write the digest it would.
    let digest = support::digest(&world.light(HA[0]));
    world
        .sql(
            "UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?2) \
             WHERE id = ?1",
            &[&second.id.to_string(), &digest],
        )
        .await;
    // The built View places the second copy, not the first: the manifest is
    // append-only, so the fixture lifts its guard to write that fact.
    world.sql("DROP TRIGGER view_manifest_entries_built_update", &[]).await;
    world
        .sql(
            "UPDATE view_manifest_entries SET asset_id = ?1 WHERE asset_id IS NOT NULL",
            &[&second.id.to_string()],
        )
        .await;
    let trash = bin(world.temp.path());
    let live = world.library.catalog().live_duplicate_copies().await.unwrap();
    assert!(live.iter().any(|copy| copy.asset_id == second.id), "{live:#?}");

    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    let offer = duplicates(&review);
    assert!(offer.items.iter().all(|item| item.id != Some(second.id)), "{offer:#?}");
    let refusal = offer
        .refused
        .iter()
        .find(|r| r.id == Some(second.id))
        .unwrap_or_else(|| panic!("{offer:#?} {}", second.id));
    assert_eq!(refusal.reason.code, ReasonCode::InProjectView, "{refusal:?}");
    assert!(refusal.reason.detail.contains("NGC 7000"), "{refusal:?}");
}

/// STO-AC-18, STO-FR-18: the Unusable clean-up offers an Unusable frame no
/// open Project's View holds, refuses one a View holds, and leaves out a
/// `ChangedContent` frame and a Trashed one.
#[tokio::test]
async fn unusable_cleanup_offers_only_what_no_view_holds_and_content_still_matches() {
    let world = world(ViewMode::Symlinks).await;
    let ha = world.session_of(&world.captures, HA[0]).await;
    let gain0 = world.session_of(&world.captures, HA_GAIN_0).await;
    world.apply().await;
    world.mark(&ha, Quality::Unusable).await;
    world.mark(&gain0, Quality::Unusable).await;
    let trash = bin(world.temp.path());

    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    let offer = rejected(&review);
    let offered: Vec<&NativePath> = offer.items.iter().flat_map(|item| &item.files).collect();
    assert_eq!(offered, [&NativePath::from_path(&world.light(HA_GAIN_0))], "{offer:#?}");
    assert_eq!(offer.refused.len(), 2, "the two held frames are refused: {offer:#?}");
    assert!(offer.refused.iter().all(|r| r.reason.detail.contains("NGC 7000")));
    assert!(!offer.preselected);
    assert!(world.light(HA_GAIN_0).exists(), "review moves nothing");

    // The frame's bytes change in place: it is ChangedContent and not offered.
    append(&world.light(HA_GAIN_0));
    scan_support::scan_to_end(&world.library, world.captures.id).await;
    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    assert!(rejected(&review).items.is_empty(), "{:#?}", rejected(&review));
}

/// STO-FR-18: confirming moves the ticked Unusable frame to the OS Trash and
/// marks it Trashed; a Trashed frame is not offered again.
#[tokio::test]
async fn confirming_an_unusable_frame_trashes_it_and_records_it() {
    let world = catalogued(ViewMode::Symlinks).await;
    let gain0 = world.session_of(&world.captures, HA_GAIN_0).await;
    world.mark(&gain0, Quality::Unusable).await;
    let trash = bin(world.temp.path());
    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    let offer = rejected(&review);
    assert_eq!(offer.items.len(), 1, "{offer:#?}");
    let key = offer.items[0].id.unwrap();

    let report = world
        .library
        .library_cleanup(
            &request(&review, vec![pick(TrashGroup::RejectedFrames, key)]),
            trash.dyn_trash(),
        )
        .await
        .unwrap();

    assert_eq!(report.moved, [NativePath::from_path(&world.light(HA_GAIN_0))], "{report:#?}");
    assert!(!world.light(HA_GAIN_0).exists());
    let asset = world.asset_at(&world.captures, HA_GAIN_0).await;
    assert_eq!(asset.availability, Availability::Trashed);
    let again = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    assert_eq!(rejected(&again).items.len(), 0);
    assert_eq!(world.library.catalog().unsettled_storage_operations().await.unwrap().len(), 0);
}

// ── Review findings (PR #1981): ownership, consent, holds, offers, partials ──

/// An OS Trash that runs `hook` before its `n`th move (from 0) and refuses
/// the moves listed in `fail`.
struct HookTrash {
    inner: Arc<ScopedTrash>,
    calls: std::sync::atomic::AtomicUsize,
    hook_at: usize,
    hook: Box<dyn Fn(&Path) + Send + Sync>,
    fail: Vec<usize>,
}

impl OsTrash for HookTrash {
    fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
        self.inner.support(entry, size_bytes)
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), MoveRefused> {
        let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if n == self.hook_at {
            (self.hook)(entry);
        }
        if self.fail.contains(&n) {
            return Err("the OS Trash refused the move".into());
        }
        self.inner.move_to_trash(entry, reviewed)
    }
}

fn hook_trash(
    root: &Path,
    hook_at: usize,
    hook: Box<dyn Fn(&Path) + Send + Sync>,
    fail: Vec<usize>,
) -> Arc<dyn OsTrash> {
    Arc::new(HookTrash {
        inner: bin(root),
        calls: std::sync::atomic::AtomicUsize::new(0),
        hook_at,
        hook,
        fail,
    })
}

/// `count` byte-identical copies of `path` in new Captures locations
/// `Captures-2`..., scanned and given the digest a scan of a held session
/// would record.
async fn extra_copies(world: &World, path: &str, count: usize) -> Vec<Asset> {
    let digest = support::digest(&world.light(path));
    let mut copies = Vec::new();
    for n in 0..count {
        let root = world.temp.path().join(format!("Astro-T7/Captures-{}", n + 2));
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::copy(world.light(path), &file).unwrap();
        let location = register(&world.library, &root, &format!("Captures {}", n + 2)).await;
        scan_support::scan_to_end(&world.library, location.id).await;
        let copy = world.library.catalog().location_assets(location.id).await.unwrap().remove(0);
        world
            .sql(
                "UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?2) \
                 WHERE id = ?1",
                &[&copy.id.to_string(), &digest],
            )
            .await;
        copies.push(copy);
    }
    copies
}

/// An OS Trash whose first move leaves an entry that took the path out of
/// place, beside it at `stranded` where it really is, and that counts its
/// moves.
#[cfg(unix)]
struct StrandingTrash {
    stranded: PathBuf,
    calls: std::sync::atomic::AtomicUsize,
}

#[cfg(unix)]
impl OsTrash for StrandingTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), MoveRefused> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::fs::write(&self.stranded, b"stranger").unwrap();
        Err(MoveRefused::NotPutBack {
            at: self.stranded.clone(),
            detail: format!(
                "another entry took {} and could not be put back; last known at {}",
                entry.display(),
                self.stranded.display()
            ),
        })
    }
}

/// STO-FR-18: an entry that took a copy's path and could not be put back is
/// reported uncertain with where it was last known, never as stayed or as a
/// place it is verified to be, and the clean-up stops: no later copy is
/// asked to move.
#[cfg(unix)] // The stranded name is not UTF-8, which only Unix paths can hold.
#[tokio::test]
async fn a_failed_put_back_is_reported_uncertain_and_stops_the_clean_up() {
    use std::os::unix::ffi::OsStrExt as _;
    let world = copies().await;
    // A name that is not UTF-8: its display text alone could name another file.
    let name = std::ffi::OsStr::from_bytes(b"light_001.fits.platevault-returned-\xff");
    let stranded = world.temp.path().join("Disk B/M31").join(name);
    let trash = Arc::new(StrandingTrash {
        stranded: stranded.clone(),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let review = world.library.library_cleanup_review(trash.clone()).await.unwrap();
    let picks = vec![
        pick(TrashGroup::DuplicateCopies, world.assets[1]),
        pick(TrashGroup::DuplicateCopies, world.assets[2]),
    ];

    let report =
        world.library.library_cleanup(&request(&review, picks), trash.clone()).await.unwrap();

    assert_eq!(trash.calls.load(std::sync::atomic::Ordering::SeqCst), 1, "{report:#?}");
    assert!(report.moved.is_empty(), "{report:#?}");
    let [uncertain] = report.uncertain.as_slice() else { panic!("{report:#?}") };
    assert_eq!(uncertain.reason.code, ReasonCode::PutBackFailed);
    assert!(uncertain.reason.detail.ends_with(&stranded.display().to_string()));
    assert_eq!(uncertain.reason.now_at, None, "no current location is claimed");
    let [stopped] = report.refused.as_slice() else { panic!("{report:#?}") };
    assert_eq!(stopped.reason.code, ReasonCode::Stopped, "{}", stopped.reason.detail);
    assert_ne!(stopped.path, uncertain.path);
    assert!(world.paths.iter().all(|path| path.exists()));
    assert_eq!(world.library.catalog().unsettled_storage_operations().await.unwrap().len(), 0);
}

/// The Linux adapter, with a copy swapped for another entry as the move
/// starts and the copy's own name taken again when the swapped entry is
/// found out: the no-replace put-back fails.
#[cfg(target_os = "linux")]
struct OccupyingTrash {
    inner: platevault_core::custody::trash::SystemTrash,
    stranger: PathBuf,
    aside: PathBuf,
    calls: std::sync::atomic::AtomicUsize,
}

#[cfg(target_os = "linux")]
impl OsTrash for OccupyingTrash {
    fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
        self.inner.support(entry, size_bytes)
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), MoveRefused> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        fs::rename(entry, &self.aside).unwrap();
        fs::rename(&self.stranger, entry).unwrap();
        let occupying = |at: &platevault_core::custody::trash::HeldEntry| {
            let holds = reviewed(at);
            if !holds {
                fs::write(entry, b"third").unwrap();
            }
            holds
        };
        self.inner.move_to_trash(entry, &occupying)
    }
}

/// STO-FR-18 through the real adapter: when the entry that took a copy's
/// path cannot be put back, the user-facing outcome is uncertain, with the
/// staging path as last known and no current location, and the clean-up
/// stops. The entry that did not move stays recoverable under the staging
/// path the reason names.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_put_back_that_fails_in_the_adapter_is_uncertain_not_failed() {
    let world = copies().await;
    let root = fs::canonicalize(world.temp.path()).unwrap();
    let stranger = root.join("stranger.fits");
    fs::write(&stranger, b"stranger").unwrap();
    let trash = Arc::new(OccupyingTrash {
        inner: platevault_core::custody::trash::SystemTrash::with_data_home(root.join("share")),
        stranger,
        aside: root.join("aside.fits"),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let review = world.library.library_cleanup_review(trash.clone()).await.unwrap();
    let picks = vec![
        pick(TrashGroup::DuplicateCopies, world.assets[1]),
        pick(TrashGroup::DuplicateCopies, world.assets[2]),
    ];

    let report =
        world.library.library_cleanup(&request(&review, picks), trash.clone()).await.unwrap();

    assert_eq!(trash.calls.load(std::sync::atomic::Ordering::SeqCst), 1, "{report:#?}");
    assert!(report.moved.is_empty(), "{report:#?}");
    let [uncertain] = report.uncertain.as_slice() else { panic!("{report:#?}") };
    assert_eq!(uncertain.reason.code, ReasonCode::PutBackFailed, "{report:#?}");
    assert_eq!(uncertain.reason.now_at, None, "{report:#?}");
    let detail = &uncertain.reason.detail;
    let (_, staged) = detail.rsplit_once("last known at ").expect(detail);
    assert_eq!(fs::read(staged).unwrap(), b"stranger", "{detail}");
    let [stopped] = report.refused.as_slice() else { panic!("{report:#?}") };
    assert_eq!(stopped.reason.code, ReasonCode::Stopped, "{}", stopped.reason.detail);
    let in_trash = fs::read_dir(root.join("share/Trash/files")).map_or(0, Iterator::count);
    assert_eq!(in_trash, 0, "nothing reached the Trash");
    assert_eq!(world.library.catalog().unsettled_storage_operations().await.unwrap().len(), 0);
}

/// Finding 1: recovery runs only the journals a library clean-up owns. A
/// Trash journal an Import recorded but had not attached yet is left alone.
#[tokio::test]
async fn recovery_leaves_a_trash_journal_it_does_not_own_alone() {
    let world = copies().await;
    let trash = bin(world.temp.path());
    let source = world.library.review_storage_entry(NativePath::from_path(&world.paths[1])).await;
    let draft =
        StorageItemDraft { source: source.unwrap(), relied_on: Vec::new(), destination: None };
    let unattached = world
        .library
        .catalog()
        .record_storage_operation(StorageOperationKind::Trash, &[draft])
        .await
        .unwrap();

    let resumed = world.library.recover_library_cleanups(trash.dyn_trash()).await.unwrap();

    assert_eq!(resumed, 0, "recovery claimed a journal it does not own");
    assert!(world.paths[1].exists(), "someone else's Trash item moved");
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
    let after = world.library.catalog().storage_operation(unattached.id).await.unwrap();
    assert_eq!(after.state, StorageOperationState::Reviewed, "{after:#?}");
}

/// Finding 2: the consent digest covers the evidence each move relies on,
/// not only the rows shown. Evidence that changed under unchanged rows is a
/// Conflict, and nothing moves.
#[tokio::test]
async fn changed_evidence_under_unchanged_rows_is_a_conflict() {
    use sqlx::Connection as _;
    let world = copies().await;
    let trash = bin(world.temp.path());
    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(fs::canonicalize(world.temp.path()).unwrap().join("library.sqlite")),
    )
    .await
    .unwrap();
    // A rescan refreshed the recorded identity of the kept copy; every row
    // shown (ids, paths, sizes, kept paths) stays the same.
    sqlx::query(
        "UPDATE assets SET fingerprint = json_set(fingerprint, '$.identity.fileId', 'refreshed') \
         WHERE id = ?1",
    )
    .bind(world.assets[0].to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    let again = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    assert_eq!(again.groups, review.groups, "the shown rows changed: {again:#?}");

    let error = world
        .library
        .library_cleanup(
            &request(&review, vec![pick(TrashGroup::DuplicateCopies, world.assets[1])]),
            trash.dyn_trash(),
        )
        .await
        .unwrap_err();

    assert_eq!(error.code().as_str(), "conflict", "{error}");
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
    assert!(world.paths[1].exists());
}

/// Finding 4: the two offers are planned apart. An Unusable light's extra
/// byte-identical copy is still a duplicate naming its kept copy, and a
/// frame and its own extra copy cannot both be ticked.
#[tokio::test]
async fn an_unusable_frame_keeps_its_duplicate_offer_and_overlap_is_refused() {
    let world = catalogued(ViewMode::Symlinks).await;
    let gain0 = world.session_of(&world.captures, HA_GAIN_0).await;
    let extra = extra_copies(&world, HA_GAIN_0, 1).await.remove(0);
    world.mark(&gain0, Quality::Unusable).await;
    let trash = bin(world.temp.path());

    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    let duplicate = duplicates(&review)
        .items
        .iter()
        .find(|item| item.id == Some(extra.id))
        .unwrap_or_else(|| panic!("the extra copy is not a duplicate: {review:#?}"));
    assert_eq!(duplicate.kept, Some(NativePath::from_path(&world.light(HA_GAIN_0))));
    let frame = rejected(&review).items.first().and_then(|item| item.id);
    let frame = frame.unwrap_or_else(|| panic!("no Unusable frame: {review:#?}"));

    let error = world
        .library
        .library_cleanup(
            &request(
                &review,
                vec![
                    pick(TrashGroup::RejectedFrames, frame),
                    pick(TrashGroup::DuplicateCopies, extra.id),
                ],
            ),
            trash.dyn_trash(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code().as_str(), "invalid_input", "{error}");
    assert_eq!(trash.moved(), Vec::<PathBuf>::new());
}

/// Finding 4, STO-FR-18: an Unusable calibration frame a session pins is
/// reported refused in the Unusable offer, never moved.
#[tokio::test]
async fn a_pinned_unusable_calibration_frame_is_refused() {
    let world = catalogued(ViewMode::Symlinks).await;
    let darks = world.session_of(&world.calibration, DARKS[0]).await;
    let light = world.session_of(&world.captures, HA[0]).await;
    world.pin(light.id, "dark", &world.raw_set(DARKS[0], "2026-10-12").await).await;
    world.mark(&darks, Quality::Unusable).await;
    let trash = bin(world.temp.path());

    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    let offer = rejected(&review);
    let dark = NativePath::from_path(&world.calibration_file(DARKS[0]));
    assert!(
        offer.items.iter().all(|item| !item.files.contains(&dark)),
        "a pinned dark is offered: {offer:#?}"
    );
    let refusal = offer
        .refused
        .iter()
        .find(|refusal| refusal.path == dark)
        .unwrap_or_else(|| panic!("the pinned dark is not reported refused: {offer:#?}"));
    assert_eq!(refusal.reason.code, ReasonCode::PinnedByCalibration, "{refusal:?}");
}

/// Finding 5: a frame's second copy failing to move after its first moved is
/// reported as a partial frame, not as a refusal where nothing moved; the
/// copy that moved is recorded Trashed.
#[tokio::test]
async fn a_second_move_failing_reports_a_partial_frame() {
    let world = catalogued(ViewMode::Symlinks).await;
    let gain0 = world.session_of(&world.captures, HA_GAIN_0).await;
    let extra = extra_copies(&world, HA_GAIN_0, 1).await.remove(0);
    world.mark(&gain0, Quality::Unusable).await;
    let review = world.library.library_cleanup_review(bin(world.temp.path()).dyn_trash()).await;
    let review = review.unwrap();
    let frame = rejected(&review).items[0].id.unwrap();
    let trash = hook_trash(world.temp.path(), usize::MAX, Box::new(|_| {}), vec![1]);

    let report = world
        .library
        .library_cleanup(&request(&review, vec![pick(TrashGroup::RejectedFrames, frame)]), trash)
        .await
        .unwrap();

    assert_eq!(report.moved.len(), 1, "{report:#?}");
    assert_eq!(report.partial.len(), 1, "the frame moved in part: {report:#?}");
    let stayed = &report.partial[0];
    assert_eq!(stayed.id, Some(frame), "{stayed:?}");
    assert_eq!(stayed.reason.code, ReasonCode::TrashFailed, "{stayed:?}");
    assert!(stayed.path.to_path_buf().unwrap().exists(), "{stayed:?}");
    assert!(report.refused.is_empty(), "{report:#?}");
    let first = world.asset_at(&world.captures, HA_GAIN_0).await;
    let moved_one = [first.id, extra.id];
    let mut trashed = 0;
    for id in moved_one {
        let asset = world.library.catalog().asset(id).await.unwrap();
        trashed += usize::from(asset.availability == Availability::Trashed);
    }
    assert_eq!(trashed, 1, "exactly the copy that moved is recorded Trashed");
}

/// Finding 3: a View that takes a hold on a selected copy after the offers
/// were rebuilt for the confirmation keeps that copy in place.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The fixture builds a Symlinks View, which only Unix supports here.
async fn a_hold_taken_during_execution_keeps_the_next_copy() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    scan_support::scan_to_end(&world.library, world.captures.id).await;
    let extras = extra_copies(&world, HA[0], 2).await;
    world.sql("DROP TRIGGER view_manifest_entries_built_update", &[]).await;
    let review = world.library.library_cleanup_review(bin(world.temp.path()).dyn_trash()).await;
    let review = review.unwrap();
    let offered: Vec<Uuid> = duplicates(&review).items.iter().filter_map(|item| item.id).collect();
    assert!(extras.iter().all(|copy| offered.contains(&copy.id)), "{review:#?}");
    let db = world.db.clone();
    // Whichever copy moves first, the View then takes the other.
    let paths: Vec<(PathBuf, String)> = (0..2)
        .map(|n| {
            let root = world.temp.path().join(format!("Astro-T7/Captures-{}", n + 2));
            (fs::canonicalize(root.join(HA[0])).unwrap(), extras[n].id.to_string())
        })
        .collect();
    let handle = tokio::runtime::Handle::current();
    let hook = Box::new(move |entry: &Path| {
        let entry = fs::canonicalize(entry).unwrap_or_else(|_| entry.to_path_buf());
        let other = paths.iter().find(|(path, _)| *path != entry).unwrap().1.clone();
        let (db, second) = (db.clone(), other);
        handle.block_on(async move {
            use sqlx::Connection as _;
            let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new().filename(&db),
            )
            .await
            .unwrap();
            sqlx::query(
                "UPDATE view_manifest_entries SET asset_id = ?1 WHERE asset_id IS NOT NULL",
            )
            .bind(second)
            .execute(&mut conn)
            .await
            .unwrap();
        });
    });
    let trash = hook_trash(world.temp.path(), 0, hook, Vec::new());
    let picks = extras.iter().map(|copy| pick(TrashGroup::DuplicateCopies, copy.id)).collect();

    let report = world.library.library_cleanup(&request(&review, picks), trash).await.unwrap();

    assert_eq!(report.moved.len(), 1, "{report:#?}");
    assert_eq!(report.refused.len(), 1, "{report:#?}");
    let kept = &report.refused[0];
    assert_eq!(kept.reason.code, ReasonCode::InProjectView, "{kept:?}");
    let held = world.library.catalog().asset(kept.id.unwrap()).await.unwrap();
    assert_ne!(held.availability, Availability::Trashed);
}

// ── Review findings (PR #1981, review 20) ──

/// Give `asset` the content digest `digest`, as a scan that hashed it would.
async fn set_digest(world: &World, asset: Uuid, digest: &str) {
    world
        .sql(
            "UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?2) \
             WHERE id = ?1",
            &[&asset.to_string(), digest],
        )
        .await;
}

/// Point the `dark` pin of the session holding `HA[0]` at `asset`.
async fn pin_to(world: &World, asset: Uuid) {
    world
        .sql(
            "UPDATE session_calibration_kinds \
             SET pin = json_set(pin, '$.target.files[0].assetId', ?1) WHERE kind = 'dark'",
            &[&asset.to_string()],
        )
        .await;
}

/// `HA[0]` with its digest and two byte-identical extra copies, and a
/// settled dark pin on its session.
async fn pinned_world() -> (World, Vec<Asset>) {
    let world = catalogued(ViewMode::Symlinks).await;
    let light = world.session_of(&world.captures, HA[0]).await;
    world.pin(light.id, "dark", &world.raw_set(DARKS[0], "2026-10-12").await).await;
    let original = world.asset_at(&world.captures, HA[0]).await;
    set_digest(&world, original.id, &support::digest(&world.light(HA[0]))).await;
    let extras = extra_copies(&world, HA[0], 2).await;
    (world, extras)
}

/// Blocker 2, D-W156: an extra copy a calibration pin names is refused in
/// the duplicate offer even though the pin does not name the kept copy.
#[tokio::test]
async fn an_extra_copy_a_pin_names_is_refused_as_a_duplicate() {
    let (world, extras) = pinned_world().await;
    pin_to(&world, extras[0].id).await;
    let trash = bin(world.temp.path());

    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    let offer = duplicates(&review);
    let offered: Vec<Uuid> = offer.items.iter().filter_map(|item| item.id).collect();
    assert_eq!(offered, [extras[1].id], "{offer:#?}");
    let refusal = offer.refused.iter().find(|r| r.id == Some(extras[0].id));
    let refusal = refusal.unwrap_or_else(|| panic!("the pinned copy is not refused: {offer:#?}"));
    assert_eq!(refusal.reason.code, ReasonCode::PinnedByCalibration, "{refusal:?}");
    assert!(refusal.reason.detail.contains("calibration"), "{refusal:?}");
}

/// Blockers 1 and 2: once a copy is reserved for its move no pin can take
/// it, and a pin taken after confirmation on the next copy keeps that copy.
#[tokio::test(flavor = "multi_thread")]
async fn a_pin_taken_during_execution_keeps_the_next_copy_and_cannot_take_the_moving_one() {
    let (world, extras) = pinned_world().await;
    let review = world.library.library_cleanup_review(bin(world.temp.path()).dyn_trash()).await;
    let review = review.unwrap();
    let offered: Vec<Uuid> = duplicates(&review).items.iter().filter_map(|item| item.id).collect();
    assert!(extras.iter().all(|copy| offered.contains(&copy.id)), "{review:#?}");
    let paths: Vec<(PathBuf, Uuid)> = (0..2)
        .map(|n| {
            let root = world.temp.path().join(format!("Astro-T7/Captures-{}", n + 2));
            (fs::canonicalize(root.join(HA[0])).unwrap(), extras[n].id)
        })
        .collect();
    let db = world.db.clone();
    let outcome: Arc<std::sync::Mutex<Vec<bool>>> = Arc::default();
    let seen = Arc::clone(&outcome);
    let handle = tokio::runtime::Handle::current();
    let hook = Box::new(move |entry: &Path| {
        let entry = fs::canonicalize(entry).unwrap_or_else(|_| entry.to_path_buf());
        let moving = paths.iter().find(|(path, _)| *path == entry).unwrap().1;
        let other = paths.iter().find(|(path, _)| *path != entry).unwrap().1;
        let (db, seen) = (db.clone(), Arc::clone(&seen));
        handle.block_on(async move {
            use sqlx::Connection as _;
            let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new().filename(&db),
            )
            .await
            .unwrap();
            for asset in [moving, other] {
                let pinned = sqlx::query(
                    "UPDATE session_calibration_kinds \
                     SET pin = json_set(pin, '$.target.files[0].assetId', ?1) WHERE kind = 'dark'",
                )
                .bind(asset.to_string())
                .execute(&mut conn)
                .await;
                seen.lock().unwrap().push(pinned.is_ok());
            }
        });
    });
    let trash = hook_trash(world.temp.path(), 0, hook, Vec::new());
    let picks = extras.iter().map(|copy| pick(TrashGroup::DuplicateCopies, copy.id)).collect();

    let report = world.library.library_cleanup(&request(&review, picks), trash).await.unwrap();

    assert_eq!(*outcome.lock().unwrap(), [false, true], "the moving copy took a pin");
    assert_eq!(report.moved.len(), 1, "{report:#?}");
    assert_eq!(report.refused.len(), 1, "{report:#?}");
    let kept = &report.refused[0];
    assert_eq!(kept.reason.code, ReasonCode::PinnedByCalibration, "{kept:?}");
    assert!(kept.reason.detail.contains("calibration pin"), "{kept:?}");
    let held = world.library.catalog().asset(kept.id.unwrap()).await.unwrap();
    assert_ne!(held.availability, Availability::Trashed);
    assert!(kept.path.to_path_buf().unwrap().exists());
}

/// Blocker 3: the first move of a frame failing keeps every other copy of
/// it in place; the frame is refused, not partial, and names why.
#[tokio::test]
async fn a_first_move_failing_keeps_the_rest_of_the_frame() {
    let world = catalogued(ViewMode::Symlinks).await;
    let gain0 = world.session_of(&world.captures, HA_GAIN_0).await;
    let extra = extra_copies(&world, HA_GAIN_0, 1).await.remove(0);
    world.mark(&gain0, Quality::Unusable).await;
    let review = world.library.library_cleanup_review(bin(world.temp.path()).dyn_trash()).await;
    let review = review.unwrap();
    let frame = rejected(&review).items[0].id.unwrap();
    let trash = hook_trash(world.temp.path(), usize::MAX, Box::new(|_| {}), vec![0]);

    let report = world
        .library
        .library_cleanup(&request(&review, vec![pick(TrashGroup::RejectedFrames, frame)]), trash)
        .await
        .unwrap();

    assert!(report.moved.is_empty() && report.partial.is_empty(), "{report:#?}");
    assert_eq!(report.refused.len(), 2, "{report:#?}");
    let codes: Vec<ReasonCode> = report.refused.iter().map(|r| r.reason.code).collect();
    assert_eq!(codes, [ReasonCode::TrashFailed; 2], "{report:#?}");
    assert!(report.refused.iter().any(|r| r.reason.detail.contains("another copy")));
    assert!(world.light(HA_GAIN_0).exists());
    let copy = world.library.catalog().asset(extra.id).await.unwrap();
    assert_ne!(copy.availability, Availability::Trashed);
    assert!(copy_path(&world, &extra).exists(), "a sibling of a failed move moved");
}

fn copy_path(world: &World, copy: &Asset) -> PathBuf {
    let locations = (2..6).map(|n| world.temp.path().join(format!("Astro-T7/Captures-{n}")));
    locations
        .map(|root| root.join(copy.relative_path.relative_path().unwrap()))
        .find(|path| path.exists())
        .unwrap_or_else(|| world.temp.path().join("missing"))
}

/// Blocker 4: a moved copy the catalog refuses to record Trashed does not
/// stop its sibling's record; it is reported and never retried.
#[tokio::test(flavor = "multi_thread")]
async fn one_refused_record_does_not_starve_its_siblings() {
    let world = copies().await;
    let review = world.library.library_cleanup_review(bin(world.temp.path()).dyn_trash()).await;
    let review = review.unwrap();
    let db = fs::canonicalize(world.temp.path()).unwrap().join("library.sqlite");
    let first = world.assets[1];
    let handle = tokio::runtime::Handle::current();
    // Before the second move, a rescan records other bytes for the first.
    let hook = Box::new(move |_: &Path| {
        let db = db.clone();
        handle.block_on(async move {
            use sqlx::Connection as _;
            let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new().filename(&db),
            )
            .await
            .unwrap();
            sqlx::query(
                "UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?2) \
                 WHERE id = ?1",
            )
            .bind(first.to_string())
            .bind("0".repeat(64))
            .execute(&mut conn)
            .await
            .unwrap();
        });
    });
    let trash = hook_trash(world.temp.path(), 1, hook, Vec::new());
    let picks = vec![
        pick(TrashGroup::DuplicateCopies, world.assets[1]),
        pick(TrashGroup::DuplicateCopies, world.assets[2]),
    ];

    let report = world.library.library_cleanup(&request(&review, picks), trash).await.unwrap();

    assert_eq!(report.moved.len(), 2, "{report:#?}");
    assert_eq!(report.unrecorded.len(), 1, "{report:#?}");
    assert_eq!(report.unrecorded[0].path, NativePath::from_path(&world.paths[1]));
    let second = world.library.catalog().asset(world.assets[2]).await.unwrap();
    assert_eq!(second.availability, Availability::Trashed, "the sibling was not recorded");
    let first = world.library.catalog().asset(world.assets[1]).await.unwrap();
    assert_ne!(first.availability, Availability::Trashed);
    assert_eq!(
        world.library.catalog().unrecorded_library_cleanups().await.unwrap(),
        Vec::<Uuid>::new()
    );
    let resumed = world.library.recover_library_cleanups(bin(world.temp.path()).dyn_trash());
    assert_eq!(resumed.await.unwrap(), 0);
}

/// Blocker 5, D-W116: two byte-identical files in one location are
/// duplicates; the copy catalogued first is kept.
#[tokio::test]
async fn two_identical_files_in_one_location_are_duplicates() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let library = Library::open(&root.join("library.sqlite"), None).await.unwrap();
    let disk = root.join("Disk A");
    let first = disk.join("M31/light_001.fits");
    let second = disk.join("M31/copy/light_001.fits");
    fs::create_dir_all(first.parent().unwrap()).unwrap();
    support::fits(&first, &[("IMAGETYP", "'LIGHT'"), ("EXPTIME", "300")]).unwrap();
    let location = register(&library, &disk, "Disk A").await;
    scan_support::scan_to_end(&library, location.id).await;
    fs::create_dir_all(second.parent().unwrap()).unwrap();
    fs::copy(&first, &second).unwrap();
    scan_support::scan_to_end(&library, location.id).await;
    let assets = library.catalog().location_assets(location.id).await.unwrap();
    assert_eq!(assets.len(), 2, "{assets:#?}");
    let digest = support::digest(&first);
    {
        use sqlx::Connection as _;
        let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new().filename(root.join("library.sqlite")),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?1)")
            .bind(&digest)
            .execute(&mut conn)
            .await
            .unwrap();
    }
    let trash = bin(&root);

    let review = library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    let offer = duplicates(&review);
    assert_eq!(offer.items.len(), 1, "{offer:#?}");
    assert_eq!(offer.items[0].files, [NativePath::from_path(&second)], "{offer:#?}");
    assert_eq!(offer.items[0].kept, Some(NativePath::from_path(&first)), "{offer:#?}");
}

/// Blocker 6: bytes rewritten in place, size and modification time kept,
/// are caught by the digest re-read before the move.
#[tokio::test]
async fn bytes_changed_with_size_and_mtime_kept_are_refused() {
    use std::io::{Seek, SeekFrom, Write};
    let world = copies().await;
    let trash = bin(world.temp.path());
    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    let path = &world.paths[1];
    let metadata = fs::metadata(path).unwrap();
    let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::End(-1)).unwrap();
    let last = fs::read(path).unwrap().pop().unwrap();
    file.write_all(&[last ^ 0xff]).unwrap();
    file.set_modified(metadata.modified().unwrap()).unwrap();
    file.sync_all().unwrap();
    drop(file);
    assert_eq!(fs::metadata(path).unwrap().len(), metadata.len());
    assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), metadata.modified().unwrap());

    let report = world
        .library
        .library_cleanup(
            &request(&review, vec![pick(TrashGroup::DuplicateCopies, world.assets[1])]),
            trash.dyn_trash(),
        )
        .await
        .unwrap();

    assert!(report.moved.is_empty(), "{report:#?}");
    assert_eq!(report.refused.len(), 1, "{report:#?}");
    assert_eq!(report.refused[0].reason.code, ReasonCode::SourceDrift, "{report:#?}");
    assert!(path.exists());
    assert_eq!(trash.moved().len(), 0);
}

/// Blocker 6: an extra copy on an offline location is refused at review
/// while the extra copy on an online one, with the kept copy online, is
/// offered.
#[tokio::test]
async fn an_offline_extra_with_an_online_keeper_is_refused() {
    use sqlx::Connection as _;
    let world = copies().await;
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(fs::canonicalize(world.temp.path()).unwrap().join("library.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE locations SET availability = 'offline' WHERE name = 'Disk C'")
        .execute(&mut conn)
        .await
        .unwrap();
    let trash = bin(world.temp.path());

    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();

    let offer = duplicates(&review);
    let offered: Vec<Uuid> = offer.items.iter().filter_map(|item| item.id).collect();
    assert_eq!(offered, [world.assets[1]], "{offer:#?}");
    assert_eq!(offer.items[0].kept, Some(NativePath::from_path(&world.paths[0])));
    assert_eq!(offer.refused.len(), 1, "{offer:#?}");
    assert_eq!(offer.refused[0].id, Some(world.assets[2]));
    assert_eq!(offer.refused[0].reason.code, ReasonCode::SourceUnavailable);
}

/// Blocker 1: a stop during the move leaves the copy reserved: no pin can
/// take it while it waits in `Retiring`, and recovery finishes the move.
#[tokio::test(flavor = "multi_thread")]
async fn an_interrupted_retirement_stays_reserved_and_recovery_moves_it() {
    let (world, extras) = pinned_world().await;
    let review = world.library.library_cleanup_review(bin(world.temp.path()).dyn_trash()).await;
    let review = review.unwrap();
    let dies = hook_trash(
        world.temp.path(),
        0,
        Box::new(|_| panic!("the app stopped during the move")),
        Vec::new(),
    );
    let picks = vec![pick(TrashGroup::DuplicateCopies, extras[0].id)];
    assert!(world.library.library_cleanup(&request(&review, picks), dies).await.is_err());
    let unsettled = world.library.catalog().unsettled_storage_operations().await.unwrap();
    assert_eq!(unsettled.len(), 1, "{unsettled:#?}");
    assert_eq!(unsettled[0].items[0].phase, ItemPhase::Retiring, "{unsettled:#?}");

    let pinned = {
        use sqlx::Connection as _;
        let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new().filename(&world.db),
        )
        .await
        .unwrap();
        sqlx::query(
            "UPDATE session_calibration_kinds \
             SET pin = json_set(pin, '$.target.files[0].assetId', ?1) WHERE kind = 'dark'",
        )
        .bind(extras[0].id.to_string())
        .execute(&mut conn)
        .await
    };
    assert!(pinned.is_err(), "a pin took the copy being moved");

    let trash = bin(world.temp.path());
    let resumed = world.library.recover_library_cleanups(trash.dyn_trash()).await.unwrap();

    assert_eq!(resumed, 1);
    assert_eq!(trash.moved().len(), 1);
    let moved = world.library.catalog().asset(extras[0].id).await.unwrap();
    assert_eq!(moved.availability, Availability::Trashed);
    assert_eq!(world.library.catalog().unsettled_storage_operations().await.unwrap().len(), 0);
}

// ── Review findings (PR #1981, round 3) ──

/// An Unusable `HA_GAIN_0` frame with one byte-identical extra copy, and a
/// settled dark pin on `HA[0]`'s session a test can point at either copy.
async fn pinnable_frame() -> (World, [Asset; 2]) {
    let world = catalogued(ViewMode::Symlinks).await;
    let light = world.session_of(&world.captures, HA[0]).await;
    world.pin(light.id, "dark", &world.raw_set(DARKS[0], "2026-10-12").await).await;
    let gain0 = world.session_of(&world.captures, HA_GAIN_0).await;
    let extra = extra_copies(&world, HA_GAIN_0, 1).await.remove(0);
    world.mark(&gain0, Quality::Unusable).await;
    let first = world.asset_at(&world.captures, HA_GAIN_0).await;
    (world, [first, extra])
}

/// STO-FR-15: the whole Unusable frame is reserved before its first copy
/// moves, so a pin cannot take the other copy mid-move and the frame moves
/// whole.
#[tokio::test(flavor = "multi_thread")]
async fn a_pin_cannot_take_a_sibling_while_the_first_copy_of_a_frame_moves() {
    let (world, copies) = pinnable_frame().await;
    let review = world.library.library_cleanup_review(bin(world.temp.path()).dyn_trash()).await;
    let review = review.unwrap();
    let frame = rejected(&review).items[0].id.unwrap();
    let paths: Vec<(PathBuf, Uuid)> = vec![
        (fs::canonicalize(world.light(HA_GAIN_0)).unwrap(), copies[0].id),
        (fs::canonicalize(copy_path(&world, &copies[1])).unwrap(), copies[1].id),
    ];
    let db = world.db.clone();
    let outcome: Arc<std::sync::Mutex<Vec<bool>>> = Arc::default();
    let seen = Arc::clone(&outcome);
    let handle = tokio::runtime::Handle::current();
    let hook = Box::new(move |entry: &Path| {
        let entry = fs::canonicalize(entry).unwrap_or_else(|_| entry.to_path_buf());
        let other = paths.iter().find(|(path, _)| *path != entry).unwrap().1;
        let (db, seen) = (db.clone(), Arc::clone(&seen));
        handle.block_on(async move {
            use sqlx::Connection as _;
            let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new().filename(&db),
            )
            .await
            .unwrap();
            let pinned = sqlx::query(
                "UPDATE session_calibration_kinds \
                 SET pin = json_set(pin, '$.target.files[0].assetId', ?1) WHERE kind = 'dark'",
            )
            .bind(other.to_string())
            .execute(&mut conn)
            .await;
            seen.lock().unwrap().push(pinned.is_ok());
        });
    });
    let trash = hook_trash(world.temp.path(), 0, hook, Vec::new());

    let report = world
        .library
        .library_cleanup(&request(&review, vec![pick(TrashGroup::RejectedFrames, frame)]), trash)
        .await
        .unwrap();

    assert_eq!(*outcome.lock().unwrap(), [false], "the sibling took a pin mid-move");
    assert!(report.partial.is_empty() && report.refused.is_empty(), "{report:#?}");
    for copy in &copies {
        let asset = world.library.catalog().asset(copy.id).await.unwrap();
        assert_eq!(asset.availability, Availability::Trashed, "{report:#?}");
    }
}

/// STO-FR-15: a hold on either copy of a frame, taken after the review and
/// before the clean-up reserves it, keeps the whole frame: nothing moves.
#[tokio::test]
async fn a_hold_on_either_sibling_before_reservation_moves_nothing() {
    for held in 0..2 {
        let (world, copies) = pinnable_frame().await;
        let review = world.library.library_cleanup_review(bin(world.temp.path()).dyn_trash()).await;
        let review = review.unwrap();
        let frame = rejected(&review).items[0].id.unwrap();
        pin_to(&world, copies[held].id).await;
        let trash = hook_trash(world.temp.path(), usize::MAX, Box::new(|_| {}), Vec::new());

        let result = world
            .library
            .library_cleanup(
                &request(&review, vec![pick(TrashGroup::RejectedFrames, frame)]),
                trash,
            )
            .await;

        if let Ok(report) = &result {
            assert!(report.moved.is_empty() && report.partial.is_empty(), "{report:#?}");
        }
        assert!(world.light(HA_GAIN_0).exists(), "copy 0 moved with copy {held} held");
        assert!(copy_path(&world, &copies[1]).exists(), "copy 1 moved with copy {held} held");
    }
}

/// Review 1981-2: two drivers on one frame. Driver B reserves the frame and
/// starts moving copy 0; driver A found a hold before B reserved and now
/// commits its refusal at the revisions it checked. Copy 0, already
/// `Retiring` at a newer revision, keeps its move and records Trashed; copy
/// 1, still pending at the checked revision, stays on disk Blocked.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_hold_refusal_cannot_block_a_copy_another_driver_is_moving() {
    use sqlx::Connection as _;
    let (world, copies) = pinnable_frame().await;
    let review = world.library.library_cleanup_review(bin(world.temp.path()).dyn_trash()).await;
    let review = review.unwrap();
    let frame = rejected(&review).items[0].id.unwrap();
    let db = world.db.clone();
    let connect = move || {
        let db = db.clone();
        async move {
            sqlx::sqlite::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new().filename(&db),
            )
            .await
            .unwrap()
        }
    };
    // What driver A holds against: the dark frame the session's pin names.
    let pinned: String = sqlx::query_scalar(
        "SELECT json_extract(pin, '$.target.files[0].assetId') \
         FROM session_calibration_kinds WHERE kind = 'dark'",
    )
    .fetch_one(&mut connect().await)
    .await
    .unwrap();
    let pinned: Uuid = pinned.parse().unwrap();
    let library = Arc::clone(&world.library);
    let refused: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let seen = Arc::clone(&refused);
    let handle = tokio::runtime::Handle::current();
    let hook = Box::new(move |_: &Path| {
        let (library, seen) = (Arc::clone(&library), Arc::clone(&seen));
        handle.block_on(async move {
            let catalog = library.catalog();
            let storage = catalog.unrecorded_library_cleanups().await.unwrap()[0];
            let operation = catalog.storage_operation(storage).await.unwrap();
            let moving = operation.items.iter().find(|step| step.phase != ItemPhase::Pending);
            let pending = operation.items.iter().find(|step| step.phase == ItemPhase::Pending);
            let (moving, pending) = (moving.unwrap(), pending.unwrap());
            assert_ne!(moving.revision, pending.revision, "B's move bumps its revision");
            // A checked both copies while they were pending, at one revision.
            let checked = [(moving.seq, pending.revision), (pending.seq, pending.revision)];
            let refusal =
                |_: u32, _: Uuid, code: ReasonCode, holder: &str| ItemReason::new(code, holder);
            let held = catalog
                .reserve_cleanup_move(storage, &checked, &[pinned].into(), &refusal)
                .await
                .unwrap();
            seen.lock().unwrap().push(held.map(|(_, holder)| holder).unwrap_or_default());
        });
    });
    let trash = hook_trash(world.temp.path(), 0, hook, Vec::new());

    let report = world
        .library
        .library_cleanup(&request(&review, vec![pick(TrashGroup::RejectedFrames, frame)]), trash)
        .await
        .unwrap();

    let refused = refused.lock().unwrap().clone();
    assert!(refused.len() == 1 && !refused[0].is_empty(), "A saw no hold: {refused:?}");
    assert_eq!(report.moved.len(), 1, "{report:#?}");
    assert_eq!(report.partial.len(), 1, "{report:#?}");
    assert!(report.unrecorded.is_empty(), "{report:#?}");
    let paths = [world.light(HA_GAIN_0), copy_path(&world, &copies[1])];
    let mut trashed = 0;
    for (copy, path) in copies.iter().zip(&paths) {
        let asset = world.library.catalog().asset(copy.id).await.unwrap();
        if asset.availability == Availability::Trashed {
            trashed += 1;
            assert!(!path.exists(), "{} is recorded Trashed but on disk", path.display());
        } else {
            assert!(path.exists(), "{} moved with no Trash record", path.display());
        }
    }
    assert_eq!(trashed, 1, "exactly the copy B was moving is Trashed");
}

/// A driver whose item list went stale replays the receipt of a copy
/// another driver recorded Trashed and the user then put back: the claim
/// fails, the stored outcome comes back, and the restored copy stays
/// Available with its one Trash episode closed.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_receipt_cannot_trash_a_restored_copy() {
    use persistence_library::{CleanupRecord, TrashedFrame};
    use sqlx::Connection as _;
    let world = copies().await;
    let trash = bin(world.temp.path());
    let review = world.library.library_cleanup_review(trash.dyn_trash()).await.unwrap();
    let picks = vec![pick(TrashGroup::DuplicateCopies, world.assets[1])];
    let report =
        world.library.library_cleanup(&request(&review, picks), trash.dyn_trash()).await.unwrap();
    assert_eq!(report.moved.len(), 1, "{report:#?}");
    let catalog = world.library.catalog();
    let copy = catalog.asset(world.assets[1]).await.unwrap();
    assert_eq!(copy.availability, Availability::Trashed);

    // The user puts the file back and a rescan closes its Trash episode.
    let moved = trash.moved();
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0], world.paths[1]);
    let binned = world.temp.path().join("bin/000-light_001.fits");
    fs::rename(binned, &world.paths[1]).unwrap();
    scan_support::scan_to_end(&world.library, copy.location_id).await;
    assert_ne!(catalog.asset(world.assets[1]).await.unwrap().availability, Availability::Trashed);

    // A second driver replays the receipt from the item list it read first.
    let db = fs::canonicalize(world.temp.path()).unwrap().join("library.sqlite");
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&db),
    )
    .await
    .unwrap();
    let (storage, seq): (String, i64) = sqlx::query_as(
        "SELECT storage_operation_id, seq FROM library_cleanup_items WHERE asset_id = ?1",
    )
    .bind(world.assets[1].to_string())
    .fetch_one(&mut conn)
    .await
    .unwrap();
    let storage: Uuid = storage.parse().unwrap();
    let seq = u32::try_from(seq).unwrap();
    let operation = catalog.storage_operation(storage).await.unwrap();
    let sha256 = operation.items[seq as usize].source.sha256.clone().unwrap();
    let frame = TrashedFrame { asset_id: world.assets[1], sha256 };
    let replay = catalog.record_library_cleanup_item(storage, seq, &frame).await.unwrap();
    assert!(matches!(replay, CleanupRecord::AlreadyRecorded), "{replay:?}");
    let reason = ItemReason::new(ReasonCode::Interrupted, "stale");
    let refused = catalog.mark_library_cleanup_unrecorded(storage, seq, &reason).await.unwrap();
    assert!(matches!(refused, CleanupRecord::AlreadyRecorded), "{refused:?}");

    let copy = catalog.asset(world.assets[1]).await.unwrap();
    assert_eq!(copy.availability, Availability::Available);
    assert!(world.paths[1].exists());
    let episodes: Vec<(Option<String>,)> =
        sqlx::query_as("SELECT put_back_at FROM asset_trash_episodes WHERE asset_id = ?1")
            .bind(world.assets[1].to_string())
            .fetch_all(&mut conn)
            .await
            .unwrap();
    assert_eq!(episodes.len(), 1, "one OS move opened one episode: {episodes:?}");
    assert!(episodes[0].0.is_some(), "the episode stays closed");
}
