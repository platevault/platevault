// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The counts one ingest-resolution drain pass reports.

/// Summary of one ingest-resolution drain pass.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DrainSummary {
    pub considered: usize,
    pub resolved: usize,
    pub unresolved: usize,
    /// Rows left `pending` due to a transient/offline condition (no `attempts`
    /// increment) — retried on the next drain pass (FIX-4).
    pub pending: usize,
}
