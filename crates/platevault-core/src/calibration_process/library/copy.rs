// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// The needs-attention outcome of a copy install: nothing changed, no file
/// made or removed.
pub(super) fn copy_attention(detail: impl std::fmt::Display) -> StepError {
    import_error(format!("{detail}; every file stays and the attempt needs attention"))
}

/// A read-only handle on `name` in `opened`'s folder, no link followed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn open_in(opened: &InstallFolder, name: &std::ffi::OsStr) -> std::io::Result<fs::File> {
    use rustix::fs::{openat, Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    Ok(fs::File::from(openat(&opened.handle, name, flags, Mode::empty())?))
}

/// The stage `name`, opened and proved through its own handle: the journaled
/// volume and file ID, size and, when given, permission bits. Returns the
/// handle whose bytes and permissions are copied (astro_plan-ih7r5, point 4).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn prove_stage(
    opened: &InstallFolder,
    name: &std::ffi::OsStr,
    staged: &crate::ObservationFingerprint,
    mode: Option<u32>,
) -> Result<fs::File, StepError> {
    use std::os::unix::fs::MetadataExt;
    let changed = || copy_attention("the stage is not the journaled one any more");
    let stage = open_in(opened, name).map_err(import_error)?;
    let held = stage.metadata().map_err(import_error)?;
    if !held_is(&stage, opened, &staged.identity)
        || held.len() != staged.size_bytes
        || mode.is_some_and(|mode| held.mode() & 0o7777 != mode)
    {
        return Err(changed());
    }
    Ok(stage)
}

/// Mark the install as a copy: the stage proved through its handle, the
/// target name free, the final permission bits read from that handle. The
/// mark is saved before the claim file exists (astro_plan-ih7r5).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn mark_copy(
    opened: &InstallFolder,
    from: &std::ffi::OsStr,
    to: &std::ffi::OsStr,
    staged: &crate::ObservationFingerprint,
    current: &CalibrationProcess,
) -> Result<CalibrationProcess, StepError> {
    use std::os::unix::fs::MetadataExt;
    let stage = prove_stage(opened, from, staged, None)?;
    match opened.entry(to) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {
            return Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds another file", to.to_string_lossy()),
            ));
        }
        Err(error) => return Err(import_error(error)),
    }
    let mode = stage.metadata().map_err(import_error)?.mode() & 0o7777;
    let mut next = current.clone();
    next.import_linking = false;
    next.import_copy = Some(ImportCopy { mode, claimed: None });
    Ok(next)
}

/// The journal still names this install, marked as a copy.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn copy_journal<'a>(
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    current: &'a CalibrationProcess,
) -> Result<&'a ImportCopy, StepError> {
    let journaled = current.import_target.as_ref() == Some(&NativePath::from_path(target))
        && current.import_staging.as_ref() == Some(&NativePath::from_path(staging))
        && current.import_staged.as_ref() == Some(staged);
    match current.import_copy.as_ref() {
        Some(copy) if journaled && staging.parent() == target.parent() => Ok(copy),
        _ => Err(import_error("the journal no longer names this install; the stage stays")),
    }
}

/// Make the claim: an empty private file at the target name, created
/// exclusively, its identity read through the handle that created it and
/// returned in the next journal, which the caller saves in the same
/// transaction (astro_plan-ih7r5, point 1). The stage is proved first; a
/// name already taken is `NameTaken`, untouched. A stop between the create
/// and the commit leaves an unnamed empty file, which recovery treats as
/// needing attention (point 6).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn claim_copy(
    root: &CalibrationRoot,
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    current: &CalibrationProcess,
) -> Result<(CalibrationProcess, fs::File), StepError> {
    let copy = copy_journal(staging, target, staged, current)?;
    if copy.claimed.is_some() {
        return Err(import_error("the target is already claimed; recovery decides"));
    }
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let (Some(from), Some(to)) = (staging.file_name(), target.file_name()) else {
        return Err(import_error("no file name"));
    };
    let opened = InstallFolder::open(root, folder, None)?;
    prove_stage(&opened, from, staged, Some(copy.mode))?;
    let file = match opened.create_new(to, 0o600) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds another file", target.display()),
            ));
        }
        Err(error) => return Err(import_error(error)),
    };
    let identity = crate::FileIdentity {
        volume: staged.identity.volume.clone(),
        file_id: held_file_id(&file),
    };
    if !held_is(&file, &opened, &identity) || !handle_names(&file, target) {
        return Err(copy_attention(format!(
            "{} was made, but its file ID can't be read through its own handle",
            target.display()
        )));
    }
    let mut next = current.clone();
    next.import_copy = Some(ImportCopy { mode: copy.mode, claimed: Some(identity) });
    Ok((next, file))
}

