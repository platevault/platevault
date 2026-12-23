// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Project folder guard's refusals and system folders (spec 069
//! PREP-FR-22, PREP-AC-42, PREP-AC-43).
//!
//! A Project's parent folder is any folder the user picks, except one that
//! overlaps a registered library location, one that is a system folder, and
//! one that cannot be written. The same guard runs at New Project, at Edit
//! Project and again at Apply.

use serde::{Deserialize, Serialize};

use crate::NativePath;

/// Why a folder is refused as a Project's parent. The desktop words each
/// reason from its tag; `describe` is the English diagnostic for logs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ProjectFolderRefusal {
    /// The folder is inside, is, or contains a registered library location,
    /// whatever its role. `location` is that location's name.
    OverlapsLocation { location: String },
    /// A filesystem root or a drive root.
    VolumeRoot,
    /// The user's home folder itself; a folder inside it is accepted.
    HomeFolder,
    /// An operating-system folder or a folder inside one.
    SystemFolder,
    /// The folder is on a read-only volume, or `PlateVault` cannot write to it.
    NotWritable,
    /// The path cannot be reduced to one the guard can compare, so it is
    /// refused rather than guessed at.
    UnresolvablePath { cause: UnresolvableReason },
}

/// Why a path that does not exist yet cannot be normalised.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum UnresolvableReason {
    /// A Windows device path (`\\.\...`) that is not a drive.
    DevicePath,
    /// A Windows 8.3 short name (`PROGRA~1`), which names a folder the guard
    /// cannot see by text.
    ShortName,
}

impl ProjectFolderRefusal {
    /// An English diagnostic; the user-facing words come from the catalogues.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::OverlapsLocation { location } => {
                format!("the folder overlaps the registered location {location}")
            }
            Self::VolumeRoot => "the folder is a filesystem or drive root".into(),
            Self::HomeFolder => "the folder is the home folder itself".into(),
            Self::SystemFolder => "the folder is an operating-system folder".into(),
            Self::NotWritable => "the folder is on a read-only volume or cannot be written".into(),
            Self::UnresolvablePath { cause: UnresolvableReason::DevicePath } => {
                "the folder is a Windows device path".into()
            }
            Self::UnresolvablePath { cause: UnresolvableReason::ShortName } => {
                "the folder uses a Windows 8.3 short name; use the full name".into()
            }
        }
    }
}

/// The Project folder default as New Project's Location step reads it
/// (PREP-FR-22, PREP-AC-41).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ProjectFolderDefault {
    /// No Project has saved a parent yet: nothing is pre-filled and there is
    /// no assumed root.
    NotSet,
    /// The last parent used, in use as the pre-fill.
    Available { parent: NativePath },
    /// The last parent used, which cannot be used now. It is shown as
    /// unavailable, nothing is pre-filled and no other drive is substituted.
    Unavailable { parent: NativePath, cause: DefaultUnavailable },
}

/// Why the Project folder default cannot be used.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cause", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum DefaultUnavailable {
    /// The folder is gone, offline or not a folder.
    Missing,
    /// The folder no longer passes the Project folder guard.
    Refused { refusal: ProjectFolderRefusal },
}

/// The host operating system a system-folder list is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostOs {
    Windows,
    MacOs,
    Linux,
}

impl HostOs {
    /// The operating system this build runs on.
    pub const CURRENT: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::MacOs
    } else {
        Self::Linux
    };

    /// Whether this system compares folder names without regard to case.
    #[must_use]
    pub const fn case_insensitive(self) -> bool {
        !matches!(self, Self::Linux)
    }

    /// Operating-system folders from the root: the folder and everything in
    /// it is refused. A Windows folder lives on a drive, so it is a path
    /// below the drive and the environment names its drive (see
    /// [`WINDOWS_SYSTEM_ENV`]); the others are absolute.
    #[must_use]
    pub const fn system_folders(self) -> &'static [&'static str] {
        match self {
            Self::Windows => &[],
            Self::MacOs => MACOS_SYSTEM_FOLDERS,
            Self::Linux => LINUX_SYSTEM_FOLDERS,
        }
    }
}

