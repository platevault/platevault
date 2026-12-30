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
#[cfg(unix)]
use std::time::SystemTime;

#[cfg(unix)]
use apply_support::HA;
use apply_support::{world, World};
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

/// Windows has no execute bit: any file is Ready (the launch is faked).
#[cfg(windows)]
fn executable(dir: &Path) -> PathBuf {
    let path = dir.join("siril.exe");
    fs::write(&path, b"MZ").unwrap();
    path
}

fn read_only() -> CapabilityEvidence {
    CapabilityEvidence {
        input_behavior: InputBehavior::ReadOnly,
        proofs: vec![CapabilityProof {
            capability: Capability::Input,
            evidence: "opens View/ read-only".into(),
        }],
        ..CapabilityEvidence::default()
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
    opened_in(world(mode).await, program).await
}

/// [`opened`] over a world the caller built.
async fn opened_in(world: World, program: Option<&Path>) -> (World, Profile) {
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
#[cfg(unix)]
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

#[cfg(unix)]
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
    assert_eq!(seen[0].executable.as_path(), program);
    assert_eq!(seen[0].view, world.view());
    let view = world.view().to_string_lossy().into_owned();
    assert_eq!(seen[0].args, ["--dir", view.as_str(), "two words"]);
}

/// PREP-FR-07: the tool starts in `Processing/<Tool>/`, made for a Project
/// applied before that folder existed, while its input names the View; a link
/// or file in the way refuses Open before anything starts.
#[cfg(unix)]
#[tokio::test]
async fn open_starts_the_tool_in_its_processing_folder() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let tool = world.folder().join("Processing/Siril");
    assert!(tool.is_dir(), "Apply made it");
    fs::remove_dir(&tool).unwrap();
    let launcher = Recorder::default();

    world.library.open_view(world.project, &launcher).await.unwrap();

    assert!(tool.is_dir(), "Open made it for a Project applied without it");
    {
        let seen = launcher.launches.lock().unwrap();
        assert_eq!(seen[0].working, tool);
        assert_eq!(seen[0].view, world.view());
    }

    fs::remove_dir(&tool).unwrap();
    fs::write(&tool, b"a file").unwrap();
    world.library.open_view(world.project, &launcher).await.unwrap_err();
    assert_eq!(launcher.count(), 1, "nothing started");
    assert!(tool.is_file(), "the file is untouched");
}

/// A View under a processing folder whose name isn't valid text opens: each
/// `{view}` (whole argument or embedded) carries the exact native path.
#[cfg(target_os = "linux")] // APFS refuses non-UTF-8 names
#[tokio::test]
async fn a_view_path_that_is_not_text_opens_with_the_exact_native_path() {
    use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};

    let bin = tempfile::tempdir().unwrap();
    let program = executable(bin.path());
    let processing = Path::new("Work").join(std::ffi::OsStr::from_bytes(b"Processing-\xff"));
    let world =
        apply_support::world_in(ViewMode::Symlinks, Path::new("Astro-T7/Calibration"), &processing)
            .await;
    let (world, profile) = opened_in(world, Some(&program)).await;
    world
        .catalog()
        .update_profile(
            profile.id,
            profile.revision,
            &ProfileInput {
                args: vec!["--dir".into(), "{view}".into(), "--in={view}/x".into(), "--on".into()],
                ..profile_input("Siril", Some(&program))
            },
        )
        .await
        .unwrap();
    let launcher = Recorder::default();

    world.library.open_view(world.project, &launcher).await.unwrap();

    let view = world.view();
    assert!(view.to_str().is_none(), "the fixture is not UTF-8");
    let seen = launcher.launches.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].view, view);
    let mut embedded = b"--in=".to_vec();
    embedded.extend_from_slice(view.as_os_str().as_bytes());
    embedded.extend_from_slice(b"/x");
    assert_eq!(
        seen[0].args,
        [
            std::ffi::OsString::from("--dir"),
            view.clone().into_os_string(),
            std::ffi::OsString::from_vec(embedded),
            std::ffi::OsString::from("--on"),
        ]
    );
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

