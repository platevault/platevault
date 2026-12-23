// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Several archive locations and one Default (spec 071 STO-FR-06/13,
//! STO-AC-17; J28 S1/S1a; astro-plan-gjmef) on the Apply world: the
//! destinations a review can take, the Default that is saved and changed
//! without moving a file, and a per-archive override in both the Sessions and
//! the Wrap up review.

#[path = "support/apply.rs"]
mod apply_support;

use std::fs;
use std::path::PathBuf;

use apply_support::{world, World, HA, OIII};
use platevault_core::*;
use uuid::Uuid;

fn kind(error: &LibraryError) -> String {
    error.code().as_str().into()
}

/// An empty, active, canonical `Captures` location named `name`.
async fn archive(world: &World, name: &str) -> (Location, PathBuf) {
    let root = world.temp.path().join(name);
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let location = world
        .library
        .register_location(NativePath::from_path(&root), name.into(), LocationRole::Captures)
        .await
        .unwrap();
    (location, root)
}

async fn default_of(world: &World) -> Vec<Uuid> {
    world
        .library
        .archive_destinations()
        .await
        .unwrap()
        .into_iter()
        .filter(|destination| destination.is_default)
        .map(|destination| destination.location.id)
        .collect()
}

async fn settings_revision(world: &World) -> u64 {
    world.library.workflow_settings().await.unwrap().revision
}

/// STO-FR-06: every Active Captures location is a destination, a Calibration
/// location is not, and none is the Default until one is chosen.
#[tokio::test]
async fn destinations_are_the_active_captures_locations_with_no_default_at_first() {
    let world = world(ViewMode::Symlinks).await;
    let (a, _) = archive(&world, "Archive/NGC7000").await;
    let (b, _) = archive(&world, "Archive/Long-term").await;

    let listed: Vec<Uuid> = world
        .library
        .archive_destinations()
        .await
        .unwrap()
        .iter()
        .map(|destination| destination.location.id)
        .collect();
    assert!(listed.contains(&a.id) && listed.contains(&b.id), "{listed:?}");
    assert!(!listed.contains(&world.calibration.id), "a Calibration location is no archive");
    assert_eq!(default_of(&world).await, Vec::<Uuid>::new(), "no Default until chosen");
}

/// J28 S1a: exactly one destination carries the Default, changing it moves
/// the pill and no file, and clearing it leaves none.
#[tokio::test]
async fn exactly_one_default_and_changing_it_moves_no_file() {
    let world = world(ViewMode::Symlinks).await;
    let (a, a_root) = archive(&world, "Archive/NGC7000").await;
    let (b, b_root) = archive(&world, "Archive/Long-term").await;
    let source = world.light(HA[0]);

    world.library.set_default_archive(Some(a.id), settings_revision(&world).await).await.unwrap();
    assert_eq!(default_of(&world).await, [a.id]);
    let record = world
        .library
        .set_default_archive(Some(b.id), settings_revision(&world).await)
        .await
        .unwrap();
    assert_eq!(default_of(&world).await, [b.id], "the Default moved, it did not double");
    assert_eq!(record.settings.storage.default_archive, Some(b.id));
    assert_eq!(record.revision, settings_revision(&world).await);

    assert!(source.exists(), "the source stays");
    assert!(fs::read_dir(&a_root).unwrap().next().is_none(), "nothing moved to the old Default");
    assert!(fs::read_dir(&b_root).unwrap().next().is_none(), "nothing moved to the new Default");

    world.library.set_default_archive(None, settings_revision(&world).await).await.unwrap();
    assert_eq!(default_of(&world).await, Vec::<Uuid>::new());
}

