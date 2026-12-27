// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A saved site always carries an IANA zone from the bundled database, and the
//! observing night of an instant follows that zone (owner ruling 2026-12-23).

use platevault_core::library::Library;
use platevault_core::planning::night_of;
use platevault_core::{LibraryError, LibraryErrorCode, SiteInput};
use time::macros::{date, datetime};

fn input(zone: &str) -> SiteInput {
    SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: "Outback".into(),
        latitude_deg: -33.87,
        longitude_deg: 151.2,
        elevation_m: None,
        time_zone: zone.into(),
        obstruction_floor_deg: None,
    }
}

#[tokio::test]
async fn site_save_refuses_unknown_zones_and_round_trips_a_chosen_one() {
    let directory = tempfile::tempdir().unwrap();
    let library = Library::open(&directory.path().join("library.db"), None).await.unwrap();

    for zone in ["Mars/Olympus", "", "  "] {
        let refused = library.save_site(None, None, &input(zone)).await.unwrap_err();
        assert_eq!(refused.code(), LibraryErrorCode::InvalidInput, "{zone:?}: {refused:?}");
        assert!(matches!(refused, LibraryError::InvalidField { .. }), "{zone:?}");
    }
    assert_eq!(library.catalog().list_sites().await.unwrap().sites, []);

    let created = library.save_site(None, None, &input("Australia/Sydney")).await.unwrap().site;
    assert_eq!(created.time_zone, "Australia/Sydney");

    let edited = SiteInput { time_zone: "Australia/Perth".into(), ..input("") };
    let saved = library.save_site(Some(created.id), Some(created.revision), &edited).await.unwrap();
    assert_eq!(saved.site.time_zone, "Australia/Perth");
    let listed = library.catalog().list_sites().await.unwrap().sites;
    assert_eq!(listed[0].time_zone, "Australia/Perth");

    // A refused edit leaves the stored zone alone.
    let bad = SiteInput { time_zone: "Nowhere/Land".into(), ..input("") };
    library.save_site(Some(created.id), Some(saved.site.revision), &bad).await.unwrap_err();
    let listed = library.catalog().list_sites().await.unwrap().sites;
    assert_eq!(listed[0].time_zone, "Australia/Perth");
}

#[tokio::test]
async fn the_night_of_an_instant_follows_the_sites_zone() {
    let directory = tempfile::tempdir().unwrap();
    let library = Library::open(&directory.path().join("library.db"), None).await.unwrap();
    let sydney = library.save_site(None, None, &input("Australia/Sydney")).await.unwrap().site;
    let perth = SiteInput { name: "West".into(), ..input("Australia/Perth") };
    let perth = library.save_site(None, None, &perth).await.unwrap().site;

    // 2026-12-22 14:30Z: 01:30 on Dec 23 in Sydney (UTC+11), 22:30 on Dec 22 in Perth (UTC+8).
    let instant = datetime!(2026-12-22 14:30 UTC);
    assert_eq!(night_of(instant, &sydney).unwrap(), date!(2026 - 12 - 22));
    assert_eq!(night_of(instant, &perth).unwrap(), date!(2026 - 12 - 22));
    // 2026-12-22 17:30Z: 04:30 Dec 23 in Sydney, 01:30 Dec 23 in Perth; both still night of Dec 22.
    let later = datetime!(2026-12-22 17:30 UTC);
    assert_eq!(night_of(later, &sydney).unwrap(), date!(2026 - 12 - 22));
    // 2026-12-23 01:30Z: noon Dec 23 in Sydney starts a new night, Perth is 09:30 (still Dec 22's).
    let noon = datetime!(2026-12-23 01:30 UTC);
    assert_eq!(night_of(noon, &sydney).unwrap(), date!(2026 - 12 - 23));
    assert_eq!(night_of(noon, &perth).unwrap(), date!(2026 - 12 - 22));
}
