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
        .map_or_else(|| VolumeSpec::ext4(&format!("fake-{:x}", device(meta))), |o| o.spec.clone())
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
    use crate::inventory::{HeldFile, OsVolumes, VolumeCache};

    fn meta(path: &Path) -> Metadata {
        std::fs::symlink_metadata(path).unwrap()
    }

    #[test]
    fn every_path_is_a_local_ext4_volume_named_after_its_device() {
        let folder = tempfile::tempdir().unwrap();
        let probed = OsVolumes.probe(folder.path(), &meta(folder.path())).unwrap();
        assert_eq!(probed.kind, VolumeKind::Local);
        assert_eq!(probed.volume.filesystem, "ext4");
        assert!(probed.volume.file_ids_stable);
        assert_eq!(probed.volume.case, PathSensitivity::Sensitive);
        let id = probed.volume.stable_id.clone().unwrap();
        assert!(id.starts_with("fake-"), "{id}");
        let sibling = tempfile::tempdir().unwrap();
        let again = OsVolumes.probe(sibling.path(), &meta(sibling.path())).unwrap();
        assert_eq!(again.volume.stable_id.as_deref(), Some(id.as_str()), "same device, same id");
        let handle = OsVolumes.handle_volume(folder.path(), &meta(folder.path())).unwrap();
        assert_eq!(handle.id, id);
    }

    #[test]
    fn on_overrides_a_prefix_until_its_guard_drops() {
        let folder = tempfile::tempdir().unwrap();
        let below = folder.path().join("below");
        std::fs::create_dir(&below).unwrap();
        let before = OsVolumes.probe(&below, &meta(&below)).unwrap();
        {
            let _outer = on(folder.path(), VolumeSpec::removable("USB-1"));
            let _inner = on(&below, VolumeSpec::share("NAS", "astro"));
            let near = OsVolumes.probe(folder.path(), &meta(folder.path())).unwrap();
            assert_eq!(
                (near.kind, near.volume.filesystem.as_str()),
                (VolumeKind::Removable, "exfat")
            );
            assert_eq!(near.volume.stable_id.as_deref(), Some("USB-1"));
            let deep = OsVolumes.probe(&below, &meta(&below)).unwrap();
            assert_eq!(deep.kind, VolumeKind::Network, "the longest prefix wins");
            assert_eq!(deep.volume.stable_id.as_deref(), Some("nfs://nas/astro"));
            assert_eq!(
                OsVolumes.handle_volume(&below, &meta(&below)),
                None,
                "a share has no handle"
            );
        }
        let after = OsVolumes.probe(&below, &meta(&below)).unwrap();
        assert_eq!(after.volume.stable_id, before.volume.stable_id);
        assert_eq!(after.kind, VolumeKind::Local);
    }

    #[test]
    fn a_volume_without_an_id_is_refused_as_the_real_probe_refuses_it() {
        let folder = tempfile::tempdir().unwrap();
        let _guard = on(folder.path(), VolumeSpec { stable_id: None, ..VolumeSpec::ext4("x") });
        let refused = OsVolumes.probe(folder.path(), &meta(folder.path())).unwrap_err();
        assert!(refused.to_string().contains("unqualified"), "{refused}");
        assert_eq!(OsVolumes.handle_volume(folder.path(), &meta(folder.path())), None);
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

    #[test]
    fn a_cache_over_the_fake_keeps_one_probe_per_root_and_misses_on_an_override() {
        let folder = tempfile::tempdir().unwrap();
        let cache = VolumeCache::default();
        let first = cache.probe(folder.path(), &meta(folder.path())).unwrap();
        let second = cache.probe(folder.path(), &meta(folder.path())).unwrap();
        assert_eq!(first.volume, second.volume);
        let _guard = on(folder.path(), VolumeSpec::fat("FAT-3"));
        let other = cache.probe(folder.path(), &meta(folder.path())).unwrap();
        assert_eq!(other.volume.filesystem, "vfat", "another id is another volume, not a hit");
    }
}
