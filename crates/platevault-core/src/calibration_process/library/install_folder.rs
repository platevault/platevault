// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// The install folder below the Calibration location, opened one level at a
/// time from the registered root (review 9, blocker 1). It never makes the
/// root itself: a vanished root leaves the first level nothing to be made in.
///
/// On Linux and macOS each level is a directory handle opened relative to the
/// verified one above it (`mkdirat`/`openat`, no links followed), and the
/// stage and the install are created and renamed relative to the last
/// handle, so a folder swapped at a path afterwards receives no write. On
/// Windows the same holds through folder handles
/// ([`fs_dir_handle_windows::Dir`]: `NtCreateFile` with `RootDirectory`,
/// `FileRenameInformation` without replace; astro_plan-9nzb3). On other platforms
/// each level's `(volume, file ID)` is recorded after it is made and checked
/// again immediately before and after every write; anything that differs
/// refuses. shortcut: that leaves a race between the check and the write on
/// those platforms (a folder swapped in that gap), accepted until a
/// supported target needs it.
///
/// Nothing made here is removed again: a refusal leaves any folder it made.
pub(super) struct InstallFolder {
    /// Each level from the root down, with the identity it was opened as.
    pub(super) chain: Vec<(PathBuf, crate::FileIdentity)>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) handle: rustix::fd::OwnedFd,
    /// The last level's folder handle; entries are made relative to it.
    #[cfg(windows)]
    pub(super) handle: fs_dir_handle_windows::Dir,
    /// The device the registered root's handle is on.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) root_dev: rustix::fs::Dev,
}

impl InstallFolder {
    /// Open `folder` below `root`; with `create`, make each missing level
    /// (calling the hook with its path first).
    pub(super) fn open(
        root: &CalibrationRoot,
        folder: &Path,
        mut create: Option<&mut dyn FnMut(&Path)>,
    ) -> Result<Self, StepError> {
        let relative = folder.strip_prefix(&root.path).map_err(|_| {
            import_error(format!("{} is not below the Calibration location", folder.display()))
        })?;
        root.check()?;
        let identity =
            crate::inventory::observe_folder_identity(&root.path).map_err(import_error)?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let handle = open_dir(rustix::fs::CWD, &root.path).map_err(import_error)?;
        #[cfg(windows)]
        let handle = fs_dir_handle_windows::Dir::open(&root.path).map_err(import_error)?;
        let mut this = Self {
            chain: vec![(root.path.clone(), identity)],
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            root_dev: rustix::fs::fstat(&handle)
                .map_err(|error| import_error(std::io::Error::from(error)))?
                .st_dev,
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            handle,
        };
        // The handle is the folder the check validated.
        this.verify()?;
        root.check()?;
        let mut current = root.path.clone();
        for part in relative.components() {
            let std::path::Component::Normal(part) = part else {
                return Err(import_error(format!("{} is not a plain path", folder.display())));
            };
            current.push(part);
            if let Some(hook) = create.as_mut() {
                hook(&current);
            }
            root.check()?;
            this.verify()?;
            if create.is_some() {
                // The folder the new one goes in is on the registered volume
                // with stable IDs, checked on the opened handle before each
                // mkdirat (review 10, blocker 5). The parent is synced after
                // every mkdirat, on EEXIST too, so a retry after a failed or
                // interrupted sync performs it before anything is published
                // (review 11, blocker 3).
                this.on_registered_volume(root)?;
                this.make(part, &current)?;
                this.sync()?;
            }
            this.descend(part, &current)?;
            root.check()?;
            this.verify()?;
        }
        Ok(this)
    }

