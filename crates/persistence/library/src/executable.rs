// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The executable a handoff starts, held open from the observation its
//! evidence is checked against through the launch (spec 069 PREP-FR-02,
//! PREP-FR-04, PREP-FR-10, PREP-AC-11, D04).
//!
//! A profile's evidence is stamped with a token of the executable it was
//! observed on. [`HeldExecutable::open`] opens the file once, without
//! following a symlink in its last component and without blocking, refuses
//! anything that is not a regular file, and takes the token from that open
//! handle. Only a native program image holds a token.
//!
//! Originals go only to one launch form ([`HeldExecutable::reads_originals`]):
//! on Linux, an ELF image that is not an interpreter or launcher, owned by
//! root and not writable by group or others, on a local filesystem, given
//! only the View, started from the held handle (`/proc/self/fd/N`) without
//! the loader's preload variables. Every
//! other form
//! is unknown: Open refuses a linked View and calibration stages copies.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use sha2::{Digest, Sha256};

/// The format of the token [`HeldExecutable::open`] takes. A token of another
/// format, such as one stored before the digest was taken, never matches.
const OBSERVATION: &str = "v3";

/// The one placeholder a qualified launch may pass.
const VIEW: &str = "{view}";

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
    originals: bool,
    #[cfg_attr(not(unix), allow(dead_code))]
    digest: [u8; 32],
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
        let mut head = [0_u8; 4];
        let (digest, head_len) = digest(&mut &file, &mut head)?;
        let after = file.metadata().ok()?;
        let observed = seen(&after)?;
        if seen(&before)? != observed {
            return None;
        }
        // A script (`#!`, a Windows `.cmd` or `.bat` that std runs through
        // `cmd.exe`, any other text) is not the program it starts, so only a
        // native program image is observed.
        let image = native(&head[..head_len]);
        let token = image.then(|| {
            format!(
                "{OBSERVATION}|{}|{link}|{}|{}|{}|{}|{}",
                configured.display(),
                resolved.display(),
                identity(&after),
                observed.size,
                observed.modified,
                hex(&digest)
            )
        });
        let originals = head.starts_with(b"\x7fELF")
            && only_the_view(args)
            && !launcher(&resolved)
            && pinned(&file, &after);
        Some(Self {
            file: Arc::new(file),
            configured: configured.to_path_buf(),
            resolved,
            token,
            originals,
            digest,
            seen: observed,
        })
    }

    /// The observation evidence is stamped with; `None` for a file that is
    /// not a native program image.
    #[must_use]
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// Whether this launch may be handed originals once its evidence proves
    /// read-only inputs (PREP-AC-11, PREP-FR-04, D04): the one form whose
    /// start is bound to the verified bytes. Every other form is unknown.
    ///
    /// A delegated launch is not qualified: a script, an interpreter or
    /// launcher (by name), or any argument other than the View, alone or as
    /// `-f {view}` or `--flag={view}`, since a module name, a flag value or a
    /// file argument can be code the token doesn't cover. Neither is a start
    /// that looks the path up again (macOS and Windows), nor a file a user
    /// can rewrite in place: Linux holds the inode, not its bytes, so only a
    /// root-owned file with no group or other write, on a local filesystem,
    /// keeps the verified bytes until the exec. Only an ELF image: Linux
    /// hands a PE or Mach-O to a registered interpreter.
    #[must_use]
    pub fn reads_originals(&self) -> bool {
        self.originals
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

    /// Start the held program with `args` in `working`, its input closed.
    ///
    /// For the form that reads originals the process starts from the held
    /// handle (`/proc/self/fd/N`), so a swap of the path or of a folder on it
    /// can't change what runs, and the bytes are hashed again through the
    /// handle right before the spawn. Any other form starts the resolved
    /// path; it is never handed originals.
    ///
    /// # Errors
    /// The file changed since it was checked, or the OS refused the start.
    pub fn spawn(&self, args: &[String], working: &Path) -> std::io::Result<Child> {
        let mut command = self.command();
        command.args(args).current_dir(working).stdin(Stdio::null());
        if !self.unchanged() || (self.originals && !self.same_bytes()) {
            return Err(std::io::Error::other(
                "the executable changed after it was checked; open it again",
            ));
        }
        command.spawn()
    }

    fn command(&self) -> Command {
        #[cfg(target_os = "linux")]
        if self.originals {
            use std::os::fd::AsRawFd;
            use std::os::unix::process::CommandExt;
            let mut command = Command::new(format!("/proc/self/fd/{}", self.file.as_raw_fd()));
            command.arg0(&self.configured);
            // Code the loader would add from the environment is not covered
            // by the token.
            for name in ["LD_PRELOAD", "LD_LIBRARY_PATH", "LD_AUDIT"] {
                command.env_remove(name);
            }
            return command;
        }
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut command = Command::new(&self.resolved);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.arg0(&self.configured);
        }
        command
    }

    /// Whether the held handle still reads the bytes it was hashed from.
    #[cfg(unix)]
    fn same_bytes(&self) -> bool {
        struct At<'a>(&'a File, u64);
        impl Read for At<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                use std::os::unix::fs::FileExt;
                let read = self.0.read_at(buf, self.1)?;
                self.1 += read as u64;
                Ok(read)
            }
        }
        digest(&mut At(&self.file, 0), &mut [0; 4]).is_some_and(|(now, _)| now == self.digest)
    }

    // shortcut: nothing reads originals off Linux, so there is no second
    // hash; upgrade with a spawn from a descriptor there.
    #[cfg(not(unix))]
    fn same_bytes(&self) -> bool {
        false
    }
}