/// The frames a Copies View holds, by View-relative path, sorted.
#[cfg(unix)]
fn view_frames(world: &World) -> Vec<String> {
    let mut frames: Vec<String> = World::tree(&world.view())
        .into_iter()
        .filter(|path| Path::new(path).extension().is_some_and(|ext| ext == "fits"))
        .collect();
    frames.sort();
    frames
}

/// The changed entries an Open refusal names in its response.
#[cfg(unix)]
fn drifted(refused: &LibraryError) -> (Vec<String>, u32) {
    let drift = refused.response(None, None).drift.expect("the refusal names the drift");
    (drift.entries.iter().map(NativePath::display).collect(), drift.more)
}

/// J24 S10a, PREP-FR-10: the refusal itself names each changed entry, typed
/// for the client, not only in its log detail.
#[cfg(unix)]
#[tokio::test]
async fn a_drift_refusal_names_each_changed_entry() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let frames = view_frames(&world);
    for frame in &frames[..2] {
        rewrite_in_place(&world.view().join(frame));
    }

    let refused = world.library.open_view(world.project, &launcher).await.unwrap_err();

    assert_eq!(refused.code(), LibraryErrorCode::IdentityConflict, "{refused:?}");
    assert_eq!(refused.response(None, None).identity, Some(world.project));
    let (mut entries, more) = drifted(&refused);
    entries.sort();
    assert_eq!((entries, more), (frames[..2].to_vec(), 0));
    assert_eq!(launcher.count(), 0);
}

/// Past the named few, the refusal counts the rest.
#[cfg(unix)]
#[tokio::test]
async fn a_drift_refusal_names_the_first_entries_and_counts_the_rest() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let frames = view_frames(&world);
    assert!(frames.len() > 5, "the View holds more frames than a refusal names: {frames:?}");
    for frame in &frames {
        rewrite_in_place(&world.view().join(frame));
    }

    let refused = world.library.open_view(world.project, &launcher).await.unwrap_err();

    let (entries, more) = drifted(&refused);
    assert_eq!(entries.len(), 5, "{entries:?}");
    assert!(entries.iter().all(|entry| frames.contains(entry)), "{entries:?}");
    assert_eq!(more as usize, frames.len() - 5);
    assert_eq!(launcher.count(), 0);
}