    /// Refuse unless every level still names the object it was opened as.
    pub(super) fn verify(&self) -> Result<(), StepError> {
        for (path, identity) in &self.chain {
            let now = crate::inventory::observe_folder_identity(path);
            if now.as_ref().ok() != Some(identity) {
                return Err(import_error(format!(
                    "{} is not the folder Import opened; it leads outside the Calibration location",
                    path.display()
                )));
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::fs::{fstat, statat, AtFlags, CWD};
            let os = |error: rustix::io::Errno| import_error(std::io::Error::from(error));
            let held = fstat(&self.handle).map_err(os)?;
            let (path, _) = self.chain.last().expect("the root is always there");
            let named = statat(CWD, path, AtFlags::SYMLINK_NOFOLLOW).map_err(os)?;
            let same = held.st_dev == named.st_dev && held.st_ino == named.st_ino;
            if !same {
                return Err(import_error(format!(
                    "{} is not the folder Import opened",
                    path.display()
                )));
            }
        }
        #[cfg(windows)]
        {
            let (path, _) = self.chain.last().expect("the root is always there");
            if !handle_names(self.handle.as_file(), path) {
                return Err(import_error(format!(
                    "{} is not the folder Import opened",
                    path.display()
                )));
            }
        }
        Ok(())
    }

    /// Refuse unless this level is on the registered volume, with stable
    /// file IDs: its recorded identity, and on Linux and macOS the device of
    /// the opened handle itself.
    pub(super) fn on_registered_volume(&self, root: &CalibrationRoot) -> Result<(), StepError> {
        let (path, identity) = self.chain.last().expect("the root is always there");
        #[cfg(test)]
        let identity = &tests::seen_level(path, identity);
        let same = installable(identity, root);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let same = {
            let held = rustix::fs::fstat(&self.handle)
                .map_err(|error| import_error(std::io::Error::from(error)))?;
            same && held.st_dev == self.root_dev
        };
        if !same {
            return Err(import_error(format!(
                "{} is on another volume than the Calibration location, or one without stable \
                 file IDs; Import makes no folder there",
                path.display()
            )));
        }
        Ok(())
    }

    /// Flush this folder, so a name just made in it survives a power loss.
    pub(super) fn sync(&self) -> Result<(), StepError> {
        #[cfg(test)]
        tests::count_folder_sync()?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let synced = rustix::fs::fsync(&self.handle).map_err(std::io::Error::from);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let synced = crate::custody::transfer::sync_folder(
            &self.chain.last().expect("the root is always there").0,
        );
        synced.map_err(import_error)
    }

    /// Make `part` in this folder, unless it is already there.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn make(&self, part: &std::ffi::OsStr, _: &Path) -> Result<(), StepError> {
        match rustix::fs::mkdirat(&self.handle, part, rustix::fs::Mode::from_raw_mode(0o777)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => Ok(()),
            Err(error) => Err(import_error(std::io::Error::from(error))),
        }
    }

    #[cfg(windows)]
    pub(super) fn make(&self, part: &std::ffi::OsStr, _: &Path) -> Result<(), StepError> {
        match self.handle.create_dir(part) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(import_error(error)),
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    pub(super) fn make(&self, _: &std::ffi::OsStr, path: &Path) -> Result<(), StepError> {
        match fs::create_dir(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(import_error(error)),
        }
    }

    pub(super) fn descend(&mut self, part: &std::ffi::OsStr, path: &Path) -> Result<(), StepError> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.handle = open_dir(&self.handle, part).map_err(import_error)?;
        }
        #[cfg(windows)]
        {
            self.handle = self.handle.open_dir(part).map_err(import_error)?;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let _ = part;
        let identity = crate::inventory::observe_folder_identity(path).map_err(import_error)?;
        self.chain.push((path.to_path_buf(), identity));
        Ok(())
    }

