// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The volume holding a path on Windows, read through Win32 calls
//! (astro-plan-f2di3): no process is spawned, so a probe costs microseconds
//! where the PowerShell CIM query it replaces took seconds.
//!
//! [`volume`] asks `GetVolumePathNameW` for the mount point of the volume
//! holding the path, a drive root such as `C:\` or a mounted folder such as
//! `C:\Volumes\Captures\`, then reads that root's file system name and serial
//! (`GetVolumeInformationW`), its drive type (`GetDriveTypeW`) and the
//! `\\?\Volume{GUID}\` name of the local volume mounted there
//! (`GetVolumeNameForVolumeMountPointW`). A mapped network drive answers with
//! the file system and serial its server reports for the share, and has no
//! such name; neither has a SUBST drive. The answer describes the volume the
//! path names; a caller that needs the volume an entry is actually on
//! compares the serial with the one a handle on the entry reports.
//! [`drive_type`] is `GetDriveTypeW` alone, for a drive letter's root.
//! [`logical_drives`] and [`volume_mount_points`] list the drive letters and
//! every folder a volume is mounted at, for the folder chooser's side list.
//! [`without_error_dialogs`] runs a query with this thread's critical-error
//! dialogs off (`SetThreadErrorMode`), so an empty card-reader slot answers
//! `ERROR_NOT_READY` instead of asking the user to insert a disk.
//!
//! The crate allows `unsafe` at those calls, so `platevault_core` keeps
//! the workspace `forbid`. On every other target it is empty.
#![cfg(windows)]

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use fs_pathsafe::long_path;

use windows_sys::Win32::Foundation::{
    ERROR_MORE_DATA, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDiskSpaceInformationW, GetDriveTypeW,
    GetLogicalDrives, GetVolumeInformationByHandleW, GetVolumeInformationW,
    GetVolumeNameForVolumeMountPointW, GetVolumePathNameW, GetVolumePathNamesForVolumeNameW,
    DISK_SPACE_INFORMATION,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    GetThreadErrorMode, SetThreadErrorMode, SEM_FAILCRITICALERRORS, THREAD_ERROR_MODE,
};

/// `MAX_PATH`, the longest name `GetVolumeInformationW` reports.
const MAX_PATH: u32 = 260;

/// The volume holding a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// The volume's mount point, with its trailing `\`, as a plain drive path
    /// (`C:\`, `C:\Volumes\Captures\`) where Windows names it in its `\\?\`
    /// form.
    pub root: PathBuf,
    /// The file system name, such as `NTFS`, `ReFS`, `FAT32` or `exFAT`.
    pub filesystem: String,
    /// The volume serial number.
    pub serial: u32,
    /// The `GetDriveTypeW` answer: 2 removable, 3 fixed, 4 remote (a mapped
    /// share), 5 optical, 6 RAM disk; 0 or 1 where Windows cannot tell.
    pub drive_type: u32,
    /// The `\\?\Volume{GUID}\` name of the local volume mounted at `root`;
    /// `None` where `root` is no volume mount point, as for a mapped share or
    /// a SUBST drive.
    pub name: Option<OsString>,
}