/// Copy the proved stage into the claim, through the claim's own handle:
/// bytes hashed as they are read from the stage handle, flushed, read back,
/// then the final permission bits applied with `fchmod` on that handle and
/// flushed again, so no step reopens the target for writing (a `0444`
/// master needs none). Nothing is ever truncated or rewritten by name; a
/// failure leaves the claim as it is (astro_plan-ih7r5).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn fill_copy(
    root: &CalibrationRoot,
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    copy: &ImportCopy,
    claim: fs::File,
) -> Result<fs::File, StepError> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use std::os::unix::fs::MetadataExt;
    let claimed =
        copy.claimed.as_ref().ok_or_else(|| import_error("the claim was not journaled"))?;
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let from = staging.file_name().ok_or_else(|| import_error("no file name"))?;
    let opened = InstallFolder::open(root, folder, None)?;
    let proved = |claim: &fs::File| held_is(claim, &opened, claimed) && handle_names(claim, target);
    if !proved(&claim) {
        return Err(copy_attention(format!(
            "{} is not the claim this install made",
            target.display()
        )));
    }
    let mut stage = prove_stage(&opened, from, staged, Some(copy.mode))?;
    // In userspace, so every byte is hashed (`io::copy` may skip the read).
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    let mut writer = &claim;
    loop {
        let read = match stage.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(import_error(error)),
        };
        hasher.update(&buffer[..read]);
        writer.write_all(&buffer[..read]).map_err(import_error)?;
    }
    let digest = hex::encode(hasher.finalize());
    if staged.content_sha256.as_deref() != Some(digest.as_str()) {
        return Err(copy_attention("the stage's bytes are not the journaled digest"));
    }
    let flush = |claim: &fs::File| fs_pathsafe::sync::sync(claim).map_err(import_error);
    flush(&claim)?;
    let read_back = sha256_of_file(&claim).map_err(import_error)?;
    if read_back != digest || claim.metadata().map_err(import_error)?.len() != staged.size_bytes {
        return Err(copy_attention(format!(
            "{} does not read back as the master",
            target.display()
        )));
    }
    #[cfg(feature = "test-pacing")]
    if super::super::pacing::copy_stop(target, "written") {
        super::super::pacing::record_stop(target);
        return Err(import_error("a test stopped the copy"));
    }
    rustix::fs::fchmod(&claim, rustix::fs::Mode::from_raw_mode((copy.mode & 0o7777) as _))
        .map_err(|error| import_error(std::io::Error::from(error)))?;
    if claim.metadata().map_err(import_error)?.mode() & 0o7777 != copy.mode {
        return Err(copy_attention(format!(
            "{} did not take the master's permission bits",
            target.display()
        )));
    }
    flush(&claim)?;
    opened.sync()?;
    if !proved(&claim) {
        return Err(copy_attention(format!("{} was replaced while copied", target.display())));
    }
    Ok(claim)
}

/// The receipt for a complete claim: the claim re-proved through `claim`'s
/// own handle (volume and file ID, name, size, permission bits), then
/// journaled as the install. `claim` is returned so it stays open until the
/// caller's transaction has committed (astro_plan-ih7r5).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn receipt_copy(
    root: &CalibrationRoot,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    claim: fs::File,
    current: &CalibrationProcess,
) -> Result<(CalibrationProcess, fs::File), StepError> {
    use std::os::unix::fs::MetadataExt;
    let copy = current.import_copy.as_ref().filter(|_| {
        current.import_target.as_ref() == Some(&NativePath::from_path(target))
            && current.import_installed.is_none()
    });
    let Some((copy, claimed)) = copy.and_then(|copy| Some((copy, copy.claimed.as_ref()?))) else {
        return Err(import_error("the journal holds no claim for this install"));
    };
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let opened = InstallFolder::open(root, folder, None)?;
    let held = claim.metadata().map_err(import_error)?;
    let not_claim =
        || copy_attention(format!("{} is not the claim this install made", target.display()));
    if !held_is(&claim, &opened, claimed)
        || !handle_names(&claim, target)
        || held.len() != staged.size_bytes
        || held.mode() & 0o7777 != copy.mode
    {
        return Err(not_claim());
    }
    let now = InventoryProbe::default().fingerprint(target).map_err(import_error)?;
    if now.identity != *claimed {
        return Err(not_claim());
    }
    let mut next = current.clone();
    next.import_installed = Some(crate::ObservationFingerprint {
        content_sha256: staged.content_sha256.clone(),
        ..now
    });
    Ok((next, claim))
}

