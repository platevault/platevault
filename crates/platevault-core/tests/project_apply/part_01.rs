// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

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