    /// Create `name` new in this folder, for reading and writing, with the
    /// source's permission bits `mode` on Linux and macOS.
    pub(super) fn create_new(
        &self,
        name: &std::ffi::OsStr,
        mode: u32,
    ) -> std::io::Result<fs::File> {
        self.verify().map_err(|error| std::io::Error::other(error.detail))?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let file = create_new_at(&self.handle, name, mode)?;
        #[cfg(windows)]
        let file = {
            let _ = mode;
            self.handle.create_file(name)?
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let file = {
            let _ = mode;
            let (path, _) = self.chain.last().expect("the root is always there");
            fs::OpenOptions::new().read(true).write(true).create_new(true).open(path.join(name))?
        };
        Ok(file)
    }

    /// The identity of the entry `name` in this folder, read relative to the
    /// opened folder on Linux and macOS, no link followed.
    pub(super) fn entry(&self, name: &std::ffi::OsStr) -> std::io::Result<impl PartialEq> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let id = {
            use rustix::fs::{statat, AtFlags};
            let stat = statat(&self.handle, name, AtFlags::SYMLINK_NOFOLLOW)?;
            (stat.st_dev, stat.st_ino)
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let id = {
            let (path, _) = self.chain.last().expect("the root is always there");
            InventoryProbe::default()
                .fingerprint(&path.join(name))
                .map_err(|error| std::io::Error::other(error.to_string()))?
                .identity
        };
        Ok(id)
    }

    /// Rename `from` to `to` in this folder, never replacing an entry; the
    /// renamed object keeps its identity. With `link`, a hard link publishes
    /// it instead, on Linux and macOS only. Without `link`, a volume that has
    /// no no-replace rename but may link answers `WouldBlock`: the caller
    /// saves its link mark, then calls again with `link` (review 2113-3). On
    /// Windows the rename moves the object of the handle it opened on `from`,
    /// and only when that handle is the journaled `staged` identity
    /// ([`held_is`]); otherwise `InvalidData`, nothing renamed (review 2279-2,
    /// finding 3). Elsewhere no call renames by handle: the caller checks
    /// `from` by name before and `to` after.
    pub(super) fn rename_noreplace(
        &self,
        from: &std::ffi::OsStr,
        to: &std::ffi::OsStr,
        link: bool,
        staged: &crate::FileIdentity,
    ) -> std::io::Result<()> {
        self.verify().map_err(|error| std::io::Error::other(error.detail))?;
        #[cfg(test)]
        let lacks = tests::volume_lacks();
        #[cfg(all(not(test), feature = "test-pacing"))]
        let lacks =
            super::super::pacing::volume_lacks(&self.chain.last().expect("the root is there").0);
        #[cfg(all(not(test), not(feature = "test-pacing")))]
        let lacks = 0_u8;
        let unsupported = || {
            std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "this volume has neither a no-replace rename nor hard links",
            )
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::fs::{linkat, renameat_with, AtFlags, RenameFlags};
            use rustix::io::Errno;
            let _ = staged;
            let renamed = if link || lacks >= 1 {
                Err(Errno::INVAL)
            } else {
                renameat_with(&self.handle, from, &self.handle, to, RenameFlags::NOREPLACE)
            };
            match renamed {
                Ok(()) => return Ok(()),
                // macOS has both ENOTSUP and EOPNOTSUPP; Linux one value.
                Err(errno)
                    if [Errno::INVAL, Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOSYS]
                        .contains(&errno) => {}
                Err(error) => return Err(error.into()),
            }
            if lacks >= 2 {
                return Err(unsupported());
            }
            if !link {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "the link mark must be saved before a link publishes",
                ));
            }
            // A hard link refuses a taken name atomically and keeps the
            // stage's identity, so the journal still names the install
            // (astro_plan-z7hm8). A volume without links either refuses as
            // before: no copy is made in its place.
            match linkat(&self.handle, from, &self.handle, to, AtFlags::empty()) {
                Ok(()) => {}
                Err(errno)
                    if [Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOSYS, Errno::PERM]
                        .contains(&errno) =>
                {
                    return Err(unsupported());
                }
                Err(error) => return Err(error.into()),
            }
            // The stage's name stays: no call removes a name only while it
            // names this object, so removing it could take a replacement
            // (review 2113-1, blocker 3). [`drop_stage`] logs the leftover.
        }
        #[cfg(windows)]
        {
            if lacks >= 2 || link {
                return Err(unsupported());
            }
            self.handle.rename_noreplace_checked(from, to, |file| held_is(file, self, staged))?;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            if lacks >= 2 || link {
                return Err(unsupported());
            }
            let _ = staged;
            let (path, _) = self.chain.last().expect("the root is always there");
            crate::custody::transfer::rename_keeping_identity(&path.join(from), &path.join(to))?;
        }
        Ok(())
    }
}

