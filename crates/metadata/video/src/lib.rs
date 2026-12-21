// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Video file detection for the Inbox `video` lane (spec 005 T-VideoDetect).
//!
//! This crate performs extension-based detection only. No pixel or container
//! parsing is done here. Files with video extensions are routed to
//! `lane = "video"` in the inbox scan and are NOT subject to FITS/XISF
//! classification.
//!
//! Out-of-scope for spec 005: planetary/lunar metadata extraction, SER header
//! parsing, frame-count/duration extraction. Those belong to a future spec.
//! (Ref: R-Video-1, T-VideoLaneDocs)
#![allow(clippy::doc_markdown)]

/// A video file record discovered during an inbox scan.
///
/// Contains path metadata only; no frame content is inspected here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFileRecord {
    /// Absolute or root-relative path to the file.
    pub path: std::path::PathBuf,
    /// File name (last component of `path`).
    pub file_name: String,
    /// Lower-case extension without the leading dot.
    pub extension: String,
}

/// Video extensions recognized for inbox `lane = "video"` routing.
///
/// `.ser` — SharpCap, FireCapture, ZWO, ASIAIR planetary capture
/// `.avi` — legacy Windows video container (various)
/// `.mp4` — modern compressed video
/// `.mov` — QuickTime container (macOS capture tools)
const VIDEO_EXTENSIONS: &[&str] = &["ser", "avi", "mp4", "mov"];

/// Returns `true` if the given file extension (without dot, case-insensitive)
/// is recognized as a video format.
#[must_use]
pub fn is_video_extension(ext: &str) -> bool {
    let lower = ext.trim().to_ascii_lowercase();
    VIDEO_EXTENSIONS.contains(&lower.as_str())
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_match_ignores_case_and_surrounding_whitespace() {
        assert!(is_video_extension(" SER "));
        assert!(is_video_extension("Mp4"));
    }

    #[test]
    fn accepts_exactly_the_video_formats() {
        for accepted in ["ser", "avi", "mp4", "mov"] {
            assert!(is_video_extension(accepted), "{accepted}");
        }
        for rejected in ["fits", "fit", "fts", "xisf", "png", ""] {
            assert!(!is_video_extension(rejected), "{rejected}");
        }
    }
}