/// The volume holding `path`.
///
/// An absolute path reaches `GetVolumePathNameW` in its `\\?\` form
/// ([`fs_pathsafe::long_path`]), so a path longer than `MAX_PATH` resolves as
/// a short one does. A relative path names the boot volume, as
/// `GetVolumePathNameW` documents, so a caller makes it absolute first.
///
/// # Errors
/// `InvalidInput` when the path holds a NUL; otherwise the error the failing
/// Win32 call reports, such as `ERROR_NOT_READY` for a drive without media.
pub fn volume(path: &Path) -> io::Result<Volume> {
    let path = wide(long_path(path).as_os_str())?;
    // The mount point is a prefix of the path plus at most a trailing `\`;
    // a relative path's boot volume root fits in `MAX_PATH`.
    let mut root = vec![0_u16; (path.len() + 1).max(MAX_PATH as usize + 1)];
    let capacity = u32::try_from(root.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the path is too long"))?;
    // SAFETY: `path` is a NUL-terminated UTF-16 buffer and `root` a writable
    // one of `capacity` units; both outlive the call, which only reads `path`
    // and writes at most `capacity` units of `root` during it.
    #[allow(unsafe_code)]
    let found = unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), capacity) };
    if found == 0 {
        return Err(io::Error::last_os_error());
    }
    let root = plain_drive_root(until_nul(&root));
    let root_z = wide(&OsString::from_wide(root))?;

    let mut serial = 0_u32;
    let mut filesystem = [0_u16; MAX_PATH as usize + 1];
    // SAFETY: `root_z` is a NUL-terminated UTF-16 buffer, `serial` a writable
    // `u32` and `filesystem` a writable buffer of `MAX_PATH + 1` units, all
    // outliving the call; the null pointers are the optional outputs the call
    // documents as skipped when null, with a zero-length volume name buffer.
    #[allow(unsafe_code)]
    let read = unsafe {
        GetVolumeInformationW(
            root_z.as_ptr(),
            std::ptr::null_mut(),
            0,
            &raw mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            filesystem.as_mut_ptr(),
            MAX_PATH + 1,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: `root_z` is a NUL-terminated UTF-16 buffer that outlives the
    // call, which only reads it during it.
    #[allow(unsafe_code)]
    let drive_type = unsafe { GetDriveTypeW(root_z.as_ptr()) };

    let mut name = [0_u16; MAX_PATH as usize + 1];
    // SAFETY: `root_z` is a NUL-terminated UTF-16 buffer and `name` a
    // writable one of `MAX_PATH + 1` units; both outlive the call, which only
    // reads `root_z` and writes at most that many units of `name` during it.
    #[allow(unsafe_code)]
    let named = unsafe {
        GetVolumeNameForVolumeMountPointW(root_z.as_ptr(), name.as_mut_ptr(), MAX_PATH + 1)
    };
    let name = until_nul(&name);
    let prefix = r"\\?\Volume{".encode_utf16();
    let is_volume_name = name.iter().copied().take(prefix.clone().count()).eq(prefix);

    Ok(Volume {
        root: PathBuf::from(OsString::from_wide(root)),
        filesystem: String::from_utf16_lossy(until_nul(&filesystem)),
        serial,
        drive_type,
        name: (named != 0 && is_volume_name).then(|| OsString::from_wide(name)),
    })
}

/// The file system name and serial of the volume an open file is on, read
/// through its handle (`GetVolumeInformationByHandleW`): no path is looked up,
/// so the answer is about the file the handle holds whatever its name now
/// names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandleVolume {
    /// The file system name, such as `NTFS`, `ReFS`, `FAT32` or `exFAT`.
    pub filesystem: String,
    /// The volume serial number.
    pub serial: u32,
}

/// [`HandleVolume`] of the volume `file` is on.
///
/// # Errors
/// The error `GetVolumeInformationByHandleW` reports.
pub fn handle_volume(file: &std::fs::File) -> io::Result<HandleVolume> {
    use std::os::windows::io::AsRawHandle;
    let mut serial = 0_u32;
    let mut filesystem = [0_u16; MAX_PATH as usize + 1];
    // SAFETY: the handle is open for the call's duration (`file` is borrowed),
    // `serial` a writable `u32` and `filesystem` a writable buffer of
    // `MAX_PATH + 1` units, all outliving the call; the null pointers are the
    // optional outputs the call documents as skipped when null, with a
    // zero-length volume name buffer.
    #[allow(unsafe_code)]
    let read = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            &raw mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            filesystem.as_mut_ptr(),
            MAX_PATH + 1,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(HandleVolume { filesystem: String::from_utf16_lossy(until_nul(&filesystem)), serial })
}

/// The `GetDriveTypeW` answer for `root`, a root with its trailing `\` such
/// as `Z:\`; 1 (`DRIVE_NO_ROOT_DIR`) where nothing is mounted there.
///
/// # Errors
/// `InvalidInput` when the root holds a NUL.
pub fn drive_type(root: &Path) -> io::Result<u32> {
    let root = wide(root.as_os_str())?;
    // SAFETY: `root` is a NUL-terminated UTF-16 buffer that outlives the
    // call, which only reads it during it.
    #[allow(unsafe_code)]
    Ok(unsafe { GetDriveTypeW(root.as_ptr()) })
}

