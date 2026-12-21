// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! F4 Apply (spec 066 VSEL-AC-28/29/31/32/34/35, 069 PREP-AC-05/06/11/12/14/
//! 25/26/28/32/33/34/36/38/39, 071 STO-AC-11/26; astro-plan-y1zq7,
//! astro-plan-mks5g, astro-plan-q8rxp, astro-plan-x18oa): the View rebuilt
//! from the originals only, corrected frames as isolated patched copies, a
//! restart-safe swap, and old copies deleted only once their originals
//! verify, against a real catalog and real files.

#[path = "support/apply.rs"]
mod apply_support;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use apply_support::{
    calibration_frames, catalogued, corrected, digest, file_node, frame, hard_links, meta, native,
    reads_below, scan, scan_files, sep24_frame, wire, world, Gate, Recorder, World, DARKS, HA,
    HA_FLATS, HA_GAIN_0, OIII, PATIENCE, SEP24, SEP28,
};
use metadata_core::MetadataExtractor;
use platevault_core::apply::{ApplyControl, Unattended};
use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::library::InventoryProbe;
use platevault_core::*;
use serde_json::{json, Value};

fn names(tree: &[String], folder: &str) -> Vec<String> {
    tree.iter()
        .filter_map(|path| path.strip_prefix(folder).map(str::to_owned))
        .filter(|rest| !rest.contains('/'))
        .collect()
}

fn layout_of(preview: &ApplyPreview) -> Vec<(String, LayoutState)> {
    preview
        .layout
        .iter()
        .map(|f| (f.path.to_path_buf().unwrap().display().to_string(), f.state))
        .collect()
}

/// PREP-FR-06, PREP-AC-01: the preview lists the Project layout, and Apply
/// makes `Processing/<Tool>/` and `Output/` beside `View/`; a refused Apply
/// makes neither.
#[tokio::test]
async fn apply_makes_the_tool_and_output_folders_and_the_preview_lists_them() {
    let world = world(ViewMode::Symlinks).await;
    with_siril(&world).await;
    let sep = std::path::MAIN_SEPARATOR;
    let tool = format!("Processing{sep}Siril");
    let before = world.preview().await;
    assert_eq!(
        layout_of(&before),
        [
            ("View".to_owned(), LayoutState::New),
            (tool.clone(), LayoutState::New),
            ("Output".to_owned(), LayoutState::New),
        ]
    );

    let report = world.library.apply(&World::request(&before), &Unattended).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(world.folder().join("Processing/Siril").is_dir());
    assert!(world.folder().join("Output").is_dir());
    assert!(!world.view().join("Processing").exists() && !world.view().join("Output").exists());
    assert!(layout_of(&world.preview().await)
        .iter()
        .all(|(_, state)| *state == LayoutState::Present));
}

#[tokio::test]
async fn a_refused_apply_makes_no_tool_or_output_folder() {
    let world = world(ViewMode::Symlinks).await;
    with_siril(&world).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    fs::remove_dir(world.folder().join("Output")).unwrap();
    fs::write(world.folder().join("Output"), b"a file").unwrap();
    fs::remove_dir_all(world.folder().join("Processing")).unwrap();
    let preview = world.preview().await;
    assert!(!preview.blockers.is_empty(), "Output as a file is in the way");

    world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();

    assert!(!world.folder().join("Processing").exists(), "nothing made on a refusal");
    assert_eq!(fs::read(world.folder().join("Output")).unwrap(), b"a file");
}

#[tokio::test]
async fn the_first_apply_builds_the_night_layout_from_symlinks_to_the_originals() {
    let world = world(ViewMode::Symlinks).await;
    let preview = world.preview().await;
    assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
    assert_eq!(preview.applied_generation, None);
    let linked = u64::try_from(preview.entries.len()).unwrap();
    assert_eq!(
        preview.footprint,
        ViewFootprint { linked, ..ViewFootprint::default() },
        "Linked · 0 B"
    );

    let report = world.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

    let tree = World::tree(&world.view());
    let ha = names(&tree, "NIGHT_2026-10-12/Lights/Ha_300s/");
    let oiii = names(&tree, "NIGHT_2026-10-13/Lights/OIII_300s/");
    assert_eq!(ha.len(), 2, "{tree:#?}");
    assert_eq!(oiii.len(), 2, "{tree:#?}");
    let all: Vec<&String> = ha.iter().chain(&oiii).collect();
    assert_eq!(all.iter().filter(|name| name.as_str() == "Light_001.fits").count(), 1);
    assert!(all.iter().any(|name| name.starts_with("Light_001-")
        && Path::new(name.as_str()).extension().is_some_and(|ext| ext == "fits")));
    assert_eq!(names(&tree, "NIGHT_2026-10-12/Flats/Ha/").len(), 2, "{tree:#?}");
    assert_eq!(names(&tree, "NIGHT_2026-10-13/Flats/OIII/").len(), 2, "{tree:#?}");
    assert_eq!(names(&tree, "Darks/"), ["Dark_300s_001.fits", "Dark_300s_002.fits"]);
    assert!(!tree.iter().any(|path| path.starts_with("GROUP_")), "one group, no group level");
    assert!(!world.previous().exists() && !world.building().exists());

    let captures = world.captures.path.to_path_buf().unwrap();
    let calibration = world.calibration.path.to_path_buf().unwrap();
    for entry in &tree {
        let path = world.view().join(entry);
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert!(metadata.file_type().is_symlink(), "{entry} is a symlink");
        assert!(
            reads_below(&path, &captures) || reads_below(&path, &calibration),
            "{entry} reads an original"
        );
        assert_eq!(hard_links(&path), 1, "an original is never hard-linked");
    }
}

/// D-W81, 063 FR-005: every Copies entry is its own file made from the
/// original, so a flat set placed for two nights is two files, a write to
/// one leaves the other as it was, and the footprint counts both.
#[tokio::test]
async fn copies_place_every_entry_as_its_own_file_and_never_hard_link() {
    let world = catalogued(ViewMode::Copies).await;
    world.hold(HA[0]).await;
    world.hold(HA_GAIN_0).await;
    let preview = world.preview().await;
    let footprint: u64 = preview.entries.iter().map(|entry| entry.size_bytes).sum();
    assert!(preview.entries.iter().all(|entry| entry.placement != EntryPlacement::Symlink));
    assert_eq!(preview.footprint.bytes, footprint, "the footprint counts each copy");
    assert_eq!(preview.footprint.frames, u64::try_from(preview.entries.len()).unwrap());
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

    let tree = World::tree(&world.view());
    assert_eq!(tree.len(), preview.entries.len(), "{tree:#?}");
    // Gain is part of the folder name when the Project mixes it; offset is not.
    assert_eq!(names(&tree, "NIGHT_2026-10-12/Lights/Ha_GAIN_100_300s/").len(), 2, "{tree:#?}");
    assert_eq!(names(&tree, "NIGHT_2026-10-14/Lights/Ha_GAIN_0_300s/").len(), 1, "{tree:#?}");
    assert!(!tree.iter().any(|path| path.contains("OFFSET_")));
    // The 14 Oct lights' flats were taken on 12 Oct: they sit beside the
    // lights they calibrate, under those lights' gain.
    let first = names(&tree, "NIGHT_2026-10-12/Flats/Ha_GAIN_100/");
    let second = names(&tree, "NIGHT_2026-10-14/Flats/Ha_GAIN_0/");
    assert_eq!(first.len(), 2, "{tree:#?}");
    assert_eq!(first, second);
    // Darks add their exposure after the gain (PREP-AC-38).
    assert_eq!(names(&tree, "Darks/GAIN_100_300s/").len(), 2, "{tree:#?}");
    assert_eq!(names(&tree, "Darks/GAIN_0_300s/").len(), 2, "{tree:#?}");

    for entry in &tree {
        let path = world.view().join(entry);
        assert!(fs::symlink_metadata(&path).unwrap().is_file(), "{entry} is a copy");
        assert_eq!(hard_links(&path), 1, "{entry} is no hard link");
    }
    for (index, flat) in HA_FLATS.iter().enumerate() {
        let original = world.calibration_file(flat);
        let a = world.view().join("NIGHT_2026-10-12/Flats/Ha_GAIN_100").join(&first[index]);
        let b = world.view().join("NIGHT_2026-10-14/Flats/Ha_GAIN_0").join(&second[index]);
        let (file_a, file_b, file_original) = (file_node(&a), file_node(&b), file_node(&original));
        assert_ne!(file_a, file_b, "each night's flat is its own file");
        assert_ne!(file_a, file_original, "an original is never hard-linked");
        assert_eq!(hard_links(&original), 1);
        let bytes = fs::read(&b).unwrap();
        fs::write(&a, b"rewritten by a stacking tool").unwrap();
        assert_eq!(fs::read(&b).unwrap(), bytes, "rewriting one night's copy leaves the other");
        assert_eq!(digest(&b), digest(&original));
    }
    let light = names(&tree, "NIGHT_2026-10-14/Lights/Ha_GAIN_0_300s/").remove(0);
    let placed = world.view().join("NIGHT_2026-10-14/Lights/Ha_GAIN_0_300s").join(light);
    assert_eq!(digest(&placed), digest(&world.light(HA_GAIN_0)));
}

/// The catalog's storage key of `path`: its encoding tag, then its bytes.
fn path_key(path: &NativePath) -> Vec<u8> {
    match path {
        NativePath::UnixBytes(bytes) => [0].into_iter().chain(bytes.iter().copied()).collect(),
        NativePath::WindowsUtf16(units) => {
            [1].into_iter().chain(units.iter().flat_map(|unit| unit.to_le_bytes())).collect()
        }
    }
}

/// Move the installed View's darks to the layout before the exposure part,
/// `Darks/GAIN_<g>/`, as an Apply of that release built them. Returns their
/// wire paths, sorted.
async fn as_before_the_exposure_part(world: &World) -> Vec<String> {
    world.sql("DROP TRIGGER view_manifest_entries_built_update", &[]).await;
    let mut conn = world.conn().await;
    let rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT generation, seq, entry FROM view_manifest_entries \
         WHERE project_id = ?1 AND input = 'dark'",
    )
    .bind(world.project.to_string())
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let mut old = Vec::new();
    let mut emptied = BTreeSet::new();
    for (generation, seq, entry) in rows {
        let mut entry: Value = serde_json::from_str(&entry).unwrap();
        let path: NativePath = serde_json::from_value(entry["path"].clone()).unwrap();
        let new = path.to_path_buf().unwrap();
        let folder = new.parent().unwrap().to_string_lossy().replace("_300s", "");
        let earlier = Path::new(&folder).join(new.file_name().unwrap());
        fs::create_dir_all(world.view().join(&folder)).unwrap();
        fs::rename(world.view().join(&new), world.view().join(&earlier)).unwrap();
        emptied.insert(new.parent().unwrap().to_path_buf());
        let native = NativePath::from_path(&earlier);
        entry["path"] = serde_json::to_value(&native).unwrap();
        sqlx::query(
            "UPDATE view_manifest_entries SET entry = ?1, path_key = ?2 \
             WHERE project_id = ?3 AND generation = ?4 AND seq = ?5",
        )
        .bind(entry.to_string())
        .bind(path_key(&native))
        .bind(world.project.to_string())
        .bind(generation)
        .bind(seq)
        .execute(&mut conn)
        .await
        .unwrap();
        old.push(fs_pathsafe::wire_path(&earlier));
    }
    for folder in emptied {
        fs::remove_dir(world.view().join(folder)).unwrap();
    }
    old.sort();
    old
}

/// PREP-FR-19, PREP-AC-38, J25 S7a: a mixed-gain View built before darks
/// took the exposure part keeps its dark paths when an unrelated change is
/// applied, so a stacking project that saved them still opens them.
#[tokio::test]
async fn an_unchanged_dark_keeps_the_folder_the_installed_view_gave_it() {
    let world = catalogued(ViewMode::Symlinks).await;
    world.hold(HA[0]).await;
    world.hold(HA_GAIN_0).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let old = as_before_the_exposure_part(&world).await;
    assert_eq!(old.len(), 4, "{old:#?}");

    world.hold(OIII[0]).await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let tree = World::tree(&world.view());
    let darks: Vec<String> =
        tree.iter().filter(|path| path.starts_with("Darks/")).cloned().collect();
    assert_eq!(darks, old, "{tree:#?}");
    for path in &old {
        let placed = world.view().join(path);
        assert!(reads_below(&placed, &world.calibration.path.to_path_buf().unwrap()), "{path}");
    }
}

/// Give the Project a Siril profile, so Apply builds its working sets.
async fn with_siril(world: &World) {
    let profile = ProfileInput {
        name: "Siril".into(),
        kind: ProfileKind::Siril,
        executable: None,
        args: Vec::new(),
        capability_evidence: CapabilityEvidence {
            input_behavior: InputBehavior::ReadOnly,
            proofs: vec![CapabilityProof {
                capability: Capability::Input,
                evidence: "opens View/ read-only".into(),
            }],
            ..CapabilityEvidence::default()
        },
    };
    let profile = world.catalog().create_profile(&profile).await.unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
}

/// Each Siril set's dark links, as `<set> -> <View path>`, sorted.
fn siril_dark_links(world: &World) -> Vec<String> {
    let siril = world.folder().join("Processing/Siril");
    let mut links: Vec<String> = Vec::new();
    for set in fs::read_dir(&siril).unwrap() {
        let set = set.unwrap().path();
        let Ok(files) = fs::read_dir(set.join("darks")) else { continue };
        for link in files {
            let link = link.unwrap().path();
            let to = fs::read_link(&link).unwrap();
            let to = fs_pathsafe::wire_path(&to);
            let to = to.split_once("View/").unwrap().1.to_owned();
            links.push(format!("{} -> {to}", set.file_name().unwrap().to_string_lossy()));
        }
    }
    links.sort();
    links
}

/// The digest of every file below the calibration location, by path.
fn library_darks(world: &World) -> Vec<(String, String)> {
    let root = world.calibration.path.to_path_buf().unwrap();
    World::tree(&root).into_iter().map(|path| (digest(&root.join(&path)), path)).collect()
}

/// PREP-FR-19, PREP-AC-38: when the only light reading a kept dark folder
/// drops a dark from its pin, the folder stays and is rebuilt to hold
/// exactly the dark the pin keeps; Siril links only that dark, and no
/// library file changes.
#[tokio::test]
async fn the_last_pin_that_drops_a_dark_keeps_its_folder_with_only_its_pin() {
    let world = catalogued(ViewMode::Symlinks).await;
    with_siril(&world).await;
    let ha = world.hold(HA[0]).await;
    world.hold(HA_GAIN_0).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let old = as_before_the_exposure_part(&world).await;
    assert_eq!(old.iter().filter(|path| path.starts_with("Darks/GAIN_100/")).count(), 2);
    let library = library_darks(&world);
    for path in DARKS {
        assert!(library.iter().any(|(_, held)| held == path), "{path}: {library:#?}");
    }

    let mut pin = world.raw_set(DARKS[0], "2026-10-12").await;
    let PinState::Pinned { target, .. } = &mut pin else { unreachable!() };
    target.files.truncate(1);
    let kept = target.files[0].asset_id.unwrap();
    world.pin(ha, "dark", &pin).await;
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

    let mut name = None;
    for path in DARKS {
        if world.asset_at(&world.calibration, path).await.id == kept {
            name = path.rsplit('/').next();
        }
    }
    let name = name.unwrap();
    let tree = World::tree(&world.view());
    let darks: Vec<String> =
        tree.iter().filter(|path| path.starts_with("Darks/")).cloned().collect();
    let expected: Vec<String> = old
        .iter()
        .filter(|path| !path.starts_with("Darks/GAIN_100/") || path.ends_with(name))
        .cloned()
        .collect();
    assert_eq!(darks, expected, "{tree:#?}");
    assert_eq!(library_darks(&world), library);

    let mut links: Vec<String> = siril_dark_links(&world)
        .into_iter()
        .map(|link| link.split_once(" -> ").unwrap().1.to_owned())
        .collect();
    links.sort();
    let mut expected: Vec<String> = old
        .iter()
        .filter(|path| path.starts_with("Darks/GAIN_0/"))
        .cloned()
        .chain([format!("Darks/GAIN_100/{name}")])
        .collect();
    expected.sort();
    assert_eq!(links, expected);
}

