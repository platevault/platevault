// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Windows folder handles that act relative to themselves (astro_plan-9nzb3).
//!
//! A [`Dir`] holds a folder open. [`Dir::open_dir`], [`Dir::create_dir`],
//! [`Dir::create_file`], [`Dir::rename_noreplace`] and
//! [`Dir::rename_noreplace_checked`] name their entry relative to that
//! handle (`NtCreateFile` with `RootDirectory`, and `NtSetInformationFile`
//! `FileRenameInformation` with `RootDirectory`), never by a path. A folder
//! moved or swapped at its path after it was opened therefore receives no
//! write: the write lands in the folder the handle holds, wherever it now is.
//! This is what `openat`/`mkdirat`/`renameat` give on Linux and macOS.
//!
//! The rename calls `ntdll` directly: `SetFileInformationByHandle` converts
//! the new name to a full path from the process's current folder before it
//! reaches the kernel, so a bare name relative to `RootDirectory` fails there
//! with `ERROR_INVALID_PARAMETER` (review 2279-2, finding 1).
//!
//! The handles share read, write and delete, as `std::fs` opens do, so a held
//! folder can still be moved by anyone; callers that must refuse a moved
//! folder compare the handle with its path themselves.
//!
//! No call follows a link: an entry that is a reparse point (a symbolic link
//! or a junction) is refused by [`Dir::open`] and [`Dir::open_dir`], and
//! [`Dir::rename_noreplace`] renames the link itself. [`Dir::create_dir`] and
//! [`Dir::create_file`] pass `FILE_OPEN_REPARSE_POINT` with `FILE_CREATE`, so
//! a link at the name, even a dangling one, is found as the taken name and
//! refused: creation is never redirected to where the link points. Any entry
//! at the name, of either kind, link or not, is reported as `AlreadyExists`.
//!
//! The crate allows `unsafe` at its FFI calls, so `platevault_core` keeps the
//! workspace `forbid`. On every other target it is empty.
#![cfg(windows)]

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FileRenameInformation, NtCreateFile, NtSetInformationFile, FILE_CREATE, FILE_DIRECTORY_FILE,
    FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION,
    FILE_SYNCHRONOUS_IO_NONALERT, NTCREATEFILE_CREATE_DISPOSITION, NTCREATEFILE_CREATE_OPTIONS,
};
use windows_sys::Win32::Foundation::{
    RtlNtStatusToDosError, ERROR_ALREADY_EXISTS, HANDLE, NTSTATUS, OBJ_CASE_INSENSITIVE,
    STATUS_ACCESS_DENIED, STATUS_FILE_IS_A_DIRECTORY, STATUS_NOT_A_DIRECTORY, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
    SYNCHRONIZE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

/// What a folder handle may do: list and traverse it, and read its attributes
/// (its identity). Making entries in it is checked against the folder's ACL,
/// not the handle's access.
const DIR_ACCESS: FILE_ACCESS_RIGHTS =
    FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
/// The sharing `std::fs` opens with, so a held entry can still be moved.
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
/// What a `FILE_CREATE` may report instead of a collision when an entry holds
/// the name: the entry's other kind, or an access denial ([`Dir::nt_create`]).
const REFUSED_AT_A_TAKEN_NAME: [NTSTATUS; 3] =
    [STATUS_FILE_IS_A_DIRECTORY, STATUS_NOT_A_DIRECTORY, STATUS_ACCESS_DENIED];

/// A folder held open; entries are named relative to it.
#[derive(Debug)]
pub struct Dir {
    file: File,
}

impl Dir {
    /// Open the folder at `path`, refusing a final link or junction.
    ///
    /// # Errors
    /// What opening `path` reports, or `InvalidInput` when it is not a plain
    /// folder.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .access_mode(DIR_ACCESS)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Self::plain_folder(file)
    }

    /// Open the folder `name` in this one, refusing a link or junction.
    ///
    /// # Errors
    /// `NotFound` when it is missing, `InvalidInput` for a name that is not
    /// one plain entry or for an entry that is not a plain folder, otherwise
    /// what `NtCreateFile` reports.
    pub fn open_dir(&self, name: &OsStr) -> io::Result<Self> {
        let handle = self.nt_create(
            name,
            DIR_ACCESS,
            0,
            FILE_OPEN,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        Self::plain_folder(File::from(handle))
    }

    /// Make the folder `name` in this one. A link or junction at `name`,
    /// dangling or not, is refused as taken, never followed.
    ///
    /// # Errors
    /// `AlreadyExists` when anything holds `name`, a link included,
    /// `InvalidInput` for a name that is not one plain entry, otherwise what
    /// `NtCreateFile` reports.
    pub fn create_dir(&self, name: &OsStr) -> io::Result<()> {
        self.nt_create(
            name,
            FILE_LIST_DIRECTORY | SYNCHRONIZE,
            FILE_ATTRIBUTE_NORMAL,
            FILE_CREATE,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )
        .map(drop)
    }

    /// Create the file `name` new in this one, open for reading and writing.
    /// A link or junction at `name`, dangling or not, is refused as taken,
    /// never followed.
    ///
    /// # Errors
    /// `AlreadyExists` when anything holds `name`, a link included,
    /// `InvalidInput` for a name that is not one plain entry, otherwise what
    /// `NtCreateFile` reports.
    pub fn create_file(&self, name: &OsStr) -> io::Result<File> {
        self.nt_create(
            name,
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            FILE_ATTRIBUTE_NORMAL,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )
        .map(File::from)
    }

    /// Rename the entry `from` in this folder to `to` in this folder, never
    /// replacing anything at `to`; the entry keeps its identity. A link is
    /// renamed as the link itself.
    ///
    /// `FileRenameInformation` with `ReplaceIfExists` false, relative to this
    /// folder's handle, on every volume: it refuses a taken name as part of
    /// the rename.
    ///
    /// # Errors
    /// `AlreadyExists` when `to` is taken, `NotFound` when `from` is missing,
    /// `InvalidInput` for a name that is not one plain entry, otherwise what
    /// the open or the rename reports.
    pub fn rename_noreplace(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        self.rename_noreplace_checked(from, to, |_| true)
    }

    /// [`Dir::rename_noreplace`], publishing only the object `is_expected`
    /// accepts: `from` is opened once, `is_expected` reads that handle (its
    /// volume serial and file index), and the rename moves the object that
    /// handle holds, so an entry swapped in at `from` after the open is never
    /// the one published (review 2279-2, finding 3).
    ///
    /// # Errors
    /// `InvalidData` when `is_expected` refuses the handle, nothing renamed;
    /// otherwise as [`Dir::rename_noreplace`].
    pub fn rename_noreplace_checked(
        &self,
        from: &OsStr,
        to: &OsStr,
        is_expected: impl FnOnce(&File) -> bool,
    ) -> io::Result<()> {
        let to = entry_name(to)?;
        let moving = File::from(self.nt_create(
            from,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            0,
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT,
        )?);
        if !is_expected(&moving) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the entry is not the expected object; nothing was renamed",
            ));
        }
        self.set_rename(&moving, &to)
    }

    /// The handle as a file, to read its identity (volume serial, file index).
    #[must_use]
    pub const fn as_file(&self) -> &File {
        &self.file
    }

    fn plain_folder(file: File) -> io::Result<Self> {
        let attributes = file.metadata()?.file_attributes();
        if attributes & FILE_ATTRIBUTE_DIRECTORY == 0
            || attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a folder; links and junctions are not followed",
            ));
        }
        Ok(Self { file })
    }

    /// `NtCreateFile` of `name` relative to this folder, case-insensitive as
    /// Win32 opens are, with synchronous I/O so the handle works as a
    /// `std::fs::File`.
    ///
    /// A `FILE_CREATE` that meets an entry of the other kind reports that
    /// kind instead of a collision: a file at a folder or folder link is
    /// `STATUS_FILE_IS_A_DIRECTORY`, which Win32 reads as access denied (5),
    /// and a folder at a file is `STATUS_NOT_A_DIRECTORY` (review 2279-2,
    /// finding 2). Callers read `AlreadyExists` as "the name is taken", as
    /// `openat` with `O_EXCL | O_NOFOLLOW` gives on Linux and macOS, so when
    /// such a refusal (or an access denial) meets a name that opens as itself,
    /// it is reported as `AlreadyExists`.
    fn nt_create(
        &self,
        name: &OsStr,
        access: FILE_ACCESS_RIGHTS,
        attributes: FILE_FLAGS_AND_ATTRIBUTES,
        disposition: NTCREATEFILE_CREATE_DISPOSITION,
        options: NTCREATEFILE_CREATE_OPTIONS,
    ) -> io::Result<OwnedHandle> {
        let name = entry_name(name)?;
        match self.nt_open(&name, access, attributes, disposition, options)? {
            Ok(handle) => Ok(handle),
            Err(status)
                if disposition == FILE_CREATE
                    && REFUSED_AT_A_TAKEN_NAME.contains(&status)
                    && self.opens_as_itself(&name) =>
            {
                Err(io::Error::from_raw_os_error(
                    i32::try_from(ERROR_ALREADY_EXISTS).expect("183 fits an i32"),
                ))
            }
            Err(status) => Err(nt_error(status)),
        }
    }

    /// Whether `name` opens as itself (a link as the link), so something
    /// holds it.
    fn opens_as_itself(&self, name: &[u16]) -> bool {
        matches!(
            self.nt_open(
                name,
                FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                0,
                FILE_OPEN,
                FILE_OPEN_REPARSE_POINT
            ),
            Ok(Ok(_))
        )
    }

    /// The `NtCreateFile` call itself, for a name [`entry_name`] accepted:
    /// the handle, or the `NTSTATUS` it failed with.
    fn nt_open(
        &self,
        name: &[u16],
        access: FILE_ACCESS_RIGHTS,
        attributes: FILE_FLAGS_AND_ATTRIBUTES,
        disposition: NTCREATEFILE_CREATE_DISPOSITION,
        options: NTCREATEFILE_CREATE_OPTIONS,
    ) -> io::Result<Result<OwnedHandle, NTSTATUS>> {
        let bytes = u16::try_from(std::mem::size_of_val(name))
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the name is too long"))?;
        let object_name = UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            // NtCreateFile only reads the name; the cast is for the C type.
            Buffer: name.as_ptr().cast_mut(),
        };
        let object = OBJECT_ATTRIBUTES {
            Length: u32::try_from(std::mem::size_of::<OBJECT_ATTRIBUTES>())
                .expect("OBJECT_ATTRIBUTES fits a u32"),
            RootDirectory: self.raw(),
            ObjectName: &raw const object_name,
            Attributes: OBJ_CASE_INSENSITIVE,
            ..OBJECT_ATTRIBUTES::default()
        };
        let mut status_block = IO_STATUS_BLOCK::default();
        let mut handle: HANDLE = std::ptr::null_mut();
        // SAFETY: every pointer is to a live local that outlives the call:
        // `handle` is written, `object` (and the `object_name` and `name`
        // buffer it points to) is only read, `status_block` is written. The
        // root is `self.file`'s handle, open for the whole call. No
        // allocation size and no extended attributes are passed (null, 0).
        // Every caller passes `FILE_OPEN_REPARSE_POINT`, so a link at `name`
        // is opened (or, with `FILE_CREATE`, refused as a collision) as
        // itself and the call never reaches an entry outside this folder.
        #[allow(unsafe_code)]
        let status = unsafe {
            NtCreateFile(
                &raw mut handle,
                access,
                &raw const object,
                &raw mut status_block,
                std::ptr::null(),
                attributes,
                SHARE_ALL,
                disposition,
                options | FILE_SYNCHRONOUS_IO_NONALERT,
                std::ptr::null(),
                0,
            )
        };
        if status < 0 {
            return Ok(Err(status));
        }
        // SAFETY: `NtCreateFile` succeeded, so `handle` is a new open handle
        // that nothing else owns; the `OwnedHandle` closes it once.
        #[allow(unsafe_code)]
        Ok(Ok(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    /// Rename the entry `moving` holds to `to` relative to this folder:
    /// `NtSetInformationFile` with `FileRenameInformation`, `RootDirectory`
    /// this folder's handle and `ReplaceIfExists` false (the zeroed union),
    /// which every Windows file system takes. Not `SetFileInformationByHandle`:
    /// it rewrites `FileName` to a full path from the current folder and keeps
    /// `RootDirectory`, a pair the kernel refuses with
    /// `STATUS_INVALID_PARAMETER` (87) before it looks at the name, taken or
    /// not (review 2279-2, finding 1).
    fn set_rename(&self, moving: &File, to: &[u16]) -> io::Result<()> {
        let name_bytes = std::mem::size_of_val(to);
        let size = std::mem::size_of::<FILE_RENAME_INFORMATION>() + name_bytes;
        // A u64 buffer is aligned for FILE_RENAME_INFORMATION (a HANDLE at
        // most), and zeroed, so the union is no-replace and the name ends in
        // NULs.
        let mut buffer = vec![0_u64; size.div_ceil(8)];
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        let length = u32::try_from(name_bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the name is too long"))?;
        let size = u32::try_from(size)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the name is too long"))?;
        // SAFETY: `buffer` is zeroed, aligned for `FILE_RENAME_INFORMATION`
        // and at least `size_of::<FILE_RENAME_INFORMATION>() + name_bytes`
        // long, so the header fields and the `to.len()` UTF-16 units written
        // from `FileName` on all lie inside it; `to` does not overlap it.
        #[allow(unsafe_code)]
        unsafe {
            (&raw mut (*info).RootDirectory).write(self.raw());
            (&raw mut (*info).FileNameLength).write(length);
            std::ptr::copy_nonoverlapping(
                to.as_ptr(),
                (&raw mut (*info).FileName).cast::<u16>(),
                to.len(),
            );
        }
        let mut status_block = IO_STATUS_BLOCK::default();
        // SAFETY: `moving` is an open handle with `DELETE` access, opened for
        // synchronous I/O, so the call completes before it returns;
        // `status_block` is a live local it writes; `info` points to `size`
        // initialised bytes in `buffer`, which outlives the call and is only
        // read; its `RootDirectory` is `self.file`'s handle, open for the
        // whole call.
        #[allow(unsafe_code)]
        let status = unsafe {
            NtSetInformationFile(
                moving.as_raw_handle(),
                &raw mut status_block,
                info.cast(),
                size,
                FileRenameInformation,
            )
        };
        if status < 0 {
            Err(nt_error(status))
        } else {
            Ok(())
        }
    }

    fn raw(&self) -> HANDLE {
        self.file.as_raw_handle()
    }
}

/// `name` as UTF-16 (not NUL-terminated), refused unless it names one plain
/// entry: not empty, `.` or `..`, and holding no separator, stream colon or
/// NUL, any of which would reach another entry than `name` says.
fn entry_name(name: &OsStr) -> io::Result<Vec<u16>> {
    let wide: Vec<u16> = name.encode_wide().collect();
    let plain = !wide.is_empty()
        && wide != [u16::from(b'.')]
        && wide != [u16::from(b'.'), u16::from(b'.')]
        && !wide
            .iter()
            .any(|&unit| [0, u16::from(b'\\'), u16::from(b'/'), u16::from(b':')].contains(&unit));
    if plain {
        Ok(wide)
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, "not one plain entry name"))
    }
}

