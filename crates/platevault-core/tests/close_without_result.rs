// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! RES-FR-06, RES-AC-06, RES-AC-12 (spec 070; astro_plan-firse): Close needs
//! no Result and never touches `Output/`. An empty `Output/`, and a mosaic
//! with panel results but no assembled image, both close; every file under
//! `Output/` is byte-identical after Close without an archive.

#[path = "support/apply.rs"]
mod apply_support;
#[path = "support/cleanup.rs"]
mod cleanup_support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use apply_support::{world, World, OIII};
use cleanup_support::ScopedTrash;
use persistence_library::NewGroup;
use platevault_core::apply::Unattended;
use platevault_core::*;
use uuid::Uuid;

fn bin(world: &World) -> Arc<ScopedTrash> {
    ScopedTrash::new(&world.temp.path().join("bin"))
}

fn write(world: &World, relative: &str, bytes: &[u8]) {
    let path = world.folder().join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Every path under `root` (files and folders), with each file's bytes.
/// Panics when a folder cannot be read, so a deleted `Output/` never reads
/// as an empty one.
fn snapshot(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        let entries =
            fs::read_dir(dir).unwrap_or_else(|error| panic!("read {}: {error}", dir.display()));
        for entry in entries {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                out.insert(name, None);
                walk(root, &path, out);
            } else {
                out.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Make the Project a mosaic as the Project page does (PRJ-FR-29): split
/// the OIII session into a second group, then mark both groups as panels.
/// Returns the panel names, in group order.
async fn make_mosaic(world: &World) -> Vec<String> {
    let catalog = world.catalog();
    let desired = catalog.project_desired(world.project).await.unwrap();
    let [first] = desired.groups.as_slice() else { panic!("{desired:#?}") };
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let second = NewGroup {
        id: Uuid::new_v4(),
        rig_id: world.rig,
        name: GroupName::new("RedCat OIII").unwrap(),
        origin: GroupOrigin::User,
        optics: first.optics.clone(),
        framing: first.framing,
    };
    let split = catalog
        .create_project_group(world.project, desired.revision, &second, &[oiii])
        .await
        .unwrap();
    let mut revision = split.revision;
    let mut marked = None;
    for group in [world.group, second.id] {
        let desired = world
            .library
            .set_project_group_panel(world.project, revision, group, true, None)
            .await
            .unwrap();
        revision = desired.revision;
        marked = Some(desired);
    }
    let desired = marked.unwrap();
    // PlateVault calls a Project a mosaic when any group is a panel.
    assert_eq!(desired.groups.len(), 2, "{desired:#?}");
    assert!(desired.groups.iter().all(|group| group.panel), "{desired:#?}");
    desired.groups.iter().map(|group| group.name.as_str().to_owned()).collect()
}

/// Clean up and Trash with nothing ticked, then Close without an archive.
async fn close_without_archive(world: &World) -> CloseReport {
    let trash = bin(world);
    let review = world.library.clean_up_review(world.project, trash.dyn_trash()).await.unwrap();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest,
        selected: Vec::new(),
    };
    world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let request =
        TrashRequest { project_id: world.project, digest: review.digest, ticked: Vec::new() };
    world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
    let desired_revision =
        world.library.wrap_up_status(world.project).await.unwrap().desired_revision;
    let request = CloseRequest { project_id: world.project, desired_revision, archive: None };
    world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap()
}

/// RES-AC-06: an empty `Output/` closes; Close asks for no Result.
#[tokio::test]
async fn an_empty_output_folder_closes() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    fs::create_dir_all(world.folder().join("Output")).unwrap();

    let report = close_without_archive(&world).await;

    assert_eq!(report.lifecycle, ProjectLifecycle::Closed);
    assert!(world.folder().join("Output").is_dir(), "Close keeps the empty Output/");
    assert_eq!(snapshot(&world.folder().join("Output")), BTreeMap::new());
}

/// RES-AC-06, RES-FR-06, RES-FR-08: a mosaic of two panel groups, each with
/// its result in its own `Output/Panels/<panel>/` folder and no assembled
/// image, closes; the panels stay where they were.
#[tokio::test]
async fn a_mosaic_with_panel_results_and_no_assembled_image_closes() {
    let world = world(ViewMode::Symlinks).await;
    let panels = make_mosaic(&world).await;
    assert_eq!(panels, ["Panel 1", "Panel 2"]);
    world.apply().await;
    write(&world, "Output/Panels/Panel-1/panel_1.xisf", b"panel one");
    write(&world, "Output/Panels/Panel-2/panel_2.xisf", b"panel two");
    let before = snapshot(&world.folder().join("Output"));
    assert_eq!(before.len(), 5, "Panels, two panel folders, two results: {before:?}");

    let report = close_without_archive(&world).await;

    assert_eq!(report.lifecycle, ProjectLifecycle::Closed);
    assert_eq!(snapshot(&world.folder().join("Output")), before);
}

/// RES-AC-12: Close without an archive leaves every file in `Output/`
/// byte-identical, and adds none.
#[tokio::test]
async fn close_leaves_every_output_file_byte_identical() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    write(&world, "Output/NGC7000_final.xisf", &[0, 1, 2, 255, 254, 7]);
    write(&world, "Output/Panels/panel_1.fits", b"SIMPLE  = T");
    write(&world, "Output/notes.txt", b"user notes");
    let before = snapshot(&world.folder().join("Output"));

    let report = close_without_archive(&world).await;

    assert_eq!(report.lifecycle, ProjectLifecycle::Closed);
    assert_eq!(snapshot(&world.folder().join("Output")), before);
}