/// Review of PR 2358 round 4, PREP-FR-19: when two lights sharing a kept
/// dark folder each keep a different dark of it, the folder stays as
/// installed, each pin takes a folder of its own, Siril links each light
/// only the dark it pins, and no library file changes.
#[tokio::test]
async fn two_pins_that_shrink_differently_leave_the_kept_folder_as_installed() {
    let world = catalogued(ViewMode::Symlinks).await;
    with_siril(&world).await;
    let ha = world.hold(HA[0]).await;
    let oiii = world.hold(OIII[0]).await;
    world.hold(HA_GAIN_0).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let old = as_before_the_exposure_part(&world).await;
    assert_eq!(old.iter().filter(|path| path.starts_with("Darks/GAIN_100/")).count(), 2);
    let library = library_darks(&world);

    let mut kept = Vec::new();
    for (light, index) in [(ha, 0), (oiii, 1)] {
        let mut pin = world.raw_set(DARKS[0], "2026-10-12").await;
        let PinState::Pinned { target, .. } = &mut pin else { unreachable!() };
        let file = target.files.remove(index);
        target.files = vec![file];
        kept.push(target.files[0].asset_id.unwrap());
        world.pin(light, "dark", &pin).await;
    }
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

    let mut names = Vec::new();
    for id in &kept {
        for path in DARKS {
            if world.asset_at(&world.calibration, path).await.id == *id {
                names.push(path.rsplit('/').next().unwrap().to_owned());
            }
        }
    }
    assert_ne!(names[0], names[1]);
    let tree = World::tree(&world.view());
    let (kept_folder, own): (Vec<String>, Vec<String>) = tree
        .iter()
        .filter(|path| path.starts_with("Darks/"))
        .cloned()
        .partition(|path| old.contains(path));
    assert_eq!(kept_folder, old, "{tree:#?}");
    assert_eq!(own.len(), 2, "{tree:#?}");
    assert_eq!(library_darks(&world), library);

    let links = siril_dark_links(&world);
    let ha_links: Vec<&String> =
        links.iter().filter(|link| link.starts_with("NIGHT_2026-10-12_Ha ")).collect();
    let oiii_links: Vec<&String> = links.iter().filter(|link| link.starts_with("OIII ")).collect();
    for (set, name) in [(&ha_links, &names[0]), (&oiii_links, &names[1])] {
        assert_eq!(set.len(), 1, "{links:#?}");
        let to = set[0].split_once(" -> ").unwrap().1;
        assert!(own.iter().any(|path| path == to), "{to}: {own:#?}");
        assert!(to.starts_with("Darks/GAIN_100_300s_") && to.ends_with(name.as_str()), "{to}");
    }

    // Review of PR 2358 round 6: applying again unchanged keeps both saved
    // paths of the kept folder and every link.
    let darks: Vec<String> =
        tree.iter().filter(|path| path.starts_with("Darks/")).cloned().collect();
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let again = World::tree(&world.view());
    let darks_again: Vec<String> =
        again.iter().filter(|path| path.starts_with("Darks/")).cloned().collect();
    assert_eq!(darks_again, darks, "{again:#?}");
    for path in &old {
        assert!(world.view().join(path).exists(), "{path} no longer resolves");
    }
    assert_eq!(siril_dark_links(&world), links);
    assert_eq!(library_darks(&world), library);
}

/// Review of PR 2358 round 7, PREP-FR-19: after Ha's Copies View is
/// installed, one of its darks takes new bytes of the same size and a rescan
/// reads them under the same asset. Reassigning Ha to the same raw set lets
/// Apply proceed, and the View's copy holds the new bytes.
#[tokio::test]
async fn a_kept_dark_with_new_bytes_reassigned_to_its_set_reaches_a_copies_view() {
    let world = catalogued(ViewMode::Copies).await;
    let ha = world.hold(HA[0]).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));

    let dark = world.calibration_file(DARKS[1]);
    let mut bytes = fs::read(&dark).unwrap();
    let comment = bytes.windows(8).position(|card| card == b"COMMENT ").unwrap();
    bytes[comment + 8] = b'X';
    fs::write(&dark, &bytes).unwrap();
    let root = world.calibration.path.to_path_buf().unwrap();
    let frames: Vec<_> = calibration_frames()
        .into_iter()
        .map(|(path, metadata)| {
            let held = fs::read(root.join(&path)).unwrap();
            (path, metadata, held)
        })
        .collect();
    let before = world.asset_at(&world.calibration, DARKS[1]).await.id;
    scan_files(&world.library, &world.calibration, &root, &frames).await;
    assert_eq!(world.asset_at(&world.calibration, DARKS[1]).await.id, before);

    world.pin(ha, "dark", &world.raw_set(DARKS[0], "2026-10-12").await).await;
    world.bump().await;
    let preview = world.preview().await;
    assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let tree = World::tree(&world.view());
    let copy = tree
        .iter()
        .find(|path| path.starts_with("Darks/") && path.ends_with("Dark_300s_002.fits"))
        .unwrap();
    assert_eq!(fs::read(world.view().join(copy)).unwrap(), bytes);
    assert_eq!(fs::read(&dark).unwrap(), bytes, "the library file is unchanged");
}

/// PREP-FR-19, PREP-AC-38: when one of two lights sharing a kept dark
/// folder drops a dark from its pin, the folder keeps exactly the unchanged
/// pin's files and the changed pin takes the folder of the current layout,
/// so Siril's set for it links only the dark it still pins.
#[tokio::test]
async fn a_dark_pin_that_drops_a_file_leaves_the_kept_folder() {
    let world = catalogued(ViewMode::Symlinks).await;
    with_siril(&world).await;
    world.hold(HA[0]).await;
    let oiii = world.hold(OIII[0]).await;
    world.hold(HA_GAIN_0).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let old = as_before_the_exposure_part(&world).await;
    let gain_100 = old.iter().filter(|path| path.starts_with("Darks/GAIN_100/")).count();
    assert_eq!(gain_100, 2, "{old:#?}");

    let mut pin = world.raw_set(DARKS[0], "2026-10-12").await;
    let PinState::Pinned { target, .. } = &mut pin else { unreachable!() };
    target.files.truncate(1);
    let kept = target.files[0].asset_id.unwrap();
    world.pin(oiii, "dark", &pin).await;
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

    let mut name = None;
    for path in DARKS {
        if world.asset_at(&world.calibration, path).await.id == kept {
            name = path.rsplit('/').next();
        }
    }
    let name = name.unwrap();
    let tree = World::tree(&world.view());
    let darks: Vec<String> =
        tree.iter().filter(|path| path.starts_with("Darks/")).cloned().collect();
    let mut expected: Vec<String> = old.clone();
    expected.push(format!("Darks/GAIN_100_300s/{name}"));
    expected.sort();
    assert_eq!(darks, expected, "{tree:#?}");

    let links = siril_dark_links(&world);
    let expected = [
        "NIGHT_2026-10-12_Ha -> Darks/GAIN_100/Dark_300s_001.fits".to_owned(),
        "NIGHT_2026-10-12_Ha -> Darks/GAIN_100/Dark_300s_002.fits".to_owned(),
        "NIGHT_2026-10-14_Ha -> Darks/GAIN_0/Dark_300s_001.fits".to_owned(),
        "NIGHT_2026-10-14_Ha -> Darks/GAIN_0/Dark_300s_002.fits".to_owned(),
        format!("OIII -> Darks/GAIN_100_300s/{name}"),
    ];
    assert_eq!(links, expected);
}

/// J25 S5: the sheet carries the installed View's footprint and the
/// processing location's free bytes, so it can state the peak a Copies
/// Apply needs while both Views exist; a Symlinks View takes no copies.
#[tokio::test]
async fn the_sheet_carries_the_installed_views_footprint_and_the_free_bytes() {
    for mode in [ViewMode::Copies, ViewMode::Symlinks] {
        let world = world(mode).await;
        let first = world.preview().await;
        assert_eq!(first.installed_footprint, ViewFootprint::default(), "{mode:?}: none yet");
        assert!(first.free_bytes.is_some_and(|bytes| bytes > 0), "{mode:?}: {first:#?}");
        let report = world.library.apply(&World::request(&first), &Unattended).await.unwrap();
        assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

        let next = world.preview().await;
        assert_eq!(next.installed_footprint, report.footprint, "{mode:?}");
        assert!(next.free_bytes.is_some_and(|bytes| bytes > 0), "{mode:?}");
        match mode {
            ViewMode::Copies => assert!(next.installed_footprint.bytes > 0),
            ViewMode::Symlinks => assert_eq!(
                next.installed_footprint,
                ViewFootprint {
                    linked: u64::try_from(first.entries.len()).unwrap(),
                    ..Default::default()
                }
            ),
        }
    }
}

#[tokio::test]
async fn an_unresolved_flat_still_keys_the_lights_dark_settings() {
    let world = catalogued(ViewMode::Symlinks).await;
    let first = world.hold(HA[0]).await;
    let second = world.hold(OIII[0]).await;
    world.pin(second, "flat", &PinState::Unresolved).await;
    let preview = world.preview().await;
    assert!(preview.dark_keys.contains_key(&first), "{preview:#?}");
    assert!(preview.dark_keys.contains_key(&second), "{preview:#?}");
}

#[tokio::test]
async fn an_entry_keeps_its_name_and_a_newcomer_takes_a_suffix() {
    let world = catalogued(ViewMode::Symlinks).await;
    world.hold(HA[0]).await;
    world.apply().await;
    let before = World::tree(&world.view());
    assert!(before.contains(&"NIGHT_2026-10-12/Lights/Ha_300s/Light_001.fits".to_owned()));

    world.hold(OIII[0]).await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let tree = World::tree(&world.view());
    assert!(tree.contains(&"NIGHT_2026-10-12/Lights/Ha_300s/Light_001.fits".to_owned()));
    let oiii = names(&tree, "NIGHT_2026-10-13/Lights/OIII_300s/");
    assert_eq!(oiii.len(), 2);
    assert!(oiii.iter().any(
        |name| name.starts_with("Light_001-") && name.len() == "Light_001-12345678.fits".len()
    ));
    assert!(!world.previous().exists(), "every old link was retired");
}

#[tokio::test]
async fn an_offline_original_refuses_apply_and_changes_nothing() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let root = world.captures.path.to_path_buf().unwrap();
    let away = root.with_file_name("Captures (unmounted)");
    fs::rename(&root, &away).unwrap();

    let preview = world.preview().await;
    let offline = preview
        .blockers
        .iter()
        .filter(|blocker| matches!(blocker, ApplyBlocker::OriginalOffline { .. }))
        .count();
    assert_eq!(offline, 4, "{:#?}", preview.blockers);
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(
        matches!(refused, LibraryError::InvalidInput(ref message) if message.contains("offline"))
    );

    fs::rename(&away, &root).unwrap();
    assert_eq!(World::tree(&world.view()), before);
    assert!(!world.previous().exists() && !world.building().exists());
}

/// PREP-FR-06, PREP-AC-02 (J24 S4): a folder already at a new Project's
/// path is unrelated, even when it is empty or holds only Project folder
/// names; Apply asks for another name or location and leaves it as it was.
#[tokio::test]
async fn a_folder_no_apply_made_is_never_adopted_even_empty_or_with_project_names() {
    for names in [&[][..], &["Output"][..], &["Processing/Siril", "Output"][..]] {
        let world = world(ViewMode::Symlinks).await;
        fs::create_dir_all(world.folder()).unwrap();
        for name in names {
            fs::create_dir_all(world.folder().join(name)).unwrap();
        }
        let before = World::tree(&world.folder());
        let preview = world.preview().await;
        assert_eq!(preview.project_root, Some(ProjectRoot::Unrelated), "{names:?}");
        assert!(
            preview.blockers.contains(&ApplyBlocker::ProjectFolderOccupied {
                path: NativePath::from_path(&world.folder()),
            }),
            "{names:?}: {:#?}",
            preview.blockers
        );
        let refused =
            world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
        assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused:?}");
        assert_eq!(World::tree(&world.folder()), before, "{names:?}");
        assert!(!world.view().exists() && !world.building().exists(), "{names:?}");
    }
}

/// PREP-FR-06: the sheet's "new" binds the Apply: a folder that appears at
/// the path after the sheet is never adopted.
#[tokio::test]
async fn a_folder_made_at_a_new_projects_path_after_the_sheet_is_never_adopted() {
    let world = world(ViewMode::Symlinks).await;
    let preview = world.preview().await;
    assert_eq!(preview.project_root, Some(ProjectRoot::New));
    fs::create_dir_all(world.folder().join("Output")).unwrap();
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused:?}");
    assert_eq!(World::tree(&world.folder()), Vec::<String>::new());
    assert!(!world.view().exists());
}

/// PREP-FR-06: the folder a canceled first Apply made stays the Project's
/// own, so the next Apply uses it; so does the one an Apply installed into.
#[tokio::test]
async fn the_folder_an_earlier_apply_made_stays_the_projects_own() {
    let world = world(ViewMode::Copies).await;
    let control = Recorder::default();
    control.cancel.store(true, Ordering::SeqCst);
    let preview = world.preview().await;
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled));
    assert!(world.folder().is_dir());

    let preview = world.preview().await;
    assert_eq!(preview.project_root, Some(ProjectRoot::Owned), "{:#?}", preview.blockers);
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    assert_eq!(world.preview().await.project_root, Some(ProjectRoot::Owned));
}

/// PREP-FR-06: a folder put at the path after the Project's own was removed
/// is unrelated, though it has the same name.
#[tokio::test]
async fn a_folder_replacing_the_projects_own_is_unrelated() {
    let world = world(ViewMode::Copies).await;
    let control = Recorder::default();
    control.cancel.store(true, Ordering::SeqCst);
    let preview = world.preview().await;
    world.library.apply(&World::request(&preview), &control).await.unwrap();
    // Made before the old one goes, so it can't reuse the old identity.
    let away = world.folder().with_file_name("removed");
    fs::rename(world.folder(), &away).unwrap();
    fs::create_dir(world.folder()).unwrap();
    fs::remove_dir_all(&away).unwrap();
    assert_eq!(world.preview().await.project_root, Some(ProjectRoot::Unrelated));
}

/// PREP-FR-06, PREP-AC-02: after a successful Apply, renaming the
/// Project's folder away and putting another at its path leaves the
/// installed View recorded, but the new folder is unrelated: Apply is
/// refused and the folder, empty folders included, stays as it was.
#[tokio::test]
async fn a_folder_replacing_an_installed_projects_own_is_unrelated() {
    let world = world(ViewMode::Copies).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let away = world.folder().with_file_name("renamed");
    fs::rename(world.folder(), &away).unwrap();
    let empty = world.folder().join("View (previous)/a");
    fs::create_dir_all(&empty).unwrap();
    fs::write(world.folder().join("notes.txt"), b"mine").unwrap();
    let before = World::tree(&world.folder());

    let preview = world.preview().await;
    assert_eq!(preview.project_root, Some(ProjectRoot::Unrelated));
    assert!(preview.blockers.contains(&ApplyBlocker::ProjectFolderOccupied {
        path: NativePath::from_path(&world.folder()),
    }));
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused:?}");
    assert_eq!(World::tree(&world.folder()), before);
    assert!(empty.is_dir() && !world.view().exists());
}

/// PREP-FR-06: replacing a folder above the Project's own, after a
/// successful Apply, makes the folder now at the Project's path unrelated.
#[tokio::test]
async fn a_folder_under_a_replaced_parent_is_unrelated() {
    let world = world(ViewMode::Copies).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let parent = world.folder().parent().unwrap().to_path_buf();
    fs::rename(&parent, parent.with_file_name("old parent")).unwrap();
    let empty = world.folder().join("Output");
    fs::create_dir_all(&empty).unwrap();

    let preview = world.preview().await;
    assert_eq!(preview.project_root, Some(ProjectRoot::Unrelated), "{:#?}", preview.blockers);
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused:?}");
    assert!(empty.is_dir() && !world.view().exists());
}

