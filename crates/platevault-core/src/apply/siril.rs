// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Siril's working sets (spec 069 PREP-FR-07/17, PREP-AC-37): each set is a
//! folder of `Processing/Siril/` whose `lights/`, `flats/`, `darks/` and
//! `biases/` are folder symlinks into `View/`, in either View mode. Siril
//! works and writes inside the set, outside `View/` and `Output/`; the View
//! stays its input. Links are relative, so they follow the Project folder.
//!
//! shortcut: a set of an earlier Apply whose lights no longer sit in the View
//! keeps its folder and stale links; prune those once a Siril rerun's output
//! there has a review of its own.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::plan::SirilSet;
use crate::layout::{PROCESSING_FOLDER, VIEW_FOLDER};

/// Siril's folder in `Processing/`.
pub const SIRIL_FOLDER: &str = "Siril";

/// The Siril folders a set can hold.
const KINDS: [&str; 4] = ["lights", "flats", "darks", "biases"];

/// `Processing/Siril/` of `project`.
pub fn root(project: &Path) -> PathBuf {
    project.join(PROCESSING_FOLDER).join(SIRIL_FOLDER)
}

/// What a link of a set points at: `View/<folder>` from inside the set.
fn target(view_folder: &Path) -> PathBuf {
    Path::new("..").join("..").join("..").join(VIEW_FOLDER).join(view_folder)
}

fn is_link(path: &Path) -> Option<bool> {
    fs::symlink_metadata(path)
        .ok()
        .map(|metadata| fs_pathsafe::is_link_or_junction_metadata(&metadata))
}

/// The first path in the way of `sets`: a folder on the way that is a link
/// or not a folder, or a set's Siril folder that is not a link. Apply never
/// replaces what it didn't make.
pub fn occupied(project: &Path, sets: &[SirilSet]) -> Option<PathBuf> {
    let root = root(project);
    for folder in [project.join(PROCESSING_FOLDER), root.clone()] {
        if let Ok(metadata) = fs::symlink_metadata(&folder) {
            if !metadata.is_dir() || fs_pathsafe::is_link_or_junction_metadata(&metadata) {
                return Some(folder);
            }
        }
    }
    for set in sets {
        let folder = root.join(&set.name);
        if let Ok(metadata) = fs::symlink_metadata(&folder) {
            if !metadata.is_dir() || fs_pathsafe::is_link_or_junction_metadata(&metadata) {
                return Some(folder);
            }
        }
        for kind in KINDS {
            let path = folder.join(kind);
            if is_link(&path) == Some(false) {
                return Some(path);
            }
        }
    }
    None
}

/// A link Apply made: it points into `View/` from inside its set.
fn ours(path: &Path) -> bool {
    fs::read_link(path).is_ok_and(|to| to.starts_with(target(Path::new(""))))
}

fn remove_link(path: &Path) -> io::Result<()> {
    // A folder link on Windows is removed as a folder; elsewhere as a file.
    fs::remove_file(path).or_else(|_| fs::remove_dir(path))
}

/// Install `sets` in `project`: each set's folder, and a link for each kind
/// whose View folder the applied View holds (`view_folders`, relative to
/// `View/`). A link of an earlier Apply that points elsewhere is replaced,
/// and one for a kind the set no longer takes is removed.
///
/// # Errors
/// The first path that can't be made, or that something Apply didn't make
/// holds.
pub fn install(
    project: &Path,
    sets: &[SirilSet],
    view_folders: &BTreeSet<PathBuf>,
) -> Result<(), (PathBuf, io::Error)> {
    let root = root(project);
    for set in sets {
        let Some((_, lights)) = set.links.iter().find(|(kind, _)| *kind == "lights") else {
            continue;
        };
        if !view_folders.contains(lights) {
            continue;
        }
        let folder = root.join(&set.name);
        fs::create_dir_all(&folder).map_err(|error| (folder.clone(), error))?;
        for kind in KINDS {
            let path = folder.join(kind);
            let wanted = set
                .links
                .iter()
                .find(|(name, view_folder)| *name == kind && view_folders.contains(view_folder))
                .map(|(_, view_folder)| target(view_folder));
            match (is_link(&path), wanted) {
                (None | Some(false), None) => {}
                (None, Some(to)) => {
                    fs_pathsafe::create_dir_symlink(&to, &path).map_err(|error| (path, error))?;
                }
                (Some(true), wanted) => {
                    let current = fs::read_link(&path).ok();
                    if wanted.is_some() && current == wanted {
                        continue;
                    }
                    if wanted.is_none() && !ours(&path) {
                        continue;
                    }
                    remove_link(&path).map_err(|error| (path.clone(), error))?;
                    if let Some(to) = wanted {
                        fs_pathsafe::create_dir_symlink(&to, &path)
                            .map_err(|error| (path, error))?;
                    }
                }
                (Some(false), Some(_)) => {
                    return Err((
                        path,
                        io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "it holds something PlateVault didn't make",
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn set(name: &str, links: &[(&'static str, &str)]) -> SirilSet {
        SirilSet {
            name: name.into(),
            links: links.iter().map(|(kind, folder)| (*kind, PathBuf::from(folder))).collect(),
        }
    }

    fn view(project: &Path, folders: &[&str]) -> BTreeSet<PathBuf> {
        for folder in folders {
            fs::create_dir_all(project.join(VIEW_FOLDER).join(folder)).unwrap();
            fs::write(project.join(VIEW_FOLDER).join(folder).join("a.fits"), b"x").unwrap();
        }
        folders.iter().map(PathBuf::from).collect()
    }

    /// PREP-AC-37: each set's Siril folders are folder links that Siril can
    /// follow into the View, one set per group and filter.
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
            let link = folder.join(kind);
            assert!(is_link(&link).unwrap(), "{kind} is a link");
            assert!(fs::read_link(&link).unwrap().is_relative());
            assert_eq!(fs::read(link.join("a.fits")).unwrap(), b"x");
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
}