/// A refusal that is not drift names none.
#[tokio::test]
async fn a_refusal_without_drift_names_no_entries() {
    let (world, _) = opened(ViewMode::Symlinks, Some(&missing_program())).await;

    let refused = world.library.open_view(world.project, &Recorder::default()).await.unwrap_err();

    assert_eq!(refused.response(None, None).drift, None);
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
#[cfg(unix)]
async fn lose_read_only_evidence(world: &World, profile: &Profile) {
    let input = ProfileInput {
        capability_evidence: CapabilityEvidence {
            input_behavior: InputBehavior::WriteProne,
            proofs: Vec::new(),
            ..CapabilityEvidence::default()
        },
        ..profile_input(
            &profile.name,
            profile.executable.as_ref().map(|p| p.to_path_buf().unwrap()).as_deref(),
        )
    };
    world.catalog().update_profile(profile.id, profile.revision, &input).await.unwrap();
}

/// Owner ruling 2026-12-18 (PREP-AC-11): the application the user chose opens
/// the View, linked or copied, whatever its recorded input behaviour, even
/// after the profile loses its read-only evidence.
#[cfg(unix)]
#[tokio::test]
async fn a_profile_changed_to_write_prone_after_apply_still_opens_the_view() {
    let bin = tempfile::tempdir().unwrap();
    let launcher = Recorder::default();
    for mode in [ViewMode::Symlinks, ViewMode::Copies] {
        let (world, profile) = opened(mode, Some(&executable(bin.path()))).await;
        lose_read_only_evidence(&world, &profile).await;
        let before = launcher.count();

        world.library.open_view(world.project, &launcher).await.unwrap();

        assert_eq!(launcher.count(), before + 1, "{mode:?}");
    }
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

// ── PR 1975 round 2: what the application is handed ─────────────────────────

/// The input proof qualifies one launch configuration: a different
/// executable or different arguments keep no proof from the old one, unless
/// the same update brings its own evidence; an unchanged launch keeps it.
#[cfg(unix)]
#[tokio::test]
async fn a_changed_launch_configuration_drops_the_old_input_proof() {
    let bin = tempfile::tempdir().unwrap();
    let program = executable(bin.path());
    let other = bin.path().join("other");
    fs::copy(&program, &other).unwrap();
    let (world, profile) = opened(ViewMode::Symlinks, Some(&program)).await;
    let catalog = world.catalog();
    let launcher = Recorder::default();

    let kept = catalog
        .update_profile(profile.id, profile.revision, &profile_input("Siril", Some(&program)))
        .await
        .unwrap();
    assert!(kept.capability_evidence.inputs_read_only(), "same launch, same proof");

    let other_program = catalog
        .update_profile(kept.id, kept.revision, &profile_input("Siril", Some(&other)))
        .await
        .unwrap();
    assert!(!other_program.capability_evidence.inputs_read_only(), "{other_program:?}");
    world.library.open_view(world.project, &launcher).await.unwrap();
    assert_eq!(launcher.count(), 1, "the chosen application opens the View whatever its evidence");

    // Evidence given with the change is the user's new claim for it.
    let fresh = ProfileInput {
        capability_evidence: CapabilityEvidence {
            input_behavior: InputBehavior::ReadOnly,
            proofs: vec![CapabilityProof {
                capability: Capability::Input,
                evidence: "observed again with the new program".into(),
            }],
            ..CapabilityEvidence::default()
        },
        ..profile_input("Siril", Some(&other))
    };
    let proven =
        catalog.update_profile(other_program.id, other_program.revision, &fresh).await.unwrap();
    assert!(proven.capability_evidence.inputs_read_only());

    let more_args = ProfileInput {
        args: vec!["--other".into(), "{view}".into()],
        capability_evidence: proven.capability_evidence.clone(),
        ..profile_input("Siril", Some(&other))
    };
    let changed = catalog.update_profile(proven.id, proven.revision, &more_args).await.unwrap();
    assert!(!changed.capability_evidence.inputs_read_only(), "other arguments, no proof");
}

/// An Open that has verified must reach the process start before an Apply
/// can swap the View: Apply waits for it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn apply_waits_until_a_pending_open_has_started_its_process() {
    use std::sync::mpsc;
    use std::sync::Arc;
    use std::time::Duration;

    struct Gate {
        entered: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl ViewLauncher for Gate {
        fn launch(&self, _: &ViewLaunch) -> Result<(), String> {
            self.entered.send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
            Ok(())
        }
    }

    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let gate = Arc::new(Gate { entered: entered_tx, release: Mutex::new(release_rx) });
    let library = Arc::clone(&world.library);
    let project = world.project;
    let open = tokio::spawn(async move { library.open_view(project, gate.as_ref()).await });
    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap()).await.unwrap();

    let request = World::request(&world.preview().await);
    let library = Arc::clone(&world.library);
    let mut apply = tokio::spawn(async move {
        library.apply(&request, &platevault_core::apply::Unattended).await.map(drop)
    });
    let early = tokio::time::timeout(Duration::from_millis(400), &mut apply).await;
    assert!(early.is_err(), "Apply ran while a verified Open was still starting: {early:?}");

    release_tx.send(()).unwrap();
    open.await.unwrap().unwrap();
    apply.await.unwrap().unwrap();
}

/// An entry the catalog can't read as a path inside the View is refused, not
/// skipped: the application would be handed a View with part of it unchecked.
#[cfg(unix)]
#[tokio::test]
async fn an_entry_with_an_unreadable_path_stops_open() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let escaping =
        serde_json::to_string(&NativePath::from_path(Path::new("../escape.fits"))).unwrap();
    world.sql("DROP TRIGGER view_manifest_entries_built_update", &[]).await;
    world
        .sql(
            "UPDATE view_manifest_entries SET entry = json_set(entry, '$.path', json(?1)) \
             WHERE seq = 0",
            &[&escaping],
        )
        .await;

    let refused = world.library.open_view(world.project, &launcher).await.unwrap_err();

    assert_eq!(refused.code(), LibraryErrorCode::IdentityConflict, "{refused:?}");
    assert_eq!(launcher.count(), 0, "nothing launched with part of the View unchecked");
}