/// D-W113, CAL-AC-29: changed and missing pinned files block Apply with the
/// file name and session Reassign guidance; restoring the recorded bytes, or
/// reassigning the pin, lets it proceed.
#[tokio::test]
async fn a_drifted_pin_blocks_apply_until_its_bytes_return_or_it_is_reassigned() {
    const FRESH: [&str; 2] = ["flats/Ha/Flat_Ha_101.fits", "flats/Ha/Flat_Ha_102.fits"];
    let world = catalogued(ViewMode::Symlinks).await;
    let session = world.hold(HA[0]).await;
    let flat = world.calibration_file(HA_FLATS[1]);
    let recorded = fs::read(&flat).unwrap();
    let modified = fs::metadata(&flat).unwrap().modified().unwrap();

    fs::write(&flat, vec![b'x'; recorded.len()]).unwrap();
    let preview = world.preview().await;
    assert!(
        preview.blockers.contains(&ApplyBlocker::PinDrift {
            session_id: session,
            kind: InputKind::Flat,
            path: Some(NativePath::from_path(&flat)),
            health: PinHealth::Changed
        }),
        "{:#?}",
        preview.blockers
    );
    let refusal = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(refusal.to_string().contains("Flat_Ha_002.fits"), "{refusal}");
    assert!(refusal.to_string().to_lowercase().contains("reassign"), "{refusal}");
    assert!(!world.view().exists(), "blocked Apply makes no View");

    fs::write(&flat, &recorded).unwrap();
    fs::File::options().write(true).open(&flat).unwrap().set_modified(modified).unwrap();
    let restored = world.preview().await;
    assert!(!restored.blockers.iter().any(|blocker| matches!(blocker, ApplyBlocker::PinDrift { session_id, kind: InputKind::Flat, .. } if *session_id == session)));
    assert_eq!(
        world.library.apply(&World::request(&restored), &Unattended).await.unwrap().outcome,
        Some(ApplyOutcome::Applied)
    );

    fs::remove_file(&flat).unwrap();
    let missing = world.preview().await;
    assert!(
        missing.blockers.contains(&ApplyBlocker::PinDrift {
            session_id: session,
            kind: InputKind::Flat,
            path: Some(NativePath::from_path(&flat)),
            health: PinHealth::Missing
        }),
        "{:#?}",
        missing.blockers
    );
    assert!(world.library.apply(&World::request(&missing), &Unattended).await.is_err());

    // The user reassigns the flat to a fresh set of Ha flats.
    let root = world.calibration.path.to_path_buf().unwrap();
    let mut frames: Vec<_> =
        calibration_frames().into_iter().filter(|(path, _)| path != HA_FLATS[1]).collect();
    frames.extend(
        FRESH.map(|path| (path.to_owned(), meta("FLAT", Some("Ha"), 2.0, 100.0, "2026-10-11"))),
    );
    scan(&world.library, &world.calibration, &root, &frames).await;
    let flats = world.session_of(&world.calibration, FRESH[0]).await;
    let input =
        InputRef::RawSet { session_id: flats.id, grouping_revision: flats.grouping_revision };
    let generation = world
        .catalog()
        .session_calibration(session, InventoryProbe::default())
        .await
        .unwrap()
        .calibration
        .generation;
    world
        .library
        .reassign_calibration(session, InputKind::Flat, input, generation, None)
        .await
        .unwrap();
    let reassigned = world.preview().await;
    assert!(
        !reassigned.blockers.iter().any(|blocker| matches!(blocker, ApplyBlocker::PinDrift { .. })),
        "{:#?}",
        reassigned.blockers
    );
    assert_eq!(
        world.library.apply(&World::request(&reassigned), &Unattended).await.unwrap().outcome,
        Some(ApplyOutcome::Applied)
    );
}

/// LIB-AC-33, LIB-FR-23 (astro_plan-15mt2): a pinned flat's recorded bytes
/// return as a new file with a new inode and mtime. Apply compares its bytes
/// with the pin's digest and proceeds; other bytes of the same size in a new
/// file still block it as changed.
#[tokio::test]
async fn a_pinned_flat_whose_recorded_bytes_return_as_a_new_file_lets_apply_proceed() {
    let world = catalogued(ViewMode::Symlinks).await;
    let session = world.hold(HA[0]).await;
    let flat = world.calibration_file(HA_FLATS[1]);
    let recorded = fs::read(&flat).unwrap();
    let modified = fs::metadata(&flat).unwrap().modified().unwrap();
    let replace = |bytes: &[u8], seconds: u64| {
        let copy = flat.with_extension("copy");
        fs::write(&copy, bytes).unwrap();
        let later = modified + std::time::Duration::from_secs(seconds);
        fs::File::options().write(true).open(&copy).unwrap().set_modified(later).unwrap();
        fs::rename(&copy, &flat).unwrap();
    };
    let drifted = |blockers: &[ApplyBlocker]| {
        blockers.iter().any(|blocker| matches!(blocker, ApplyBlocker::PinDrift { session_id, kind: InputKind::Flat, .. } if *session_id == session))
    };

    let other: Vec<u8> = recorded.iter().rev().copied().collect();
    assert_ne!(other, recorded, "same length, other bytes");
    replace(&other, 30);
    let changed = world.preview().await;
    assert!(
        changed.blockers.contains(&ApplyBlocker::PinDrift {
            session_id: session,
            kind: InputKind::Flat,
            path: Some(NativePath::from_path(&flat)),
            health: PinHealth::Changed
        }),
        "{:#?}",
        changed.blockers
    );

    replace(&recorded, 60);
    let restored = world.preview().await;
    assert!(!drifted(&restored.blockers), "{:#?}", restored.blockers);
    // The re-index records the new file's observation, which Apply places.
    let root = world.calibration.path.to_path_buf().unwrap();
    scan(&world.library, &world.calibration, &root, &calibration_frames()).await;
    let restored = world.preview().await;
    assert!(!drifted(&restored.blockers), "{:#?}", restored.blockers);
    let report = world.library.apply(&World::request(&restored), &Unattended).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
}

/// LIB-AC-33, STO-FR-07: Apply preview reads a drifted pin's bytes from its
/// location root without following a link, as the build does. The recorded
/// bytes return as a new file in a folder that is then swapped for a link to
/// a folder outside the root; the preview does not read through it and
/// reports the pin changed.
#[cfg(unix)]
#[tokio::test]
async fn a_pinned_flat_reached_through_a_linked_folder_is_not_read() {
    let world = catalogued(ViewMode::Symlinks).await;
    let session = world.hold(HA[0]).await;
    let flat = world.calibration_file(HA_FLATS[1]);
    let recorded = fs::read(&flat).unwrap();
    let modified = fs::metadata(&flat).unwrap().modified().unwrap();
    let copy = flat.with_extension("copy");
    fs::write(&copy, &recorded).unwrap();
    let later = modified + std::time::Duration::from_secs(60);
    fs::File::options().write(true).open(&copy).unwrap().set_modified(later).unwrap();
    fs::rename(&copy, &flat).unwrap();
    let drifted = |blockers: &[ApplyBlocker]| {
        blockers.iter().any(|blocker| matches!(blocker, ApplyBlocker::PinDrift { session_id, kind: InputKind::Flat, .. } if *session_id == session))
    };
    let restored = world.preview().await;
    assert!(
        !drifted(&restored.blockers),
        "the restored bytes hold the pin: {:#?}",
        restored.blockers
    );

    let folder = flat.parent().unwrap().to_path_buf();
    let root = world.calibration.path.to_path_buf().unwrap();
    let outside = root.parent().unwrap().join("outside-Ha");
    fs::rename(&folder, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &folder).unwrap();
    let linked = world.preview().await;
    assert!(
        linked.blockers.contains(&ApplyBlocker::PinDrift {
            session_id: session,
            kind: InputKind::Flat,
            path: Some(NativePath::from_path(&flat)),
            health: PinHealth::Changed
        }),
        "a flat reached through a linked folder is not read: {:#?}",
        linked.blockers
    );
    assert!(world.library.apply(&World::request(&linked), &Unattended).await.is_err());
}

#[tokio::test]
async fn a_sheet_the_project_or_the_library_moved_past_is_refused() {
    let world = world(ViewMode::Symlinks).await;
    let preview = world.preview().await;
    world.bump().await;
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(matches!(refused, LibraryError::Conflict { id, .. } if id == world.project));

    // A Library rejection reaches the Project after the sheet opened.
    let preview = world.preview().await;
    let session = world.session_of(&world.captures, HA[0]).await;
    world.mark(&session, Quality::Unusable).await;
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(matches!(refused, LibraryError::Conflict { .. }));
    let fresh = world.preview().await;
    assert_ne!(fresh.basis_digest, preview.basis_digest);
    assert!(!fresh.entries.iter().any(|entry| wire(&entry.path).contains("Lights/Ha_300s")));
    assert!(!world.view().exists(), "nothing was built");
}

struct FolderTrash(std::path::PathBuf);

impl OsTrash for FolderTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }
    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&std::path::Path) -> bool,
    ) -> Result<(), MoveRefused> {
        fs::create_dir_all(&self.0).map_err(|error| error.to_string())?;
        fs::rename(entry, self.0.join(entry.file_name().unwrap()))
            .map_err(|error| error.to_string().into())
    }
}

#[tokio::test]
async fn the_swap_retires_verified_copies_and_keeps_changed_unknown_and_unverified_ones() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let view = world.view();
    let tree = World::tree(&view);
    let ha_dir = "NIGHT_2026-10-12/Lights/Ha_300s/";
    let ha = names(&tree, ha_dir);
    // A tool rewrites one copy in place; DSS writes an .Info.txt; the user
    // saves a note.
    let edited = format!("{ha_dir}{}", ha[0]);
    fs::write(view.join(&edited), b"a tool rewrote this copy's header").unwrap();
    fs::write(view.join(ha_dir).join("Light_001.Info.txt"), b"dss info").unwrap();
    fs::write(view.join("notes.txt"), b"my notes").unwrap();
    // The user excludes the other Ha capture; then its original changes.
    let excluded = world.asset_at(&world.captures, HA[1]).await;
    world
        .sql(
            "UPDATE project_captures SET inclusion = 'excluded', basis = 'user' \
             WHERE project_id = ?1 AND capture_key = ?2",
            &[&world.project.to_string(), &excluded.id.to_string()],
        )
        .await;
    world.bump().await;
    fs::write(world.light(HA[1]), b"the original changed after Apply").unwrap();

    let preview = world.preview().await;
    assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
    assert_eq!(preview.changed_copies, vec![native(&edited)]);
    let foreign: Vec<String> = preview.foreign.iter().map(|file| wire(&file.path)).collect();
    assert_eq!(foreign, [format!("{ha_dir}Light_001.Info.txt"), "notes.txt".to_owned()]);
    let mut request = World::request(&preview);
    request.ticked = vec![native(&format!("{ha_dir}Light_001.Info.txt"))];
    let report = world.library.apply(&request, &Unattended).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

    // The new View holds fresh copies from the originals and the ticked file.
    // `ha` is sorted, so its first entry is the 12 Oct `Light_001.fits`.
    let fresh = view.join(&edited);
    assert_eq!(digest(&fresh), digest(&world.light(HA[0])));
    assert!(view.join(ha_dir).join("Light_001.Info.txt").exists());
    assert!(!view.join("notes.txt").exists());
    // View (previous)/ keeps exactly the changed copy, the unverifiable copy
    // and the unticked note.
    let mut kept: Vec<(String, PreviousItemReason)> =
        report.leftovers.iter().map(|item| (wire(&item.path), item.reason)).collect();
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    let unverified = format!("View (previous)/{ha_dir}{}", ha[1]);
    let mut expected = vec![
        (format!("View (previous)/{edited}"), PreviousItemReason::ChangedCopy),
        (unverified.clone(), PreviousItemReason::UnverifiedCopy),
        ("View (previous)/notes.txt".to_owned(), PreviousItemReason::UntickedFile),
    ];
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(kept, expected);
    assert_eq!(World::tree(&world.previous()).len(), 3, "every verified copy was deleted");

    // The next Apply waits until each leftover is reviewed.
    world.bump().await;
    let blocked = world.preview().await;
    assert!(blocked.blockers.contains(&ApplyBlocker::LeftoversPending { count: 3 }));
    let trash = FolderTrash(world.temp.path().join("Trash"));
    for (path, review) in [
        (format!("View (previous)/{edited}"), PreviousItemReview::Trashed),
        (unverified, PreviousItemReview::Trashed),
        ("View (previous)/notes.txt".to_owned(), PreviousItemReview::Kept),
    ] {
        world
            .library
            .review_view_leftover(world.project, native(&path), review, &trash)
            .await
            .unwrap();
    }
    // A kept file is never asked about again, and the next Apply doesn't
    // wait for it (D-W110).
    let kept = world.preview().await;
    assert!(kept.blockers.is_empty(), "{:#?}", kept.blockers);
    world
        .library
        .review_view_leftover(
            world.project,
            native("View (previous)/notes.txt"),
            PreviousItemReview::Moved,
            &trash,
        )
        .await
        .unwrap();
    assert!(view.join("notes.txt").exists());
    assert!(!world.previous().exists(), "an empty View (previous)/ is removed");
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
}

const HA_DIR: &str = "NIGHT_2026-10-12/Lights/Ha_300s/";

/// The user saves `files` in `View/`, leaves them unticked at the next
/// Apply and keeps each in `View (previous)/` (D-W110).
async fn keep(world: &World, files: &[(&str, &[u8])]) {
    for (relative, bytes) in files {
        let path = world.view().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
    }
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.leftovers.len(), files.len(), "{:#?}", report.leftovers);
    let trash = FolderTrash(world.temp.path().join("Trash"));
    for (relative, _) in files {
        let path = native(&format!("View (previous)/{relative}"));
        world
            .library
            .review_view_leftover(world.project, path, PreviousItemReview::Kept, &trash)
            .await
            .unwrap();
    }
}

fn kept_folder(world: &World) -> PathBuf {
    world.folder().join("View (kept)")
}

#[tokio::test]
async fn the_next_apply_moves_a_kept_file_to_view_kept_at_its_view_path() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    let file = file_node(&world.previous().join(&note));

    // Apply doesn't wait for a file already kept.
    world.bump().await;
    let preview = world.preview().await;
    assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
    let report = world.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);

    let moved = kept_folder(&world).join(&note);
    assert_eq!(fs::read(&moved).unwrap(), b"my notes");
    assert_eq!(file_node(&moved), file, "moved, never copied");
    assert!(!world.previous().exists(), "{:?}", World::tree(&world.previous()));
    // A later sheet doesn't list it, and a later Apply leaves it alone.
    world.bump().await;
    let later = world.preview().await;
    assert!(later.leftovers.is_empty(), "{:#?}", later.leftovers);
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    assert_eq!(fs::read(&moved).unwrap(), b"my notes");
}

#[tokio::test]
async fn a_kept_file_whose_name_view_kept_holds_takes_the_next_free_number() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    for bytes in [b"first" as &[u8], b"second", b"third"] {
        keep(&world, &[(&note, bytes)]).await;
        world.bump().await;
        let report = world.apply().await;
        assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    }
    let kept = kept_folder(&world).join(HA_DIR);
    assert_eq!(fs::read(kept.join("notes.txt")).unwrap(), b"first");
    assert_eq!(fs::read(kept.join("notes-2.txt")).unwrap(), b"second");
    assert_eq!(fs::read(kept.join("notes-3.txt")).unwrap(), b"third");
    assert_eq!(World::tree(&kept).len(), 3);
}

#[tokio::test]
async fn a_kept_file_gone_from_disk_is_named_in_the_apply_outcome() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let (gone, stays) = (format!("{HA_DIR}notes.txt"), format!("{HA_DIR}todo.txt"));
    keep(&world, &[(&gone, b"my notes"), (&stays, b"my todo")]).await;
    fs::remove_file(world.previous().join(&gone)).unwrap();
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let named = native(&format!("View (previous)/{gone}"));
    assert_eq!(report.kept_missing, vec![named]);
    assert_eq!(fs::read(kept_folder(&world).join(&stays)).unwrap(), b"my todo");

    // The only kept file gone: View (previous)/ then holds nothing at all.
    let last = format!("{HA_DIR}last.txt");
    keep(&world, &[(&last, b"last")]).await;
    fs::remove_file(world.previous().join(&last)).unwrap();
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let named = native(&format!("View (previous)/{last}"));
    assert_eq!(report.kept_missing, vec![named]);

    // Named once: the next sheet and Apply no longer hold it.
    world.bump().await;
    let leftovers = world.preview().await.leftovers;
    assert!(leftovers.is_empty(), "{leftovers:#?}");
    let report = world.apply().await;
    assert!(report.kept_missing.is_empty(), "{report:#?}");
}

