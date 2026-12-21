// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Import masters (spec 068 CAL-FR-13, CAL-AC-15) on a real catalog and real
//! files: the preview reads headers and classifies each picked file against
//! the library without writing anything, and confirming imports the files
//! that are new or a new version and skips the duplicate.

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use platevault_core::calibration_import::{
    MasterImportOutcome, MasterImportPick, MasterImportRow, MasterImportStatus, NotMasterReason,
};
use platevault_core::library::Library;
use platevault_core::{InputKind, Location, LocationRole, NativePath};
use support::fits;
use tempfile::TempDir;

const DARK: [(&str, &str); 9] = [
    ("IMAGETYP", "'Dark'"),
    ("STACKCNT", "20"),
    ("INSTRUME", "'ASI2600MM'"),
    ("EXPTIME", "300"),
    ("GAIN", "100"),
    ("OFFSET", "50"),
    ("XBINNING", "1"),
    ("YBINNING", "1"),
    ("SET-TEMP", "-10"),
];

fn bias(date: &str) -> Vec<(&'static str, String)> {
    vec![
        ("IMAGETYP", "'Bias'".into()),
        ("STACKCNT", "50".into()),
        ("INSTRUME", "'ASI2600MM'".into()),
        ("EXPTIME", "0".into()),
        ("GAIN", "100".into()),
        ("OFFSET", "50".into()),
        ("XBINNING", "1".into()),
        ("YBINNING", "1".into()),
        ("SET-TEMP", "-10".into()),
        ("DATE-OBS", format!("'{date}T22:00:00'")),
    ]
}

fn write(path: &Path, cards: &[(&str, &str)]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fits(path, cards).unwrap();
}

fn write_owned(path: &Path, cards: &[(&str, String)]) {
    let borrowed: Vec<(&str, &str)> = cards.iter().map(|(k, v)| (*k, v.as_str())).collect();
    write(path, &borrowed);
}

fn pick(path: &Path) -> MasterImportPick {
    MasterImportPick { path: NativePath::from_path(path), camera_id: None }
}

struct World {
    _temp: TempDir,
    library: std::sync::Arc<Library>,
    location: Location,
    root: PathBuf,
    src: PathBuf,
}

async fn world() -> World {
    let temp = tempfile::tempdir().unwrap();
    let library = Library::open(&temp.path().join("catalog.sqlite"), None).await.unwrap();
    let root = fs::canonicalize({
        let root = temp.path().join("Calibration");
        fs::create_dir_all(&root).unwrap();
        root
    })
    .unwrap();
    let location = library
        .register_location(
            NativePath::from_path(&root),
            "Calibration".into(),
            LocationRole::Calibration,
        )
        .await
        .unwrap();
    let src = fs::canonicalize(temp.path()).unwrap().join("picked");
    World { _temp: temp, library, location, root, src }
}

fn files_in(root: &Path) -> usize {
    fs::read_dir(root).unwrap().count()
}

fn status(rows: &[MasterImportRow], name: &str) -> MasterImportStatus {
    rows.iter().find(|row| row.file_name == name).unwrap_or_else(|| panic!("{name}")).status.clone()
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn the_preview_names_new_version_duplicate_and_non_masters_and_confirm_imports_two() {
    let world = world().await;
    // The library holds a dark A and a bias B.
    let dated_dark: Vec<(&str, String)> = DARK
        .iter()
        .map(|(k, v)| (*k, (*v).to_owned()))
        .chain([("DATE-OBS", "'2026-05-01T22:00:00'".to_owned())])
        .collect();
    write_owned(&world.src.join("darkA.fit"), &dated_dark);
    write_owned(&world.src.join("biasB.fit"), &bias("2026-05-01"));
    let first = world
        .library
        .calibration_import_masters_confirm(
            world.location.id,
            vec![pick(&world.src.join("darkA.fit")), pick(&world.src.join("biasB.fit"))],
        )
        .await
        .unwrap();
    let ids: Vec<_> = first
        .iter()
        .map(|result| match &result.outcome {
            MasterImportOutcome::Imported { master_id } => *master_id,
            other => panic!("{other:#?}"),
        })
        .collect();
    assert_eq!(files_in(&world.root), 2);
    assert!(first.iter().all(|result| result.master_revision.is_some()), "a Reassign names it");

    // Three picked files: a new dark, a copy of A, a bias matching B; and a
    // raw dark, which is no master.
    let picked = world.src.join("again");
    let mut longer = dated_dark.clone();
    longer.retain(|(key, _)| *key != "EXPTIME");
    longer.push(("EXPTIME", "600".into()));
    write_owned(&picked.join("dark600.fit"), &longer);
    fs::copy(world.src.join("darkA.fit"), picked.join("copyOfA.fit")).unwrap();
    write_owned(&picked.join("bias2.fit"), &bias("2026-06-01"));
    write(&picked.join("raw.fit"), &[("IMAGETYP", "'Dark'"), ("EXPTIME", "300")]);
    let names = ["dark600.fit", "copyOfA.fit", "bias2.fit", "raw.fit"];
    let picks: Vec<_> = names.iter().map(|name| pick(&picked.join(name))).collect();

    let rows = world.library.calibration_import_masters_preview(picks.clone()).await.unwrap();
    assert_eq!(status(&rows, "dark600.fit"), MasterImportStatus::New);
    assert_eq!(status(&rows, "copyOfA.fit"), MasterImportStatus::Duplicate { master_id: ids[0] });
    assert_eq!(status(&rows, "bias2.fit"), MasterImportStatus::NewVersion { master_id: ids[1] });
    assert_eq!(
        status(&rows, "raw.fit"),
        MasterImportStatus::NotMaster { reason: NotMasterReason::RawFrame }
    );
    let dark = rows.iter().find(|row| row.file_name == "dark600.fit").unwrap();
    assert_eq!(dark.kind, Some(InputKind::Dark));
    assert_eq!(dark.camera.as_deref(), Some("ASI2600MM"));
    assert_eq!((dark.gain, dark.offset), (Some(100.0), Some(50)));
    assert_eq!((dark.set_temperature_c, dark.exposure_seconds), (Some(-10.0), Some(600.0)));
    assert_eq!(files_in(&world.root), 2, "the preview imports nothing");

    let results =
        world.library.calibration_import_masters_confirm(world.location.id, picks).await.unwrap();
    let outcome = |name: &str| {
        results
            .iter()
            .find(|result| result.path == NativePath::from_path(&picked.join(name)))
            .unwrap()
            .outcome
            .clone()
    };
    assert!(matches!(outcome("dark600.fit"), MasterImportOutcome::Imported { .. }));
    assert_eq!(outcome("copyOfA.fit"), MasterImportOutcome::SkippedDuplicate { master_id: ids[0] });
    assert!(matches!(
        outcome("bias2.fit"),
        MasterImportOutcome::ImportedVersion { of, .. } if of == ids[1]
    ));
    assert!(matches!(outcome("raw.fit"), MasterImportOutcome::NotImported { .. }));
    assert!(world.root.join("dark600.fit").exists());
    assert!(world.root.join("bias2.fit").exists());
    assert!(!world.root.join("copyOfA.fit").exists(), "a duplicate is skipped");
    assert!(!world.root.join("raw.fit").exists(), "a non-master is not imported");
    assert_eq!(files_in(&world.root), 4);
}