/// Reveal View shows the View Apply installed: a folder or a link put at its
/// name afterwards is not the Project's View.
#[cfg(unix)]
#[tokio::test]
async fn reveal_refuses_a_replacement_of_the_installed_view() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    world.library.view_folder(world.project).await.unwrap();
    let aside = world.folder().join("View aside");
    fs::rename(world.view(), &aside).unwrap();

    fs::create_dir(world.view()).unwrap();
    let replaced = world.library.view_folder(world.project).await.unwrap_err();
    assert_eq!(replaced.code(), LibraryErrorCode::NotFound, "{replaced:?}");

    fs::remove_dir(world.view()).unwrap();
    std::os::unix::fs::symlink(&aside, world.view()).unwrap();
    let linked = world.library.view_folder(world.project).await.unwrap_err();
    assert_eq!(linked.code(), LibraryErrorCode::NotFound, "{linked:?}");

    fs::remove_file(world.view()).unwrap();
    fs::rename(&aside, world.view()).unwrap();
    world.library.view_folder(world.project).await.unwrap();
}

/// A name differing only in non-ASCII case is the same name.
#[tokio::test]
async fn a_name_differing_in_non_ascii_case_is_a_duplicate() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let first = catalog.create_profile(&profile_input("Äpp", None)).await.unwrap();

    let same = catalog.create_profile(&profile_input("äpp", None)).await.unwrap_err();
    let other = catalog.create_profile(&profile_input("Other", None)).await.unwrap();
    let renamed =
        catalog.update_profile(other.id, other.revision, &profile_input("ÄPP", None)).await;

    assert_eq!(
        same.response(None, None).field.map(|field| field.to_string()).as_deref(),
        Some("name")
    );
    assert!(renamed.is_err(), "the update takes the same comparison");
    assert_eq!(first.name, "Äpp");
}

/// An executable the host can't read as a path or that holds a NUL is
/// refused at save under `executable`, not saved to read as missing later.
#[cfg(unix)]
#[tokio::test]
async fn an_executable_that_is_not_a_path_on_this_system_is_refused_at_save() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    for bad in [
        NativePath::UnixBytes(b"/usr/bin/a\0b".to_vec()),
        NativePath::WindowsUtf16(vec![67, 58, 92, 97]),
    ] {
        let input = ProfileInput { executable: Some(bad.clone()), ..profile_input("Odd", None) };
        let refused = catalog.create_profile(&input).await.unwrap_err();
        assert_eq!(
            refused.response(None, None).field.map(|field| field.to_string()).as_deref(),
            Some("executable"),
            "{bad:?}"
        );
    }
}

/// Ready means this user can run it: a file only another user may execute is
/// not Ready.
#[cfg(unix)]
#[tokio::test]
async fn an_executable_only_another_user_may_run_is_not_ready() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return; // root passes any file that has an execute bit
    }
    let world = world(ViewMode::Copies).await;
    let bin = tempfile::tempdir().unwrap();
    let program = executable(bin.path());
    fs::set_permissions(&program, fs::Permissions::from_mode(0o001)).unwrap();
    let profile =
        world.catalog().create_profile(&profile_input("Siril", Some(&program))).await.unwrap();

    assert_eq!(
        world.library.profile_check(profile.id).await.unwrap().executable,
        ExecutableStatus::NotExecutable
    );
}

