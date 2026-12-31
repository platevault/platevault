// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Writes the library-shell bindings over the committed file.
//!
//! `apps/desktop-ui/src/api/generated/library-index.ts` is generated from
//! `desktop_shell::library_shell::library_specta_builder()`, the same
//! `library_commands!` list `run` registers, and committed. This generator is
//! the only writer: `task library-bindings` runs it alone, and `task
//! check-generated` runs it before `scripts/check-generated-drift.sh`, which is
//! the one check that the file matches the command list. No test writes the
//! file, so `task test` can never overwrite an uncommitted edit. It stays
//! separate from the legacy `index.ts` (`tests/bindings.rs`).
//!
//! Like `index.ts`, the file carries no SPDX header: the exporter never emits
//! one, and adding one by hand makes the drift check fail.

use specta_typescript::Typescript;

fn main() {
    let committed_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("desktop-ui")
        .join("src")
        .join("api")
        .join("generated")
        .join("library-index.ts");

    desktop_shell::library_shell::library_specta_builder()
        .export(Typescript::default(), &committed_path)
        .expect("export the library-shell bindings");
}
