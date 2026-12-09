// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Target lookup provider (spec 064 LIB-FR-13): the default at revision 0,
//! a revision-checked save that survives reopening, and an explicit lookup
//! that honours it.

use std::sync::Arc;

use persistence_library::LOOKUP_PROVIDER_ID;
use platevault_core::library::Library;
use platevault_core::targets::SimbadConfig;
use platevault_core::*;

async fn open(database: &std::path::Path) -> Arc<Library> {
    Library::open(database, None).await.unwrap()
}

/// Nothing saved: online lookup is off and CDS Sesame is the provider.
#[tokio::test]
async fn unsaved_lookup_reads_sesame_offline_at_revision_zero() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let record = library.lookup_settings().await.unwrap();
    assert_eq!(record.revision, 0);
    assert_eq!(record.settings, LookupSettings { online: false, provider: LookupProvider::Sesame });
}

/// A save stores at the next revision and survives reopening; a stale
/// revision is a Conflict naming the setting and stores nothing.
#[tokio::test]
async fn a_save_is_revision_checked_and_survives_reopening() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("library.sqlite");
    let library = open(&database).await;
    let simbad = LookupSettings { online: true, provider: LookupProvider::Simbad };
    let first = library.save_lookup_settings(0, &simbad).await.unwrap();
    assert_eq!(first, LookupSettingsRecord { settings: simbad, revision: 1 });

    let stale = library.save_lookup_settings(0, &LookupSettings::default()).await.unwrap_err();
    assert!(
        matches!(stale, LibraryError::Conflict { id, current: 1, .. } if id == LOOKUP_PROVIDER_ID),
        "{stale:?}"
    );
    assert_eq!(library.lookup_settings().await.unwrap(), first);
    drop(library);
    assert_eq!(open(&database).await.lookup_settings().await.unwrap(), first);
}

/// With online lookup off, an explicit lookup is `ProviderUnavailable`
/// without any request, whichever provider is chosen.
#[tokio::test]
async fn resolve_is_unavailable_while_online_lookup_is_off() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let off = LookupSettings { online: false, provider: LookupProvider::Simbad };
    library.save_lookup_settings(0, &off).await.unwrap();
    assert!(matches!(
        library.resolve_target("M31").await,
        Err(LibraryError::ProviderUnavailable(_))
    ));
}

/// A launch endpoint serves lookups only until the user saves a setting:
/// saving online off then refuses without a request.
#[tokio::test]
async fn a_saved_setting_overrides_the_launch_endpoint() {
    let temp = tempfile::tempdir().unwrap();
    let config = SimbadConfig::from_settings("http://127.0.0.1:9/tap", 1);
    let library = Library::open(&temp.path().join("library.sqlite"), Some(&config)).await.unwrap();
    // Unsaved: the launch endpoint is asked (and its failure is not "off").
    let before = library.resolve_target("M31").await.unwrap_err().to_string();
    assert!(!before.contains("online lookup is off"), "{before}");
    library.save_lookup_settings(0, &LookupSettings::default()).await.unwrap();
    let after = library.resolve_target("M31").await.unwrap_err().to_string();
    assert!(after.contains("online lookup is off"), "{after}");
}
