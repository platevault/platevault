// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The executable a handoff starts, held open from the observation its
//! evidence is checked against through the launch (spec 069 PREP-FR-02,
//! PREP-AC-11, D04).
//!
//! A profile's evidence is stamped with a token of the executable it was
//! observed on. [`HeldExecutable::open`] opens the file once, without
//! following a symlink in its last component and without blocking, refuses
//! anything that is not a regular file, and takes the token from that open
//! handle. Every later use goes through the same handle: Open and a
//! calibration launch compare the token with the stored one, check the handle
//! is unchanged, and start the process from it ([`HeldExecutable::command`]).
//!
//! Where the process can't be started from the handle, the path is opened
//! again and compared with the held file first; what remains is documented on
//! [`HeldExecutable::command`].

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use sha2::{Digest, Sha256};

/// The format of the token [`HeldExecutable::open`] takes. A token of another
/// format, such as one stored before the digest was taken, never matches.
const OBSERVATION: &str = "v3";

/// Whether evidence stamped with `stored` holds for the executable observed
/// as `now`: both tokens present and equal. No observation on either side is
/// not a match, so two missing files never vouch for each other.
#[must_use]
pub fn holds(stored: Option<&str>, now: Option<&str>) -> bool {
    matches!((stored, now), (Some(stored), Some(now)) if stored == now)
}

/// An executable opened once, with the token its evidence is checked against.
#[derive(Clone, Debug)]
pub struct HeldExecutable {
    file: Arc<File>,
    configured: PathBuf,
    resolved: PathBuf,
    token: Option<String>,
    delegates: bool,
    seen: Seen,
}

/// What a write to the held file changes: size, modification time and, on
/// unix, the change time no caller can set back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Seen {
    size: u64,
    modified: u128,
    changed: u128,
}

impl HeldExecutable {
    /// Open `configured` and observe it. `None` when it can't be opened, is
    /// not a regular file (a folder, a FIFO, a device, a socket), or changed
    /// while it was read. A FIFO is opened without blocking and refused.
    #[must_use]
    pub fn open(configured: &Path, args: &[String]) -> Option<Self> {
        let link = std::fs::symlink_metadata(configured).ok()?.file_type().is_symlink();
        let resolved = std::fs::canonicalize(configured).ok()?;
        let file = open_file(&resolved)?;
        let before = file.metadata().ok()?;
        if !before.is_file() {
            return None;
        }
        let mut hasher = Sha256::new();
        let mut head = [0_u8; 4];
        let mut head_len = 0;
        let mut buf = vec![0_u8; 64 * 1024];
        loop {
            let read = (&file).read(&mut buf).ok()?;
            if read == 0 {
                break;
            }
            let take = (head.len() - head_len).min(read);
            head[head_len..head_len + take].copy_from_slice(&buf[..take]);
            head_len += take;
            hasher.update(&buf[..read]);
        }
        let after = file.metadata().ok()?;
        let observed = seen(&after)?;
        if seen(&before)? != observed {
            return None;
        }
        // Only a native program image is the program the token names. A
        // script (`#!`, a Windows `.cmd` or `.bat` that std runs through
        // `cmd.exe`, any other text) hands its work to an interpreter and
        // whatever the script starts; a file named as an argument, or a path
        // built on the View, is a script some program reads. The launch is
        // then not observed and no evidence holds for it (PREP-AC-11, D04).
        let delegates = !native(&head[..head_len]) || names_a_file(args);
        let token = (!delegates).then(|| {
            format!(
                "{OBSERVATION}|{}|{link}|{}|{}|{}|{}|{:x}",
                configured.display(),
                resolved.display(),
                identity(&after),
                observed.size,
                observed.modified,
                hasher.finalize()
            )
        });
        Some(Self {
            file: Arc::new(file),
            configured: configured.to_path_buf(),
            resolved,
            token,
            delegates,
            seen: observed,
        })
    }

    /// The observation evidence is stamped with; `None` for a launch that
    /// delegates to a program the token does not name.
    #[must_use]
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// The path the profile names.
    #[must_use]
    pub fn configured(&self) -> &Path {
        &self.configured
    }

    /// Whether the held file still has the size and times it was hashed with.
    #[must_use]
    pub fn unchanged(&self) -> bool {
        self.file.metadata().ok().as_ref().and_then(seen) == Some(self.seen)
    }