/// Recover an attempt journaled as a copy install (astro_plan-ih7r5). It
/// never writes bytes: it accepts a claim that is already complete, proved
/// through its own handle by volume and file ID and by digest, and finishes
/// its permission bits, receipt and flush. Anything else (a claim that is
/// partial, replaced, or whose file ID can't tell reuse apart; an unnamed
/// empty file left by a stop between create and commit; a missing or
/// changed stage) needs attention, and every file stays. An outstanding
/// claim is decided here, before `installed.or(staged)` is ever read.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn resume_copied(
    root: &CalibrationRoot,
    target: &Path,
    staging: Option<&Path>,
    staged: Option<&crate::ObservationFingerprint>,
    installed: Option<&crate::ObservationFingerprint>,
    copy: &ImportCopy,
    sync: SyncInstall,
) -> Result<Resume, StepError> {
    use std::os::unix::fs::MetadataExt;
    if let Some(installed) = installed {
        if copy.claimed.as_ref() != Some(&installed.identity) {
            return Err(copy_attention(format!(
                "{}'s receipt is not the journaled claim",
                target.display()
            )));
        }
        let (sha256, fingerprint) = finish_install_with(root, target, installed, sync)?;
        return Ok(Resume::Installed(sha256, fingerprint));
    }
    let Some(claimed) = copy.claimed.as_ref() else {
        // Marked, no claim journaled: a file at the target is an orphan of
        // a stop between create and commit, or someone else's.
        let proved = match (staging, staged) {
            (Some(staging), Some(staged)) => same_object(staging, staged),
            _ => false,
        };
        if !proved || present(target)? {
            return Err(copy_attention(format!(
                "{} was being installed by a copy; its stage is not intact or the name is taken",
                target.display()
            )));
        }
        return Ok(Resume::Claim);
    };
    let attention = |why: &str| {
        copy_attention(format!("{} was being installed by a copy: {why}", target.display()))
    };
    let Some(staged) = staged else { return Err(attention("its stage record is gone")) };
    // A file ID is volume-local: the same number on another volume is
    // another file, so no bit of it is touched (review 2240-1, finding 3).
    if claimed.volume != staged.identity.volume {
        return Err(attention("its claim is journaled on another volume"));
    }
    if !tells_reuse_apart(claimed.file_id.as_deref()) {
        return Err(attention("its file ID can't tell a reused number apart"));
    }
    require_contained(&root.path, target).map_err(import_error)?;
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let name = target.file_name().ok_or_else(|| import_error("no file name"))?;
    let opened = InstallFolder::open(root, folder, None)?;
    let Ok(handle) = open_in(&opened, name) else { return Err(attention("the claim is gone")) };
    let held = handle.metadata().map_err(import_error)?;
    if !held_is(&handle, &opened, claimed) || !handle_names(&handle, target) {
        return Err(attention("the target is not the claim"));
    }
    if held.len() != staged.size_bytes
        || sha256_of_file(&handle).map_err(import_error)?.as_str()
            != staged.content_sha256.as_deref().unwrap_or_default()
    {
        return Err(attention("the claim is partial or holds other bytes"));
    }
    let mode = held.mode() & 0o7777;
    if mode != copy.mode {
        if mode != 0o600 {
            return Err(attention("the claim has permission bits this install never set"));
        }
        // Through the proven read-only handle: a `0444` master needs no
        // write-open of its target.
        #[cfg(feature = "test-pacing")]
        super::super::pacing::before_copy_chmod(target);
        rustix::fs::fchmod(&handle, rustix::fs::Mode::from_raw_mode((copy.mode & 0o7777) as _))
            .map_err(|error| import_error(std::io::Error::from(error)))?;
    }
    sync(&handle, target)?;
    if !held_is(&handle, &opened, claimed) || !handle_names(&handle, target) {
        return Err(attention("the target changed while it was checked"));
    }
    Ok(Resume::Claimed(handle))
}

