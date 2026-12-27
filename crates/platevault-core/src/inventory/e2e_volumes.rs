// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The e2e test host's volume table (astro_plan-0zbnl): named volumes the
//! harness can eject and mount again on a host that has no second disk.
//!
//! Compiled only with the `e2e-volumes` feature, which `desktop_shell/e2e`
//! turns on, and read only when [`ENV`] names a JSON file, so an `e2e` build
//! without it probes the host's disks as before. A release build has no way to
//! name a volume this way (`scripts/check-dev-surface-absent.sh`).
//!
//! The file is a JSON array of volumes, read on every probe so the harness can
//! rewrite it:
//!
//! ```json
//! [{"root": "/data/Cold-1", "id": "E2E-COLD-1", "removable": true, "device": false}]
//! ```
//!
//! A path at or below `root` reads as that volume: an ext4-like volume with
//! stable file IDs and the stable id `id`, removable when `removable` is true.
//! A removable volume is listed under Import's removable devices while its
//! `root` is a folder, unless `device` is false. Ejecting is the harness
//! renaming `root` away and mounting is renaming it back: the root goes missing,
//! so the availability check marks the location Offline and the device leaves
//! the list, as for a real eject.
//!
//! shortcut: the held-file volume read follows the same table on Linux only,
//! and macOS and Windows read a held entry's own handle, which no table
//! reaches. The harness's Linux lane is the one that needs it; upgrade when
//! the macOS lane drives an import from a double.

// Under `test-volumes` (this crate's own tests) `OsVolumes` answers from the
// fake, so the probe hooks have no caller outside this file's tests.
#![cfg_attr(feature = "test-volumes", allow(dead_code))]

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::import::devices::{Mount, MountTable};
use crate::{LibraryError, PathSensitivity, VolumeIdentity, VolumeKind};

use super::Probed;

/// The environment variable naming the volume table file.
pub const ENV: &str = "PV_E2E_VOLUMES";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    root: PathBuf,
    id: String,
    #[serde(default)]
    removable: bool,
    /// Listed as an Import device while mounted. Defaults to `removable`.
    device: Option<bool>,
}

/// Whether a table file is named, so the host's own probes are replaced.
pub fn active() -> bool {
    std::env::var_os(ENV).is_some_and(|value| !value.is_empty())
}

fn entries() -> Vec<Entry> {
    let Some(file) = std::env::var_os(ENV).filter(|value| !value.is_empty()) else {
        return Vec::new();
    };
    let bytes = match std::fs::read(&file) {
        Ok(bytes) => bytes,
        // The harness writes the file when it names its first volume.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::error!(%error, "the e2e volume table is unreadable");
            return Vec::new();
        }
    };
    parse(&bytes).unwrap_or_else(|error| {
        // Fail closed: no entry means the host's own probe, which refuses an
        // unqualified volume, rather than a half-read table naming a wrong one.
        tracing::error!(%error, file = %Path::new(&file).display(), "the e2e volume table is unreadable");
        Vec::new()
    })
}

fn parse(bytes: &[u8]) -> Result<Vec<Entry>, String> {
    serde_json::from_slice(bytes).map_err(|error| error.to_string())
}

fn entry_for<'a>(table: &'a [Entry], path: &Path) -> Option<&'a Entry> {
    let by = |path: &Path| {
        table
            .iter()
            .filter(|entry| path.starts_with(&entry.root))
            .max_by_key(|entry| entry.root.components().count())
    };
    by(path).or_else(|| path.canonicalize().ok().and_then(|real| by(&real)))
}

/// The volume `path` is on, when the table names it.
pub fn probe(path: &Path) -> Option<Result<Probed, LibraryError>> {
    probe_in(&entries(), path)
}

fn probe_in(table: &[Entry], path: &Path) -> Option<Result<Probed, LibraryError>> {
    let entry = entry_for(table, path)?;
    let volume = VolumeIdentity {
        filesystem: "ext4".into(),
        stable_id: Some(entry.id.clone()),
        file_ids_stable: true,
        case: PathSensitivity::Sensitive,
        normalization: PathSensitivity::Sensitive,
    };
    let kind = if entry.removable { VolumeKind::Removable } else { VolumeKind::Local };
    Some(volume.validate().map(|()| Probed { volume, kind }))
}

/// The table's mount table: each device volume whose root is a folder now.
#[derive(Debug, Default)]
pub struct Mounts;

impl MountTable for Mounts {
    fn mounts(&self) -> std::io::Result<Vec<Mount>> {
        Ok(mounts_in(entries()))
    }
}

fn mounts_in(table: Vec<Entry>) -> Vec<Mount> {
    table
        .into_iter()
        .filter(|entry| entry.device.unwrap_or(entry.removable) && entry.root.is_dir())
        .filter_map(|entry| {
            let name = entry.root.file_name()?.to_string_lossy().into_owned();
            Some(Mount { root: entry.root, name, instance: entry.id })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(root: &Path, json: &str) -> Vec<Entry> {
        parse(json.replace("<root>", &root.display().to_string()).as_bytes()).unwrap()
    }

    #[test]
    fn a_path_under_a_root_reads_as_that_volume() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let table = table(
            root,
            r#"[
            {"root": "<root>/Cold-1", "id": "COLD-1", "removable": true, "device": false},
            {"root": "<root>/Cold-1/inner", "id": "INNER"},
            {"root": "<root>/Spare", "id": "SPARE"}
        ]"#,
        );
        let cold = probe_in(&table, &root.join("Cold-1/captures")).unwrap().unwrap();
        assert_eq!(cold.volume.stable_id.as_deref(), Some("COLD-1"));
        assert_eq!(cold.kind, VolumeKind::Removable);
        let inner = probe_in(&table, &root.join("Cold-1/inner/x")).unwrap().unwrap();
        assert_eq!(inner.volume.stable_id.as_deref(), Some("INNER"), "longest root wins");
        assert_eq!(inner.kind, VolumeKind::Local);
        assert!(
            probe_in(&table, &root.join("Cold-10")).is_none(),
            "a sibling prefix is another path"
        );
        assert!(probe_in(&table, &root.join("elsewhere")).is_none());
    }

    #[test]
    fn an_empty_id_is_refused_not_guessed() {
        let dir = tempfile::tempdir().unwrap();
        let table = table(dir.path(), r#"[{"root": "<root>/A", "id": ""}]"#);
        assert!(probe_in(&table, &dir.path().join("A")).unwrap().is_err());
    }

    #[test]
    fn a_malformed_table_or_unknown_field_is_an_error() {
        assert!(parse(b"not json").is_err());
        assert!(parse(br#"[{"root": "/a", "id": "x", "mounted": true}]"#).is_err());
    }

    #[test]
    fn a_device_is_mounted_exactly_while_its_root_is_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let json = r#"[
            {"root": "<root>/Card-2", "id": "CARD-2", "removable": true},
            {"root": "<root>/Cold-1", "id": "COLD-1", "removable": true, "device": false},
            {"root": "<root>/Fixed", "id": "FIXED"}
        ]"#;
        for name in ["Card-2", "Cold-1", "Fixed"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        let names =
            || mounts_in(table(root, json)).into_iter().map(|mount| mount.name).collect::<Vec<_>>();
        assert_eq!(names(), ["Card-2"], "only a removable device is listed");
        std::fs::rename(root.join("Card-2"), root.join("Card-2.ejected")).unwrap();
        assert!(names().is_empty(), "an ejected volume leaves the list");
        std::fs::rename(root.join("Card-2.ejected"), root.join("Card-2")).unwrap();
        assert_eq!(names(), ["Card-2"], "and returns when mounted again");
    }
}
