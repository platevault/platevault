// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The process-wide keyword matching config the extractors read. One test in
//! its own binary: `set_active` is global state.

use std::path::Path;

use metadata_core::keyword_matching::{active, set_active, with_path_keywords};
use metadata_core::{KeywordMatching, MatchField, RawFileMetadata};

#[test]
fn set_active_changes_what_the_extractors_read_and_an_invalid_config_is_refused() {
    let name = Path::new("dark_ISO-800.fits");
    assert_eq!(with_path_keywords(RawFileMetadata::default(), name).gain, None);

    let edited = KeywordMatching::default().with_keys(MatchField::Gain, &["GAIN", "ISO"]);
    set_active(edited.clone()).unwrap();
    assert_eq!(*active(), edited);
    let meta = with_path_keywords(RawFileMetadata::default(), name);
    assert_eq!(meta.gain.as_deref(), Some("800"));
    assert_eq!(meta.path_sourced, vec![MatchField::Gain]);

    let bad = KeywordMatching::default().with_keys(MatchField::Gain, &["has space"]);
    assert!(set_active(bad).is_err());
    assert_eq!(*active(), edited, "a refused config leaves the active one in place");

    set_active(KeywordMatching::default()).unwrap();
    assert_eq!(with_path_keywords(RawFileMetadata::default(), name).gain, None, "reset");
}