#[tokio::test]
async fn the_sheet_names_a_kept_file_gone_from_disk_and_moves_nothing() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let (gone, stays) = (format!("{HA_DIR}notes.txt"), format!("{HA_DIR}todo.txt"));
    keep(&world, &[(&gone, b"my notes"), (&stays, b"my todo")]).await;
    world.bump().await;
    let intact = world.preview().await;
    assert!(intact.kept_missing.is_empty(), "both kept files are on disk");

    fs::remove_file(world.previous().join(&gone)).unwrap();
    let before = World::tree(&world.folder());
    let sheet = world.preview().await;
    assert_eq!(sheet.kept_missing, vec![native(&format!("View (previous)/{gone}"))]);
    let again = world.preview().await;
    assert_eq!(again.kept_missing, sheet.kept_missing);
    assert_eq!(again.basis_digest, sheet.basis_digest, "a gone file is not a plan change");
    assert_eq!(intact.basis_digest, sheet.basis_digest, "losing a kept file changes no digest");
    // Opening the sheet moves no file (J25 S7e).
    assert_eq!(World::tree(&world.folder()), before);
    assert_eq!(fs::read(world.previous().join(&stays)).unwrap(), b"my todo");
    assert!(fs::symlink_metadata(kept_folder(&world)).is_err());

    // Apply names the same file the sheet showed.
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.kept_missing, sheet.kept_missing);
}

async fn manifests_in(world: &World, state: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM view_manifests WHERE project_id = ?1 AND state = ?2")
        .bind(world.project.to_string())
        .bind(state)
        .fetch_one(&mut world.conn().await)
        .await
        .unwrap()
}

/// 5u6x7 (1): with `View/` deleted while `View (previous)/` holds a kept
/// file, Apply still moves it to `View (kept)/`, retires the previous View
/// and settles Applied: there is never a second previous manifest.
#[tokio::test]
async fn apply_settles_with_view_deleted_and_a_kept_file_in_view_previous() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    fs::remove_dir_all(world.view()).unwrap();
    world.bump().await;

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(fs::read(kept_folder(&world).join(&note)).unwrap(), b"my notes");
    assert!(!world.previous().exists(), "{:?}", World::tree(&world.previous()));
    assert!(manifests_in(&world, "previous").await <= 1);
    assert_eq!(manifests_in(&world, "installed").await, 1);
    world.bump().await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

/// Writes `bytes` at `at` in the new View once it is installed, before the
/// ticked foreign files move, as another program could.
struct WriteOnInstall {
    at: PathBuf,
    bytes: &'static [u8],
    done: AtomicBool,
}

impl ApplyControl for WriteOnInstall {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::NewInstalled && !self.done.swap(true, Ordering::SeqCst) {
            fs::create_dir_all(self.at.parent().unwrap()).unwrap();
            fs::write(&self.at, self.bytes).unwrap();
        }
        false
    }
}

/// 5u6x7 (2): a file another program put at a ticked foreign file's path
/// in the new View is never removed, even when it is empty or holds the
/// foreign file's first bytes: no journal claimed that name. The foreign
/// file stays in `View (previous)/` and its name is reported taken.
#[tokio::test]
async fn a_file_at_a_ticked_foreign_files_new_path_is_kept_and_its_name_reported_taken() {
    for theirs in [&b""[..], b"the user"] {
        let world = world(ViewMode::Copies).await;
        world.apply().await;
        let note = format!("{HA_DIR}notes.txt");
        fs::write(world.view().join(&note), b"the user's notes").unwrap();
        world.bump().await;
        let preview = world.preview().await;
        let mut request = World::request(&preview);
        request.ticked = vec![native(&note)];
        let at = world.view().join(&note);
        let control =
            WriteOnInstall { at: at.clone(), bytes: theirs, done: AtomicBool::new(false) };

        let report = world.library.apply(&request, &control).await.unwrap();
        assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
        let item = report.foreign.iter().find(|item| wire(&item.path) == note).unwrap();
        assert_eq!(
            (item.state, item.reason),
            (ForeignItemState::Failed, Some(ForeignItemFailure::NameTaken)),
            "{item:#?}"
        );
        assert_eq!(fs::read(&at).unwrap(), theirs, "their file stays");
        assert_eq!(fs::read(world.previous().join(&note)).unwrap(), b"the user's notes");
    }
}

/// Every foreign outcome update fails from now on, as `PlateVault` closing
/// after a ticked foreign file's attempt and before its outcome is recorded
/// would leave it.
const CLOSE_BEFORE_OUTCOME: &str = "CREATE TRIGGER closed_before_outcome \
     BEFORE UPDATE OF state ON apply_foreign_items \
     BEGIN SELECT RAISE(ABORT, 'PlateVault closed'); END";

/// What `PlateVault` closing mid move leaves where the volume has no
/// no-replace rename (macOS exFAT, and Linux volumes that refuse
/// `RENAME_NOREPLACE`), once the file that was at `from` is already at
/// `moved`: a verified copy at `moved` with the source's modification time,
/// and the source moved aside beside `from` to the hidden name it takes
/// before it is unlinked. Simulated here where the platform renames, so
/// the source keeps its identity. Returns that name's path.
#[cfg(unix)]
fn closed_before_the_source_unlink(from: &Path, moved: &Path) -> PathBuf {
    let aside = from.with_file_name(format!(".pv-{}.removing", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(aside.parent().unwrap()).unwrap();
    fs::rename(moved, &aside).unwrap();
    fs::copy(&aside, moved).unwrap();
    let modified = fs::metadata(&aside).unwrap().modified().unwrap();
    fs::File::options().write(true).open(moved).unwrap().set_modified(modified).unwrap();
    aside
}

/// What a Move review of the leftover at `relative` in `View (previous)/`
/// leaves when `PlateVault` closes mid move where the volume has no
/// no-replace rename ([`closed_before_the_source_unlink`]): the copy in
/// `View/` and the file moved aside, its review unrecorded. Returns where
/// it is.
#[cfg(unix)]
fn closed_mid_leftover_move(world: &World, relative: &str) -> PathBuf {
    let (from, to) = (world.previous().join(relative), world.view().join(relative));
    fs::rename(&from, &to).unwrap();
    closed_before_the_source_unlink(&from, &to)
}

/// 5u6x7 review: `PlateVault` closing after a ticked foreign file's
/// attempt and before its outcome is recorded, where another program's
/// prefix of it already held the new path. Resumed at the next start, the
/// move never takes that file for its own unfinished copy: it stays, and
/// the name is reported taken.
#[tokio::test]
async fn a_resumed_foreign_move_never_removes_a_file_that_held_its_path_first() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    fs::write(world.view().join(&note), b"the user's notes").unwrap();
    world.bump().await;
    let preview = world.preview().await;
    let mut request = World::request(&preview);
    request.ticked = vec![native(&note)];
    let at = world.view().join(&note);
    let control =
        WriteOnInstall { at: at.clone(), bytes: b"the user", done: AtomicBool::new(false) };
    world.sql(CLOSE_BEFORE_OUTCOME, &[]).await;
    world.library.apply(&request, &control).await.unwrap_err();
    world.sql("DROP TRIGGER closed_before_outcome", &[]).await;
    world.reopen().await;

    let journal = world.catalog().latest_apply_journal(world.project).await.unwrap().unwrap();
    assert_eq!(journal.outcome, Some(ApplyOutcome::Applied), "{journal:#?}");
    let items = world.catalog().apply_foreign_items(journal.operation_id).await.unwrap();
    let item = items.iter().find(|item| wire(&item.path) == note).unwrap();
    assert_eq!(
        (item.state, item.reason),
        (ForeignItemState::Failed, Some(ForeignItemFailure::NameTaken)),
        "{item:#?}"
    );
    assert_eq!(fs::read(&at).unwrap(), b"the user", "their file stays");
    assert_eq!(fs::read(world.previous().join(&note)).unwrap(), b"the user's notes");
}

/// vmv9s: `PlateVault` closing mid way through a ticked foreign file's move
/// where the volume has no no-replace rename, after its verified copy and
/// before its source is unlinked. Resumed at the next start, the move
/// removes the source it proves the copy holds, so nothing hidden stays in
/// `View (previous)/` for a later Apply to keep.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::remove_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_resumed_foreign_move_removes_the_source_its_copy_holds() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    fs::write(world.view().join(&note), b"the user's notes").unwrap();
    world.bump().await;
    let preview = world.preview().await;
    let mut request = World::request(&preview);
    request.ticked = vec![native(&note)];
    world.sql(CLOSE_BEFORE_OUTCOME, &[]).await;
    world.library.apply(&request, &Unattended).await.unwrap_err();
    world.sql("DROP TRIGGER closed_before_outcome", &[]).await;
    let at = world.view().join(&note);
    let aside = closed_before_the_source_unlink(&world.previous().join(&note), &at);
    world.reopen().await;

    let journal = world.catalog().latest_apply_journal(world.project).await.unwrap().unwrap();
    assert_eq!(journal.outcome, Some(ApplyOutcome::Applied), "{journal:#?}");
    let items = world.catalog().apply_foreign_items(journal.operation_id).await.unwrap();
    let item = items.iter().find(|item| wire(&item.path) == note).unwrap();
    assert_eq!(item.state, ForeignItemState::Moved, "{item:#?}");
    assert!(!aside.exists(), "the source its copy holds is removed");
    assert_eq!(fs::read(&at).unwrap(), b"the user's notes");
}

/// zx3l2: as above, but the copy in the new View changed before the
/// restart, so it no longer holds the source's bytes. Resumed at the next
/// start, the move puts the source it proves moved aside back at its name
/// and reports it Stayed: it is left in `View (previous)/` for review,
/// never hidden, and the changed copy stays too.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_resumed_foreign_move_puts_back_a_source_its_copy_no_longer_holds() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    fs::write(world.view().join(&note), b"the user's notes").unwrap();
    world.bump().await;
    let preview = world.preview().await;
    let mut request = World::request(&preview);
    request.ticked = vec![native(&note)];
    world.sql(CLOSE_BEFORE_OUTCOME, &[]).await;
    world.library.apply(&request, &Unattended).await.unwrap_err();
    world.sql("DROP TRIGGER closed_before_outcome", &[]).await;
    let (from, at) = (world.previous().join(&note), world.view().join(&note));
    let aside = closed_before_the_source_unlink(&from, &at);
    fs::write(&at, b"the user's edit").unwrap();
    world.reopen().await;

    let journal = world.catalog().latest_apply_journal(world.project).await.unwrap().unwrap();
    assert_eq!(journal.outcome, Some(ApplyOutcome::Applied), "{journal:#?}");
    let items = world.catalog().apply_foreign_items(journal.operation_id).await.unwrap();
    let item = items.iter().find(|item| wire(&item.path) == note).unwrap();
    assert_eq!((item.state, item.reason), (ForeignItemState::Stayed, None), "{item:#?}");
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(fs::read(&from).unwrap(), b"the user's notes");
    assert_eq!(fs::read(&at).unwrap(), b"the user's edit");
    let leftovers = world.catalog().apply_inputs(world.project).await.unwrap().leftovers;
    let left = format!("View (previous)/{note}");
    assert!(leftovers.iter().any(|item| wire(&item.path) == left), "{leftovers:#?}");
}

/// Every review update fails from now on, as `PlateVault` closing right
/// after a kept file moved and before its move was recorded would leave it.
const CLOSE_BEFORE_RECORD: &str = "CREATE TRIGGER closed_before_record \
     BEFORE UPDATE OF review ON view_previous_items \
     BEGIN SELECT RAISE(ABORT, 'PlateVault closed'); END";

/// Apply the sheet with `PlateVault` closing right after the first kept
/// file moves, then start again.
async fn closed_after_a_kept_move(world: &mut World) {
    world.sql(CLOSE_BEFORE_RECORD, &[]).await;
    world.bump().await;
    let preview = world.preview().await;
    world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    world.sql("DROP TRIGGER closed_before_record", &[]).await;
}

/// 5u6x7 (5): `PlateVault` closing between a kept file's move and its
/// record leaves no kept file reported gone from disk: the next start
/// records the move, and the next Apply moves the rest.
#[tokio::test]
async fn a_kept_move_closed_before_its_record_is_never_reported_missing() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let (first, second) = (format!("{HA_DIR}notes.txt"), format!("{HA_DIR}todo.txt"));
    keep(&world, &[(&first, b"my notes"), (&second, b"my todo")]).await;
    closed_after_a_kept_move(&mut world).await;
    world.reopen().await;

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    assert_eq!(fs::read(kept_folder(&world).join(&first)).unwrap(), b"my notes");
    assert_eq!(fs::read(kept_folder(&world).join(&second)).unwrap(), b"my todo");
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), ["notes.txt", "todo.txt"]);
}

/// 5u6x7 (4): where the volume has no no-replace rename (macOS exFAT) a
/// kept file moves as a copy made under its kept name, so `PlateVault`
/// closing mid copy leaves that name holding the copy's first bytes and the
/// file still in `View (previous)/`. Simulated here where the platform
/// renames: the next start removes the unfinished copy, which the move's
/// claim names, and the next Apply moves the file to that name. Nothing
/// unrecorded stays.
// Windows always moves by MoveFileExW rename, so it never makes an unfinished
// copy under a kept name (`transfer::remove_unfinished_copy`).
#[cfg(unix)]
#[tokio::test]
async fn an_interrupted_kept_copy_leaves_no_unrecorded_partial() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let (from, to) = (world.previous().join(&note), kept_folder(&world).join(&note));
    fs::create_dir_all(from.parent().unwrap()).unwrap();
    fs::rename(&to, &from).unwrap();
    fs::write(&to, b"my no").unwrap();
    world.reopen().await;

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), ["notes.txt"]);
    assert_eq!(fs::read(&to).unwrap(), b"my notes");
}

/// vmv9s: `PlateVault` closing mid way through a kept file's move where the
/// volume has no no-replace rename, after its verified copy under its kept
/// name and before its source is unlinked
/// ([`closed_before_the_source_unlink`]). The next start, which finds the
/// claimed copy under the kept name, removes the source it proves the copy
/// holds, so the next Apply keeps no hidden duplicate in `View (kept)/`.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::remove_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_kept_move_closed_before_its_source_unlink_keeps_no_hidden_duplicate() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let to = kept_folder(&world).join(&note);
    let aside = closed_before_the_source_unlink(&world.previous().join(&note), &to);
    world.reopen().await;
    assert!(!aside.exists(), "the source its copy holds is removed");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), ["notes.txt"]);
    assert_eq!(fs::read(&to).unwrap(), b"my notes");
}

/// vmv9s: beside a claimed kept move, a file under the hidden name a moved
/// source takes, holding the kept file's bytes but not being that file, is
/// the user's: the next start leaves it, and the next Apply keeps it.
#[tokio::test]
async fn a_file_named_like_a_moved_source_is_never_taken_for_one() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let to = kept_folder(&world).join(&note);
    let name = format!(".pv-{}.removing", uuid::Uuid::new_v4().simple());
    let theirs = world.previous().join(HA_DIR).join(&name);
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    fs::copy(&to, &theirs).unwrap();
    world.reopen().await;
    assert_eq!(fs::read(&theirs).unwrap(), b"my notes", "their file stays");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), [name.as_str(), "notes.txt"]);
    assert_eq!(fs::read(kept_folder(&world).join(HA_DIR).join(&name)).unwrap(), b"my notes");
}

/// zx3l2: as [`a_kept_move_closed_before_its_source_unlink_keeps_no_hidden_duplicate`],
/// but the copy under the kept name changed before the restart, so it no
/// longer holds the file's bytes. The next start puts the file it proves
/// moved aside back at its name, never leaving it hidden, and the next
/// Apply keeps it beside the changed copy.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_kept_move_closed_before_its_source_unlink_puts_back_what_its_copy_lost() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let (from, to) = (world.previous().join(&note), kept_folder(&world).join(&note));
    let aside = closed_before_the_source_unlink(&from, &to);
    fs::write(&to, b"my edit").unwrap();
    world.reopen().await;
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(fs::read(&from).unwrap(), b"my notes", "it is back at its name");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    let kept = kept_folder(&world).join(HA_DIR);
    assert_eq!(World::tree(&kept), ["notes-2.txt", "notes.txt"]);
    assert_eq!(fs::read(kept.join("notes-2.txt")).unwrap(), b"my notes");
    assert_eq!(fs::read(&to).unwrap(), b"my edit");
}