/// A refused Default changes nothing: a stale revision (`conflict`), an
/// unknown location (`not_found`), a Calibration location, a retired one
/// (`invalid_input`).
#[tokio::test]
async fn a_refused_default_leaves_the_saved_one_in_force() {
    let world = world(ViewMode::Symlinks).await;
    let (a, _) = archive(&world, "Archive/NGC7000").await;
    let (retired, _) = archive(&world, "Archive/Cold").await;
    let review = world.library.review_retire_location(retired.id).await.unwrap();
    world.library.retire_location(review.id, retired.id, review.expected_revision).await.unwrap();
    world.library.set_default_archive(Some(a.id), settings_revision(&world).await).await.unwrap();
    let held = settings_revision(&world).await;

    let stale = world.library.set_default_archive(Some(a.id), held - 1).await.unwrap_err();
    assert_eq!(kind(&stale), "conflict", "{stale}");
    let unknown = world.library.set_default_archive(Some(Uuid::new_v4()), held).await.unwrap_err();
    assert_eq!(kind(&unknown), "not_found", "{unknown}");
    for refused in [world.calibration.id, retired.id] {
        let error = world.library.set_default_archive(Some(refused), held).await.unwrap_err();
        assert_eq!(kind(&error), "invalid_input", "{error}");
    }
    assert_eq!(default_of(&world).await, [a.id]);
    assert_eq!(settings_revision(&world).await, held, "no refused call saved anything");
}

/// A Default that is retired afterwards reads as no Default, not a dangling
/// one; the retired location is no destination.
#[tokio::test]
async fn a_retired_default_reads_as_no_default_and_is_no_destination() {
    let world = world(ViewMode::Symlinks).await;
    let (a, _) = archive(&world, "Archive/NGC7000").await;
    world.library.set_default_archive(Some(a.id), settings_revision(&world).await).await.unwrap();
    let review = world.library.review_retire_location(a.id).await.unwrap();
    world.library.retire_location(review.id, a.id, review.expected_revision).await.unwrap();

    let listed = world.library.archive_destinations().await.unwrap();
    assert!(listed.iter().all(|destination| destination.location.id != a.id), "{listed:#?}");
    assert_eq!(default_of(&world).await, Vec::<Uuid>::new());
}

/// STO-AC-17, J28 S1/S1a: both reviews lay their files out under the
/// destination they are given, whichever one is the Default, and the
/// per-archive choice does not change the Default.
#[tokio::test]
async fn both_reviews_follow_the_chosen_destination_not_the_default() {
    let world = world(ViewMode::Symlinks).await;
    let (a, a_root) = archive(&world, "Archive/NGC7000").await;
    let (b, b_root) = archive(&world, "Archive/Long-term").await;
    world.library.set_default_archive(Some(b.id), settings_revision(&world).await).await.unwrap();
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;

    let wrap_up = world.library.wrap_up_archive_review(world.project, a.id).await.unwrap();
    let sessions = world.library.sessions_archive_review(&[oiii], a.id).await.unwrap();
    for review in [&wrap_up, &sessions] {
        assert_eq!(review.destination, a.id);
        let files: Vec<&ArchiveFile> =
            review.sessions.iter().flat_map(|offer| &offer.files).collect();
        assert!(!files.is_empty(), "{review:#?}");
        assert!(
            files.iter().all(|file| file.to.to_path_buf().unwrap().starts_with(&a_root)),
            "every to path sits under the chosen archive: {review:#?}"
        );
        assert!(
            files.iter().all(|file| !file.to.to_path_buf().unwrap().starts_with(&b_root)),
            "none sits under the Default: {review:#?}"
        );
    }
    assert_eq!(default_of(&world).await, [b.id], "choosing a destination keeps the Default");
    assert!(world.light(OIII[0]).exists(), "a review moves nothing");
}

/// A Results location (a library's processed output) registered beside the
/// Captures ones.
async fn results(world: &World, name: &str) -> Location {
    let root = world.temp.path().join(name);
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    world
        .library
        .register_location(NativePath::from_path(&root), name.into(), LocationRole::Captures)
        .await
        .unwrap()
}

