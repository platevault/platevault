// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The volume probe a test runs on instead of the host's disks.
//!
//! With the `test-volumes` feature, `OsVolumes` (the probe every production
//! caller names) and the held-file volume read answer from [`FakeVolumes`], so
//! no test needs `/dev/disk/by-uuid`, a disk-backed temporary folder or a
//! mount table entry. Real probes stay reachable as `RealVolumes`, for the
//! tests that check them against the host.
//!
//! Default rule: every path is a local ext4 volume (case and normalization
//! sensitive, stable file IDs) named after its `st_dev`, so two paths on
//! different mounts are different volumes, as on a real disk. [`on`] gives a
//! path prefix another volume (removable, FAT, a share) until its guard drops.
//!
//! shortcut: overrides are process-global and matched by path prefix, so they
//! only suit unique temporary folders; upgrade to a per-test scope if a test
//! ever needs to override a shared path.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::inventory::{HandleVolume, Probed, VolumeProbe};
use crate::{LibraryError, PathSensitivity, VolumeIdentity, VolumeKind};

/// The volume a path reads as: a [`VolumeIdentity`] and its [`VolumeKind`].
#[derive(Clone, Debug)]
pub struct VolumeSpec {
    pub filesystem: String,
    /// `None` reads as an unqualified volume, which the probe refuses.
    pub stable_id: Option<String>,
    pub file_ids_stable: bool,
    pub case: PathSensitivity,
    pub normalization: PathSensitivity,
    pub kind: VolumeKind,
}

impl VolumeSpec {
    /// A local ext4 volume with stable file IDs, the default for every path.
    #[must_use]
    pub fn ext4(id: &str) -> Self {
        Self {
            filesystem: "ext4".into(),
            stable_id: Some(id.into()),
            file_ids_stable: true,
            case: PathSensitivity::Sensitive,
            normalization: PathSensitivity::Sensitive,
            kind: VolumeKind::Local,
        }
    }

    /// A removable exFAT disk: case-insensitive, no stable file IDs.
    #[must_use]
    pub fn removable(id: &str) -> Self {
        Self {
            filesystem: "exfat".into(),
            file_ids_stable: false,
            case: PathSensitivity::Insensitive,
            normalization: PathSensitivity::Unknown,
            kind: VolumeKind::Removable,
            ..Self::ext4(id)
        }
    }

    /// A local FAT volume.
    #[must_use]
    pub fn fat(id: &str) -> Self {
        Self { filesystem: "vfat".into(), kind: VolumeKind::Local, ..Self::removable(id) }
    }

    /// An NFS share, identified as the probe does: by server and share.
    #[must_use]
    pub fn share(server: &str, share: &str) -> Self {
        Self {
            filesystem: "nfs4".into(),
            stable_id: Some(format!("nfs://{}/{}", server.to_ascii_lowercase(), share)),
            file_ids_stable: true,
            case: PathSensitivity::Unknown,
            normalization: PathSensitivity::Unknown,
            kind: VolumeKind::Network,
        }
    }

    fn probed(&self) -> Probed {
        Probed {
            volume: VolumeIdentity {
                filesystem: self.filesystem.clone(),
                stable_id: self.stable_id.clone(),
                file_ids_stable: self.file_ids_stable,
                case: self.case,
                normalization: self.normalization,
            },
            kind: self.kind,
        }
    }
}

/// The probe `OsVolumes` delegates to under `test-volumes`.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeVolumes;

struct Override {
    token: u64,
    prefix: PathBuf,
    spec: VolumeSpec,
}

static OVERRIDES: Mutex<Vec<Override>> = Mutex::new(Vec::new());
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(0);

/// Removes its override when dropped.
#[must_use = "the override ends when the guard drops"]
pub struct Guard {
    token: u64,
}

impl Drop for Guard {
    fn drop(&mut self) {
        OVERRIDES.lock().unwrap_or_else(PoisonError::into_inner).retain(|o| o.token != self.token);
    }
}

/// Make every path at or below `prefix` read as `spec` until the guard drops.
/// The longest matching prefix wins. `prefix` must lie under the temporary
/// directory: an override of a shared path would leak into parallel tests.
///
/// # Panics
/// In a debug build, when `prefix` is outside the temporary directory.
pub fn on(prefix: &Path, spec: VolumeSpec) -> Guard {
    debug_assert!(
        under_temp(prefix),
        "volume overrides belong on unique temporary folders: {}",
        prefix.display()
    );
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    OVERRIDES.lock().unwrap_or_else(PoisonError::into_inner).push(Override {
        token,
        prefix: prefix.to_path_buf(),
        spec,
    });
    Guard { token }
}

fn under_temp(prefix: &Path) -> bool {
    let temp = std::env::temp_dir();
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    prefix.starts_with(&temp) || canonical(prefix).starts_with(canonical(&temp))
}

fn device(meta: &Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.dev()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}

fn spec_for(path: &Path, meta: &Metadata) -> VolumeSpec {
    let overrides = OVERRIDES.lock().unwrap_or_else(PoisonError::into_inner);
    overrides
        .iter()
        .filter(|o| path.starts_with(&o.prefix))
        .max_by_key(|o| o.prefix.components().count())
        .map_or_else(|| default_spec(path, meta), |o| o.spec.clone())
}

/// The volume a path reads as with no override: ext4, except that Windows
/// keeps the host's NTFS name rules (case-insensitive, no normalization
/// folding), since its real file system resolves names that way whatever the
/// fake reports.
fn default_spec(path: &Path, meta: &Metadata) -> VolumeSpec {
    let spec = VolumeSpec::ext4(&default_id(path, meta));
    if cfg!(windows) {
        VolumeSpec { case: PathSensitivity::Insensitive, ..spec }
    } else {
        spec
    }
}

/// The id of the default volume: named after its `st_dev`, as on a real disk.
/// Windows has no `st_dev`, and its `file_id` checks the handle's serial
/// against the volume's id, so the default there is the host volume's own
/// serial (two drives stay two volumes).
fn default_id(path: &Path, meta: &Metadata) -> String {
    #[cfg(windows)]
    if let Some(serial) = crate::inventory::host_volume_serial(path) {
        return serial;
    }
    let _ = path;
    format!("fake-{:x}", device(meta))
}

impl VolumeProbe for FakeVolumes {
    fn probe(&self, path: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
        let probed = spec_for(path, meta).probed();
        probed.volume.validate()?;
        Ok(probed)
    }

    /// A local volume reports its id and a mount token of its device; a share
    /// has no native id, as on a real host.
    fn handle_volume(&self, path: &Path, meta: &Metadata) -> Option<HandleVolume> {
        let spec = spec_for(path, meta);
        if spec.kind == VolumeKind::Network {
            return None;
        }
        Some(HandleVolume { id: spec.stable_id?, mount: format!("fake-{:x}", device(meta)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{HeldFile, OsVolumes};

    fn meta(path: &Path) -> Metadata {
        std::fs::symlink_metadata(path).unwrap()
    }

    #[test]
    fn a_held_file_reads_the_same_volume_as_a_scan_of_its_path() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("frame.fits");
        std::fs::write(&file, b"x").unwrap();
        let _guard = on(folder.path(), VolumeSpec::removable("USB-2"));
        let held = HeldFile::open(&file).unwrap().volume(None).unwrap();
        let scanned = OsVolumes.probe(&file, &meta(&file)).unwrap().volume;
        assert_eq!(held, scanned);
        assert_eq!(held.stable_id.as_deref(), Some("USB-2"));
    }
}
