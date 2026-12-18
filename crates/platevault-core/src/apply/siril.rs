// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Siril's working sets (spec 069 PREP-FR-07/17, PREP-AC-37): each set is a
//! folder of `Processing/Siril/` whose `lights/`, `flats/`, `darks/` and
//! `biases/` are folders holding a file symlink per View file, in either
//! View mode. They are real folders, not folder links, so `..` from inside
//! one is the set: Siril's own scripts (`cd lights`, `convert light
//! -out=../process`) then work and write inside the set, outside `View/`
//! and `Output/`; the View stays its input. Links are relative, so they
//! follow the Project folder.
//!
//! shortcut: a set of an earlier Apply whose lights no longer sit in the View
//! keeps its folder and stale links; prune those once a Siril rerun's output
//! there has a review of its own.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use super::plan::{SirilLink, SirilSet};
use crate::layout::{PROCESSING_FOLDER, VIEW_FOLDER};
use crate::EntrySource;

/// Siril's folder in `Processing/`.
pub const SIRIL_FOLDER: &str = "Siril";

/// The Siril folders a set can hold.
const KINDS: [&str; 4] = ["lights", "flats", "darks", "biases"];

/// `Processing/Siril/` of `project`.
pub fn root(project: &Path) -> PathBuf {
    project.join(PROCESSING_FOLDER).join(SIRIL_FOLDER)
}

/// What a link in a set's Siril folder points at: `View/<file>` from there.
fn target(view_file: &Path) -> PathBuf {
    Path::new("../../../..").join(VIEW_FOLDER).join(view_file)
}

fn is_link(path: &Path) -> Option<bool> {
    fs::symlink_metadata(path)
        .ok()
        .map(|metadata| fs_pathsafe::is_link_or_junction_metadata(&metadata))
}

/// A link Apply made: it points into `View/` from inside a Siril folder.
fn ours(path: &Path) -> bool {
    is_link(path) == Some(true)
        && fs::read_link(path).is_ok_and(|to| to.starts_with(target(Path::new(""))))
}

/// Whether `folder`, a set's Siril folder, holds only links Apply made.
/// Missing counts as ours.
fn ours_folder(folder: &Path) -> bool {
    match fs::symlink_metadata(folder) {
        Err(_) => true,
        Ok(metadata)
            if !metadata.is_dir() || fs_pathsafe::is_link_or_junction_metadata(&metadata) =>
        {
            false
        }
        Ok(_) => fs::read_dir(folder).is_ok_and(|entries| {
            entries.into_iter().all(|entry| entry.is_ok_and(|entry| ours(&entry.path())))
        }),
    }
}

/// The first path in the way of `sets`: a folder on the way that is a link
/// or not a folder, or a set's Siril folder that holds anything but links
/// Apply made. Apply never replaces what it didn't make.
pub fn occupied(project: &Path, sets: &[SirilSet]) -> Option<PathBuf> {
    let root = root(project);
    let folders = [project.join(PROCESSING_FOLDER), root.clone()]
        .into_iter()
        .chain(sets.iter().map(|set| root.join(&set.name)));
    for path in folders {
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            if !metadata.is_dir() || fs_pathsafe::is_link_or_junction_metadata(&metadata) {
                return Some(path);
            }
        }
    }
    for set in sets {
        let folder = root.join(&set.name);
        for kind in KINDS {
            let path = folder.join(kind);
            if !ours_folder(&path) {
                return Some(path);
            }
        }
    }
    None
}

/// The input a View entry places: a master or raw calibration set, which
/// a Siril link filters a folder's files by.
pub(super) fn input(source: &EntrySource) -> Option<Uuid> {
    match source {
        EntrySource::Light { .. } => None,
        EntrySource::CalibrationFrame { session_id, .. } => Some(*session_id),
        EntrySource::Master { master_id, .. } => Some(*master_id),
    }
}

/// Whether `link` takes the View file `file`, which places `source`.
pub(super) fn takes(link: &SirilLink, file: &Path, source: &EntrySource) -> bool {
    file.parent() == Some(link.folder.as_path())
        && link.input.is_none_or(|id| input(source) == Some(id))
        && link.files.as_ref().is_none_or(|files| files.contains(source))
}