/// Run `work` with this thread's critical-error dialogs off
/// (`SEM_FAILCRITICALERRORS`), so a query of a removable drive with no
/// media, such as an empty card-reader slot, fails with `ERROR_NOT_READY`
/// instead of showing "There is no disk in the drive". The thread's own mode
/// is restored afterwards, also when `work` panics. Where the mode cannot be
/// set, `work` still runs.
pub fn without_error_dialogs<T>(work: impl FnOnce() -> T) -> T {
    /// Puts the thread's previous mode back on drop.
    struct Restore(THREAD_ERROR_MODE);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: the old-mode output is optional and documented as
            // skipped when null; the call reads only its mode argument.
            #[allow(unsafe_code)]
            unsafe {
                SetThreadErrorMode(self.0, std::ptr::null_mut());
            }
        }
    }

    // SAFETY: takes no arguments and only reads this thread's mode.
    #[allow(unsafe_code)]
    let previous = unsafe { GetThreadErrorMode() };
    let mut replaced: THREAD_ERROR_MODE = 0;
    // SAFETY: `replaced` is a writable `THREAD_ERROR_MODE` that outlives the
    // call, which writes the thread's previous mode to it.
    #[allow(unsafe_code)]
    let set = unsafe { SetThreadErrorMode(previous | SEM_FAILCRITICALERRORS, &raw mut replaced) };
    let _restore = (set != 0).then_some(Restore(replaced));
    work()
}

/// The volume's actual capacity, independent of the caller's disk quota.
///
/// # Errors
/// `InvalidInput` when the root holds a NUL; otherwise the failing Win32
/// HRESULT, or `InvalidData` if the reported capacity overflows `u64`.
pub fn capacity(root: &Path) -> io::Result<u64> {
    let root = wide(root.as_os_str())?;
    let mut information = DISK_SPACE_INFORMATION::default();
    // SAFETY: `root` is NUL-terminated UTF-16 and `information` is a writable
    // Win32 structure; both remain alive for the duration of the call.
    #[allow(unsafe_code)]
    let result = unsafe { GetDiskSpaceInformationW(root.as_ptr(), &raw mut information) };
    if result < 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    u64::from(information.SectorsPerAllocationUnit)
        .checked_mul(u64::from(information.BytesPerSector))
        .and_then(|bytes_per_unit| {
            information.ActualTotalAllocationUnits.checked_mul(bytes_per_unit)
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "volume capacity overflowed u64"))
}

