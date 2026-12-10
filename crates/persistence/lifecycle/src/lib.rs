// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Lifecycle domain persistence: state transitions, provenance, settings, onboarding.
#![allow(clippy::doc_markdown)]

pub mod repositories;

#[cfg(any(test, feature = "test-fixture"))]
pub mod test_support;

/// A `sqlite://` URL for a database file at `path`. Percent-encodes `%`, `?`
/// and `#`, which a URL would otherwise read as escapes or delimiters, so a
/// temp directory containing them still names the right file.
#[cfg(test)]
pub(crate) fn sqlite_file_url(path: &std::path::Path) -> String {
    let encoded =
        path.display().to_string().replace('%', "%25").replace('?', "%3F").replace('#', "%23");
    format!("sqlite://{encoded}?mode=rwc")
}