/// The SHA-256 of everything `file` reads, and how much of `head` it filled.
fn digest(file: &mut impl Read, head: &mut [u8]) -> Option<([u8; 32], usize)> {
    let mut hasher = Sha256::new();
    let mut head_len = 0;
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).ok()?;
        if read == 0 {
            break;
        }
        let take = (head.len() - head_len).min(read);
        head[head_len..head_len + take].copy_from_slice(&buf[..take]);
        head_len += take;
        hasher.update(&buf[..read]);
    }
    Some((hasher.finalize().into(), head_len))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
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

/// Whether `args` pass the View and nothing else: `{view}`, `-f {view}` or
/// `--flag={view}`.
fn only_the_view(args: &[String]) -> bool {
    let flag = |arg: &str| {
        arg.strip_prefix('-').map(|name| name.trim_start_matches('-')).is_some_and(|name| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        })
    };
    let mut rest = args.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        let qualified = match arg.split_once('=') {
            _ if arg == VIEW => true,
            Some((name, value)) => flag(name) && value == VIEW,
            None => flag(arg) && rest.next() == Some(VIEW),
        };
        if !qualified {
            return false;
        }
    }
    true
}

/// Whether `resolved` names a program that runs other code it is given: a
/// shell, an interpreter, a runtime or a launcher.
// shortcut: a name list, which only narrows: a root-owned program under
// another name that runs code of its own choosing (an editor's init file, a
// plug-in folder) still qualifies. Upgrade to an allowlist of maintained
// profile kinds if that is ruled in scope.
fn launcher(resolved: &Path) -> bool {
    const LAUNCHERS: [&str; 38] = [
        "sh", "bash", "dash", "zsh", "fish", "ksh", "mksh", "csh", "tcsh", "busybox", "env",
        "python", "pypy", "perl", "ruby", "node", "nodejs", "deno", "bun", "java", "wine", "mono",
        "dotnet", "flatpak", "snap", "rscript", "julia", "lua", "luajit", "php", "tclsh", "wish",
        "gjs", "pwsh", "xdg-open", "gio", "bwrap", "firejail",
    ];
    let Some(name) = resolved.file_name().and_then(|name| name.to_str()) else { return true };
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || ".-".contains(c));
    LAUNCHERS.contains(&name) || name.starts_with("ld-")
}

/// Whether no process of this user can rewrite the held file in place:
/// owned by root (a uid outside this namespace, such as a user's subordinate
/// uids, does not count), with this process not root, no group or other
/// write (an ACL's write shows in the group bits), on a local filesystem
/// whose contents only its own writes change.
#[cfg(target_os = "linux")]
fn pinned(file: &File, meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // ext2-4, XFS, Btrfs, tmpfs, overlayfs, squashfs, F2FS, ZFS, bcachefs,
    // EROFS. Not FUSE or a network filesystem.
    const LOCAL: [i128; 10] = [
        0xEF53,
        0x5846_5342,
        0x9123_683E,
        0x0102_1994,
        0x794C_7630,
        0x7371_7368,
        0xF2F5_2010,
        0x2FC1_2FC1,
        0xCA45_1A4E,
        0xE0F5_E1E2,
    ];
    meta.uid() == 0
        && !rustix::process::geteuid().is_root()
        && meta.mode() & 0o022 == 0
        && rustix::fs::fstatfs(file).is_ok_and(|fs| LOCAL.contains(&i128::from(fs.f_type)))
}

