// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Open in the application (spec 069 PREP-FR-10, PREP-AC-10, PREP-AC-15,
//! RES-FR-07; astro-plan-fnxx3, astro-plan-wre19.8) and the application
//! profile lifecycle (PREP-FR-02; astro-plan-uavpv): Open re-verifies the
//! bytes the application will read, and a refused or failed launch changes
//! nothing.

#[path = "support/apply.rs"]
mod apply_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use apply_support::{world, World, HA};
use platevault_core::handoff::{ViewLaunch, ViewLauncher};
use platevault_core::*;

/// Records each launch the library makes; fails when told to.
#[derive(Default)]
struct Recorder {
    fails: bool,
    launches: Mutex<Vec<ViewLaunch>>,
}

impl ViewLauncher for Recorder {
    fn launch(&self, launch: &ViewLaunch) -> Result<(), String> {
        self.launches.lock().unwrap().push(launch.clone());
        if self.fails {
            Err("no display".into())
        } else {
            Ok(())
        }
    }
}

impl Recorder {
    fn count(&self) -> usize {
        self.launches.lock().unwrap().len()
    }
}

#[cfg(unix)]
fn executable(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("siril");
    fs::write(&path, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn read_only() -> CapabilityEvidence {
    CapabilityEvidence {
        input_behavior: InputBehavior::ReadOnly,
        proofs: vec![CapabilityProof {
            capability: Capability::Input,
            evidence: "opens View/ read-only".into(),
        }],
    }
}

fn profile_input(name: &str, program: Option<&Path>) -> ProfileInput {
    ProfileInput {
        name: name.into(),
        kind: ProfileKind::Generic,
        executable: program.map(NativePath::from_path),
        args: vec!["--dir".into(), "{view}".into(), "two words".into()],
        capability_evidence: read_only(),
    }
}

/// A full path (on every OS) where no program exists.
fn missing_program() -> std::path::PathBuf {
    std::env::temp_dir().join("platevault-no-such-dir").join("siril")
}

/// The world with a profile chosen for its Project and its View applied.
async fn opened(mode: ViewMode, program: Option<&Path>) -> (World, Profile) {
    let world = world(mode).await;
    let profile = world.catalog().create_profile(&profile_input("Siril", program)).await.unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    (world, profile)
}

/// Flip one byte of `path` in place, keeping its file, size and time.
fn rewrite_in_place(path: &Path) -> Vec<u8> {
    let before = fs::read(path).unwrap();
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    let mut bytes = before.clone();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    fs::write(path, &bytes).unwrap();
    fs::File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
    assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), modified as SystemTime);
    before
}

fn original(world: &World) -> PathBuf {
    world.captures.path.to_path_buf().unwrap().join(HA[0])
}

/// A ready View launches the chosen application with its arguments, each one
/// argument, `{view}` replaced by the Project's View folder.
#[cfg(unix)]
#[tokio::test]
async fn a_ready_view_opens_in_the_chosen_application() {
    let bin = tempfile::tempdir().unwrap();
    let program = executable(bin.path());
    let (world, profile) = opened(ViewMode::Symlinks, Some(&program)).await;
    let launcher = Recorder::default();

    world.library.open_view(world.project, &launcher).await.unwrap();

    let seen = launcher.launches.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].profile_id, profile.id);
    assert_eq!(seen[0].executable, program);
    assert_eq!(seen[0].view, world.view());
    let view = world.view().to_string_lossy().into_owned();
    assert_eq!(seen[0].args, ["--dir", view.as_str(), "two words"]);
}

/// PREP-AC-15: an original overwritten in place with its size and time kept
/// stops Open and is named; once its bytes return, Open launches.
#[cfg(unix)]
#[tokio::test]
async fn a_symlink_target_changed_in_place_stops_open_until_its_bytes_return() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let target = original(&world);
    let modified = fs::metadata(&target).unwrap().modified().unwrap();
    let snapshot = rewrite_in_place(&target);

    let refused = world.library.open_view(world.project, &launcher).await.unwrap_err();
    assert_eq!(refused.code(), LibraryErrorCode::IdentityConflict, "{refused:?}");
    assert!(refused.to_string().contains("Light_001"), "the changed entry is named: {refused}");
    assert_eq!(launcher.count(), 0, "nothing launched");

    fs::write(&target, snapshot).unwrap();
    fs::File::options().write(true).open(&target).unwrap().set_modified(modified).unwrap();
    world.library.open_view(world.project, &launcher).await.unwrap();
    assert_eq!(launcher.count(), 1);
}