/// A `View` that is a link to the installed folder, or another folder put at
/// its name, is not the installed folder, whatever the application's
/// evidence: a read-only application is refused it too.
#[cfg(unix)]
#[tokio::test]
async fn open_refuses_a_view_that_is_a_link_to_the_installed_folder() {
    let bin = tempfile::tempdir().unwrap();
    for read_only in [true, false] {
        let launcher = Recorder::default();
        let (world, profile) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
        if !read_only {
            lose_read_only_evidence(&world, &profile).await;
        }
        let aside = world.folder().join("View aside");
        fs::rename(world.view(), &aside).unwrap();
        std::os::unix::fs::symlink(&aside, world.view()).unwrap();

        let linked = world.library.open_view(world.project, &launcher).await.unwrap_err();
        assert_eq!(linked.code(), LibraryErrorCode::NotFound, "read-only {read_only}: {linked:?}");
        assert!(!linked.to_string().contains("remove"), "{linked}");

        fs::remove_file(world.view()).unwrap();
        fs::create_dir(world.view()).unwrap();
        let replaced = world.library.open_view(world.project, &launcher).await.unwrap_err();
        assert_eq!(replaced.code(), LibraryErrorCode::NotFound, "{replaced:?}");
        assert_eq!(launcher.count(), 0, "read-only {read_only}: nothing launched");

        fs::remove_dir(world.view()).unwrap();
        fs::rename(&aside, world.view()).unwrap();
        world.library.open_view(world.project, &launcher).await.unwrap();
        assert_eq!(launcher.count(), 1, "the installed folder opens again");
    }
}

/// A View on a drive whose folders have no stable ID (FAT, exFAT) can't be
/// told apart from another folder there: a volume-only match is no proof,
/// so Open and Reveal report the View unavailable.
#[cfg(any(unix, windows))]
#[tokio::test]
async fn a_volume_only_match_does_not_prove_the_installed_view() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    world.library.view_folder(world.project).await.unwrap();
    // The journal is settled; stand in for an Apply that recorded a FAT View.
    world.sql("DROP TRIGGER apply_operations_forward", &[]).await;
    world
        .sql(
            "UPDATE apply_operations SET expected = json_set(expected, \
             '$.building.volume.fileIdsStable', json('false'), '$.building.fileId', json('null')) \
             WHERE project_id = ?1 AND outcome = 'applied'",
            &[&world.project.to_string()],
        )
        .await;

    let reveal = world.library.view_folder(world.project).await.unwrap_err();
    let open = world.library.open_view(world.project, &launcher).await.unwrap_err();

    assert_eq!(reveal.code(), LibraryErrorCode::NotFound, "{reveal:?}");
    assert_eq!(open.code(), LibraryErrorCode::NotFound, "{open:?}");
    assert!(open.to_string().contains("told apart"), "{open}");
    assert_eq!(launcher.count(), 0);
}

/// The input proof qualifies the launch it was observed on: changing the
/// launch while only other evidence changes keeps no Input proof, and an
/// unrelated proof edit or a reordered list on the same launch keeps it.
#[cfg(unix)]
#[tokio::test]
async fn a_changed_launch_with_other_evidence_edits_does_not_renew_the_input_proof() {
    let bin = tempfile::tempdir().unwrap();
    let program = executable(bin.path());
    let (world, profile) = opened(ViewMode::Symlinks, Some(&program)).await;
    let catalog = world.catalog();
    let layout = CapabilityProof { capability: Capability::Layout, evidence: "loads View/".into() };
    let input = read_only().proofs[0].clone();
    let with = |proofs: Vec<CapabilityProof>, args: &[&str]| ProfileInput {
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        capability_evidence: CapabilityEvidence {
            input_behavior: InputBehavior::ReadOnly,
            proofs,
            ..CapabilityEvidence::default()
        },
        ..profile_input("Siril", Some(&program))
    };

    let same_launch = catalog
        .update_profile(
            profile.id,
            profile.revision,
            &with(vec![layout.clone(), input.clone()], &["--dir", "{view}", "two words"]),
        )
        .await
        .unwrap();
    assert!(same_launch.capability_evidence.inputs_read_only(), "same launch keeps its proof");

    let moved = catalog
        .update_profile(
            same_launch.id,
            same_launch.revision,
            &with(
                vec![
                    input,
                    layout,
                    CapabilityProof {
                        capability: Capability::Configuration,
                        evidence: "set".into(),
                    },
                ],
                &["--other", "{view}"],
            ),
        )
        .await
        .unwrap();
    assert!(!moved.capability_evidence.inputs_read_only(), "{moved:?}");
    assert!(
        moved.capability_evidence.proofs.iter().any(|p| p.capability == Capability::Layout),
        "other evidence the user gave stays"
    );
}

