// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Plans domain persistence: plans, artifacts, projects, source views, manifests.
#![allow(clippy::doc_markdown)]

pub mod repositories;

#[cfg(any(test, feature = "test-fixture"))]
pub mod test_support;