/// A directory handle on `path` relative to `at`, following no link.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn open_dir<Fd: rustix::fd::AsFd, P: rustix::path::Arg>(
    at: Fd,
    path: P,
) -> std::io::Result<rustix::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(rustix::fs::openat(at, path, flags, Mode::empty())?)
}

/// Move the journaled staging file to `target` without replacing anything
/// ([`crate::custody::transfer::move_noreplace`]), and return `current` with
/// the object now at `target` journaled as its install. It runs with the
/// catalog writer held on `current`'s revision ([`Catalog`]'s
/// `calibration_process_guarded`), and first re-checks that the journal still
/// names this staging file for `target`, that both lie below the Calibration
/// location, and that the staging file is still the journaled object (review
/// 6, blocker 5). A changed stage stays where it is. An entry that appeared
/// at `target` is `NameTaken`, untouched. On a volume without a no-replace
/// rename it returns `current` with only the link mark set and no install:
/// the caller saves that, then calls again to link (review 2113-3).
///
/// [`Catalog`]: persistence_library::Catalog
pub(super) fn place(
    root: &CalibrationRoot,
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    current: &CalibrationProcess,
) -> Result<CalibrationProcess, StepError> {
    place_with(root, staging, target, staged, current, &mut || {})
}

/// [`place`], running `before_rename` between the last check of the stage
/// and its publication (a test replaces the stage there).
pub(super) fn place_with(
    root: &CalibrationRoot,
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    current: &CalibrationProcess,
    before_rename: &mut dyn FnMut(),
) -> Result<CalibrationProcess, StepError> {
    let journaled = current.import_target.as_ref() == Some(&NativePath::from_path(target))
        && current.import_staging.as_ref() == Some(&NativePath::from_path(staging))
        && current.import_staged.as_ref() == Some(staged);
    if !journaled {
        return Err(import_error("the journal no longer names this install; the stage stays"));
    }
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    if staging.parent() != Some(folder) {
        return Err(import_error("the stage is not in the install folder; it stays"));
    }
    let (Some(from), Some(to)) = (staging.file_name(), target.file_name()) else {
        return Err(import_error("no file name"));
    };
    // The folder opened again from the verified root; the rename happens
    // relative to it (review 9, blocker 1).
    let opened = InstallFolder::open(root, folder, None)?;
    require_contained(&root.path, staging).map_err(import_error)?;
    // The entry the folder handle names, pinned before the stage is proved
    // and checked again right before the rename: placement publishes only
    // the entry it staged (review 10, blocker 6). On Windows the rename
    // itself moves the object of a handle checked against the journaled
    // identity (review 2279-2, finding 3). shortcut: Linux and macOS have no
    // rename by handle, so there an entry swapped between that last check
    // and the rename itself is caught only after it (the identity check
    // below); upgrade if such a call becomes available.
    let changed = || {
        import_error(format!(
            "{} changed before publication; it stays and the attempt needs attention",
            staging.display()
        ))
    };
    let pinned = opened.entry(from).map_err(import_error)?;
    if !same_object(staging, staged) {
        return Err(import_error(format!(
            "{} is not the staged master any more; it stays",
            staging.display()
        )));
    }
    if opened.entry(from).map_err(import_error)? != pinned {
        return Err(changed());
    }
    before_rename();
    opened.verify()?;
    if opened.entry(from).ok().as_ref() != Some(&pinned) {
        return Err(changed());
    }
    // A rename keeps the staged identity, which the journal recorded before
    // the move: a stop before the catalog commits still finds this object at
    // the target as its own (review 7, blocker 2). A hard link, where the
    // volume has no no-replace rename, keeps it too. A volume that could only
    // publish a copy, with an identity known only after it appears, refuses.
    match opened.rename_noreplace(from, to, current.import_linking, &staged.identity) {
        Ok(()) => {}
        // The handle Windows renames by is not the journaled stage: nothing
        // was renamed (review 2279-2, finding 3).
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => return Err(changed()),
        // No no-replace rename: save the link mark alone first, so a resumed
        // Import knows a link may publish this stage (review 2113-3). The
        // stage stays untouched until the next transaction links it.
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
            let mut next = current.clone();
            next.import_linking = true;
            return Ok(next);
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds another file", target.display()),
            ));
        }
        // Neither a no-replace rename nor a hard link: the stage is
        // installed by a copy, journaled before any byte is written
        // (astro_plan-ih7r5). Windows never gets here: its move is a
        // no-replace publish.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
            return mark_copy(&opened, from, to, staged, current);
        }
        Err(error) => return Err(import_error(error)),
    }
    opened.verify()?;
    if opened.entry(to).ok().as_ref() != Some(&pinned) {
        return Err(import_error(format!(
            "{} is not the entry the install staged; it stays and the attempt needs attention",
            target.display()
        )));
    }
    let expected = staged.identity.clone();
    let now = InventoryProbe::default().fingerprint(target).map_err(import_error)?;
    if now.identity != expected {
        return Err(import_error(format!(
            "{} is not the object the install put there",
            target.display()
        )));
    }
    let mut next = current.clone();
    next.import_installed = Some(crate::ObservationFingerprint {
        content_sha256: staged.content_sha256.clone(),
        ..now
    });
    Ok(next)
}

