// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// What a resumed Import finds of its journaled install.
pub(super) enum Resume {
    /// The target is the object this process installed: its digest and
    /// fingerprint.
    Installed(String, crate::ObservationFingerprint),
    /// The journaled staging file is intact and the target is free.
    Install(PathBuf, crate::ObservationFingerprint),
    /// Nothing of this process's is there: stage a new copy.
    Stage,
    /// A copy install is marked and its claim not yet made; the stage is
    /// proved (astro_plan-ih7r5).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Claim,
    /// A copy install's claim is complete, proved through this handle, and
    /// has no receipt yet (astro_plan-ih7r5).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Claimed(fs::File),
}

/// `path` is the very object `staged` journaled: same volume and file ID
/// (a file system without stable IDs proves nothing), size and bytes.
pub(super) fn same_object(path: &Path, staged: &crate::ObservationFingerprint) -> bool {
    let Ok(now) = InventoryProbe::default().fingerprint(path) else { return false };
    now.identity.file_id.is_some()
        && now.identity == staged.identity
        && now.size_bytes == staged.size_bytes
        && staged.content_sha256.is_some()
        && sha256_of(path) == staged.content_sha256
}

pub(super) fn import_error(error: impl std::fmt::Display) -> StepError {
    StepError::new(ProcessReason::ImportFailed, error.to_string())
}

/// A handle on `file` the platform can flush: Windows' `FlushFileBuffers`
/// needs write access, so a read-only handle cannot (review 6, blocker 3).
/// It opens the existing file without truncating or creating it. Windows
/// stages carry no read-only attribute (the master's mode is not copied
/// there), so this open succeeds.
#[cfg(windows)]
pub(super) fn flush_handle(file: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new().write(true).open(file)
}

/// The install flush: the verified handle and the name it was verified at.
pub(super) type SyncInstall = fn(&fs::File, &Path) -> Result<(), StepError>;

/// Flush the verified install `held` (named `file`) and its folder to the
/// volume as the platform allows, and the folder sync custody uses, which
/// Windows skips; an error fails Import (review 5, blocker 9). On Linux and
/// macOS `fsync` works on the read handle itself, so an install that keeps
/// a read-only master's mode is never reopened for write (review 2113-4,
/// blocker B4). Windows flushes through [`flush_handle`].
pub(super) fn sync_install(held: &fs::File, file: &Path) -> Result<(), StepError> {
    #[cfg(windows)]
    {
        let _ = held;
        let handle = flush_handle(file).map_err(import_error)?;
        fs_pathsafe::sync::sync(&handle).map_err(import_error)?;
    }
    #[cfg(not(windows))]
    fs_pathsafe::sync::sync(held).map_err(import_error)?;
    let folder = file.parent().ok_or_else(|| import_error("no folder"))?;
    crate::custody::transfer::sync_folder(folder).map_err(import_error)
}

/// The state of a journaled install: the target when it is this process's
/// object (synced again before it counts), the staging file when it is, or a
/// new stage. The target is this process's object when it is the journaled
/// install (`installed`) or the journaled stage, renamed with its identity
/// kept; the same bytes under another identity are not. Any other entry at
/// the target is `NameTaken` and left alone. A file at the journaled staging
/// name that is not the journaled stage, including one whose identity was
/// never journaled, refuses: no second copy is made beside it.
///
/// An attempt journaled `linking` (its stage published, or about to be, by a
/// hard link) is recovered only by [`resume_linked`].
pub(super) fn resume_install(
    root: &CalibrationRoot,
    target: &Path,
    staging: Option<&Path>,
    staged: Option<&crate::ObservationFingerprint>,
    installed: Option<&crate::ObservationFingerprint>,
    linking: bool,
    sync: SyncInstall,
) -> Result<Resume, StepError> {
    if linking {
        return resume_linked(root, target, staging, staged, installed, sync);
    }
    if present(target)? {
        let owned = installed.or(staged);
        let ours = owned.is_some_and(|owned| {
            require_contained(&root.path, target).is_ok() && same_object(target, owned)
        });
        let Some(owned) = owned.filter(|_| ours) else {
            return Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds a file this process did not install", target.display()),
            ));
        };
        // The same held-object, digest and root checks a fresh placement
        // ends with, not a by-name reopen (review 9, blocker 3).
        let (sha256, fingerprint) = finish_install_with(root, target, owned, sync)?;
        return Ok(Resume::Installed(sha256, fingerprint));
    }
    match (staging, staged) {
        (Some(staging), Some(staged)) if same_object(staging, staged) => {
            Ok(Resume::Install(staging.to_path_buf(), staged.clone()))
        }
        // A journaled stage that is there but not provably this process's:
        // it stays, and no second full-size copy joins it (review 7,
        // blocker 3). The attempt needs attention.
        (Some(staging), _) if present(staging)? => Err(import_error(format!(
            "{} is left from an earlier attempt and is not the journaled stage; it stays \
             and the attempt needs attention",
            staging.display()
        ))),
        _ => Ok(Resume::Stage),
    }
}