/// Removing proofs or relabelling the behaviour observes nothing new: on a
/// changed launch the surviving old Input proof does not carry over. A new
/// Input proof given with the change does.
#[cfg(unix)]
#[tokio::test]
async fn removing_or_relabelling_input_proofs_does_not_renew_them_for_a_new_launch() {
    let bin = tempfile::tempdir().unwrap();
    let program = executable(bin.path());
    let (world, profile) = opened(ViewMode::Symlinks, Some(&program)).await;
    let catalog = world.catalog();
    let input = |evidence: &str| CapabilityProof {
        capability: Capability::Input,
        evidence: evidence.into(),
    };
    let with =
        |behavior: InputBehavior, proofs: Vec<CapabilityProof>, args: &[&str]| ProfileInput {
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            capability_evidence: CapabilityEvidence {
                input_behavior: behavior,
                proofs,
                ..CapabilityEvidence::default()
            },
            ..profile_input("Siril", Some(&program))
        };
    let launch = ["--dir", "{view}", "two words"];
    let two = catalog
        .update_profile(
            profile.id,
            profile.revision,
            &with(InputBehavior::ReadOnly, vec![input("first"), input("second")], &launch),
        )
        .await
        .unwrap();
    assert!(two.capability_evidence.inputs_read_only(), "same launch keeps both");

    // Two Input proofs become one, on a new launch.
    let fewer = catalog
        .update_profile(
            two.id,
            two.revision,
            &with(InputBehavior::ReadOnly, vec![input("second")], &["--a", "{view}"]),
        )
        .await
        .unwrap();
    assert!(!fewer.capability_evidence.inputs_read_only(), "{fewer:?}");
    assert!(
        fewer.capability_evidence.proofs.iter().all(|p| p.capability != Capability::Input),
        "the surviving old proof is dropped: {fewer:?}"
    );

    // Back to proven on this launch with a new observation.
    let proven = catalog
        .update_profile(
            fewer.id,
            fewer.revision,
            &with(InputBehavior::ReadOnly, vec![input("seen with --a")], &["--a", "{view}"]),
        )
        .await
        .unwrap();
    assert!(proven.capability_evidence.inputs_read_only(), "a new proof on the same launch");

    // Only the behaviour label changes, on a new launch: the proof was kept
    // under another label, and relabelling it observes nothing.
    let unknown = catalog
        .update_profile(
            proven.id,
            proven.revision,
            &with(InputBehavior::Unknown, vec![input("seen with --a")], &["--a", "{view}"]),
        )
        .await
        .unwrap();
    assert!(!unknown.capability_evidence.inputs_read_only());
    let relabelled = catalog
        .update_profile(
            unknown.id,
            unknown.revision,
            &with(InputBehavior::ReadOnly, vec![input("seen with --a")], &["--b", "{view}"]),
        )
        .await
        .unwrap();
    assert!(!relabelled.capability_evidence.inputs_read_only(), "{relabelled:?}");

    // A fresh proof with the new launch is the control: it qualifies.
    let fresh = catalog
        .update_profile(
            relabelled.id,
            relabelled.revision,
            &with(InputBehavior::ReadOnly, vec![input("seen with --b")], &["--c", "{view}"]),
        )
        .await
        .unwrap();
    assert!(fresh.capability_evidence.inputs_read_only(), "{fresh:?}");

    // Padding the old proof with spaces observes nothing on a new launch.
    let padded = catalog
        .update_profile(
            fresh.id,
            fresh.revision,
            &with(InputBehavior::ReadOnly, vec![input("  seen with --b ")], &["--d", "{view}"]),
        )
        .await
        .unwrap();
    assert!(!padded.capability_evidence.inputs_read_only(), "{padded:?}");

    // A new observation for that launch still does.
    let observed = catalog
        .update_profile(
            padded.id,
            padded.revision,
            &with(InputBehavior::ReadOnly, vec![input("seen with --d")], &["--d", "{view}"]),
        )
        .await
        .unwrap();
    assert!(observed.capability_evidence.inputs_read_only(), "{observed:?}");
}