/// Off Linux the start looks the path up again, so nothing is pinned.
#[cfg(not(target_os = "linux"))]
fn pinned(_: &File, _: &std::fs::Metadata) -> bool {
    false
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

    fn args(args: &[&str]) -> Vec<String> {
        args.iter().map(|&arg| arg.to_owned()).collect()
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
    fn only_a_native_image_holds_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = script(dir.path(), "wrapper", b"#!/bin/sh\nexec tool\n");
        assert!(HeldExecutable::open(&wrapper, &[]).unwrap().token().is_none());
        let batch = script(dir.path(), "tool.cmd", b"@echo off\r\nsiril.exe %*\r\n");
        assert!(HeldExecutable::open(&batch, &[]).unwrap().token().is_none());
        let pe = script(dir.path(), "tool.exe", b"MZ\x90\x00");
        assert!(HeldExecutable::open(&pe, &[]).unwrap().token().is_some());
        let elf = script(dir.path(), "tool", b"\x7fELF");
        assert!(HeldExecutable::open(&elf, &args(&["-s", "run.ssf"])).unwrap().token().is_some());
    }

    #[test]
    fn only_the_view_passes_as_arguments() {
        for qualified in [&[][..], &["{view}"], &["-d", "{view}"], &["--dir={view}", "{view}"]] {
            assert!(only_the_view(&args(qualified)), "{qualified:?}");
        }
        for unknown in [
            &["run.ssf"][..],
            &["/abs/run.ssf"],
            &["-s", "run.ssf"],
            &["-sscript"],
            &["--script=run.ssf"],
            &["--script={view}/run.ssf"],
            &["{view}/../Processing/run.ssf"],
            &["-m", "module", "{view}"],
            &["--batch"],
            &["-d"],
            &["-", "{view}"],
            &["--", "{view}"],
            &["two words"],
        ] {
            assert!(!only_the_view(&args(unknown)), "{unknown:?}");
        }
    }

    #[test]
    fn interpreters_and_launchers_are_named() {
        for name in ["/usr/bin/python3.12", "/usr/bin/sh", "/usr/bin/env", "/opt/WINE64.EXE"] {
            assert!(launcher(Path::new(name)), "{name}");
        }
        assert!(launcher(Path::new("/lib/ld-linux-x86-64.so.2")));
        assert!(!launcher(Path::new("/usr/bin/siril")));
    }

    #[cfg(target_os = "linux")]
    fn system(program: &str) -> PathBuf {
        ["/usr/bin", "/bin"]
            .iter()
            .map(|dir| Path::new(dir).join(program))
            .find(|path| path.is_file())
            .unwrap()
    }

    /// Whether `program` shows as owned by root here; a sandbox that maps
    /// only the user's uid shows it as unmapped, and the test skips.
    #[cfg(target_os = "linux")]
    fn root_owned(program: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let root = std::fs::metadata(program).unwrap().uid() == 0;
        if !root {
            eprintln!("skipped: {} is not root-owned in this namespace", program.display());
        }
        root
    }

    /// The qualified form: a system program, given only the View.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_system_program_given_the_view_reads_originals() {
        let program = system("true");
        if !root_owned(&program) {
            return;
        }
        let held = HeldExecutable::open(&program, &args(&["-d", "{view}"])).unwrap();
        assert!(held.reads_originals(), "{} on this host", program.display());
        assert!(held.same_bytes());
        let working = tempfile::tempdir().unwrap();
        assert!(held.spawn(&[], working.path()).unwrap().wait().unwrap().success());
        // The same program with another argument, or a shell, is unknown.
        assert!(!HeldExecutable::open(&program, &args(&["-s", "x"])).unwrap().reads_originals());
        assert!(!HeldExecutable::open(&system("sh"), &args(&["{view}"]))
            .unwrap()
            .reads_originals());
    }

    /// A file its user can rewrite never reads originals: Linux holds the
    /// inode, not its bytes.
    #[test]
    fn a_writable_or_delegating_executable_does_not_read_originals() {
        let dir = tempfile::tempdir().unwrap();
        let elf = script(dir.path(), "tool", b"\x7fELF");
        assert!(!HeldExecutable::open(&elf, &[]).unwrap().reads_originals());
        let wrapper = script(dir.path(), "wrapper", b"#!/bin/sh\nexec true\n");
        assert!(!HeldExecutable::open(&wrapper, &[]).unwrap().reads_originals());
    }

    /// A write in place keeping size and modification time: the change time
    /// moves and the second hash differs, so the spawn is refused.
    #[test]
    fn a_write_in_place_after_the_check_refuses_the_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let tool = script(dir.path(), "tool", b"\x7fELF one");
        let mut held = HeldExecutable::open(&tool, &[]).unwrap();
        assert!(held.same_bytes());
        let modified = std::fs::metadata(&tool).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&tool, b"\x7fELF two").unwrap();
        std::fs::File::options().write(true).open(&tool).unwrap().set_modified(modified).unwrap();
        assert!(!held.unchanged());
        assert!(!held.same_bytes());
        // Even as the qualified form, which checks the bytes again.
        held.originals = true;
        assert!(held.spawn(&[], dir.path()).is_err());
    }

    /// The qualified form starts the held file even after the path, or a
    /// folder on it, is repointed to another program.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_swapped_path_or_parent_still_starts_the_checked_program() {
        let dir = tempfile::tempdir().unwrap();
        let (yes, no) = (system("true"), system("false"));
        if !root_owned(&yes) {
            return;
        }
        // The executable itself is a symlink, repointed by a rename over it.
        let tool = dir.path().join("tool");
        std::os::unix::fs::symlink(&yes, &tool).unwrap();
        let held = HeldExecutable::open(&tool, &[]).unwrap();
        assert!(held.reads_originals());
        let next = dir.path().join("next");
        std::os::unix::fs::symlink(&no, &next).unwrap();
        std::fs::rename(&next, &tool).unwrap();
        assert!(held.spawn(&[], dir.path()).unwrap().wait().unwrap().success());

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
        assert!(held.spawn(&[], dir.path()).unwrap().wait().unwrap().success());
    }

    /// Off Linux the start looks the path up again: nothing reads originals.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn no_launch_reads_originals_off_linux() {
        let held = HeldExecutable::open(Path::new("/usr/bin/true"), &[]).unwrap();
        assert!(!held.reads_originals());
    }
}
