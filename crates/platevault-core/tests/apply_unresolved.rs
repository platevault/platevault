// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Unresolved inputs on the Apply sheet (spec 066 VSEL-FR-09, VSEL-FR-15,
//! VSEL-AC-09; astro_plan-pu85p): a held, included capture that can't be
//! placed is listed with its session, capture and reason, and Apply refuses
//! instead of leaving it out of the build.

#[path = "support/apply.rs"]
mod apply_support;

use std::fs;

use apply_support::{catalogued, World, HA, OIII};
use platevault_core::apply::Unattended;
use platevault_core::*;
use uuid::Uuid;

fn unresolved_of(preview: &ApplyPreview, session: Uuid) -> Vec<&UnresolvedInput> {
    preview.unresolved.iter().filter(|input| input.session_id == session).collect()
}

/// Apply refuses this sheet and the View is left as it was.
async fn refused(world: &World, preview: &ApplyPreview) {
    assert!(!preview.blockers.is_empty(), "{preview:#?}");
    world.library.apply(&World::request(preview), &Unattended).await.unwrap_err();
    assert!(!world.view().exists(), "nothing was built");
}

#[tokio::test]
async fn a_capture_whose_only_copy_left_the_library_is_listed_and_refuses_apply() {
    for (availability, reason) in
        [("trashed", UnresolvedReason::Trashed), ("retired", UnresolvedReason::Retired)]
    {
        let world = catalogued(ViewMode::Copies).await;
        let held = world.hold(HA[0]).await;
        let other = world.hold(OIII[0]).await;
        let before = world.preview().await;
        assert!(before.unresolved.is_empty(), "{before:#?}");
        assert!(before.blockers.is_empty(), "{before:#?}");

        world
            .sql(
                "UPDATE assets SET availability = ?2 WHERE session_id = ?1",
                &[&held.to_string(), availability],
            )
            .await;
        let preview = world.preview().await;

        let listed = unresolved_of(&preview, held);
        assert!(!listed.is_empty(), "{availability}: {preview:#?}");
        assert!(listed.iter().all(|input| input.reason == reason), "{listed:#?}");
        assert!(
            listed.iter().all(|input| input.path.display().contains("Light_00")),
            "the last path is named: {listed:#?}"
        );
        assert!(unresolved_of(&preview, other).is_empty(), "the other session is placed");
        refused(&world, &preview).await;
    }
}

#[tokio::test]
async fn a_missing_or_unreadable_original_is_listed_with_its_reason() {
    let world = catalogued(ViewMode::Copies).await;
    let gone = world.hold(HA[0]).await;
    let odd = world.hold(OIII[0]).await;
    let root = world.captures.path.to_path_buf().unwrap();
    for frame in HA {
        fs::remove_file(root.join(frame)).unwrap();
    }
    for frame in OIII {
        let path = root.join(frame);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
    }

    let preview = world.preview().await;

    let missing = unresolved_of(&preview, gone);
    assert!(!missing.is_empty(), "{preview:#?}");
    assert!(missing.iter().all(|input| input.reason == UnresolvedReason::Missing), "{missing:#?}");
    let unreadable = unresolved_of(&preview, odd);
    assert!(!unreadable.is_empty(), "{preview:#?}");
    assert!(
        unreadable.iter().all(|input| input.reason == UnresolvedReason::Unreadable),
        "{unreadable:#?}"
    );
    refused(&world, &preview).await;
}

#[tokio::test]
async fn an_offline_original_is_listed_with_its_reason() {
    let world = catalogued(ViewMode::Copies).await;
    let held = world.hold(HA[0]).await;
    let root = world.captures.path.to_path_buf().unwrap();
    fs::rename(&root, root.with_file_name("Captures (unmounted)")).unwrap();

    let preview = world.preview().await;

    let listed = unresolved_of(&preview, held);
    assert!(!listed.is_empty(), "{preview:#?}");
    assert!(listed.iter().all(|input| input.reason == UnresolvedReason::Offline), "{listed:#?}");
    refused(&world, &preview).await;
}

#[tokio::test]
async fn an_excluded_capture_is_not_unresolved() {
    let world = catalogued(ViewMode::Copies).await;
    let held = world.hold(HA[0]).await;
    world
        .sql(
            "UPDATE project_captures SET inclusion = 'excluded', basis = 'user' \
             WHERE session_id = ?1",
            &[&held.to_string()],
        )
        .await;
    world
        .sql(
            "UPDATE assets SET availability = 'trashed' WHERE session_id = ?1",
            &[&held.to_string()],
        )
        .await;

    let preview = world.preview().await;

    assert!(preview.unresolved.is_empty(), "{preview:#?}");
}

/// A regular file the user can't open is listed as unreadable, under the
/// capture key it has when it is missing, and Apply refuses (VSEL-FR-09).
#[cfg(unix)]
#[tokio::test]
async fn a_regular_file_without_read_access_is_listed_as_unreadable() {
    use std::os::unix::fs::PermissionsExt;

    let world = catalogued(ViewMode::Copies).await;
    let held = world.hold(HA[0]).await;
    let clean = world.preview().await;
    assert!(clean.unresolved.is_empty() && clean.blockers.is_empty(), "{clean:#?}");
    let path = world.captures.path.to_path_buf().unwrap().join(HA[0]);
    let aside = path.with_extension("aside");
    fs::rename(&path, &aside).unwrap();
    let gone = world.preview().await;
    let key = unresolved_of(&gone, held)
        .iter()
        .find(|input| input.path.display().ends_with("Light_001.fits"))
        .map(|input| input.capture_key)
        .expect("the missing file is listed");
    fs::rename(&aside, &path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&path).is_ok() {
        return; // root reads past the mode
    }

    let preview = world.preview().await;

    let listed = unresolved_of(&preview, held);
    assert_eq!(listed.len(), 1, "{preview:#?}");
    assert_eq!(listed[0].capture_key, key);
    assert_eq!(listed[0].reason, UnresolvedReason::Unreadable);
    assert_eq!(listed[0].path.to_path_buf().unwrap(), path);
    refused(&world, &preview).await;
}

/// A missing held capture is reported whatever state the calibration is in,
/// and the calibration blocker stays (VSEL-FR-15).
#[tokio::test]
async fn a_missing_capture_is_listed_while_the_calibration_is_unsettled() {
    let world = catalogued(ViewMode::Copies).await;
    let held = world.hold(HA[0]).await;
    world.pin(held, "bias", &PinState::Unresolved).await;
    let root = world.captures.path.to_path_buf().unwrap();
    fs::remove_file(root.join(HA[0])).unwrap();

    let preview = world.preview().await;

    let listed = unresolved_of(&preview, held);
    assert_eq!(listed.len(), 1, "{preview:#?}");
    assert_eq!(listed[0].reason, UnresolvedReason::Missing);
    assert_eq!(listed[0].path.to_path_buf().unwrap(), root.join(HA[0]));
    assert!(
        preview.blockers.iter().any(|blocker| matches!(
            blocker,
            ApplyBlocker::CalibrationUnsettled { session_id, .. } if *session_id == held
        )),
        "{preview:#?}"
    );
    refused(&world, &preview).await;
}
