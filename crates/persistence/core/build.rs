// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// `sqlx::migrate!` embeds `migrations/` at compile time but does not tell
// Cargo to watch the directory, so a new migration file would not rebuild
// this crate. This is the build script the sqlx docs prescribe.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