/// STO-FR-06: the reviews take only what the picker lists. An active
/// Calibration or Results location is refused by UUID in both the Wrap up
/// and the Sessions review, as the Default setter refuses it.
#[tokio::test]
async fn both_reviews_refuse_a_destination_the_picker_does_not_list() {
    let world = world(ViewMode::Symlinks).await;
    let output = results(&world, "Astro-T7/Results").await;
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let listed: Vec<Uuid> = world
        .library
        .archive_destinations()
        .await
        .unwrap()
        .iter()
        .map(|destination| destination.location.id)
        .collect();

    for refused in [world.calibration.id, output.id] {
        assert!(!listed.contains(&refused), "the picker lists {refused}");
        let wrap_up =
            world.library.wrap_up_archive_review(world.project, refused).await.unwrap_err();
        assert_eq!(kind(&wrap_up), "invalid_input", "{wrap_up}");
        let sessions = world.library.sessions_archive_review(&[oiii], refused).await.unwrap_err();
        assert_eq!(kind(&sessions), "invalid_input", "{sessions}");
        let setter = world
            .library
            .set_default_archive(Some(refused), settings_revision(&world).await)
            .await
            .unwrap_err();
        assert_eq!(kind(&setter), "invalid_input", "{setter}");
    }
}

/// The whole-settings save is a write boundary too: it refuses a Default that
/// is unknown, retired or not an archive location, and stores nothing.
#[tokio::test]
async fn the_whole_settings_save_refuses_a_default_the_setter_refuses() {
    let world = world(ViewMode::Symlinks).await;
    let (a, _) = archive(&world, "Archive/NGC7000").await;
    let (retired, _) = archive(&world, "Archive/Cold").await;
    let output = results(&world, "Astro-T7/Results").await;
    let review = world.library.review_retire_location(retired.id).await.unwrap();
    world.library.retire_location(review.id, retired.id, review.expected_revision).await.unwrap();
    world.library.set_default_archive(Some(a.id), settings_revision(&world).await).await.unwrap();
    let held = world.library.workflow_settings().await.unwrap();

    for (refused, expected) in [
        (Uuid::new_v4(), "not_found"),
        (world.calibration.id, "invalid_input"),
        (output.id, "invalid_input"),
        (retired.id, "invalid_input"),
    ] {
        let mut settings = held.settings.clone();
        settings.storage.default_archive = Some(refused);
        let error =
            world.library.save_workflow_settings(held.revision, &settings).await.unwrap_err();
        assert_eq!(kind(&error), expected, "{refused}: {error}");
    }
    let after = world.library.workflow_settings().await.unwrap();
    assert_eq!(after.revision, held.revision, "no refused save stored anything");
    assert_eq!(after.settings.storage.default_archive, Some(a.id));
    assert_eq!(default_of(&world).await, [a.id]);
}

/// Retiring the Default clears it in the same write: the settings read and
/// the destinations read agree there is none, and the settings revision moves
/// so a save over the old revision is a Conflict.
#[tokio::test]
async fn retiring_the_default_clears_it_for_both_reads() {
    let world = world(ViewMode::Symlinks).await;
    let (a, _) = archive(&world, "Archive/NGC7000").await;
    world.library.set_default_archive(Some(a.id), settings_revision(&world).await).await.unwrap();
    let before = world.library.workflow_settings().await.unwrap();
    let review = world.library.review_retire_location(a.id).await.unwrap();
    world.library.retire_location(review.id, a.id, review.expected_revision).await.unwrap();

    let after = world.library.workflow_settings().await.unwrap();
    assert_eq!(after.settings.storage.default_archive, None, "the settings still name it");
    assert_eq!(default_of(&world).await, Vec::<Uuid>::new());
    assert!(after.revision > before.revision, "retiring the Default moved no revision");
    let stale =
        world.library.save_workflow_settings(before.revision, &before.settings).await.unwrap_err();
    assert_eq!(kind(&stale), "conflict", "{stale}");
}