/// A Copies View whose copy was edited does not launch.
#[cfg(unix)]
#[tokio::test]
async fn an_edited_copy_stops_open() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let name = Path::new(HA[0]).file_name().unwrap().to_string_lossy().into_owned();
    let relative = World::tree(&world.view())
        .into_iter()
        .find(|path| path.ends_with(&format!("/{name}")))
        .unwrap();
    rewrite_in_place(&world.view().join(relative));

    let refused = world.library.open_view(world.project, &launcher).await.unwrap_err();

    assert_eq!(refused.code(), LibraryErrorCode::IdentityConflict, "{refused:?}");
    assert_eq!(launcher.count(), 0);
}

/// PREP-AC-10: a missing executable refuses Open, and Reveal View still works.
#[tokio::test]
async fn a_missing_executable_refuses_open_but_the_view_can_be_revealed() {
    let (world, profile) = opened(ViewMode::Symlinks, Some(&missing_program())).await;
    let launcher = Recorder::default();

    let refused = world.library.open_view(world.project, &launcher).await.unwrap_err();

    assert_eq!(refused.code(), LibraryErrorCode::SourceUnavailable, "{refused:?}");
    assert_eq!(refused.response(None, None).identity, Some(profile.id));
    assert_eq!(launcher.count(), 0);
    assert_eq!(
        world.library.profile_check(profile.id).await.unwrap().executable,
        ExecutableStatus::Missing
    );
    assert_eq!(
        world.library.view_folder(world.project).await.unwrap(),
        NativePath::from_path(&world.view())
    );
}

/// No applied View: nothing to open and nothing to reveal.
#[tokio::test]
async fn a_project_with_no_view_has_nothing_to_open_or_reveal() {
    let world = world(ViewMode::Copies).await;
    let launcher = Recorder::default();

    let open = world.library.open_view(world.project, &launcher).await.unwrap_err();
    let reveal = world.library.view_folder(world.project).await.unwrap_err();

    assert_eq!(open.code(), LibraryErrorCode::NotFound, "{open:?}");
    assert_eq!(reveal.code(), LibraryErrorCode::NotFound, "{reveal:?}");
    assert_eq!(launcher.count(), 0);
}

/// RES-FR-07: a launch the OS refuses is an error, and the Project is as it
/// was: same revision, same View.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_launch_changes_nothing() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let before = (world.preview().await.desired_revision, World::tree(&world.view()));
    let launcher = Recorder { fails: true, ..Recorder::default() };

    let failed = world.library.open_view(world.project, &launcher).await.unwrap_err();

    assert_eq!(failed.code(), LibraryErrorCode::SourceUnavailable, "{failed:?}");
    assert_eq!(launcher.count(), 1, "the launch was tried once");
    assert_eq!((world.preview().await.desired_revision, World::tree(&world.view())), before);
}

/// PREP-FR-02: a name or an executable with the same arguments another
/// application has is refused under its field, and the update that keeps a
/// profile's own values is not.
#[tokio::test]
async fn a_duplicate_application_is_refused_under_its_field() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let program = missing_program();
    let program = program.as_path();
    let first = catalog.create_profile(&profile_input("Siril", Some(program))).await.unwrap();

    let same_name = catalog.create_profile(&profile_input("siril", None)).await.unwrap_err();
    let same_program =
        catalog.create_profile(&profile_input("Siril 2", Some(program))).await.unwrap_err();
    let kept = catalog
        .update_profile(first.id, first.revision, &profile_input("Siril", Some(program)))
        .await;

    assert_eq!(
        same_name.response(None, None).field.map(|field| field.to_string()).as_deref(),
        Some("name")
    );
    assert_eq!(
        same_program.response(None, None).field.map(|field| field.to_string()).as_deref(),
        Some("executable")
    );
    assert!(kept.is_ok(), "{kept:?}");
}

/// An unused profile is deleted at its revision; one a Project still names is
/// refused, and a stale revision conflicts.
#[tokio::test]
async fn a_profile_is_deleted_only_while_no_project_names_it() {
    let (world, used) = opened(ViewMode::Symlinks, None).await;
    let catalog = world.catalog();
    let spare = catalog.create_profile(&profile_input("Spare", None)).await.unwrap();

    let refused = catalog.delete_profile(used.id, used.revision).await.unwrap_err();
    let stale = catalog.delete_profile(spare.id, spare.revision + 1).await.unwrap_err();
    catalog.delete_profile(spare.id, spare.revision).await.unwrap();

    assert_eq!(
        refused.response(None, None).field.map(|field| field.to_string()).as_deref(),
        Some("profile")
    );
    assert_eq!(stale.code(), LibraryErrorCode::Conflict, "{stale:?}");
    let names: Vec<_> = catalog.profiles().await.unwrap().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Siril"]);
}