    /// A command that starts the held file.
    ///
    /// On Linux a native program starts from the held handle
    /// (`/proc/self/fd/N`), so a symlink swapped after the check, at the
    /// executable or at any folder on its path, can't change what runs. A
    /// rename over the checked file unlinks it, which changes its change
    /// time, so that is refused here.
    ///
    /// Elsewhere, and for a script (its interpreter would read the script by
    /// the `/proc` name, which breaks scripts that find files next to
    /// themselves), the command names the resolved path. That path is opened
    /// again without following a final symlink and must be the held file,
    /// unchanged.
    ///
    /// # Errors
    /// The path no longer opens as the held file, or the file changed.
    pub fn command(&self) -> std::io::Result<Command> {
        // shortcut: the held handle is read-only, so a write in place
        // between this check and the exec is not caught on Linux; on macOS,
        // and for scripts on Linux, a swap of the resolved path in that
        // window is not caught either. On Windows the held handle shares read
        // only, so the file can't be written, renamed or deleted while held.
        // A script holds no evidence, so it never reads originals through a
        // Symlinks View. Upgrade when macOS offers a spawn from a descriptor.
        let changed =
            || std::io::Error::other("the executable changed after it was checked; open it again");
        if !self.unchanged() {
            return Err(changed());
        }
        if let Some(command) = self.handle_command() {
            return Ok(command);
        }
        if !self.is_at(&self.resolved) {
            return Err(changed());
        }
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut command = Command::new(&self.resolved);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.arg0(&self.configured);
        }
        Ok(command)
    }

    /// The command that starts the held handle itself, where the OS can.
    #[cfg(target_os = "linux")]
    fn handle_command(&self) -> Option<Command> {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        (!self.delegates).then(|| {
            let mut command = Command::new(format!("/proc/self/fd/{}", self.file.as_raw_fd()));
            command.arg0(&self.configured);
            command
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn handle_command(&self) -> Option<Command> {
        let _ = self.delegates;
        None
    }

    /// Whether `path` opens, without following a final symlink, as the held
    /// file.
    fn is_at(&self, path: &Path) -> bool {
        let Some(file) = open_file(path) else { return false };
        let (Ok(now), Ok(held)) = (file.metadata(), self.file.metadata()) else { return false };
        now.is_file() && same_file(&now, &held) && seen(&now) == Some(self.seen)
    }
}

/// Whether `head`, a file's first bytes, opens a native program image: ELF,
/// PE (`MZ`) or Mach-O, thin or fat.
fn native(head: &[u8]) -> bool {
    head.starts_with(b"\x7fELF")
        || head.starts_with(b"MZ")
        || [[0xfe, 0xed, 0xfa, 0xce], [0xfe, 0xed, 0xfa, 0xcf], [0xce, 0xfa, 0xed, 0xfe]]
            .iter()
            .chain(&[[0xcf, 0xfa, 0xed, 0xfe], [0xca, 0xfe, 0xba, 0xbe]])
            .any(|magic| head == magic)
}

/// Whether an argument names a file the program reads beyond the View: a
/// path built on the View placeholder (`{view}/../run.ssf`), or an argument,
/// or the value after `=` in one, that is the full path of an existing file.
/// `{view}` alone, or as a flag's whole value, is the View the program is
/// handed.
// shortcut: a relative name, or a flag glued to its value (`-sscript`), is
// not looked up; upgrade when a profile's arguments need parsing per kind.
fn names_a_file(args: &[String]) -> bool {
    args.iter().any(|arg| {
        let value = arg.split_once('=').map(|(_, value)| value);
        if arg.contains("{view}") {
            return arg != "{view}" && value != Some("{view}");
        }
        [Some(arg.as_str()), value].into_iter().flatten().any(|candidate| {
            let path = Path::new(candidate);
            path.is_absolute() && path.is_file()
        })
    })
}

#[cfg(unix)]
fn open_file(path: &Path) -> Option<File> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    rustix::fs::open(path, flags, Mode::empty()).ok().map(File::from)
}

/// Opened as the reparse point itself, not its target, and shared for reading
/// only: while held, the file can't be written, renamed or deleted.
#[cfg(windows)]
fn open_file(path: &Path) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()
}

fn nanos(time: std::io::Result<std::time::SystemTime>) -> Option<u128> {
    Some(time.ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos())
}

#[cfg(unix)]
fn seen(meta: &std::fs::Metadata) -> Option<Seen> {
    use std::os::unix::fs::MetadataExt;
    let changed = u128::try_from(meta.ctime()).ok()? * 1_000_000_000
        + u128::try_from(meta.ctime_nsec()).ok()?;
    Some(Seen { size: meta.len(), modified: nanos(meta.modified())?, changed })
}

// shortcut: std offers no change time on Windows; the share mode keeps the
// held file from being written, so creation time stands in.
#[cfg(windows)]
fn seen(meta: &std::fs::Metadata) -> Option<Seen> {
    use std::os::windows::fs::MetadataExt;
    Some(Seen {
        size: meta.len(),
        modified: nanos(meta.modified())?,
        changed: u128::from(meta.creation_time()),
    })
}

#[cfg(unix)]
fn identity(meta: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", meta.dev(), meta.ino())
}