/// zx3l2: as above, with another file saved at the kept file's name before
/// the restart. That file keeps the name, and the kept file goes back
/// under a visible name beside it, never hidden; the next Apply keeps both.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_kept_file_put_back_where_its_name_was_taken_takes_a_visible_name() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let (from, to) = (world.previous().join(&note), kept_folder(&world).join(&note));
    let aside = closed_before_the_source_unlink(&from, &to);
    fs::write(&to, b"my edit").unwrap();
    fs::write(&from, b"their notes").unwrap();
    world.reopen().await;
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(fs::read(&from).unwrap(), b"their notes", "their file keeps the name");
    assert_eq!(fs::read(from.with_file_name("notes-2.txt")).unwrap(), b"my notes");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let kept = World::tree(&kept_folder(&world).join(HA_DIR));
    assert_eq!(kept, ["notes-2.txt", "notes-3.txt", "notes.txt"]);
}

/// The user saves `relative` in `View/` holding `bytes` and leaves it
/// unticked at the next Apply: a leftover of `View (previous)/` to review.
async fn left_over(world: &World, relative: &str, bytes: &[u8]) -> NativePath {
    fs::write(world.view().join(relative), bytes).unwrap();
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.leftovers.len(), 1, "{:#?}", report.leftovers);
    native(&format!("View (previous)/{relative}"))
}

/// zx3l2: `PlateVault` closing mid way through a leftover's Move review
/// where the volume has no no-replace rename, after its verified copy in
/// `View/` and before its source is unlinked ([`closed_mid_leftover_move`]).
/// The Move asked again ends the move: the source it proves the copy holds
/// is removed, nothing hidden stays, and `View (previous)/` goes.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::remove_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_move_review_closed_before_its_source_unlink_ends_when_asked_again() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    let leftover = left_over(&world, &note, b"the user's notes").await;
    let aside = closed_mid_leftover_move(&world, &note);
    world.reopen().await;

    let trash = FolderTrash(world.temp.path().join("Trash"));
    world
        .library
        .review_view_leftover(world.project, leftover, PreviousItemReview::Moved, &trash)
        .await
        .unwrap();
    assert!(!aside.exists(), "the source its copy holds is removed");
    assert_eq!(fs::read(world.view().join(&note)).unwrap(), b"the user's notes");
    assert!(!world.previous().exists(), "an empty View (previous)/ is removed");
}

/// zx3l2: as above, the user then keeping the leftover instead. It is back
/// at its name, never hidden, and the next Apply keeps it there.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_keep_review_after_a_closed_move_review_keeps_the_file_at_its_name() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    let leftover = left_over(&world, &note, b"the user's notes").await;
    let aside = closed_mid_leftover_move(&world, &note);
    world.reopen().await;

    let trash = FolderTrash(world.temp.path().join("Trash"));
    world
        .library
        .review_view_leftover(world.project, leftover, PreviousItemReview::Kept, &trash)
        .await
        .unwrap();
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(fs::read(world.previous().join(&note)).unwrap(), b"the user's notes");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), ["notes.txt"]);
}

/// `F4ReviewCustody` on #1879 (1): as above, where the put-back itself was a
/// copy, as on a volume without a no-replace rename or hard links, and an
/// interruption left that copy complete at the leftover's name beside the
/// file moved aside. The Keep review ends the put-back on the copy, which
/// has an identity of its own: the leftover's record takes it, so a later
/// Trash review acts on the file now there instead of refusing it as
/// changed.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_leftover_put_back_as_a_copy_is_recorded_as_that_copy() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    let leftover = left_over(&world, &note, b"the user's notes").await;
    let aside = closed_mid_leftover_move(&world, &note);
    fs::remove_file(world.view().join(&note)).unwrap();
    let back = world.previous().join(&note);
    fs::copy(&aside, &back).unwrap();
    world.reopen().await;

    let trash = FolderTrash(world.temp.path().join("Trash"));
    for review in [PreviousItemReview::Kept, PreviousItemReview::Trashed] {
        world
            .library
            .review_view_leftover(world.project, leftover.clone(), review, &trash)
            .await
            .unwrap_or_else(|error| panic!("{review:?}: {error}"));
    }
    assert!(!aside.exists() && !back.exists(), "the copy put back went to the Trash");
    assert!(!world.previous().exists(), "an empty View (previous)/ is removed");
}

/// zx3l2: a kept file's Move review closed mid way as above. The next
/// Apply, which finds it gone from its name, puts it back first, so it
/// keeps it under its own name, never hidden, and never names it missing.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_kept_file_a_closed_move_review_left_aside_is_kept_at_its_name() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    let aside = closed_mid_leftover_move(&world, &note);
    world.reopen().await;

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), ["notes.txt"]);
    assert_eq!(fs::read(kept_folder(&world).join(&note)).unwrap(), b"my notes");
}

#[tokio::test]
async fn switching_to_copies_unlinks_old_links_without_following_them() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let tree = World::tree(&world.view());
    let replaced = tree.iter().find(|path| path.starts_with("Darks/")).unwrap().clone();
    fs::remove_file(world.view().join(&replaced)).unwrap();
    fs::write(world.view().join(&replaced), b"a regular file where a link was").unwrap();
    let originals: Vec<String> =
        DARKS.iter().map(|dark| digest(&world.calibration_file(dark))).collect();
    world
        .sql(
            "UPDATE projects SET view_mode = 'copies' WHERE id = ?1",
            &[&world.project.to_string()],
        )
        .await;
    world.bump().await;

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(World::tree(&world.previous()), std::slice::from_ref(&replaced));
    assert_eq!(report.leftovers.len(), 1);
    assert_eq!(report.leftovers[0].reason, PreviousItemReason::UnverifiedLink);
    for (dark, before) in DARKS.iter().zip(originals) {
        assert_eq!(digest(&world.calibration_file(dark)), before, "no original changed");
    }
    assert!(fs::symlink_metadata(world.view().join(&replaced)).unwrap().is_file());
}

#[tokio::test]
async fn cancel_keeps_the_old_view() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let control = Recorder::default();
    control.cancel.store(true, Ordering::SeqCst);
    let preview = world.preview().await;
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled));
    assert_eq!(World::tree(&world.view()), before);
    assert!(!world.building().exists() && !world.previous().exists());
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

#[tokio::test]
async fn one_operation_runs_per_project() {
    let world = world(ViewMode::Symlinks).await;
    let running = uuid::Uuid::new_v4();
    world
        .sql(
            "INSERT INTO project_operations (id, project_id, kind, state, reserved_at) \
             VALUES (?1, ?2, 'copy_to_output', 'active', ?3)",
            &[&running.to_string(), &world.project.to_string(), apply_support::AT],
        )
        .await;
    let preview = world.preview().await;
    assert!(preview.blockers.contains(&ApplyBlocker::OperationRunning {
        operation_id: running,
        kind: ProjectOperationKind::CopyToOutput
    }));
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(
        matches!(refused, LibraryError::InvalidInput(ref message) if message.contains(&running.to_string()))
    );
}

async fn interrupted_at(world: &World, phase: ApplyPhase) -> ApplyReport {
    let control = Recorder::default();
    *control.stop_at.lock().unwrap() = Some(phase);
    let preview = world.preview().await;
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(report.outcome, None, "stopped at {phase:?}");
    report
}

#[tokio::test]
async fn a_restart_after_the_old_view_moved_restores_it() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let report = interrupted_at(&world, ApplyPhase::OldMoved).await;
    assert!(!world.view().exists() && world.previous().exists());

    world.reopen().await;
    assert_eq!(World::tree(&world.view()), before);
    assert!(!world.previous().exists());
    let journal = world.journal(report.operation_id).await;
    assert_eq!(journal.outcome, Some(ApplyOutcome::Failed));
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

#[tokio::test]
async fn a_restart_after_a_move_the_journal_missed_restores_the_old_view() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let report = interrupted_at(&world, ApplyPhase::BuildVerified).await;
    fs::rename(world.view(), world.previous()).unwrap();

    world.reopen().await;
    assert_eq!(World::tree(&world.view()), before);
    assert_eq!(world.journal(report.operation_id).await.outcome, Some(ApplyOutcome::Failed));
}

#[tokio::test]
async fn a_restart_after_the_install_finishes_the_apply() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let report = interrupted_at(&world, ApplyPhase::NewInstalled).await;
    assert!(world.view().exists() && world.previous().exists());

    world.reopen().await;
    let journal = world.journal(report.operation_id).await;
    assert_eq!(journal.outcome, Some(ApplyOutcome::Applied));
    assert_eq!(journal.settled_from, Some(ApplyPhase::RetiringPrevious));
    assert!(!world.previous().exists(), "the verified old copies were retired");
    assert_eq!(World::tree(&world.view()).len(), 10, "4 lights, 4 flats, 2 darks");
}

#[tokio::test]
async fn a_failed_build_keeps_the_current_view_and_its_building_folder_for_retry() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let preview = world.preview().await;
    // The original changes after the sheet, before its snapshot.
    let ha = world.light(HA[0]);
    let original = fs::read(&ha).unwrap();
    let mut changed = original.clone();
    changed[100] ^= 1;
    let modified = fs::metadata(&ha).unwrap().modified().unwrap();
    fs::write(&ha, &changed).unwrap();
    fs::File::options().write(true).open(&ha).unwrap().set_modified(modified).unwrap();
    let report = world.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].reason.code, ReasonCode::SourceDrift);
    assert_eq!(World::tree(&world.view()), before, "the current View stays as it was");

    fs::write(&ha, &original).unwrap();
    fs::File::options().write(true).open(&ha).unwrap().set_modified(modified).unwrap();
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

/// Makes the originals unreadable once the build has begun, after their
/// snapshots passed, so placing each copy meets a file that was readable.
#[cfg(unix)]
struct UnreadableMidBuild(Vec<PathBuf>);

#[cfg(unix)]
impl ApplyControl for UnreadableMidBuild {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::Building {
            for path in &self.0 {
                set_mode(path, 0o000);
            }
        }
        false
    }
}

/// PREP-AC-05: three inputs that become unreadable during the build are all
/// named in the Failed report, `View (building)/` is kept for Retry, and the
/// current View and the sources are as they were.
// chmod makes the originals unreadable; Windows files have no mode bits.
#[cfg(unix)]
#[tokio::test]
async fn three_inputs_unreadable_mid_build_are_all_named_and_the_build_is_kept() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let preview = world.preview().await;
    let blocked = vec![world.light(HA[0]), world.light(HA[1]), world.light(OIII[0])];
    let control = UnreadableMidBuild(blocked.clone());
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    for path in &blocked {
        set_mode(path, 0o644);
    }
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
    assert_eq!(report.stop, Some(ApplyStop::EntryNotPlaced), "{report:#?}");
    assert_eq!(report.failures.len(), 3, "{report:#?}");
    assert!(world.building().exists(), "the build stays for Retry");
    assert_eq!(World::tree(&world.view()), before, "the current View stays as it was");

    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

/// PREP-AC-05: when the snapshot of three originals fails, all three are
/// named and `View (building)/` still exists for Retry.
// chmod makes the originals unreadable; Windows files have no mode bits.
#[cfg(unix)]
#[tokio::test]
async fn three_originals_unreadable_at_the_snapshot_are_named_and_the_build_is_kept() {
    struct AtStart(Vec<PathBuf>);
    impl ApplyControl for AtStart {
        fn interrupted(&self, phase: ApplyPhase) -> bool {
            if phase == ApplyPhase::Reserved {
                for path in &self.0 {
                    set_mode(path, 0o000);
                }
            }
            false
        }
    }
    let world = world(ViewMode::Copies).await;
    let preview = world.preview().await;
    let blocked = vec![world.light(HA[0]), world.light(HA[1]), world.light(OIII[0])];
    let control = AtStart(blocked.clone());
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    for path in &blocked {
        set_mode(path, 0o644);
    }
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
    assert_eq!(report.stop, Some(ApplyStop::OriginalsUnverified { count: 3 }), "{report:#?}");
    assert_eq!(report.failures.len(), 3, "{report:#?}");
    assert!(world.building().exists(), "the build stays for Retry");
    assert!(!world.view().exists());

    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

// ── Corrected values as isolated patched copies ──────────────────────────────

/// The entry the View places for the light at `relative`.
fn placed(world: &World, relative: &str) -> PathBuf {
    let name = Path::new(relative).file_name().unwrap().to_string_lossy().into_owned();
    let found = World::tree(&world.view());
    let entry = found.iter().find(|path| path.ends_with(&format!("/{name}")));
    world.view().join(entry.unwrap_or_else(|| panic!("{name} is not in {found:#?}")))
}

/// What `PlateVault`'s FITS reader returns for the file at `path`.
fn read_fits(path: &Path) -> metadata_core::RawFileMetadata {
    metadata_fits::FitsExtractor.extract(path).unwrap().unwrap()
}

/// The primary header's cards up to `END`, trailing blanks trimmed.
fn cards(path: &Path) -> Vec<String> {
    fs::read(path)
        .unwrap()
        .chunks(80)
        .map(|card| String::from_utf8_lossy(card).trim_end().to_owned())
        .take_while(|card| card != "END")
        .collect()
}

/// The value field of the fixed-format `keyword` card, trimmed.
fn value(path: &Path, keyword: &str) -> Option<String> {
    cards(path).into_iter().find_map(|card| {
        let name = card.get(..8).unwrap_or(card.as_str()).trim_end();
        (name == keyword && card.get(8..10) == Some("= "))
            .then(|| card[10..].split('/').next().unwrap_or_default().trim().to_owned())
    })
}

/// PREP-FR-03, PREP-FR-20, PREP-AC-06, PREP-AC-39; J23 S11, SC7 and SC8
/// (D-W122, provisional D-W123): in a Copies View each held frame with a
/// recorded correction is an isolated patched copy whose cards carry the
/// corrected values and `PlateVault`'s FITS reader returns them; its present
/// aliases, its HIERARCH `TELESCOPE` among them, are overwritten in their
/// own units, an absent alias isn't added, and the original keeps its
/// bytes. The report reads "2 corrected values written to 2 patched copies"
/// and claims nothing about what a tool reads.
#[tokio::test]
async fn corrected_frames_reach_a_copies_view_as_isolated_patched_copies() {
    let world = corrected(ViewMode::Copies).await;
    let originals = [world.light(SEP24), world.light(SEP28)];
    let before: Vec<String> = originals.iter().map(|path| digest(path)).collect();

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let wire = serde_json::to_value(&report).unwrap();
    assert_eq!(wire["correctedValues"], json!(2), "24 Sep's Target, 28 Sep's rig: {wire:#}");
    assert_eq!(wire["patchedCopies"], json!(2), "{wire:#}");

    let sep24 = placed(&world, SEP24);
    assert_eq!(read_fits(&sep24).object.as_deref(), Some("NGC 7000"));
    assert_eq!(value(&sep24, "OBJECT").as_deref(), Some("'NGC 7000'"));
    assert_eq!(read_fits(&originals[0]).object, None, "the original still lacks OBJECT");

    let sep28 = placed(&world, SEP28);
    let read = read_fits(&sep28);
    assert_eq!(read.telescop.as_deref(), Some("RedCat 51"));
    assert_eq!(read.instrume.as_deref(), Some("ZWO ASI2600MM Pro"));
    assert_eq!(read.focal_length_mm, Some(250.0));
    assert_eq!(value(&sep28, "FOCAL").as_deref(), Some("250.0"), "Siril FOCAL is in mm");
    assert_eq!(value(&sep28, "FLENGTH").as_deref(), Some("0.25"), "Siril FLENGTH is in m");
    assert_eq!(value(&sep28, "DETECTOR").as_deref(), Some("'ZWO ASI2600MM Pro'"));
    assert_eq!(value(&sep28, "EXPOSURE").as_deref(), Some("300.0"), "uncorrected");
    assert_eq!(value(&sep28, "TARGET"), None, "an absent alias is never added");
    let hierarch = |path: &Path| -> Vec<String> {
        cards(path).into_iter().filter(|card| card.starts_with("HIERARCH")).collect()
    };
    assert_eq!(hierarch(&sep28), ["HIERARCH TELESCOPE = 'RedCat 51'"]);
    assert_eq!(hierarch(&sep24), Vec::<String>::new(), "no HIERARCH card is added");

    for ((copy, original), digested) in [&sep24, &sep28].into_iter().zip(&originals).zip(&before) {
        assert_eq!(&digest(original), digested, "the original keeps its bytes");
        let (copied, source) = (fs::read(copy).unwrap(), fs::read(original).unwrap());
        assert_ne!(copied, source, "{} carries the corrected cards", copy.display());
        assert_eq!(copied.len(), source.len());
        assert_eq!(copied[2880..], source[2880..], "only the header differs");
        assert!(fs::symlink_metadata(copy).unwrap().is_file(), "a patched copy is never a link");
        assert_eq!(hard_links(copy), 1, "never a hard link");
        assert_ne!(file_node(copy), file_node(original));
    }

    // Every other entry is a byte-for-byte copy of its original.
    let sources: BTreeSet<String> = [&world.captures, &world.calibration]
        .into_iter()
        .map(|location| location.path.to_path_buf().unwrap())
        .flat_map(|root| World::tree(&root).into_iter().map(move |file| digest(&root.join(file))))
        .collect();
    let tree = World::tree(&world.view());
    let patched: Vec<&String> =
        tree.iter().filter(|entry| !sources.contains(&digest(&world.view().join(entry)))).collect();
    assert_eq!(patched.len(), 2, "only the corrected frames are patched: {patched:#?}");
}

/// J23 S10 (PREP-FR-03): before Apply the sheet lists each corrected value
/// the new View's patched copies will carry, with its session, field,
/// header value and corrected value; Apply then reports exactly that list.
#[tokio::test]
async fn the_sheet_lists_the_corrected_values_apply_then_reports() {
    let world = corrected(ViewMode::Copies).await;
    let sheet = world.preview().await;
    let fields: Vec<(&str, Option<&str>, Option<&str>)> = sheet
        .corrected
        .iter()
        .map(|value| (value.field.as_str(), value.header.as_deref(), value.corrected.as_deref()))
        .collect();
    assert_eq!(
        fields,
        [("object", None, Some("NGC 7000")), ("equipment", None, Some("RedCat 51")),],
        "24 Sep's Target and 28 Sep's rig, each \"–\" at ingestion (J19 S10): {sheet:#?}"
    );
    assert!(sheet
        .corrected
        .iter()
        .all(|value| value.session_id.is_some() && value.night.is_some()));
    assert_ne!(sheet.corrected[0].session_id, sheet.corrected[1].session_id, "two sessions");

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.corrected, sheet.corrected, "the sheet and the report never disagree");
    assert_eq!(report.corrected_values, 2);
}