/// Reveal needs positive evidence of the installed folder: with no journal
/// record of what Apply installed, the View is unavailable.
#[cfg(unix)]
#[tokio::test]
async fn reveal_is_unavailable_without_the_installed_folder_identity() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    world.library.view_folder(world.project).await.unwrap();
    world
        .sql("DELETE FROM apply_operations WHERE project_id = ?1", &[&world.project.to_string()])
        .await;

    let refused = world.library.view_folder(world.project).await.unwrap_err();

    assert_eq!(refused.code(), LibraryErrorCode::NotFound, "{refused:?}");
}

/// The names an unverified View carries, by entry display path.
#[cfg(unix)]
fn unverified(status: ViewStatus) -> (Vec<String>, u32) {
    match status {
        ViewStatus::Unverified { drift } => {
            (drift.entries.iter().map(NativePath::display).collect(), drift.more)
        }
        ViewStatus::Verified => panic!("the View reads verified"),
    }
}

/// PREP-FR-10: a refused Open records the changed entries on the View, which
/// reads unverified, still, after a second refusal, until a later Open finds
/// the bytes back.
#[cfg(unix)]
#[tokio::test]
async fn open_drift_keeps_the_view_unverified_until_the_bytes_return() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    assert_eq!(world.library.view_status(world.project).await.unwrap(), ViewStatus::Verified);
    let target = original(&world);
    let modified = fs::metadata(&target).unwrap().modified().unwrap();
    let snapshot = rewrite_in_place(&target);

    world.library.open_view(world.project, &launcher).await.unwrap_err();
    let (entries, more) = unverified(world.library.view_status(world.project).await.unwrap());
    assert_eq!((entries.len(), more), (1, 0), "{entries:?}");
    assert!(entries[0].contains("Light_001"), "{entries:?}");

    world.library.open_view(world.project, &launcher).await.unwrap_err();
    assert_eq!(unverified(world.library.view_status(world.project).await.unwrap()).0, entries);

    fs::write(&target, snapshot).unwrap();
    fs::File::options().write(true).open(&target).unwrap().set_modified(modified).unwrap();
    world.library.open_view(world.project, &launcher).await.unwrap();
    assert_eq!(world.library.view_status(world.project).await.unwrap(), ViewStatus::Verified);
    assert_eq!(launcher.count(), 1);
}

/// PREP-FR-10 / PREP-AC-15: restoring the bytes in place without resetting
/// the modification time recovers the View. Staleness follows the file and
/// its content, so a changed stat with the same bytes is re-hashed and accepted.
#[cfg(unix)]
#[tokio::test]
async fn restoring_the_bytes_without_the_old_time_recovers_the_view() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let target = original(&world);
    let modified = fs::metadata(&target).unwrap().modified().unwrap();
    let snapshot = rewrite_in_place(&target);
    world.library.open_view(world.project, &launcher).await.unwrap_err();
    unverified(world.library.view_status(world.project).await.unwrap());

    fs::write(&target, snapshot).unwrap();
    let later = modified + std::time::Duration::from_secs(60);
    fs::File::options().write(true).open(&target).unwrap().set_modified(later).unwrap();
    assert_ne!(fs::metadata(&target).unwrap().modified().unwrap(), modified);
    world.library.open_view(world.project, &launcher).await.unwrap();

    assert_eq!(world.library.view_status(world.project).await.unwrap(), ViewStatus::Verified);
    assert_eq!(launcher.count(), 1);
}

/// Identical bytes under a new modification time never drifted: Open opens.
#[cfg(unix)]
#[tokio::test]
async fn identical_bytes_with_a_new_time_open() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let target = original(&world);
    let modified = fs::metadata(&target).unwrap().modified().unwrap();
    let later = modified + std::time::Duration::from_secs(60);
    fs::File::options().write(true).open(&target).unwrap().set_modified(later).unwrap();

    world.library.open_view(world.project, &launcher).await.unwrap();

    assert_eq!(world.library.view_status(world.project).await.unwrap(), ViewStatus::Verified);
    assert_eq!(launcher.count(), 1);
}