/// The journaled stage's name after a linked install: it stays,
/// because no call removes a name only while it names one object, so a
/// removal could take a file that replaced the stage (review 2113-1, blocker
/// 3). The leftover holds the master's bytes and is logged for clearing.
pub(super) fn drop_stage(staging: Option<&Path>, staged: Option<&crate::ObservationFingerprint>) {
    if let (Some(staging), Some(_)) = (staging, staged) {
        if fs::symlink_metadata(staging).is_ok() {
            tracing::info!(
                stage = %staging.display(),
                "the Import stage's name stays beside the install; clear it by hand"
            );
        }
    }
}

/// Whether the stable file ID `id` tells an entry made under a reused
/// number apart from the one recorded: on Unix only with the kernel file
/// handle part, whose inode generation changes on reuse
/// ([`crate::FileIdentity::unix_file_id`]); an NTFS file index carries a
/// reuse sequence.
pub(super) fn tells_reuse_apart(id: Option<&str>) -> bool {
    #[cfg(unix)]
    {
        id.is_some_and(|id| id.contains(':'))
    }
    #[cfg(not(unix))]
    {
        id.is_some()
    }
}

/// The stable file ID of the object `file` holds open, read through that
/// handle itself: on Unix its inode number and, on Linux, the kernel file
/// handle read from it; on Windows its file index. `None` when it can't be
/// read.
pub(super) fn held_file_id(file: &fs::File) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        #[cfg(test)]
        if crate::inventory::reads_inode_only() {
            return Some(crate::FileIdentity::unix_file_id(1, None));
        }
        let inode = file.metadata().ok()?.ino();
        let kernel = fs_file_handle_linux::of_file(file).ok()?;
        Some(crate::FileIdentity::unix_file_id(inode, kernel.as_deref()))
    }
    #[cfg(windows)]
    {
        let info = winapi_util::file::information(file).ok()?;
        Some(format!("{:016X}", info.file_index()))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        None
    }
}

/// Whether `a` and `b` name one entry now, as a hard link does: on Unix by
/// device and inode. Elsewhere Import makes no link, so never.
pub(super) fn names_one_entry(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (Ok(a), Ok(b)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else {
            return false;
        };
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        false
    }
}