/// The links `set` takes, by Siril folder: link name to View file.
fn wanted(
    set: &SirilSet,
    view: &[(PathBuf, EntrySource)],
) -> BTreeMap<&'static str, BTreeMap<OsString, PathBuf>> {
    let mut all: BTreeMap<&'static str, BTreeMap<OsString, PathBuf>> = BTreeMap::new();
    for link in &set.links {
        for (file, source) in view {
            if !takes(link, file, source) {
                continue;
            }
            let Some(name) = file.file_name() else { continue };
            let names = all.entry(link.kind).or_default();
            // Two light folders can hold the same file name.
            let mut unique = name.to_os_string();
            if names.contains_key(&unique) {
                let mut prefixed = link.folder.file_name().unwrap_or_default().to_os_string();
                prefixed.push("_");
                prefixed.push(name);
                unique = prefixed;
            }
            names.entry(unique).or_insert_with(|| file.clone());
        }
    }
    all
}

/// Install `sets` in `project`: each set whose lights the applied View holds
/// (`view`: each View file, relative to `View/`, with what it places) gets
/// its folder and a link per View file of each kind. A link of an earlier
/// Apply that is no longer wanted is removed, and so is a Siril folder
/// left empty.
///
/// # Errors
/// The first path that can't be made, or that something Apply didn't make
/// holds.
pub fn install(
    project: &Path,
    sets: &[SirilSet],
    view: &[(PathBuf, EntrySource)],
) -> Result<(), (PathBuf, io::Error)> {
    let root = root(project);
    for set in sets {
        let wanted = wanted(set, view);
        if !wanted.contains_key("lights") {
            continue;
        }
        let folder = root.join(&set.name);
        for kind in KINDS {
            let path = folder.join(kind);
            if !ours_folder(&path) {
                return Err((path, not_ours()));
            }
            let links = wanted.get(kind);
            if let Ok(entries) = fs::read_dir(&path) {
                for entry in entries {
                    let entry = entry.map_err(|error| (path.clone(), error))?;
                    let link = entry.path();
                    let keep = links
                        .and_then(|links| links.get(&entry.file_name()))
                        .is_some_and(|file| fs::read_link(&link).ok() == Some(target(file)));
                    if !keep {
                        fs::remove_file(&link).map_err(|error| (link, error))?;
                    }
                }
            }
            let Some(links) = links else {
                if path.exists() {
                    fs::remove_dir(&path).map_err(|error| (path, error))?;
                }
                continue;
            };
            fs::create_dir_all(&path).map_err(|error| (path.clone(), error))?;
            let made: BTreeSet<OsString> = fs::read_dir(&path)
                .map_err(|error| (path.clone(), error))?
                .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
                .collect();
            for (name, file) in links {
                if !made.contains(name) {
                    let link = path.join(name);
                    fs_pathsafe::create_symlink(&target(file), &link)
                        .map_err(|error| (link, error))?;
                }
            }
        }
    }
    Ok(())
}