/// Recover an attempt journaled as publishing by a hard link (review 2113-3,
/// conductor ruling on blocker 6). It completes only when the file ID tells
/// a reused number apart and both names are there, readable, and the one
/// journaled object: then the stage's name is that object too, so neither
/// name can be a replacement. Anything else needs review: nothing is
/// touched, and no stage or target is made, whatever names remain. A stop
/// between the mark and the link lands here too, with no target.
pub(super) fn resume_linked(
    root: &CalibrationRoot,
    target: &Path,
    staging: Option<&Path>,
    staged: Option<&crate::ObservationFingerprint>,
    installed: Option<&crate::ObservationFingerprint>,
    sync: SyncInstall,
) -> Result<Resume, StepError> {
    let proved = match (staging, staged) {
        (Some(staging), Some(staged)) => {
            let owned = installed.unwrap_or(staged);
            tells_reuse_apart(staged.identity.file_id.as_deref())
                && owned.identity == staged.identity
                && require_contained(&root.path, target).is_ok()
                && same_object(staging, staged)
                && same_object(target, owned)
                && names_one_entry(staging, target)
        }
        _ => false,
    };
    if !proved {
        return Err(import_error(format!(
            "{} was being installed by a link, and its names or file ID can't prove it is this \
             install; every file stays and the attempt needs attention",
            target.display()
        )));
    }
    let owned = installed.or(staged).expect("proved above");
    let (sha256, fingerprint) = finish_install_with(root, target, owned, sync)?;
    // The sync and digest read are slow: the stage's name may have gone or
    // been replaced meanwhile. It must still be the verified object, one
    // entry with the target, before the attempt counts; else it needs
    // review and nothing is touched (review 2113-4, blocker B6).
    let (staging, staged) = (staging.expect("proved above"), staged.expect("proved above"));
    let still_linked = names_one_entry(staging, target)
        && InventoryProbe::default().fingerprint(staging).is_ok_and(|now| {
            now.identity == staged.identity && now.size_bytes == staged.size_bytes
        })
        // Both names must still open for reading as the verified object: a
        // mode changed meanwhile leaves the held handle readable but
        // neither name (review 2113-5).
        && opens_as(root, staging, &staged.identity)
        && opens_as(root, target, &staged.identity);
    if !still_linked {
        return Err(import_error(format!(
            "{}'s stage name changed while the link install was verified; every file stays and \
             the attempt needs attention",
            target.display()
        )));
    }
    Ok(Resume::Installed(sha256, fingerprint))
}

/// Whether a fresh read-only open of `path`, not following a link, holds
/// `claim` ([`held_is`], against `path`'s folder opened from `root`).
pub(super) fn opens_as(root: &CalibrationRoot, path: &Path, claim: &crate::FileIdentity) -> bool {
    let Some(Ok(opened)) = path.parent().map(|folder| InstallFolder::open(root, folder, None))
    else {
        return false;
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{openat, Mode, OFlags, CWD};
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        openat(CWD, path, flags, Mode::empty())
            .is_ok_and(|fd| held_is(&fs::File::from(fd), &opened, claim))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (opened, claim);
        false
    }
}