/// macOS operating-system folders (PREP-FR-22). `/Volumes` is a mount
/// parent, not a system folder.
pub const MACOS_SYSTEM_FOLDERS: &[&str] =
    &["/System", "/Library", "/Applications", "/usr", "/bin", "/sbin", "/etc", "/var", "/private"];

/// Linux operating-system folders (PREP-FR-22). `/mnt` and `/media` are mount
/// parents, not system folders.
pub const LINUX_SYSTEM_FOLDERS: &[&str] =
    &["/usr", "/bin", "/sbin", "/etc", "/var", "/boot", "/proc", "/sys", "/dev"];

/// The Windows environment variables that name the Windows, Program Files,
/// Program Files (x86) and `ProgramData` folders (PREP-FR-22).
pub const WINDOWS_SYSTEM_ENV: &[&str] =
    &["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"];

/// The prefix of the file the writability check creates in the parent and
/// removes at once.
pub const WRITE_CHECK_PREFIX: &str = ".platevault-write-check-";

/// `path` with `.` and `..` resolved by text, and on Windows the `\\?\` and
/// `\\.\` prefixes removed, a trailing dot or space cut from each name (which
/// Windows does too) and `/` read as `\`. A `..` at the root stays at the root.
/// For a folder that does not exist yet; an existing one is canonicalised
/// instead, which also resolves links and short names.
///
/// # Errors
/// [`UnresolvableReason`] for a device path or a short name, which text cannot
/// resolve.
pub fn normalise_parent(path: &NativePath) -> Result<NativePath, UnresolvableReason> {
    match path {
        NativePath::UnixBytes(bytes) => {
            let mut parts: Vec<&[u8]> = Vec::new();
            for part in bytes.split(|byte| *byte == b'/') {
                match part {
                    b"" | b"." => {}
                    b".." => {
                        parts.pop();
                    }
                    _ => parts.push(part),
                }
            }
            let mut out = Vec::new();
            if bytes.first() == Some(&b'/') {
                out.push(b'/');
            }
            out.extend(parts.join(&b'/'));
            Ok(NativePath::UnixBytes(out))
        }
        NativePath::WindowsUtf16(units) => {
            let text = String::from_utf16_lossy(units).replace('/', "\\");
            let (unc, rest) = if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
                (true, rest)
            } else if let Some(rest) = text.strip_prefix("\\\\?\\") {
                (false, rest)
            } else if let Some(rest) = text.strip_prefix("\\\\.\\") {
                if !is_drive_name(rest.split('\\').next().unwrap_or_default()) {
                    return Err(UnresolvableReason::DevicePath);
                }
                (false, rest)
            } else {
                (text.starts_with("\\\\"), text.as_str())
            };
            // The first name is the drive, or the server of a share; `..` stops there.
            let floor = if unc { 2 } else { 1 };
            let mut parts: Vec<&str> = Vec::new();
            for part in rest.split('\\') {
                let part = if matches!(part, "." | "..") {
                    part
                } else {
                    part.trim_end_matches(['.', ' '])
                };
                match part {
                    "" | "." => {}
                    ".." => {
                        if parts.len() > floor {
                            parts.pop();
                        }
                    }
                    _ if is_short_name(part) => return Err(UnresolvableReason::ShortName),
                    _ => parts.push(part),
                }
            }
            let mut out = String::new();
            if unc {
                out.push_str("\\\\");
            }
            out.push_str(&parts.join("\\"));
            if parts.len() == 1 && is_drive_name(parts[0]) {
                out.push('\\');
            }
            Ok(NativePath::WindowsUtf16(out.encode_utf16().collect()))
        }
    }
}

fn is_drive_name(name: &str) -> bool {
    matches!(name.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
}

/// A name with `~` and a digit, such as `PROGRA~1`.
fn is_short_name(name: &str) -> bool {
    name.as_bytes().windows(2).any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit())
}