// shortcut: no stable file id outside unix; the resolved path, size,
// modification time and digest stand for it.
#[cfg(windows)]
fn identity(_: &std::fs::Metadata) -> String {
    "-".to_owned()
}

#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(windows)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    (a.file_size(), a.last_write_time(), a.creation_time())
        == (b.file_size(), b.last_write_time(), b.creation_time())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &Path, name: &str, body: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn a_fifo_is_refused_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("tool");
        assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(HeldExecutable::open(&fifo, &[]).is_none()));
        let refused = wait.recv_timeout(std::time::Duration::from_secs(5));
        assert_eq!(refused, Ok(true), "opening a FIFO blocked or was not refused");
    }

    #[test]
    fn a_script_or_a_file_argument_holds_no_token() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(dir.path(), "tool", b"\x7fELF");
        let wrapper = script(dir.path(), "wrapper", b"#!/bin/sh\nexec tool\n");
        let file = binary.display().to_string();
        assert!(HeldExecutable::open(&binary, &["--dir".into(), "{view}".into()])
            .unwrap()
            .token()
            .is_some());
        assert!(HeldExecutable::open(&wrapper, &[]).unwrap().token().is_none());
        for arg in [
            file.clone(),
            format!("--script={file}"),
            "{view}/../Processing/run.ssf".into(),
            "--script={view}/run.ssf".into(),
        ] {
            assert!(HeldExecutable::open(&binary, &[arg]).unwrap().token().is_none());
        }
        assert!(HeldExecutable::open(&binary, &["--dir={view}".into()]).unwrap().token().is_some());
        // A batch file or any other text is not a program image.
        let batch = script(dir.path(), "tool.cmd", b"@echo off\r\nsiril.exe %*\r\n");
        assert!(HeldExecutable::open(&batch, &[]).unwrap().token().is_none());
        let pe = script(dir.path(), "tool.exe", b"MZ\x90\x00");
        assert!(HeldExecutable::open(&pe, &[]).unwrap().token().is_some());
    }

    /// A rename over the resolved path after the check: the held handle is
    /// still the checked file, so the path no longer opens as it.
    #[test]
    fn a_rename_over_the_checked_file_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let tool = script(dir.path(), "tool", b"\x7fELF one");
        let held = HeldExecutable::open(&tool, &[]).unwrap();
        assert!(held.is_at(&held.resolved));
        let other = script(dir.path(), "other", b"\x7fELF one");
        std::fs::rename(&other, &tool).unwrap();
        assert!(!held.is_at(&held.resolved), "a renamed-over path still matched");
    }

    /// A write in place after the check changes the change time, which no
    /// caller can set back, so the held file reads as changed.
    #[test]
    fn a_write_in_place_after_the_check_refuses_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let tool = script(dir.path(), "tool", b"\x7fELF one");
        let held = HeldExecutable::open(&tool, &[]).unwrap();
        let modified = std::fs::metadata(&tool).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&tool, b"\x7fELF two").unwrap();
        std::fs::File::options().write(true).open(&tool).unwrap().set_modified(modified).unwrap();
        assert!(!held.unchanged());
        assert!(held.command().is_err());
    }

    #[cfg(target_os = "linux")]
    fn system(program: &str) -> PathBuf {
        ["/usr/bin", "/bin"]
            .iter()
            .map(|dir| Path::new(dir).join(program))
            .find(|path| path.is_file())
            .unwrap()
    }

    /// The command starts the held file even after the path, or a folder
    /// on it, is repointed to another program.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_swapped_path_or_parent_still_starts_the_checked_program() {
        let dir = tempfile::tempdir().unwrap();
        let (yes, no) = (system("true"), system("false"));
        // The executable itself is a symlink, repointed by a rename over it.
        let tool = dir.path().join("tool");
        std::os::unix::fs::symlink(&yes, &tool).unwrap();
        let held = HeldExecutable::open(&tool, &[]).unwrap();
        let next = dir.path().join("next");
        std::os::unix::fs::symlink(&no, &next).unwrap();
        std::fs::rename(&next, &tool).unwrap();
        assert!(held.command().unwrap().status().unwrap().success());

        // A folder on the path is a symlink, repointed the same way.
        for (name, target) in [("a", &yes), ("b", &no)] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
            std::os::unix::fs::symlink(target, dir.path().join(name).join("tool")).unwrap();
        }
        let bin = dir.path().join("bin");
        std::os::unix::fs::symlink(dir.path().join("a"), &bin).unwrap();
        let held = HeldExecutable::open(&bin.join("tool"), &[]).unwrap();
        let next = dir.path().join("next-bin");
        std::os::unix::fs::symlink(dir.path().join("b"), &next).unwrap();
        std::fs::rename(&next, &bin).unwrap();
        assert!(held.command().unwrap().status().unwrap().success());
    }
}