/// Whether the object `file` holds is `claim`, read through that handle
/// alone (review 2113-2, blocker 4). A file ID is volume-local, so the volume
/// comes from the handle too, never from a path lookup: on Linux and macOS
/// its device is the device of the verified root's handle in `opened`, on
/// Windows its volume serial is the claim's volume. Its file ID
/// ([`held_file_id`]) is the claim's.
pub(super) fn held_is(
    file: &fs::File,
    opened: &InstallFolder,
    claim: &crate::FileIdentity,
) -> bool {
    let same_id = claim.file_id.is_some() && held_file_id(file) == claim.file_id;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        same_id && rustix::fs::fstat(file).is_ok_and(|held| held.st_dev == opened.root_dev)
    }
    #[cfg(windows)]
    {
        let _ = opened;
        // The spelling the volume probe records for a serial.
        same_id
            && winapi_util::file::information(file).is_ok_and(|info| {
                Some(format!("{:08X}", info.volume_serial_number())) == claim.volume.stable_id
            })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (opened, same_id);
        false
    }
}

/// The placed install's last checks, on the journaled object itself: below
/// the registered Calibration location, the `installed` identity before and
/// after its bytes are read through one handle, flushed with its folder, and
/// holding the master's bytes (review 7, blocker 4). The opened handle's own
/// volume and file ID are the journaled ones ([`held_is`]). Returns its
/// digest and the journaled identity, which Register then holds the file to.
pub(super) fn finish_install(
    root: &CalibrationRoot,
    target: &Path,
    installed: &crate::ObservationFingerprint,
) -> Result<(String, crate::ObservationFingerprint), StepError> {
    finish_install_with(root, target, installed, sync_install)
}

/// [`finish_install`] with the flush `sync` (a test fails it).
pub(super) fn finish_install_with(
    root: &CalibrationRoot,
    target: &Path,
    installed: &crate::ObservationFingerprint,
    sync: SyncInstall,
) -> Result<(String, crate::ObservationFingerprint), StepError> {
    root.check()?;
    require_contained(&root.path, target).map_err(import_error)?;
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let opened = InstallFolder::open(root, folder, None)?;
    let is_installed = || {
        InventoryProbe::default().fingerprint(target).is_ok_and(|now| {
            now.identity.file_id.is_some()
                && now.identity == installed.identity
                && now.size_bytes == installed.size_bytes
        })
    };
    let not_installed =
        || import_error(format!("{} is not the object this process installed", target.display()));
    if !is_installed() {
        return Err(not_installed());
    }
    let handle = fs::File::open(target).map_err(import_error)?;
    if !held_is(&handle, &opened, &installed.identity) {
        return Err(not_installed());
    }
    sync(&handle, target)?;
    let sha256 = sha256_of_file(&handle).map_err(import_error)?;
    opened.verify()?;
    if !is_installed()
        || !handle_names(&handle, target)
        || !held_is(&handle, &opened, &installed.identity)
    {
        return Err(not_installed());
    }
    if installed.content_sha256.as_deref() != Some(sha256.as_str()) {
        return Err(import_error(format!("{} does not hold the master's bytes", target.display())));
    }
    Ok((sha256, installed.clone()))
}

/// Whether a folder observed as `folder` can hold an install: on the
/// registered volume, with a stable file ID (review 7, blocker 3).
pub(super) fn installable(folder: &crate::FileIdentity, root: &CalibrationRoot) -> bool {
    folder.volume == root.location.identity.volume && folder.file_id.is_some()
}

/// The SHA-256 of the bytes `file` holds, read from its start.
pub(super) fn sha256_of_file(mut file: &fs::File) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek};
    file.seek(std::io::SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..read]);
    }
}

/// Whether `path` still names the file `handle` holds: on Unix by device and
/// inode, on Windows by the volume serial and file index of both handles.
pub(super) fn handle_names(handle: &fs::File, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (Ok(held), Ok(named)) = (handle.metadata(), fs::symlink_metadata(path)) else {
            return false;
        };
        held.dev() == named.dev() && held.ino() == named.ino()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let Ok(named) = fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        else {
            return false;
        };
        let (Ok(held), Ok(named)) =
            (winapi_util::file::information(handle), winapi_util::file::information(&named))
        else {
            return false;
        };
        held.volume_serial_number() == named.volume_serial_number()
            && held.file_index() == named.file_index()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (handle, path);
        false
    }
}
