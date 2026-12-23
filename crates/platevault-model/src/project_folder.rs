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
        }
    }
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