/// The drive letters the system has, as roots (`C:\`), in letter order
/// (`GetLogicalDrives`). A letter is listed whether or not a volume is in it:
/// an empty card-reader slot has a letter and no volume. Nothing is opened.
#[must_use]
pub fn logical_drives() -> Vec<PathBuf> {
    // SAFETY: takes no arguments and only returns a bit mask.
    #[allow(unsafe_code)]
    let mask = unsafe { GetLogicalDrives() };
    (0_u8..26)
        .filter(|bit| mask & (1_u32 << bit) != 0)
        .map(|bit| PathBuf::from(format!(r"{}:\", char::from(b'A' + bit))))
        .collect()
}

/// Every folder a mounted volume is reachable at, drive roots included
/// (`FindFirstVolumeW`, `GetVolumePathNamesForVolumeNameW`), so a volume
/// mounted in a folder such as `C:\Volumes\Captures\` is listed too, each as
/// `(volume, folder)`: the volume's own `\\?\Volume{GUID}\` root and the
/// folder it is mounted at. Nothing is opened.
///
/// # Errors
/// The volume list cannot be read.
pub fn volume_mount_points() -> io::Result<Vec<(PathBuf, PathBuf)>> {
    struct Close(HANDLE);
    impl Drop for Close {
        fn drop(&mut self) {
            // SAFETY: the handle came from `FindFirstVolumeW` and is closed once.
            #[allow(unsafe_code)]
            unsafe {
                FindVolumeClose(self.0);
            }
        }
    }
    let mut name = [0_u16; MAX_PATH as usize + 1];
    // SAFETY: `name` is a writable buffer of the length passed.
    #[allow(unsafe_code)]
    let find = unsafe { FindFirstVolumeW(name.as_mut_ptr(), MAX_PATH + 1) };
    if find == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let close = Close(find);
    let mut volumes = Vec::new();
    loop {
        volumes.push(until_nul(&name).to_vec());
        // SAFETY: the handle is open and `name` is a writable buffer of the
        // length passed.
        #[allow(unsafe_code)]
        let next = unsafe { FindNextVolumeW(close.0, name.as_mut_ptr(), MAX_PATH + 1) };
        if next == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == i32::try_from(ERROR_NO_MORE_FILES).ok() {
                return Ok(mount_pairs(&volumes, paths_of_volume));
            }
            return Err(error);
        }
    }
}

/// Each volume's `(volume, folder)` pairs, `paths_of` giving its folders. A
/// volume whose folders can't be read is left out; the others are kept.
fn mount_pairs(
    volumes: &[Vec<u16>],
    mut paths_of: impl FnMut(&[u16]) -> io::Result<Vec<PathBuf>>,
) -> Vec<(PathBuf, PathBuf)> {
    volumes
        .iter()
        .flat_map(|name| {
            let volume = PathBuf::from(OsString::from_wide(name));
            let points = paths_of(name).unwrap_or_default();
            points.into_iter().map(move |point| (volume.clone(), point))
        })
        .collect()
}

/// The folders the volume `\\?\Volume{GUID}\` is mounted at; none for a
/// volume with no letter or folder.
fn paths_of_volume(volume: &[u16]) -> io::Result<Vec<PathBuf>> {
    let volume = wide(&OsString::from_wide(volume))?;
    let mut buffer = vec![0_u16; MAX_PATH as usize + 1];
    loop {
        let capacity = u32::try_from(buffer.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many mount points"))?;
        let mut needed = 0_u32;
        // SAFETY: `volume` is NUL-terminated UTF-16; `buffer` is writable for
        // `capacity` units and `needed` is a writable `u32`.
        #[allow(unsafe_code)]
        let read = unsafe {
            GetVolumePathNamesForVolumeNameW(
                volume.as_ptr(),
                buffer.as_mut_ptr(),
                capacity,
                &raw mut needed,
            )
        };
        if read != 0 {
            // A list of NUL-terminated paths, ended by an empty one.
            return Ok(buffer
                .split(|&unit| unit == 0)
                .take_while(|path| !path.is_empty())
                .map(|path| PathBuf::from(OsString::from_wide(path)))
                .collect());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != i32::try_from(ERROR_MORE_DATA).ok() {
            return Err(error);
        }
        buffer = vec![0_u16; usize::try_from(needed).unwrap_or(0).max(buffer.len() * 2)];
    }
}

/// A `\\?\X:\…` mount point in its plain `X:\…` form, which every volume
/// call takes; any other root is returned as given.
fn plain_drive_root(root: &[u16]) -> &[u16] {
    const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    match root.strip_prefix(&VERBATIM[..]) {
        Some(drive @ [letter, colon, ..])
            if *colon == u16::from(b':')
                && u8::try_from(*letter).is_ok_and(|letter| letter.is_ascii_alphabetic()) =>
        {
            drive
        }
        _ => root,
    }
}

/// The units of a Win32 output buffer before its terminating NUL.
fn until_nul(buffer: &[u16]) -> &[u16] {
    buffer.iter().position(|&unit| unit == 0).map_or(buffer, |end| &buffer[..end])
}

/// `path` as the NUL-terminated UTF-16 string Win32 takes; a NUL inside it
/// would end the string early and name another path.
fn wide(path: &OsStr) -> io::Result<Vec<u16>> {
    let mut wide: Vec<u16> = path.encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the path holds a NUL"));
    }
    wide.push(0);
    Ok(wide)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// One volume whose folders can't be read, between two that can: the
    /// two are still listed.
    #[test]
    fn a_volume_whose_folders_cannot_be_read_hides_no_other() {
        let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let volumes = [wide(r"\\?\Volume{a}\"), wide(r"\\?\Volume{b}\"), wide(r"\\?\Volume{c}\")];
        let pairs = mount_pairs(&volumes, |name| {
            if name == wide(r"\\?\Volume{b}\").as_slice() {
                return Err(io::Error::from_raw_os_error(21));
            }
            Ok(vec![PathBuf::from(OsString::from_wide(name)).join("at")])
        });
        let volumes: Vec<_> = pairs.iter().map(|(volume, _)| volume.clone()).collect();
        assert_eq!(volumes, [PathBuf::from(r"\\?\Volume{a}\"), PathBuf::from(r"\\?\Volume{c}\")]);
    }

    #[test]
    fn error_dialogs_are_off_inside_and_the_mode_is_restored_after() {
        // SAFETY: takes no arguments and only reads this thread's mode.
        #[allow(unsafe_code)]
        let mode = || unsafe { GetThreadErrorMode() };
        let before = mode();
        let inside = without_error_dialogs(mode);
        assert_ne!(inside & SEM_FAILCRITICALERRORS, 0);
        assert_eq!(mode(), before);
    }

    #[test]
    fn the_system_drive_is_a_logical_drive_and_a_volume_mount_point() {
        let temp = tempfile::tempdir().unwrap();
        let root = volume(temp.path()).unwrap().root;
        assert!(logical_drives().contains(&root), "{root:?}");
        let points = volume_mount_points().unwrap();
        let (volume, _) = points.iter().find(|(_, point)| *point == root).expect("listed");
        assert!(volume.to_string_lossy().starts_with(r"\\?\Volume{"), "{volume:?}");
        assert!(volume.to_string_lossy().ends_with('\\'), "{volume:?}");
    }

    #[cfg(windows)]
    #[test]
    fn capacity_includes_space_beyond_the_callers_quota() {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

        let temp = tempfile::tempdir().unwrap();
        let root = volume(temp.path()).unwrap().root;
        let mut caller_total = 0_u64;
        let root_wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `root_wide` is NUL-terminated UTF-16 and `caller_total` is
        // writable; the other outputs are optional and null.
        #[allow(unsafe_code)]
        let queried = unsafe {
            GetDiskFreeSpaceExW(
                root_wide.as_ptr(),
                std::ptr::null_mut(),
                &raw mut caller_total,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(queried, 0);

        let capacity = capacity(&root).unwrap();
        assert!(caller_total > 0 && capacity >= caller_total, "{capacity} < {caller_total}");
    }

    #[test]
    fn a_temp_folder_is_on_a_fixed_ntfs_drive_root() {
        let temp = tempfile::tempdir().unwrap();
        let volume = volume(temp.path()).unwrap();
        assert_eq!(volume.filesystem, "NTFS", "{volume:?}");
        assert_eq!(volume.drive_type, 3, "{volume:?}");
        assert!(temp.path().starts_with(&volume.root), "{volume:?}");
        assert!(volume.root.as_os_str().to_string_lossy().ends_with('\\'), "{volume:?}");
        let name = volume.name.as_ref().map(|name| name.to_string_lossy().into_owned());
        assert!(name.is_some_and(|name| name.starts_with(r"\\?\Volume{")), "{volume:?}");
        assert_eq!(drive_type(Path::new(&volume.root)).unwrap(), 3, "{volume:?}");
        assert_eq!(volume, super::volume(&volume.root).unwrap(), "the root names itself");
    }

    #[test]
    fn a_file_a_verbatim_path_and_a_long_path_name_the_same_volume() {
        let temp = tempfile::tempdir().unwrap();
        let expected = volume(temp.path()).unwrap();
        let file = temp.path().join("light_001.fits");
        fs::write(&file, b"frame").unwrap();
        assert_eq!(volume(&file).unwrap(), expected);

        let verbatim = fs::canonicalize(temp.path()).unwrap();
        assert!(verbatim.as_os_str().to_string_lossy().starts_with(r"\\?\"), "{verbatim:?}");
        assert_eq!(volume(&verbatim).unwrap(), expected, "a verbatim path's root is plain");

        let mut deep = temp.path().to_path_buf();
        while deep.as_os_str().len() < 300 {
            deep.push("a-folder-name-of-forty-characters-long-x");
        }
        fs::create_dir_all(&deep).unwrap();
        assert_eq!(volume(&deep).unwrap(), expected);
    }

    #[test]
    fn a_path_holding_a_nul_or_naming_no_volume_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let error = volume(&temp.path().join("light\0x")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
        assert!(volume(Path::new(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\")).is_err());
    }

    #[test]
    fn only_a_verbatim_drive_root_loses_its_prefix() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        assert_eq!(plain_drive_root(&units(r"\\?\C:\")), units(r"C:\"));
        assert_eq!(plain_drive_root(&units(r"\\?\d:\mnt\")), units(r"d:\mnt\"));
        for given in [r"C:\", r"\\?\UNC\nas\astro\", r"\\?\Volume{1}\", r"\\server\share\"] {
            assert_eq!(plain_drive_root(&units(given)), units(given), "{given}");
        }
    }
}
