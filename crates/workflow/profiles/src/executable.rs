// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The one rule for a tool's executable path.
//!
//! A saved executable path is the user's exact text: never trimmed or
//! rewritten, and absolute, so the saved setting (not the OS search path or
//! the current directory) decides which program runs. Every write and read of
//! a saved path goes through [`validate_executable`]; every launcher takes
//! only the [`ExecutablePath`] it returns, so the compiler refuses a raw path.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Why a text is not a usable executable path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutablePathError {
    /// No text at all.
    Empty,
    /// Not absolute on this platform (includes whitespace-only text).
    NotAbsolute,
}

impl ExecutablePathError {
    /// Stable error code for responses.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Empty => "tool.path_empty",
            Self::NotAbsolute => "tool.path_not_absolute",
        }
    }
}

impl std::fmt::Display for ExecutablePathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Empty => "executable path is empty",
            Self::NotAbsolute => "executable path must be absolute",
        })
    }
}

impl std::error::Error for ExecutablePathError {}

/// An executable path that passed [`validate_executable`]: the exact native
/// path it was given, absolute. Only [`validate_executable`] constructs one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutablePath(PathBuf);

impl ExecutablePath {
    /// The exact path, unaltered.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

/// Accept `path` as an executable path, byte for byte, or say why not. Native
/// paths that are not valid text pass unchanged.
///
/// # Errors
///
/// [`ExecutablePathError::Empty`] for an empty path,
/// [`ExecutablePathError::NotAbsolute`] for any relative one.
pub fn validate_executable(path: impl AsRef<OsStr>) -> Result<ExecutablePath, ExecutablePathError> {
    let path = Path::new(path.as_ref());
    if path.as_os_str().is_empty() {
        return Err(ExecutablePathError::Empty);
    }
    if !path.is_absolute() {
        return Err(ExecutablePathError::NotAbsolute);
    }
    Ok(ExecutablePath(path.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(rest: &str) -> String {
        if cfg!(windows) {
            format!(r"C:\{rest}")
        } else {
            format!("/{rest}")
        }
    }

    #[test]
    fn keeps_the_exact_text_including_a_trailing_space() {
        let text = abs("opt/tool ");
        assert_eq!(validate_executable(&text).unwrap().as_path(), Path::new(&text));
    }

    #[cfg(unix)]
    #[test]
    fn keeps_a_native_path_that_is_not_text() {
        use std::os::unix::ffi::OsStrExt;
        let raw = OsStr::from_bytes(b"/opt/t\xffool");
        assert_eq!(validate_executable(raw).unwrap().as_path().as_os_str(), raw);
        assert_eq!(
            validate_executable(OsStr::from_bytes(b"t\xffool")),
            Err(ExecutablePathError::NotAbsolute)
        );
    }

    #[test]
    fn rejects_empty_and_relative_text() {
        assert_eq!(validate_executable(""), Err(ExecutablePathError::Empty));
        assert_eq!(validate_executable("   "), Err(ExecutablePathError::NotAbsolute));
        assert_eq!(validate_executable("relative-tool"), Err(ExecutablePathError::NotAbsolute));
        assert_eq!(
            validate_executable(&format!(" {}", abs("x"))),
            Err(ExecutablePathError::NotAbsolute)
        );
    }
}
