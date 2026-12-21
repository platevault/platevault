// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Static Caldwell → NGC/IC (or other) designation map.
//!
//! Caldwell is **not** a SIMBAD designation (research.md R2): SIMBAD does not
//! recognise the `C…` prefix as an identifier. To resolve a Caldwell query we
//! translate it to the underlying object's *resolvable* designation (NGC, IC,
//! or another catalog SIMBAD does know) using Patrick Moore's published
//! Caldwell catalogue (C1–C109), then resolve / enrich that designation
//! normally.
//!
//! The C1–C109 map itself is maintained upstream in the published
//! `simbad-resolver` crate (the same map, verified identical entry-for-entry
//! at adoption time); this module re-exports it so the `targeting_resolver`
//! public path (`targeting_resolver::caldwell::*`, used by
//! `crates/tools/seed-builder`) is unaffected by the crate swap.
//!
//! Constitution §III: this is identity metadata only (no image processing).

pub use simbad_resolver::caldwell::{caldwell_to_designation, entry_count, parse_caldwell_number};
