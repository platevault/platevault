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

use apply_support::{catalogued, world, World, HA, HA_GAIN_0};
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