/// J23 S10: two frames of one held session corrected to different targets
/// list both values, never only the first frame's.
#[tokio::test]
async fn the_sheet_lists_each_distinct_corrected_value_of_a_session() {
    let world = catalogued(ViewMode::Copies).await;
    let (first, metadata, bytes) = sep24_frame();
    let second = first.replace("_001", "_002");
    let mut other = bytes.clone();
    *other.last_mut().unwrap() ^= 1;
    world
        .add_lights(&[(first.clone(), metadata.clone(), bytes), (second.clone(), metadata, other)])
        .await;
    world.correct(&first, &[("object", json!("NGC 7000"))]).await;
    world.correct(&second, &[("object", json!("M 31"))]).await;
    world.hold(&first).await;
    let sheet = world.preview().await;
    assert_eq!(sheet.blockers, [], "{sheet:#?}");
    let mut targets: Vec<Option<&str>> =
        sheet.corrected.iter().map(|value| value.corrected.as_deref()).collect();
    targets.sort_unstable();
    assert_eq!(targets, [Some("M 31"), Some("NGC 7000")], "{sheet:#?}");
    assert!(sheet.corrected.iter().all(|value| value.field == "object"));
}

/// PREP-FR-03 with PREP-FR-06: a further correction on a held session reaches
/// the View at the next Apply, whose fresh patched copy replaces the old one;
/// the sheet doesn't list the untouched old copy as changed, it leaves
/// `View (previous)/` as a copy `PlateVault` placed, and the original never
/// changes.
#[tokio::test]
async fn a_reapply_after_a_further_correction_replaces_the_patched_copy() {
    let world = corrected(ViewMode::Copies).await;
    let original = digest(&world.light(SEP24));
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    assert_eq!(read_fits(&placed(&world, SEP24)).object.as_deref(), Some("NGC 7000"));

    world.correct(SEP24, &[("object", json!("North America Nebula"))]).await;
    // A tool opens the patched copy for writing, changes nothing but its
    // modification time and closes it, so the sheet reads its bytes. (A file
    // still open in View holds the swap on Windows: PREP-FR-18's wait.)
    let touched = fs::File::options().write(true).open(placed(&world, SEP24)).unwrap();
    touched.set_modified(std::time::SystemTime::now()).unwrap();
    drop(touched);
    let sheet = world.preview().await;
    assert_eq!(sheet.changed_copies, Vec::<NativePath>::new(), "{sheet:#?}");
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.leftovers.is_empty(), "the old patched copy was retired: {report:#?}");
    assert!(!world.previous().exists());
    assert_eq!(read_fits(&placed(&world, SEP24)).object.as_deref(), Some("North America Nebula"));
    assert_eq!(read_fits(&placed(&world, SEP28)).telescop.as_deref(), Some("RedCat 51"));
    assert_eq!(digest(&world.light(SEP24)), original);
    assert_eq!(read_fits(&world.light(SEP24)).object, None);
}

/// Cancels once the build is verified, before the swap.
#[derive(Default)]
struct CancelAfterBuild(AtomicBool);

impl ApplyControl for CancelAfterBuild {
    fn canceled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::BuildVerified {
            self.0.store(true, Ordering::SeqCst);
        }
        false
    }
}

/// PREP-FR-09: Cancel keeps the old View with its patched copy, and the
/// canceled build's patched copies are cleared as its own.
#[tokio::test]
async fn cancel_keeps_the_old_patched_view_and_clears_the_new_patched_copies() {
    let world = corrected(ViewMode::Copies).await;
    world.apply().await;
    let kept = digest(&placed(&world, SEP24));
    world.correct(SEP24, &[("object", json!("North America Nebula"))]).await;
    let preview = world.preview().await;
    let control = CancelAfterBuild::default();
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled), "{report:#?}");
    assert!(!world.building().exists(), "{:#?}", World::tree(&world.building()));
    assert_eq!(digest(&placed(&world, SEP24)), kept);
    assert_eq!(read_fits(&placed(&world, SEP24)).object.as_deref(), Some("NGC 7000"));
}

/// The corrected XISF light of the tests below.
const XISF: &str = "2026-10-12/J23_Light_001.xisf";

/// An XISF light holding `FILTER = 'Ha'` with its image data and, when
/// `thumbnail`, a thumbnail's data block after it.
fn xisf_light(thumbnail: bool) -> Vec<u8> {
    let body = "<FITSKeyword name=\"FILTER\" value=\"'Ha'\" comment=\"\"/>";
    apply_support::xisf_frame(Some(body), &[9_u8; 16], thumbnail.then_some([5_u8; 4].as_slice()))
}

/// PREP-AC-05 and the partial copies an interruption leaves: an Apply
/// stopped after its build leaves its FITS and XISF patched copies in
/// `View (building)/`, and one killed mid-write a partial copy and the file
/// `xisf-header` writes beside one; the restart settles it Failed and the
/// next Apply clears them all as its own and succeeds.
#[tokio::test]
async fn the_next_apply_clears_what_an_interrupted_build_left() {
    let mut world = catalogued(ViewMode::Copies).await;
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[sep24_frame(), (XISF.to_owned(), metadata, xisf_light(true))]).await;
    world.correct(SEP24, &[("object", json!("NGC 7000"))]).await;
    world.correct(XISF, &[("object", json!("NGC 7000"))]).await;
    world.hold(HA[0]).await;
    let report = interrupted_at(&world, ApplyPhase::BuildVerified).await;
    let built = World::tree(&world.building());
    let xisf = built.iter().find(|path| path.ends_with("J23_Light_001.xisf")).unwrap();
    let night = world.building().join(xisf).parent().unwrap().to_path_buf();
    let partial = format!(".pv-{}-99-a1b2c3.partial", report.operation_id.simple());
    fs::write(night.join(&partial), b"SIMPLE  =                    T half a copy").unwrap();
    fs::write(night.join(format!(".{partial}.tmp-4242")), b"XISF0100 half an edit").unwrap();
    world.reopen().await;
    assert_eq!(world.journal(report.operation_id).await.outcome, Some(ApplyOutcome::Failed));
    assert!(world.building().exists(), "the failed build stays for Retry");

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(!world.building().exists());
    assert_eq!(read_fits(&placed(&world, SEP24)).object.as_deref(), Some("NGC 7000"));
    let read = metadata_xisf::XisfExtractor.extract(&placed(&world, XISF)).unwrap().unwrap();
    assert_eq!(read.object.as_deref(), Some("NGC 7000"));
}

/// zx3l2: where the volume has no no-replace rename a partial copy is
/// installed as a verified copy under its entry's name, so an interruption
/// before the partial is unlinked leaves it moved aside under a hidden
/// name beside the copy ([`closed_before_the_source_unlink`]). Beside a
/// patched copy it matches no snapshot nor planned path, yet the copy holds
/// its bytes and time: the next Apply removes it as its own, and
/// `View (building)/` goes.
// Windows always installs by MoveFileExW rename, so it never leaves a
// partial aside (`transfer::remove_aside_of_copy`).
#[cfg(unix)]
#[tokio::test]
async fn the_next_apply_clears_a_partial_an_interrupted_copy_left_aside() {
    let mut world = catalogued(ViewMode::Copies).await;
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[sep24_frame(), (XISF.to_owned(), metadata, xisf_light(true))]).await;
    world.correct(SEP24, &[("object", json!("NGC 7000"))]).await;
    world.correct(XISF, &[("object", json!("NGC 7000"))]).await;
    world.hold(HA[0]).await;
    let report = interrupted_at(&world, ApplyPhase::BuildVerified).await;
    let built = World::tree(&world.building());
    let xisf = built.iter().find(|path| path.ends_with("J23_Light_001.xisf")).unwrap();
    let copy = world.building().join(xisf);
    let partial = format!(".pv-{}-1-a1b2c3.partial", report.operation_id.simple());
    let aside = closed_before_the_source_unlink(&copy.with_file_name(partial), &copy);
    world.reopen().await;
    assert_eq!(world.journal(report.operation_id).await.outcome, Some(ApplyOutcome::Failed));

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(!aside.exists() && !world.building().exists());
    let read = metadata_xisf::XisfExtractor.extract(&placed(&world, XISF)).unwrap().unwrap();
    assert_eq!(read.object.as_deref(), Some("NGC 7000"));
}

/// The `correction_undeliverable` blockers of a sheet, by original path.
fn undeliverable(preview: &ApplyPreview) -> Vec<(Value, Value, Value)> {
    let blockers = serde_json::to_value(&preview.blockers).unwrap();
    blockers
        .as_array()
        .unwrap()
        .iter()
        .filter(|blocker| blocker["blocker"] == "correction_undeliverable")
        .map(|blocker| {
            (blocker["path"].clone(), blocker["field"].clone(), blocker["refusal"].clone())
        })
        .collect()
}

/// Nothing was built: no `View/` and no `View (building)/`.
fn nothing_built(world: &World) {
    assert!(!world.view().exists() && !world.building().exists(), "nothing was built");
}

/// The generic application profile `evidence` describes.
fn generic_profile(evidence: CapabilityEvidence) -> ProfileInput {
    ProfileInput {
        name: "Generic".into(),
        kind: ProfileKind::Generic,
        executable: None,
        args: Vec::new(),
        capability_evidence: evidence,
    }
}

/// PREP-AC-11 (owner ruling 2026-12-18): Apply reads the profile the Project
/// names, and none refuses a Symlinks View, whatever input behaviour it
/// records. The mode stays Symlinks.
#[tokio::test]
async fn a_symlinks_apply_takes_a_profile_whose_input_behaviour_is_unknown() {
    let world = world(ViewMode::Symlinks).await;
    let unknown = generic_profile(CapabilityEvidence::default());
    let profile = world.catalog().create_profile(&unknown).await.unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;

    assert_eq!(world.preview().await.blockers, []);
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    assert_eq!(world.preview().await.mode, ViewMode::Symlinks, "the mode never changes");
}

/// D-W123 owner decisions and the FITS limits: a corrected value no patched
/// copy can carry refuses Apply before anything is built, so the source
/// value never reaches the tool. Recording such a value is refused too, so
/// these were recorded below that check. An image in an extension refuses
/// even where the primary header holds the keyword, and a HIERARCH alias
/// in a spelling the header crate can't address refuses rather than keep
/// the old value. The sheet names each frame and field; Apply's coded
/// error names the session, one frame and its field, in no English.
#[tokio::test]
async fn a_correction_no_patched_copy_can_carry_refuses_apply_before_building() {
    let world = catalogued(ViewMode::Copies).await;
    let long = "NGC 7000 ".repeat(8);
    let hierarch = frame("Hierarch", true, &["HIERARCH Telescope = 'RedCat 51'"]);
    let ascii = frame("Ascii", true, &[]);
    let too_long = frame("Long", true, &[]);
    let extension = frame("Extension", false, &["OBJECT  = 'M 31'"]);
    let closed = apply_support::xisf_frame(None, &[9_u8; 16], None);
    let cases: [(&str, Vec<u8>, &str, &str, &str); 5] = [
        ("2026-10-12/J23_Ascii.fits", ascii, "object", "Hα NGC 7000", "not_printable_ascii"),
        ("2026-10-12/J23_Long.fits", too_long, "object", &long, "too_long"),
        ("2026-10-12/J23_Extension.fits", extension, "object", "NGC 7000", "image_in_extension"),
        ("2026-10-12/J23_Hierarch.fits", hierarch, "telescope", "Samyang 135", "hierarch_alias"),
        ("2026-10-12/J23_Closed.xisf", closed, "object", "NGC 7000", "xisf_layout"),
    ];
    let frames: Vec<(String, CaptureMetadata, Vec<u8>)> = cases
        .iter()
        .map(|(relative, bytes, _, _, _)| {
            let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
            ((*relative).to_owned(), metadata, bytes.clone())
        })
        .collect();
    world.add_lights(&frames).await;
    for (relative, _, field, value, _) in &cases {
        world.correct(relative, &[(*field, json!(value))]).await;
    }
    let session = world.hold(HA[0]).await;
    let path = |relative: &str| serde_json::to_value(NativePath::from_path(&world.light(relative)));

    let preview = world.preview().await;
    let mut named = undeliverable(&preview);
    named.sort_by_key(|(path, _, _)| path.to_string());
    let mut expected: Vec<(Value, Value, Value)> = cases
        .iter()
        .map(|(relative, _, field, _, refusal)| {
            (path(relative).unwrap(), json!(field), json!(refusal))
        })
        .collect();
    expected.sort_by_key(|(path, _, _)| path.to_string());
    assert_eq!(named, expected, "{:#?}", preview.blockers);

    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert_eq!(refused.code().as_str(), "correction_unpatchable", "{refused}");
    let response = serde_json::to_value(refused.response(None, None)).unwrap();
    assert_eq!(response["identity"], json!(session), "{response:#}");
    assert!(
        expected.iter().any(|(path, field, refusal)| response["scope"] == *path
            && response["correction"]["field"] == *field
            && response["correction"]["refusal"] == *refusal),
        "{response:#}"
    );
    assert!(!response.to_string().contains("can't"), "no English crosses IPC: {response}");
    nothing_built(&world);
}

/// The reviewed expectation of recording a correction for `asset`.
fn expected(asset: &Asset) -> [ExpectedAsset; 1] {
    [ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    }]
}

/// The coded refusals of recording `corrections` for one frame: at the
/// preview, naming the frame, and at the confirm of the same plan
/// previewed below that check. Each carries the refused field and why.
async fn refused_at_entry(
    world: &World,
    expected: &[ExpectedAsset],
    corrections: &[CorrectionInput],
) -> [Value; 2] {
    let refused = world.library.preview_correction(expected, corrections).await.unwrap_err();
    assert_eq!(refused.code().as_str(), "correction_unpatchable", "{refused}");
    let previewed = serde_json::to_value(refused.response(None, None)).unwrap();
    assert_eq!(previewed["identity"], json!(corrections[0].asset_id), "{previewed:#}");
    let preview = world
        .catalog()
        .preview_correction(expected, corrections, apply_support::group_by_night)
        .await
        .unwrap();
    let confirmed = world.library.confirm_correction(preview.id, expected).await;
    let Err(refused) = confirmed else { panic!("the confirm takes {corrections:?}") };
    let confirmed = serde_json::to_value(refused.response(None, None)).unwrap();
    [previewed["correction"].clone(), confirmed["correction"].clone()]
}