fn not_ours() -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, "it holds something PlateVault didn't make")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    use super::super::plan::SirilLink;

    fn set(name: &str, links: &[(&'static str, &str)]) -> SirilSet {
        SirilSet {
            name: name.into(),
            links: links
                .iter()
                .map(|(kind, folder)| SirilLink {
                    kind,
                    folder: folder.into(),
                    input: None,
                    files: None,
                })
                .collect(),
        }
    }

    fn light() -> EntrySource {
        EntrySource::Light { capture_key: Uuid::nil(), asset_id: Uuid::nil() }
    }

    /// An `a.fits` in each of `folders` of the View.
    fn view(project: &Path, folders: &[&str]) -> Vec<(PathBuf, EntrySource)> {
        for folder in folders {
            fs::create_dir_all(project.join(VIEW_FOLDER).join(folder)).unwrap();
            fs::write(project.join(VIEW_FOLDER).join(folder).join("a.fits"), b"x").unwrap();
        }
        folders.iter().map(|folder| (Path::new(folder).join("a.fits"), light())).collect()
    }

    /// PREP-AC-37: each set's Siril folders hold a link per View file, one
    /// set per group and filter.
    #[test]
    fn a_set_links_its_view_folders_and_reads_through_them() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("NGC 7000");
        let held = view(
            &project,
            &["NIGHT_2026-10-14/Lights/Ha_300s", "NIGHT_2026-10-14/Flats/Ha", "Darks", "Bias"],
        );
        let sets = [set(
            "Ha_300s",
            &[
                ("lights", "NIGHT_2026-10-14/Lights/Ha_300s"),
                ("flats", "NIGHT_2026-10-14/Flats/Ha"),
                ("darks", "Darks"),
                ("biases", "Bias"),
            ],
        )];
        assert_eq!(occupied(&project, &sets), None);
        install(&project, &sets, &held).unwrap();
        let folder = root(&project).join("Ha_300s");
        for kind in KINDS {
            let link = folder.join(kind).join("a.fits");
            assert_eq!(is_link(&folder.join(kind)), Some(false), "{kind} is a real folder");
            assert!(is_link(&link).unwrap(), "{kind}/a.fits is a link");
            assert!(fs::read_link(&link).unwrap().is_relative());
            assert_eq!(fs::read(&link).unwrap(), b"x");
        }
        // Installing again keeps every link.
        install(&project, &sets, &held).unwrap();
        assert_eq!(fs::read(folder.join("lights/a.fits")).unwrap(), b"x");
    }

    #[test]
    fn a_kind_the_view_lacks_is_not_linked_and_a_moved_folder_is_relinked() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("P");
        let held = view(&project, &["NIGHT_2026-10-14/Lights/Ha_300s", "Darks/GAIN_120"]);
        let first =
            [set("Ha", &[("lights", "NIGHT_2026-10-14/Lights/Ha_300s"), ("darks", "Darks")])];
        install(&project, &first, &held).unwrap();
        let folder = root(&project).join("Ha");
        assert_eq!(is_link(&folder.join("darks")), None, "Darks/ itself holds no file");
        assert_eq!(is_link(&folder.join("lights/a.fits")), Some(true));
        let second = [set(
            "Ha",
            &[("lights", "NIGHT_2026-10-14/Lights/Ha_300s"), ("darks", "Darks/GAIN_120")],
        )];
        install(&project, &second, &held).unwrap();
        assert_eq!(fs::read(folder.join("darks/a.fits")).unwrap(), b"x");
        install(&project, &[set("Ha", &[("lights", "NIGHT_2026-10-14/Lights/Ha_300s")])], &held)
            .unwrap();
        assert_eq!(is_link(&folder.join("darks")), None, "a dropped kind's link is gone");
    }

    #[test]
    fn a_real_folder_in_a_set_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("P");
        let held = view(&project, &["NIGHT_2026-10-14/Lights/Ha_300s"]);
        let sets = [set("Ha", &[("lights", "NIGHT_2026-10-14/Lights/Ha_300s")])];
        let mine = root(&project).join("Ha/lights");
        fs::create_dir_all(&mine).unwrap();
        fs::write(mine.join("mine.fits"), b"m").unwrap();
        assert_eq!(occupied(&project, &sets), Some(mine.clone()));
        let (path, error) = install(&project, &sets, &held).unwrap_err();
        assert_eq!((path, error.kind()), (mine.clone(), io::ErrorKind::AlreadyExists));
        assert_eq!(fs::read(mine.join("mine.fits")).unwrap(), b"m");
    }

    /// Review of PR 2242, finding 1: a link the user made where the set
    /// wants one is refused before the View changes, and keeps its target.
    #[test]
    fn a_users_link_in_a_set_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("P");
        let held =
            view(&project, &["NIGHT_2026-10-14/Lights/Ha_300s", "NIGHT_2026-10-14/Flats/Ha"]);
        let sets = [set(
            "Ha",
            &[
                ("lights", "NIGHT_2026-10-14/Lights/Ha_300s"),
                ("flats", "NIGHT_2026-10-14/Flats/Ha"),
            ],
        )];
        let own = dir.path().join("my-flats");
        fs::create_dir_all(&own).unwrap();
        let flats = root(&project).join("Ha/flats");
        fs::create_dir_all(flats.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&own, &flats).unwrap();
        assert_eq!(occupied(&project, &sets), Some(flats.clone()));
        let (path, error) = install(&project, &sets, &held).unwrap_err();
        assert_eq!((path, error.kind()), (flats.clone(), io::ErrorKind::AlreadyExists));
        assert_eq!(fs::read_link(&flats).unwrap(), own);
    }

    /// A valid 16x16 16-bit FITS image whose every pixel is `value`.
    fn fits(value: i16) -> Vec<u8> {
        let mut header = String::new();
        for card in [
            "SIMPLE  =                    T",
            "BITPIX  =                   16",
            "NAXIS   =                    2",
            "NAXIS1  =                   16",
            "NAXIS2  =                   16",
            "EXPTIME =                300.0",
            "FILTER  = 'Ha      '",
            "END",
        ] {
            std::fmt::Write::write_fmt(&mut header, format_args!("{card:<80}")).unwrap();
        }
        let mut bytes = header.into_bytes();
        bytes.resize(2880, b' ');
        for _ in 0..16 * 16 {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.resize(2880 * 2, 0);
        bytes
    }

    fn tree(root: &Path) -> BTreeSet<PathBuf> {
        let mut found = BTreeSet::new();
        let mut todo = vec![root.to_path_buf()];
        while let Some(folder) = todo.pop() {
            for entry in fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if fs::symlink_metadata(&path).unwrap().is_dir() {
                    todo.push(path.clone());
                }
                found.insert(path.strip_prefix(root).unwrap().to_path_buf());
            }
        }
        found
    }

    /// PREP-FR-17: Siril follows a set's links, and its output stays in the
    /// set, never in `View/`, with one set holding both exposures and
    /// gains of a filter. On the folder-link layout (bafa93ea) this failed: `..` from
    /// inside `lights/` was the View folder. Needs `siril-cli` on PATH (with
    /// a display, such as `xvfb-run -a`), so it runs only when asked:
    /// `cargo test -p platevault_core --lib -- --ignored siril_follows`.
    #[test]
    #[ignore = "needs siril-cli on PATH"]
    fn siril_follows_a_sets_links_and_writes_only_in_the_set() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("NGC 7000");
        let night = "NIGHT_2026-10-14/Lights";
        let mut held = Vec::new();
        for (exposure, value) in [("Ha_GAIN_100_300s", 300), ("Ha_GAIN_200_60s", 60)] {
            let folder = Path::new(night).join(exposure);
            fs::create_dir_all(project.join(VIEW_FOLDER).join(&folder)).unwrap();
            fs::write(project.join(VIEW_FOLDER).join(&folder).join("light_001.fits"), fits(value))
                .unwrap();
            held.push((folder.join("light_001.fits"), light()));
        }
        let before = tree(&project.join(VIEW_FOLDER));
        let lights = [
            ("lights", "NIGHT_2026-10-14/Lights/Ha_GAIN_100_300s"),
            ("lights", "NIGHT_2026-10-14/Lights/Ha_GAIN_200_60s"),
        ];
        install(&project, &[set("Ha", &lights)], &held).unwrap();
        let folder = root(&project).join("Ha");
        assert_eq!(
            fs::read_dir(folder.join("lights")).unwrap().count(),
            2,
            "both exposures and gains"
        );
        // Siril's own preprocessing steps: convert from `lights/` into a
        // sibling folder, then stack from there.
        fs::write(
            folder.join("stack.ssf"),
            "requires 1.2.0\ncd lights\nconvert light -out=../process\ncd ../process\n\
             stack light sum -out=../result\n",
        )
        .unwrap();
        let output = std::process::Command::new("siril-cli")
            .arg("-d")
            .arg(&folder)
            .arg("-s")
            .arg(folder.join("stack.ssf"))
            .output()
            .expect("siril-cli runs");
        assert_eq!(tree(&project.join(VIEW_FOLDER)), before, "Siril wrote nothing in View/");
        assert!(
            output.status.success(),
            "siril-cli: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            fs::read_dir(folder.join("process")).unwrap().count() >= 2,
            "Siril read both lights through the link"
        );
        assert!(
            ["result.fit", "result.fits"].iter().any(|name| folder.join(name).is_file()),
            "the stack sits in the set: {:?}",
            tree(&folder)
        );
    }
}