/// The Win32 error an `NTSTATUS` maps to, as `io::Error` reads it
/// (`STATUS_OBJECT_NAME_COLLISION` becomes `AlreadyExists`).
fn nt_error(status: i32) -> io::Error {
    // SAFETY: a pure lookup of a status code; it touches no memory of ours.
    #[allow(unsafe_code)]
    let code = unsafe { RtlNtStatusToDosError(status) };
    io::Error::from_raw_os_error(i32::try_from(code).unwrap_or(i32::MAX))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Read, Seek, Write};

    use super::*;

    fn name(text: &str) -> &OsStr {
        OsStr::new(text)
    }

    #[test]
    fn a_folder_is_made_once_and_opened() {
        let temp = tempfile::tempdir().unwrap();
        let root = Dir::open(temp.path()).unwrap();
        root.create_dir(name("masters")).unwrap();
        let error = root.create_dir(name("masters")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        let masters = root.open_dir(name("MASTERS")).unwrap();
        masters.create_dir(name("darks")).unwrap();
        assert!(temp.path().join("masters/darks").is_dir());
        let error = root.open_dir(name("missing")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
    }

    #[test]
    fn a_file_is_created_new_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = Dir::open(temp.path()).unwrap();
        let mut file = root.create_file(name("stage.partial")).unwrap();
        file.write_all(b"master bytes").unwrap();
        file.rewind().unwrap();
        let mut read = Vec::new();
        file.read_to_end(&mut read).unwrap();
        assert_eq!(read, b"master bytes");
        let error = root.create_file(name("stage.partial")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read(temp.path().join("stage.partial")).unwrap(), b"master bytes");
    }

    /// The point of the crate: a folder moved after it was opened, with a new
    /// one made at its path, receives every write; the new one receives none.
    #[test]
    fn a_moved_folder_receives_the_writes_and_its_replacement_none() {
        let temp = tempfile::tempdir().unwrap();
        let (masters, aside) = (temp.path().join("masters"), temp.path().join("aside"));
        fs::create_dir(&masters).unwrap();
        let held = Dir::open(&masters).unwrap();
        fs::rename(&masters, &aside).unwrap();
        fs::create_dir(&masters).unwrap();
        held.create_dir(name("darks")).unwrap();
        held.create_file(name("stage.partial")).unwrap().write_all(b"ours").unwrap();
        held.rename_noreplace(name("stage.partial"), name("master.fits")).unwrap();
        assert_eq!(fs::read_dir(&masters).unwrap().count(), 0, "the replacement gets nothing");
        assert!(aside.join("darks").is_dir());
        assert_eq!(fs::read(aside.join("master.fits")).unwrap(), b"ours");
        assert!(!aside.join("stage.partial").exists());
    }

    #[test]
    fn a_rename_never_replaces_a_file_or_a_folder() {
        let temp = tempfile::tempdir().unwrap();
        let root = Dir::open(temp.path()).unwrap();
        fs::write(temp.path().join("a.fits"), b"ours").unwrap();
        fs::write(temp.path().join("b.fits"), b"theirs").unwrap();
        fs::create_dir(temp.path().join("empty")).unwrap();
        for taken in ["b.fits", "empty"] {
            let error = root.rename_noreplace(name("a.fits"), name(taken)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{taken}: {error}");
        }
        assert_eq!(fs::read(temp.path().join("a.fits")).unwrap(), b"ours");
        assert_eq!(fs::read(temp.path().join("b.fits")).unwrap(), b"theirs");
        root.rename_noreplace(name("a.fits"), name("c.fits")).unwrap();
        assert_eq!(fs::read(temp.path().join("c.fits")).unwrap(), b"ours");
    }

    /// A rename of an entry held open (the stage, with std's sharing) works.
    #[test]
    fn an_open_file_is_renamed() {
        let temp = tempfile::tempdir().unwrap();
        let root = Dir::open(temp.path()).unwrap();
        let file = root.create_file(name("stage.partial")).unwrap();
        root.rename_noreplace(name("stage.partial"), name("master.fits")).unwrap();
        drop(file);
        assert!(temp.path().join("master.fits").is_file());
    }

    /// Make a junction at `link` pointing to `target`, which need not exist.
    fn junction(link: &Path, target: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    /// A dangling junction at the name must refuse creation, not redirect it
    /// to the missing target outside the held folder. The target's absence is
    /// checked before, and apart from, how the refusals are classified.
    #[test]
    fn a_dangling_junction_refuses_creation() {
        let temp = tempfile::tempdir().unwrap();
        let (inside, outside) = (temp.path().join("inside"), temp.path().join("outside"));
        fs::create_dir(&inside).unwrap();
        let target = outside.join("target");
        junction(&inside.join("link"), &target);
        let root = Dir::open(&inside).unwrap();
        let made_dir = root.create_dir(name("link"));
        let made_file = root.create_file(name("link")).map(drop);
        assert!(!target.exists(), "nothing is created at the link target");
        assert!(!outside.exists(), "nothing is created outside the folder");
        assert_eq!(fs::read_dir(&inside).unwrap().count(), 1, "only the link is inside");
        let error = made_dir.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "create_dir: {error}");
        let error = made_file.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "create_file: {error}");
    }

    /// A dangling symbolic link at the name refuses creation too, of either
    /// kind at either kind of link; nothing appears outside either way.
    #[test]
    fn a_dangling_symlink_refuses_creation() {
        let temp = tempfile::tempdir().unwrap();
        let (inside, outside) = (temp.path().join("inside"), temp.path().join("outside"));
        fs::create_dir(&inside).unwrap();
        fs::create_dir(&outside).unwrap();
        let (dir_target, file_target) = (outside.join("dir"), outside.join("file.fits"));
        std::os::windows::fs::symlink_dir(&dir_target, inside.join("dir_link")).unwrap();
        std::os::windows::fs::symlink_file(&file_target, inside.join("file_link")).unwrap();
        let root = Dir::open(&inside).unwrap();
        let mut made = Vec::new();
        for link in ["dir_link", "file_link"] {
            made.push((link, "create_dir", root.create_dir(name(link))));
            made.push((link, "create_file", root.create_file(name(link)).map(drop)));
        }
        assert!(!dir_target.exists() && !file_target.exists(), "no link target is made");
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "nothing is created outside");
        assert_eq!(fs::read_dir(&inside).unwrap().count(), 2, "only the links are inside");
        for (link, call, result) in made {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{call} {link}: {error}");
        }
    }

    /// A name held by an entry of the other kind is taken too: a file at a
    /// folder, and a folder at a file.
    #[test]
    fn a_name_held_by_the_other_kind_is_taken() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("folder")).unwrap();
        fs::write(temp.path().join("file.fits"), b"theirs").unwrap();
        let root = Dir::open(temp.path()).unwrap();
        let error = root.create_file(name("folder")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "create_file: {error}");
        let error = root.create_dir(name("file.fits")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "create_dir: {error}");
        assert!(temp.path().join("folder").is_dir());
        assert_eq!(fs::read(temp.path().join("file.fits")).unwrap(), b"theirs");
    }

    /// The checked rename publishes the object its handle holds: a refused
    /// check renames nothing, and an entry swapped in at the name after the
    /// open stays where it is while the checked object is the one renamed.
    #[test]
    fn a_checked_rename_publishes_the_handles_object() {
        let temp = tempfile::tempdir().unwrap();
        let root = Dir::open(temp.path()).unwrap();
        let (stage, aside) = (temp.path().join("stage.partial"), temp.path().join("aside"));
        fs::write(&stage, b"ours").unwrap();
        let error = root
            .rename_noreplace_checked(name("stage.partial"), name("master.fits"), |_| false)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{error}");
        assert!(!temp.path().join("master.fits").exists(), "a refused check renames nothing");
        root.rename_noreplace_checked(name("stage.partial"), name("master.fits"), |_| {
            fs::rename(&stage, &aside).unwrap();
            fs::write(&stage, b"swapped").unwrap();
            true
        })
        .unwrap();
        assert_eq!(fs::read(temp.path().join("master.fits")).unwrap(), b"ours");
        assert_eq!(fs::read(&stage).unwrap(), b"swapped", "the swapped entry stays");
        assert!(!aside.exists(), "the checked object moved from where it was");
    }

    #[test]
    fn a_junction_is_not_followed() {
        let temp = tempfile::tempdir().unwrap();
        let (target, junction_path) = (temp.path().join("target"), temp.path().join("junction"));
        fs::create_dir(&target).unwrap();
        junction(&junction_path, &target);
        let root = Dir::open(temp.path()).unwrap();
        let error = root.open_dir(name("junction")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
        let error = Dir::open(&junction_path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
    }

    #[test]
    fn a_name_that_is_not_one_plain_entry_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("inner")).unwrap();
        let root = Dir::open(&temp.path().join("inner")).unwrap();
        for bad in ["", ".", "..", "..\\x", "a/b", "a\\b", "a:stream", "a\0b"] {
            let error = root.create_dir(name(bad)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{bad:?}: {error}");
        }
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_file_is_not_opened_as_a_folder() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("f"), b"x").unwrap();
        let root = Dir::open(temp.path()).unwrap();
        assert!(root.open_dir(name("f")).is_err());
        assert!(Dir::open(&temp.path().join("f")).is_err());
    }
}
