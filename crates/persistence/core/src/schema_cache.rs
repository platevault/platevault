// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Embedded database migrations.
//!
//! `0001_initial_schema.sql` is the one pre-release baseline. Edit it in place;
//! add no second migration. See
//! `docs/development/database-baseline-and-migrations.md`.

/// The migration set consumed by [`crate::Database`].
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