/// A copy install is only made on Linux and macOS.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn resume_copied(
    _: &CalibrationRoot,
    target: &Path,
    _: Option<&Path>,
    _: Option<&crate::ObservationFingerprint>,
    _: Option<&crate::ObservationFingerprint>,
    _: &ImportCopy,
    _: SyncInstall,
) -> Result<Resume, StepError> {
    Err(copy_attention(format!("{} was being installed by a copy", target.display())))
}

/// Whether anything is at `path`. Only `NotFound` reads as absent; any other
/// error (a permission or I/O failure) propagates, so an unreadable receipt
/// never counts as a missing file and nothing is changed (review 9,
/// blocker 3).
pub(super) fn present(path: &Path) -> Result<bool, StepError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(import_error(format!(
            "{} cannot be read ({error}); the attempt is left as it is",
            path.display()
        ))),
    }
}

/// Copy `source`, only while it holds the `expected` bytes, into the
/// journaled `staging` file, created new in its folder opened from the
/// verified Calibration location ([`InstallFolder`]) and synced; returns its
/// fingerprint with its digest. Nothing is ever deleted here (review 9,
/// blocker 2): a copy that fails keeps its journaled partial, which a retry
/// refuses, so the attempt needs attention instead of a deletion by name. A
/// file already at `staging` (left by a stop before its identity was
/// journaled) is refused, not copied over or beside. `before_create` runs
/// before each folder is made (a test removes or replaces folders there).
pub(super) fn stage_copy(
    root: &CalibrationRoot,
    source: &Path,
    staging: &Path,
    expected: Option<&str>,
    before_create: &mut dyn FnMut(&Path),
) -> Result<(PathBuf, crate::ObservationFingerprint), StepError> {
    let parent = staging.parent().ok_or_else(|| import_error("no folder"))?;
    let name = staging.file_name().ok_or_else(|| import_error("no file name"))?;
    // The registered folder first, so a missing one is never recreated
    // (review 7, blocker 1), then each folder below it, one at a time,
    // relative to the folder handles already verified (review 9, blocker 1).
    let folder = InstallFolder::open(root, parent, Some(before_create))?;
    // The install proves itself by file ID across a restart, so it lands
    // only on the registered volume, whose IDs registration proved stable
    // (review 7, blocker 3). A volume without stable IDs, such as exFAT,
    // gets no partial copy, now or on a retry (astro_plan-z7hm8).
    let identity = crate::inventory::observe_folder_identity(parent).map_err(import_error)?;
    if !installable(&identity, root) {
        return Err(import_error(format!(
            "{} is on another volume than the Calibration location, or one without stable \
             file IDs; Import installs only on the registered volume",
            parent.display()
        )));
    }
    let mut reader = fs::File::open(source).map_err(import_error)?;
    // The stage takes the master's permission bits before any byte is
    // written: a private master stays private, staged and installed.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        reader.metadata().map_err(import_error)?.permissions().mode()
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let mode = 0;
    let file = match folder.create_new(name, mode) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(import_error(format!(
                "{} is left from an earlier attempt that did not record it; it stays and the \
                 attempt needs attention",
                staging.display()
            )));
        }
        Err(error) => return Err(import_error(error)),
    };
    let failed = |error: StepError| {
        import_error(format!(
            "{}; the partial copy {} stays and the attempt needs attention",
            error.detail,
            staging.display()
        ))
    };
    folder.verify().map_err(failed)?;
    std::io::copy(&mut reader, &mut &file).map_err(import_error).map_err(failed)?;
    fs_pathsafe::sync::sync(&file).map_err(import_error).map_err(failed)?;
    let sha256 = sha256_of_file(&file).map_err(import_error).map_err(failed)?;
    if expected.is_some_and(|expected| expected != sha256) {
        return Err(failed(import_error("the master changed after Detect read it")));
    }
    let fingerprint =
        InventoryProbe::default().fingerprint(staging).map_err(import_error).map_err(failed)?;
    if !handle_names(&file, staging) {
        return Err(failed(import_error(format!(
            "{} was replaced while staged",
            staging.display()
        ))));
    }
    folder.verify().map_err(failed)?;
    Ok((
        staging.to_path_buf(),
        crate::ObservationFingerprint { content_sha256: Some(sha256), ..fingerprint },
    ))
}
