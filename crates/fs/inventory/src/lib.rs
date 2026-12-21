// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library root, path, scan, and filesystem inventory boundaries.

pub mod artifact_watcher;
pub mod capability;
pub mod drive_scope;
pub mod notify_bridge;
pub mod reconcile;
pub mod watcher;

pub const CRATE_NAME: &str = env!("CARGO_PKG_NAME");
