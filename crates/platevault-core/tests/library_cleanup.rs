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
use platevault_core::custody::trash::OsTrash;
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
        fn move_to_trash(&self, _entry: &Path) -> Result<(), String> {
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
    assert_eq!(refusal.reason.code, ReasonCode::Protected, "{refusal:?}");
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

    fn move_to_trash(&self, entry: &Path) -> Result<(), String> {
        let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if n == self.hook_at {
            (self.hook)(entry);
        }
        if self.fail.contains(&n) {
            return Err("the OS Trash refused the move".into());
        }
        self.inner.move_to_trash(entry)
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
    assert_eq!(refusal.reason.code, ReasonCode::Protected, "{refusal:?}");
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
    assert_eq!(report.partial, [frame], "the frame moved in part: {report:#?}");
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
    assert_eq!(kept.reason.code, ReasonCode::Protected, "{kept:?}");
    let held = world.library.catalog().asset(kept.id.unwrap()).await.unwrap();
    assert_ne!(held.availability, Availability::Trashed);
}