/// Different bytes with the recorded size and time are still refused: the
/// digest decides, not the stat.
#[cfg(unix)]
#[tokio::test]
async fn different_bytes_with_the_same_size_and_time_are_refused() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let target = original(&world);
    let (size, modified) = {
        let meta = fs::metadata(&target).unwrap();
        (meta.len(), meta.modified().unwrap())
    };
    rewrite_in_place(&target);
    let meta = fs::metadata(&target).unwrap();
    assert_eq!((meta.len(), meta.modified().unwrap()), (size, modified));

    world.library.open_view(world.project, &launcher).await.unwrap_err();

    assert_eq!(launcher.count(), 0);
    unverified(world.library.view_status(world.project).await.unwrap());
}

/// A size change is refused, and the View recovers once the size and bytes
/// return, whatever the time.
#[cfg(unix)]
#[tokio::test]
async fn a_size_change_is_refused_until_the_bytes_return() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Symlinks, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let target = original(&world);
    let before = fs::read(&target).unwrap();
    let mut longer = before.clone();
    longer.push(0);
    fs::write(&target, &longer).unwrap();

    world.library.open_view(world.project, &launcher).await.unwrap_err();
    unverified(world.library.view_status(world.project).await.unwrap());

    fs::write(&target, &before).unwrap();
    world.library.open_view(world.project, &launcher).await.unwrap();
    assert_eq!(world.library.view_status(world.project).await.unwrap(), ViewStatus::Verified);
    assert_eq!(launcher.count(), 1);
}

/// A new Apply installs a new View, which has no recorded drift.
#[cfg(unix)]
#[tokio::test]
async fn a_new_apply_replaces_an_unverified_view() {
    let bin = tempfile::tempdir().unwrap();
    let (world, _) = opened(ViewMode::Copies, Some(&executable(bin.path()))).await;
    let launcher = Recorder::default();
    let frames = view_frames(&world);
    rewrite_in_place(&world.view().join(&frames[0]));
    world.library.open_view(world.project, &launcher).await.unwrap_err();
    unverified(world.library.view_status(world.project).await.unwrap());

    let report = world.apply().await;

    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(world.library.view_status(world.project).await.unwrap(), ViewStatus::Verified);
}

#[tokio::test]
async fn a_project_with_no_view_has_no_view_status() {
    let world = world(ViewMode::Copies).await;

    let refused = world.library.view_status(world.project).await.unwrap_err();

    assert_eq!(refused.code(), LibraryErrorCode::NotFound, "{refused:?}");
}

/// The last Apply report reads by Project, with no operation id, and reads
/// the same as by the id.
#[cfg(unix)]
#[tokio::test]
async fn the_latest_apply_reads_by_project_without_an_operation_id() {
    let bin = tempfile::tempdir().unwrap();
    let mut world = world(ViewMode::Copies).await;
    assert!(world.library.latest_apply_status(world.project).await.unwrap().is_none());
    let profile = world
        .catalog()
        .create_profile(&profile_input("Siril", Some(&executable(bin.path()))))
        .await
        .unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
    let first = world.apply().await;

    let latest = world.library.latest_apply_status(world.project).await.unwrap();
    assert_eq!(latest, Some(world.library.apply_status(first.operation_id).await.unwrap()));
    assert!(matches!(latest, Some(ApplyStatus::Settled { .. })), "{latest:?}");

    let second = world.apply().await;
    assert_ne!(second.operation_id, first.operation_id);
    let latest = world.library.latest_apply_status(world.project).await.unwrap();
    assert_eq!(latest, Some(world.library.apply_status(second.operation_id).await.unwrap()));

    // The latest report is stored, not held by the running library.
    world.reopen().await;
    let reloaded = world.library.latest_apply_status(world.project).await.unwrap();
    assert_eq!(reloaded, latest);
}