/// Owner decisions (D-W123, LIB-FR-20): a correction no patched copy can
/// deliver, a value FITS can't hold or a field no header keyword carries,
/// is refused where it is recorded, at the preview and again at the
/// confirm, with a coded error naming the frame and field, and nothing is
/// recorded. The framing label is no header correction and is taken.
#[tokio::test]
async fn recording_a_correction_no_patched_copy_can_deliver_is_refused() {
    let world = catalogued(ViewMode::Copies).await;
    let asset = world.asset_at(&world.captures, HA[0]).await;
    let correction = |field: &str, value: Value| {
        [CorrectionInput { asset_id: asset.id, field: field.into(), value }]
    };
    for (field, value, refusal) in [
        ("object", json!("Hα"), "not_printable_ascii"),
        ("dateObs", json!("2026-10-12T20:00:00"), "no_keyword"),
        ("readoutMode", json!("High Gain"), "no_keyword"),
    ] {
        let refused = json!({ "field": field, "refusal": refusal });
        let found = refused_at_entry(&world, &expected(&asset), &correction(field, value)).await;
        assert_eq!(found, [refused.clone(), refused]);
    }
    assert_eq!(world.asset_at(&world.captures, HA[0]).await, asset, "nothing was recorded");
    let framing = correction(platevault_core::FRAMING_LABEL_FIELD, json!("Ha 2"));
    assert!(world.library.preview_correction(&expected(&asset), &framing).await.is_ok());
}

/// Owner decision 2026-10-19: clearing a value the frame's header holds
/// is refused where it is recorded, at the preview and again at the
/// confirm, as no header card holds an empty value, and nothing is
/// recorded. Clearing a field the header lacks undoes an earlier
/// correction and is taken.
#[tokio::test]
async fn clearing_a_value_the_header_holds_is_refused_and_undoing_a_correction_is_taken() {
    let world = catalogued(ViewMode::Copies).await;
    world.correct(HA[0], &[("object", json!("NGC 7000"))]).await;
    let asset = world.asset_at(&world.captures, HA[0]).await;
    assert_eq!(asset.observed.filter.as_deref(), Some("Ha"));
    assert_eq!(asset.observed.object, None);
    let cleared = |field: &str| {
        [CorrectionInput { asset_id: asset.id, field: field.into(), value: Value::Null }]
    };

    let refused = json!({ "field": "filter", "refusal": "no_value" });
    let found = refused_at_entry(&world, &expected(&asset), &cleared("filter")).await;
    assert_eq!(found, [refused.clone(), refused]);
    assert_eq!(world.asset_at(&world.captures, HA[0]).await, asset, "nothing was recorded");

    let preview =
        world.library.preview_correction(&expected(&asset), &cleared("object")).await.unwrap();
    world.library.confirm_correction(preview.id, &expected(&asset)).await.unwrap();
    let undone = world.asset_at(&world.captures, HA[0]).await;
    assert_eq!(undone.effective.object, None, "the correction is undone");
}

/// A HIERARCH alias leaves its value less room than a card on its own:
/// beside `HIERARCH TELESCOPE` a telescope value fits 57 characters, as
/// the FITS patcher works it out. A 60-character one is refused where it
/// is recorded, at the preview and again at the confirm, rather than at
/// Apply; on a frame without the alias it is taken.
#[tokio::test]
async fn a_value_longer_than_its_hierarch_alias_holds_is_refused_where_it_is_recorded() {
    let world = catalogued(ViewMode::Copies).await;
    let relative = "2026-10-12/J23_Hierarch_Light_001.fits";
    let alias = "HIERARCH TELESCOPE = 'Samyang 135'";
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[(relative.to_owned(), metadata, frame(relative, true, &[alias]))]).await;
    let rig = "William Optics RedCat 51 WIFD 250 mm f/4.9 with 0.8x reducer";
    assert_eq!(rig.len(), 60);
    let telescope = |asset: &Asset| {
        [CorrectionInput { asset_id: asset.id, field: "telescope".into(), value: json!(rig) }]
    };

    let aliased = world.asset_at(&world.captures, relative).await;
    let refused = json!({ "field": "telescope", "refusal": "too_long" });
    let found = refused_at_entry(&world, &expected(&aliased), &telescope(&aliased)).await;
    assert_eq!(found, [refused.clone(), refused]);

    let plain = world.asset_at(&world.captures, HA[0]).await;
    assert!(world.library.preview_correction(&expected(&plain), &telescope(&plain)).await.is_ok());
}

/// A correction is reverted by entering the header's own value, which is
/// taken at the preview and the confirm even where that value breaks an
/// entry rule: here the UTF-8 OBJECT an XISF header holds, which FITS
/// can't. The frame reads its header value again.
#[tokio::test]
async fn reverting_to_the_header_value_is_taken_where_the_value_breaks_an_entry_rule() {
    let world = catalogued(ViewMode::Copies).await;
    let relative = "2026-10-12/J23_Coeur_Light_001.xisf";
    let coeur = "Cœur NGC 7000";
    let body = format!("<FITSKeyword name=\"OBJECT\" value=\"'{coeur}'\" comment=\"\"/>");
    let bytes = apply_support::xisf_frame(Some(body.as_str()), &[9_u8; 16], None);
    let metadata = CaptureMetadata {
        object: Some(coeur.into()),
        ..meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12")
    };
    world.add_lights(&[(relative.to_owned(), metadata, bytes)]).await;
    world.correct(relative, &[("object", json!("NGC 7000"))]).await;
    let corrected = world.asset_at(&world.captures, relative).await;
    assert_eq!(corrected.effective.object.as_deref(), Some("NGC 7000"));

    let object = |value: &str| {
        [CorrectionInput { asset_id: corrected.id, field: "object".into(), value: json!(value) }]
    };
    let refused = json!({ "field": "object", "refusal": "not_printable_ascii" });
    let found = refused_at_entry(&world, &expected(&corrected), &object("Cœur")).await;
    assert_eq!(found, [refused.clone(), refused], "another UTF-8 value is refused");

    let preview =
        world.library.preview_correction(&expected(&corrected), &object(coeur)).await.unwrap();
    world.library.confirm_correction(preview.id, &expected(&corrected)).await.unwrap();
    let reverted = world.asset_at(&world.captures, relative).await;
    assert_eq!(reverted.effective.object.as_deref(), Some(coeur), "the correction is reverted");
    assert_eq!(reverted.effective, reverted.observed);
}

/// The corrected frames are loaded as one batch for preview and confirm, and
/// a successful in-process preview lets confirm reuse its header findings.
#[tokio::test]
async fn correction_entry_checks_batch_frames_and_reuse_preview_header_results() {
    let world = catalogued(ViewMode::Copies).await;
    let first = world.asset_at(&world.captures, HA[0]).await;
    let second = world.asset_at(&world.captures, HA[1]).await;
    let expected = [expected(&first)[0].clone(), expected(&second)[0].clone()];
    let corrections = [
        CorrectionInput { asset_id: first.id, field: "object".into(), value: json!("NGC 7000") },
        CorrectionInput { asset_id: second.id, field: "object".into(), value: json!("M 31") },
    ];
    let preview = world.library.preview_correction(&expected, &corrections).await.unwrap();
    world.library.confirm_correction(preview.id, &expected).await.unwrap();
}

#[tokio::test]
async fn a_correction_of_a_frame_the_expectations_do_not_name_is_invalid_input() {
    let world = catalogued(ViewMode::Copies).await;
    let (named, other) = (
        world.asset_at(&world.captures, HA[0]).await,
        world.asset_at(&world.captures, HA[1]).await,
    );
    assert_eq!(other.observed.filter.as_deref(), Some("Ha"));
    for asset_id in [other.id, uuid::Uuid::new_v4()] {
        let cleared = [CorrectionInput { asset_id, field: "filter".into(), value: Value::Null }];
        let refused =
            world.library.preview_correction(&expected(&named), &cleared).await.unwrap_err();
        assert_eq!(refused.code().as_str(), "invalid_input", "{refused}");
    }
    assert_eq!(world.asset_at(&world.captures, HA[1]).await, other, "nothing was recorded");
}

/// A card's comment never refuses a value that fits a card on its own:
/// NINA's `OBJECT` comment leaves 35 characters, and "Heart and Soul
/// Nebulae (IC 1805 / IC 1848)" reaches the patched copy in one card, its
/// comment cut to the room left.
#[tokio::test]
async fn a_value_longer_than_the_room_a_card_comment_leaves_reaches_the_copy() {
    let world = catalogued(ViewMode::Copies).await;
    let relative = "2026-10-12/J23_NINA_Light_001.fits";
    let nina = "OBJECT  = 'IC 1805'            / Name of the object of interest";
    let metadata = CaptureMetadata {
        object: Some("IC 1805".into()),
        ..meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12")
    };
    world.add_lights(&[(relative.to_owned(), metadata, frame(relative, true, &[nina]))]).await;
    let heart = "Heart and Soul Nebulae (IC 1805 / IC 1848)";
    world.correct(relative, &[("object", json!(heart))]).await;
    world.hold(HA[0]).await;

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let copy = placed(&world, relative);
    assert_eq!(read_fits(&copy).object.as_deref(), Some(heart));
    let object: Vec<String> =
        cards(&copy).into_iter().filter(|card| card.starts_with("OBJECT")).collect();
    assert_eq!(object, [format!("OBJECT  = '{heart}' / Name of the object of")]);
    assert!(!cards(&copy).iter().any(|card| card.starts_with("CONTINUE")));
}

/// Owner decision (D-W123): a corrected XISF frame is patched too, an
/// Image with a Thumbnail among them. Its copy is a byte copy of the
/// original whose header keywords carry the corrected value, read back by
/// `PlateVault`'s XISF reader, with both data blocks unchanged; its entry
/// is a Copy that records the digest it was proven to hold, and the
/// original keeps its bytes.
#[tokio::test]
async fn a_corrected_xisf_frame_reaches_the_view_as_a_patched_copy() {
    let world = catalogued(ViewMode::Copies).await;
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[(XISF.to_owned(), metadata, xisf_light(true))]).await;
    world.correct(XISF, &[("object", json!("NGC 7000"))]).await;
    world.hold(HA[0]).await;
    let original = digest(&world.light(XISF));

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!((report.corrected_values, report.patched_copies), (1, 1));
    let copy = placed(&world, XISF);
    let read = metadata_xisf::XisfExtractor.extract(&copy).unwrap().unwrap();
    assert_eq!(read.object.as_deref(), Some("NGC 7000"));
    assert_eq!(read.filter.as_deref(), Some("Ha"));
    let blocks: Vec<u8> = [[9_u8; 16].as_slice(), &[5_u8; 4]].concat();
    assert!(fs::read(&copy).unwrap().ends_with(&blocks), "both data blocks are unchanged");
    assert_eq!(digest(&world.light(XISF)), original, "the original keeps its bytes");
    let read = metadata_xisf::XisfExtractor.extract(&world.light(XISF)).unwrap().unwrap();
    assert_eq!(read.object, None);

    let installed = world.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    let entry = installed.entries.iter().find(|entry| !entry.header_patch.is_empty()).unwrap();
    assert_eq!(entry.placement, EntryPlacement::Copy, "a patched copy is never a clone");
    assert_eq!(entry.patched_sha256.as_deref(), Some(digest(&copy).as_str()));
}

/// PREP-FR-04 with PREP-FR-03: a Symlinks View holds symlinks beside the
/// isolated patched copies of its corrected frames, never dropping a
/// correction; the sheet's footprint counts those copies' bytes, and a
/// re-Apply after a further correction replaces the copy and retires the
/// old one as `PlateVault`'s own.
#[tokio::test]
async fn a_symlinks_view_holds_patched_copies_of_its_corrected_frames() {
    let world = corrected(ViewMode::Symlinks).await;
    let preview = world.preview().await;
    let copies =
        preview.entries.iter().filter(|entry| entry.placement == EntryPlacement::Copy).count();
    assert_eq!(copies, 2, "{:#?}", preview.entries);
    let corrected_bytes: u64 = [SEP24, SEP28]
        .iter()
        .map(|relative| fs::metadata(world.light(relative)).unwrap().len())
        .sum();
    assert_eq!(
        preview.footprint,
        ViewFootprint {
            frames: 2,
            bytes: corrected_bytes,
            cloned: 0,
            linked: u64::try_from(preview.entries.len() - 2).unwrap()
        },
        "the footprint counts the patched copies, never as clones"
    );

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.patched_copies, 2);
    assert_eq!(report.footprint, preview.footprint);
    let (sep24, sep28) = (placed(&world, SEP24), placed(&world, SEP28));
    for copy in [&sep24, &sep28] {
        assert!(fs::symlink_metadata(copy).unwrap().is_file(), "{} is a copy", copy.display());
    }
    assert_eq!(read_fits(&sep24).object.as_deref(), Some("NGC 7000"));
    assert_eq!(read_fits(&sep28).telescop.as_deref(), Some("RedCat 51"));
    let links = World::tree(&world.view())
        .into_iter()
        .filter(|entry| !entry.ends_with("J23_24Sep_Light_001.fits"))
        .filter(|entry| !entry.ends_with("J23_28Sep_Light_001.fits"))
        .map(|entry| fs::symlink_metadata(world.view().join(entry)).unwrap())
        .collect::<Vec<_>>();
    assert!(!links.is_empty() && links.iter().all(|link| link.file_type().is_symlink()));

    world.correct(SEP24, &[("object", json!("North America Nebula"))]).await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.leftovers.is_empty(), "the old patched copy was retired: {report:#?}");
    let read = read_fits(&placed(&world, SEP24));
    assert_eq!(read.object.as_deref(), Some("North America Nebula"));
}

/// A corrected input neither FITS nor XISF can't be patched, and PREP-FR-03
/// forbids letting the source value reach the tool: Apply refuses before
/// building, with its own code naming the input.
#[tokio::test]
async fn a_corrected_input_neither_fits_nor_xisf_refuses_apply_naming_it() {
    let world = catalogued(ViewMode::Copies).await;
    let raw = "2026-10-12/J23_Light_001.cr2";
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[(raw.to_owned(), metadata, b"II*\0 J23 raw light".to_vec())]).await;
    world.correct(raw, &[("object", json!("NGC 7000"))]).await;
    let session = world.hold(HA[0]).await;
    let input = serde_json::to_value(NativePath::from_path(&world.light(raw))).unwrap();

    let preview = world.preview().await;
    let named = undeliverable(&preview);
    assert_eq!(named, [(input.clone(), json!("object"), json!("unsupported_format"))]);
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert_eq!(refused.code().as_str(), "correction_format_unpatchable", "{refused}");
    let response = serde_json::to_value(refused.response(None, None)).unwrap();
    assert_eq!(response["identity"], json!(session), "{response:#}");
    assert_eq!(response["scope"], input);
    assert_eq!(
        response["correction"],
        json!({ "field": "object", "refusal": "unsupported_format" })
    );
    nothing_built(&world);
}

/// PREP-FR-04, PREP-AC-25: with the originals and the Project folder on one
/// APFS volume, every Copies entry is a clone, and the sheet says so before
/// the build makes them.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn copies_on_one_clone_capable_volume_are_cloned_in_the_sheet_and_the_report() {
    let world = world(ViewMode::Copies).await;
    let preview = world.preview().await;
    assert_ne!(preview.entries.len(), 0);
    assert!(
        preview.entries.iter().all(|entry| entry.placement == EntryPlacement::Clone),
        "{:#?}",
        preview.entries
    );
    let frames = u64::try_from(preview.entries.len()).unwrap();
    let bytes = preview.entries.iter().map(|entry| entry.size_bytes).sum();
    assert_eq!(
        preview.footprint,
        ViewFootprint { frames, bytes, cloned: frames, linked: 0 },
        "(cloned)"
    );
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.footprint, preview.footprint, "the build cloned what the sheet said");
    let installed = world.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    assert!(installed.entries.iter().all(|entry| entry.placement == EntryPlacement::Clone));
}

/// Text an OS error carries; none of it may reach an Apply response (CT3).
#[cfg(unix)]
fn assert_no_os_text(response: &impl serde::Serialize, sentinel: &Path) {
    let text = serde_json::to_string(response).unwrap();
    for os in ["os error", "Permission denied", "No such file or directory"] {
        assert!(!text.contains(os), "{os:?} reached the response: {text}");
    }
    let sentinel = sentinel.display().to_string();
    assert!(!text.contains(&sentinel), "{sentinel} reached the response: {text}");
}

