// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Settings page restores the keyword rules from a JSON copy of the
//! seeded defaults. It must stay equal to the Rust defaults.

use metadata_core::KeywordMatching;

#[test]
fn the_settings_pages_default_rules_equal_the_seeded_defaults() {
    let ui: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../apps/desktop-ui/src/features/settings/keyword-matching-defaults.json"
    ))
    .unwrap();
    assert_eq!(ui, serde_json::to_value(KeywordMatching::default()).unwrap());
}
