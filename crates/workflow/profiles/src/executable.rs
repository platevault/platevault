// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The one rule for a tool's executable path.
//!
//! A saved executable path is the user's exact text: never trimmed or
//! rewritten, and absolute, so the saved setting (not the OS search path or
//! the current directory) decides which program runs. Every write and read of
//! a saved path goes through [`validate_executable`]; spawn preparation takes
//! only the [`ExecutablePath`] it returns.

use std::path::Path;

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

/// An executable path that passed [`validate_executable`]: the exact text it
/// was given, absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutablePath(String);

impl ExecutablePath {
    /// The exact text, unaltered.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The exact text as a native path.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }
}

/// Accept `text` as an executable path, byte for byte, or say why not.
///
/// # Errors
///
/// [`ExecutablePathError::Empty`] for `""`, [`ExecutablePathError::NotAbsolute`]
/// for any relative text.
pub fn validate_executable(text: &str) -> Result<ExecutablePath, ExecutablePathError> {
    if text.is_empty() {
        return Err(ExecutablePathError::Empty);
    }
    if !Path::new(text).is_absolute() {
        return Err(ExecutablePathError::NotAbsolute);
    }
    Ok(ExecutablePath(text.to_owned()))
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
        assert_eq!(validate_executable(&text).unwrap().as_str(), text);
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
