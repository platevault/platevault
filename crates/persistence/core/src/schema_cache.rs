// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Embedded database migrations.
//!
//! `0001_initial_schema.sql` shipped in the public v0.7.0 release candidates,
//! so it is frozen: editing it changes its checksum and stops every database
//! that applied it from booting. Make each schema change as a new additive
//! migration (`0002_*.sql` and later). See
//! `docs/development/database-baseline-and-migrations.md`.

/// The migration set consumed by [`crate::Database`].
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