/// Point the Project's processing location at `parent`.
#[cfg(unix)]
async fn process_in(world: &World, parent: &Path) {
    let parent = serde_json::to_string(&NativePath::from_path(parent)).unwrap();
    world
        .sql(
            "UPDATE projects SET processing_parent = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &parent],
        )
        .await;
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// CT3: an original whose folder can't be searched and a processing
/// location that is gone are blockers that name the path, never the OS
/// error text.
// chmod makes the night folder unsearchable; Windows files have no mode bits.
#[cfg(unix)]
#[tokio::test]
async fn no_blocker_carries_os_error_text() {
    let world = world(ViewMode::Copies).await;
    let night = world.light(HA[0]).parent().unwrap().to_path_buf();
    let gone = world.temp.path().join("SENTINEL-gone/Processing");
    process_in(&world, &gone).await;
    set_mode(&night, 0o000);
    let preview = world.preview().await;
    set_mode(&night, 0o755);
    let tags: Vec<Value> = preview
        .blockers
        .iter()
        .map(|blocker| serde_json::to_value(blocker).unwrap()["blocker"].clone())
        .collect();
    assert!(tags.contains(&json!("original_changed")), "{:#?}", preview.blockers);
    assert!(tags.contains(&json!("processing_location_unavailable")), "{:#?}", preview.blockers);
    assert_no_os_text(&preview.blockers, Path::new("/SENTINEL-unused"));
}

/// Makes the Project folder read-only once the build is verified, so moving
/// the old View aside fails on the OS.
#[cfg(unix)]
struct ReadOnlyAtSwap(PathBuf);

#[cfg(unix)]
impl ApplyControl for ReadOnlyAtSwap {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::BuildVerified {
            set_mode(&self.0, 0o555);
        }
        false
    }
}

/// Makes one original unreadable once Apply has reserved the Project, past
/// the checks, so the snapshot meets a file the sheet found readable.
#[cfg(unix)]
struct UnreadableAtStart(PathBuf);

#[cfg(unix)]
impl ApplyControl for UnreadableAtStart {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::Reserved {
            set_mode(&self.0, 0o000);
        }
        false
    }
}

/// CT3: an original that can't be read when Apply snapshots it is a named
/// failure, and a swap the OS refuses ends Failed; each reports its stop
/// code, and neither the report's failures nor anything else in it carry
/// the OS text or the absolute Project folder (the sentinel) it named.
// chmod makes the original unreadable and the Project folder read-only;
// Windows files have no mode bits.
#[cfg(unix)]
#[tokio::test]
async fn an_apply_the_os_refuses_reports_no_os_text() {
    let world = world(ViewMode::Symlinks).await;
    let sentinel = world.temp.path().join("SENTINEL-9f3c/Processing");
    fs::create_dir_all(&sentinel).unwrap();
    let sentinel = fs::canonicalize(sentinel).unwrap();
    process_in(&world, &sentinel).await;
    let folder = sentinel.join(apply_support::PROJECT);

    let original = world.light(HA[0]);
    let preview = world.preview().await;
    assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
    let unread = world
        .library
        .apply(&World::request(&preview), &UnreadableAtStart(original.clone()))
        .await
        .unwrap();
    set_mode(&original, 0o644);
    assert_eq!(unread.outcome, Some(ApplyOutcome::Failed), "{unread:#?}");
    assert!(!unread.failures.is_empty(), "{unread:#?}");
    let count = u64::try_from(unread.failures.len()).unwrap();
    assert_eq!(unread.stop, Some(ApplyStop::OriginalsUnverified { count }), "{unread:#?}");
    assert_no_os_text(&unread, &folder);

    let first = world.apply().await;
    assert_eq!(first.outcome, Some(ApplyOutcome::Applied), "{first:#?}");
    let preview = world.preview().await;
    let control = ReadOnlyAtSwap(folder.clone());
    let refused = world.library.apply(&World::request(&preview), &control).await;
    set_mode(&folder, 0o755);
    let refused = refused.unwrap();
    assert_eq!(refused.outcome, Some(ApplyOutcome::Failed), "{refused:#?}");
    assert_eq!(refused.stop, Some(ApplyStop::AsideFailed), "{refused:#?}");
    assert_no_os_text(&refused, &folder);
}

/// PREP-FR-09 (astro-plan-wre19.6): starting Apply returns Running with its
/// operation id once the reservation committed, while the build runs on;
/// Cancel by that id reads Running with Cancel requested, never an outcome
/// of its own, and the Apply then settles Canceled with the old View kept,
/// its report durable. A Cancel once it settled reads that report.
#[tokio::test(flavor = "multi_thread")]
async fn a_started_apply_returns_its_id_at_once_and_cancel_settles_it_canceled() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let preview = world.preview().await;
    let (gate, arrived, release) = Gate::at(ApplyPhase::SourcesVerified);

    let started =
        world.library.start_apply(&World::request(&preview), Arc::new(gate)).await.unwrap();
    let ApplyStatus::Running { progress, cancel_requested: false } = started else {
        panic!("not running as it starts: {started:#?}");
    };
    assert_eq!(progress.project_id, world.project);
    assert_eq!(progress.waiting, None);
    let operation = progress.operation_id;
    tokio::task::block_in_place(|| arrived.recv_timeout(PATIENCE)).expect("the build runs on");
    let canceling = world.library.cancel_apply(operation).await.unwrap();
    assert!(
        matches!(canceling, ApplyStatus::Running { cancel_requested: true, .. }),
        "Cancel reports no outcome of its own: {canceling:#?}"
    );
    release.send(()).unwrap();

    let report = world.settled(operation).await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled), "{report:#?}");
    assert_eq!(report.stop, Some(ApplyStop::Canceled), "{report:#?}");
    assert_eq!(World::tree(&world.view()), before, "the old View is unchanged");
    assert!(!world.building().exists());
    let journal = world.journal(operation).await;
    assert_eq!(
        (journal.phase, journal.outcome),
        (ApplyPhase::Settled, Some(ApplyOutcome::Canceled))
    );
    assert_eq!(
        world.library.cancel_apply(operation).await.unwrap(),
        ApplyStatus::Settled { report },
        "a Cancel after it settled changes nothing"
    );
}

/// PREP-FR-09: an Apply `PlateVault` stopped during reads Stopped, never
/// Running, since nothing runs it; after a restart it reads the report the
/// recovery settled it with.
#[tokio::test]
async fn an_apply_nothing_runs_never_reads_running_across_a_restart() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let report = interrupted_at(&world, ApplyPhase::Building).await;
    let operation = report.operation_id;

    let stopped = world.library.apply_status(operation).await.unwrap();
    assert!(
        matches!(&stopped, ApplyStatus::Stopped { progress, error: None }
            if progress.phase == ApplyPhase::Building),
        "{stopped:#?}"
    );
    assert!(matches!(
        world.library.cancel_apply(operation).await.unwrap(),
        ApplyStatus::Stopped { .. }
    ));

    world.reopen().await;
    let ApplyStatus::Settled { report } = world.library.apply_status(operation).await.unwrap()
    else {
        panic!("the restart settles it");
    };
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
    assert_eq!(report.stop, Some(ApplyStop::Interrupted), "{report:#?}");
    let unknown = world.library.apply_status(uuid::Uuid::new_v4()).await.unwrap_err();
    assert_eq!(unknown.code(), LibraryErrorCode::NotFound);
}

/// Another process creates an empty `View/` the moment the old View has
/// moved aside: the install is refused, and so is putting the old View back.
struct TakesView(PathBuf);

impl ApplyControl for TakesView {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::OldMoved {
            fs::create_dir(&self.0).unwrap();
        }
        false
    }
}

/// PREP-FR-09: a started Apply whose run breaks off with an error, here
/// with `View/` left without the old View, reads Stopped with that error,
/// never as if `PlateVault` closed during it, and the next start still
/// restores the old View and settles it.
#[tokio::test(flavor = "multi_thread")]
async fn a_started_apply_that_breaks_off_reads_stopped_with_its_error() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let preview = world.preview().await;

    let started = world
        .library
        .start_apply(&World::request(&preview), Arc::new(TakesView(world.view())))
        .await
        .unwrap();
    let ApplyStatus::Running { progress: began, cancel_requested: false } = started else {
        panic!("not running as it starts: {started:#?}");
    };
    assert_eq!((began.project_id, began.phase), (world.project, ApplyPhase::Reserved));
    let operation = began.operation_id;
    let deadline = std::time::Instant::now() + PATIENCE;
    let stopped = loop {
        match world.library.apply_status(operation).await.unwrap() {
            ApplyStatus::Running { .. } => {}
            status => break status,
        }
        assert!(std::time::Instant::now() < deadline, "Apply {operation} never stopped");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };

    let ApplyStatus::Stopped { progress, error: Some(error) } = &stopped else {
        panic!("it reads Stopped with why: {stopped:#?}");
    };
    assert_eq!(progress.phase, ApplyPhase::OldMoved, "{stopped:#?}");
    assert_eq!(progress.started_at, began.started_at, "it started when it reserved the Project");
    assert_eq!(error.code, LibraryErrorCode::IdentityConflict, "{error:#?}");
    assert_eq!(error.identity, Some(world.project), "{error:#?}");
    assert_eq!(world.library.cancel_apply(operation).await.unwrap(), stopped, "Cancel leaves it");
    assert_eq!(fs::read_dir(world.view()).unwrap().count(), 0, "View/ holds no View");
    assert_eq!(World::tree(&world.previous()), before, "the old View is kept whole");

    fs::remove_dir(world.view()).unwrap();
    world.reopen().await;
    assert_eq!(World::tree(&world.view()), before, "the restart restores the old View");
    let ApplyStatus::Settled { report } = world.library.apply_status(operation).await.unwrap()
    else {
        panic!("the restart settles it");
    };
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
}

/// A Siril master flat in a Results folder, adopted into Calibration.
#[cfg(unix)]
async fn adopted_siril_master_flat(world: &World) -> AdoptedMaster {
    let source_root = world.temp.path().join("Work/Siril");
    fs::create_dir_all(source_root.join("master")).unwrap();
    let source_root = fs::canonicalize(source_root).unwrap();
    let relative = "master/masterFlat_Ha.fit";
    let mut metadata = meta("FLAT", Some("Ha"), 2.0, 100.0, "2026-10-12");
    metadata.stack_count = Some(30);
    let bytes = frame(
        relative,
        true,
        &["IMAGETYP= 'FLAT    '", "FILTER  = 'Ha      '", "STACKCNT=                   30"],
    );
    fs::write(source_root.join(relative), &bytes).unwrap();
    let results = world
        .library
        .register_location(
            NativePath::from_path(&source_root),
            "Siril".into(),
            LocationRole::Results,
        )
        .await
        .unwrap();
    apply_support::scan_files(
        &world.library,
        &results,
        &source_root,
        &[(relative.into(), metadata, bytes)],
    )
    .await;
    let asset = world.asset_at(&results, relative).await;
    fs::create_dir_all(world.calibration.path.to_path_buf().unwrap().join("masters")).unwrap();
    let review = world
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
                relative_path: native("masters/masterFlat_Ha.fit"),
            },
        )
        .await
        .unwrap();
    let adopted = world.library.calibration_adopt(review.id, review.revision).await.unwrap();
    adopted.master.expect("the adoption completed")
}

/// CAL-AC-21: a session the user switched from its master flat to its raw
/// flats gets the raw flats in the next Apply, and the master no longer.
#[cfg(unix)]
#[tokio::test]
async fn switching_a_session_from_its_master_flat_to_raw_flats_places_the_raw_flats_next() {
    let world = catalogued(ViewMode::Symlinks).await;
    let session = world.hold(HA[0]).await;
    let master = Box::pin(adopted_siril_master_flat(&world)).await;
    let reassign = |input: InputRef| {
        let world = &world;
        async move {
            let generation = world
                .catalog()
                .session_calibration(session, InventoryProbe::default())
                .await
                .unwrap()
                .calibration
                .generation;
            world
                .library
                .reassign_calibration(session, InputKind::Flat, input, generation, None)
                .await
        }
    };
    reassign(InputRef::Master { master_id: master.id, revision: master.revision }).await.unwrap();
    world.bump().await;
    let flats = |preview: &ApplyPreview| -> Vec<EntrySource> {
        preview
            .entries
            .iter()
            .filter(|entry| entry.source.calibration_kind() == Some(InputKind::Flat))
            .map(|entry| entry.source)
            .collect()
    };
    let with_master = world.preview().await;
    assert_eq!(
        flats(&with_master),
        [EntrySource::Master {
            kind: InputKind::Flat,
            master_id: master.id,
            revision: master.revision
        }],
        "the master flat"
    );
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));

    let raw = world.session_of(&world.calibration, HA_FLATS[0]).await;
    reassign(InputRef::RawSet { session_id: raw.id, grouping_revision: raw.grouping_revision })
        .await
        .unwrap();
    world.bump().await;
    let with_raw = world.preview().await;
    let placed = flats(&with_raw);
    assert_eq!(placed.len(), HA_FLATS.len(), "{placed:#?}");
    assert!(
        placed.iter().all(|source| matches!(source,
            EntrySource::CalibrationFrame { kind: InputKind::Flat, session_id, .. }
                if *session_id == raw.id)),
        "the raw flats, never the master: {placed:#?}"
    );
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let tree = World::tree(&world.view());
    assert!(!tree.iter().any(|path| path.contains("masterFlat")), "{tree:#?}");
    // Apply placed both raw flats: each is in the View and reads its HA_FLATS source.
    let view = world.view();
    let mut placed_nodes: Vec<_> = tree
        .iter()
        .filter(|path| path.to_lowercase().contains("flat"))
        .map(|path| file_node(&view.join(path)))
        .collect();
    let mut source_nodes: Vec<_> =
        HA_FLATS.iter().map(|path| file_node(&world.calibration_file(path))).collect();
    placed_nodes.sort_unstable();
    source_nodes.sort_unstable();
    assert_eq!(placed_nodes, source_nodes, "both raw flats, each from its source: {tree:#?}");
}

/// PREP-FR-03, PREP-FR-08: a Symlinks View with patched copies reports the
/// linked count beside the copies, the entries that can't be links with
/// their paths, the operation count, and the footprint of the other mode.
#[tokio::test]
async fn the_sheet_reports_the_review_facts_and_the_linked_count() {
    let world = corrected(ViewMode::Symlinks).await;
    let preview = world.preview().await;
    let total = u64::try_from(preview.entries.len()).unwrap();
    assert_eq!(preview.operation_count, total);
    assert_eq!(preview.footprint.frames, 2);
    assert_eq!(preview.footprint.linked, total - 2);
    assert_eq!(preview.mode_incompatible.len(), 2, "{:#?}", preview.mode_incompatible);
    assert_eq!(
        preview.mode_incompatible.iter().map(|entry| entry.size_bytes).sum::<u64>(),
        preview.footprint.bytes
    );
    assert_eq!(preview.other_mode_footprint.frames, total, "Copies makes every entry a file");
    assert_eq!(preview.other_mode_footprint.linked, 0);
    assert_eq!(preview.excluded_count, 0);
    assert!(preview.unsupported.is_empty() && preview.blockers.is_empty(), "{preview:#?}");
    assert!(preview.calibration.iter().all(|set| set.entries > 0), "{:#?}", preview.calibration);
    assert_ne!(preview.calibration.len(), 0);
}

/// PREP-FR-09: Apply reports the entries placed of the entries to place;
/// started, it reads 0 of the operation count, and it ends at all of them.
#[tokio::test]
async fn a_started_apply_reports_placed_of_total_items() {
    let world = world(ViewMode::Symlinks).await;
    let preview = world.preview().await;
    let status =
        world.library.start_apply(&World::request(&preview), Arc::new(Unattended)).await.unwrap();
    let ApplyStatus::Running { progress, .. } = &status else { panic!("{status:#?}") };
    assert_eq!(progress.total, preview.operation_count);
    let operation = progress.operation_id;
    let settled = loop {
        match world.library.apply_status(operation).await.unwrap() {
            ApplyStatus::Settled { report } => break report,
            ApplyStatus::Running { progress, .. } => {
                assert!(progress.placed <= progress.total, "{progress:#?}");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            other @ ApplyStatus::Stopped { .. } => panic!("{other:#?}"),
        }
    };
    assert_eq!(settled.outcome, Some(ApplyOutcome::Applied), "{settled:#?}");
}
