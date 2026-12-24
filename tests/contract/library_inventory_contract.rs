// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::{fs, path::PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("contract test package should live under tests/contract")
        .to_path_buf()
}

/// The published operation catalog names the US1 inventory operations. Spec 001
/// predates generated JSON Schemas, so no Rust or generated binding registers
/// these names; the document is the only artifact that does.
#[test]
fn operation_catalog_documents_us1_inventory_operations() {
    let path = repo_root().join("specs/001-astro-library-manager/contracts/operation-catalog.md");
    let catalog = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("failed to read operation catalog at {}: {error}", path.display());
    });

    for operation in ["library.root.register", "library.scan.start", "library.inventory.query"] {
        assert!(
            catalog.contains(&format!("`{operation}`")),
            "operation catalog should document {operation}"
        );
    }
}