/// The profile's evidence after Apply: the same profile, no longer proven
/// read-only.
async fn lose_read_only_evidence(world: &World, profile: &Profile) {
    let input = ProfileInput {
        capability_evidence: CapabilityEvidence {
            input_behavior: InputBehavior::WriteProne,
            proofs: Vec::new(),
        },
        ..profile_input(
            &profile.name,
            profile.executable.as_ref().map(|p| p.to_path_buf().unwrap()).as_deref(),
        )
    };
    world.catalog().update_profile(profile.id, profile.revision, &input).await.unwrap();
}

/// A profile changed after Apply to one not evidenced read-only can't open a
/// Symlinks View, whose links still read the originals; a Copies View holds
/// no link to them and still opens.
#[cfg(unix)]
#[tokio::test]
async fn a_profile_changed_to_write_prone_after_apply_refuses_a_linked_view() {
    let bin = tempfile::tempdir().unwrap();
    let (world, profile) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    lose_read_only_evidence(&world, &profile).await;

    let refused = world.library.open_view(world.project, &launcher).await.unwrap_err();

    assert_eq!(refused.code(), LibraryErrorCode::InputWriteRisk, "{refused:?}");
    assert_eq!(launcher.count(), 0, "nothing launched");

    let (copies, profile) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    lose_read_only_evidence(&copies, &profile).await;
    copies.library.open_view(copies.project, &launcher).await.unwrap();
    assert_eq!(launcher.count(), 1);
}

/// PREP-FR-10: a link whose identity is intact but that no longer reads the
/// catalog's original (the record moved on) stops Open.
#[cfg(unix)]
#[tokio::test]
async fn a_link_that_does_not_read_the_catalogued_original_stops_open() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let asset = world
        .catalog()
        .location_assets(world.captures.id)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path == NativePath::from_path(Path::new(HA[0])))
        .unwrap();
    let moved = Path::new(HA[0]).with_file_name("renamed.fits");
    fs::rename(original(&world), world.light(moved.to_str().unwrap())).unwrap();
    world
        .sql(
            "UPDATE assets SET path_key = CAST(X'00' || ?2 AS BLOB) WHERE id = ?1",
            &[&asset.id.to_string(), moved.to_str().unwrap()],
        )
        .await;

    let refused = world.library.open_view(world.project, &launcher).await.unwrap_err();

    assert_eq!(refused.code(), LibraryErrorCode::IdentityConflict, "{refused:?}");
    assert_eq!(launcher.count(), 0);
}

/// Reveal View shows only a View Apply installed, not a folder of that name.
#[tokio::test]
async fn reveal_refuses_a_view_folder_no_apply_installed() {
    let world = world(ViewMode::Copies).await;
    fs::create_dir_all(world.view()).unwrap();

    let refused = world.library.view_folder(world.project).await.unwrap_err();

    assert_eq!(refused.code(), LibraryErrorCode::NotFound, "{refused:?}");
}

/// Check and launch name one program: a relative executable is refused at
/// save, and a stored one is neither Ready nor launched.
#[cfg(unix)]
#[tokio::test]
async fn a_relative_executable_is_refused_at_save_and_never_launched() {
    let (world, profile) = opened(ViewMode::Copies, Some(&missing_program())).await;
    let launcher = Recorder::default();
    let saved = world
        .catalog()
        .create_profile(&profile_input("Relative", Some(Path::new("bin/siril"))))
        .await
        .unwrap_err();
    assert_eq!(
        saved.response(None, None).field.map(|field| field.to_string()).as_deref(),
        Some("executable")
    );

    // A stored relative path, as an older save could have left it.
    world
        .sql(
            "UPDATE profiles SET executable = ?2 WHERE id = ?1",
            &[
                &profile.id.to_string(),
                &serde_json::to_string(&NativePath::from_path(Path::new("siril"))).unwrap(),
            ],
        )
        .await;
    let stored = world.library.open_view(world.project, &launcher).await.unwrap_err();
    assert_eq!(stored.code(), LibraryErrorCode::SourceUnavailable, "{stored:?}");
    assert_eq!(launcher.count(), 0);
    assert_eq!(
        world.library.profile_check(profile.id).await.unwrap().executable,
        ExecutableStatus::Missing
    );
}
