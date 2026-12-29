// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Durable rig filter lists (spec 072 PLAN-EQ-FR-01, PLAN-EQ-FR-06).
#![cfg(unix)]

mod support;

use persistence_library::Catalog;
use platevault_model::{
    AssociationState, Band, ColorKind, Equipment, LibraryError, Provenance, RigFilter, RigFilters,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::{kind, Fixture};
use uuid::Uuid;

async fn redcat(catalog: &Catalog) -> Equipment {
    let equipment = Equipment {
        id: Uuid::new_v4(),
        name: "RedCat".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat 51".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: Some(ColorKind::Mono),
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    catalog.save_equipment(&equipment, None).await.unwrap()
}

fn filter(id: Uuid, name: &str, values: &[&str], bands: &[Band]) -> RigFilter {
    RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(bands),
        id,
        name: name.into(),
        match_values: values.iter().map(|value| (*value).to_owned()).collect(),
        bands: bands.to_vec(),
    }
}

/// A fault armed on the catalog file itself: every filter row insert aborts
/// until it is disarmed, so the save fails after it removed the previous rows.
async fn fault(fx: &Fixture, armed: bool) {
    let options = SqliteConnectOptions::new().filename(&fx.db);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    let statement = if armed {
        "CREATE TRIGGER rig_filter_save_fault BEFORE INSERT ON rig_filters \
         BEGIN SELECT RAISE(ABORT, 'armed filter-list save fault'); END"
    } else {
        "DROP TRIGGER rig_filter_save_fault"
    };
    sqlx::query(statement).execute(&mut conn).await.unwrap();
    conn.close().await.unwrap();
}

fn assert_previous(read: &RigFilters, revision: u64, names: &[&str]) {
    assert_eq!(read.revision, revision);
    let read: Vec<&str> = read.filters.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(read, names);
}

#[tokio::test]
async fn failed_filter_save_keeps_previous_list() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let rig = redcat(&catalog).await;
    let (ha, oiii, sii) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let saved =
        [filter(ha, "Ha", &["Ha"], &[Band::Ha]), filter(oiii, "OIII", &["OIII"], &[Band::Oiii])];
    let first = catalog.save_rig_filters(rig.id, &saved, 0).await.unwrap();
    assert_previous(&first, 1, &["Ha", "OIII"]);

    // The save fails inside its transaction: the edit is not durable, the
    // saved list stays in effect and the new filter has no record.
    let mut edit = saved.to_vec();
    edit.push(filter(sii, "SII", &["SII"], &[Band::Sii]));
    fault(&fx, true).await;
    let failed = catalog.save_rig_filters(rig.id, &edit, 1).await.unwrap_err();
    assert_eq!(kind(&failed), "persistence_failure", "{failed:?}");
    assert_previous(&catalog.rig_filters(rig.id).await.unwrap(), 1, &["Ha", "OIII"]);
    assert!(catalog.filter_records().await.unwrap().iter().all(|r| r.id != sii));

    // Retry after the fault is disarmed saves the same edit.
    fault(&fx, false).await;
    let retried = catalog.save_rig_filters(rig.id, &edit, 1).await.unwrap();
    assert_previous(&retried, 2, &["Ha", "OIII", "SII"]);

    // A stale or invalid save is refused before anything changes.
    let stale = catalog.save_rig_filters(rig.id, &saved, 1).await.unwrap_err();
    assert!(matches!(stale, LibraryError::Conflict { current: 2, .. }), "{stale:?}");
    let no_band = [filter(Uuid::new_v4(), "L", &["L"], &[])];
    let invalid = catalog.save_rig_filters(rig.id, &no_band, 2).await.unwrap_err();
    assert_eq!(kind(&invalid), "invalid_input");
    let ambiguous = [
        filter(ha, "Ha", &["Ha"], &[Band::Ha]),
        filter(Uuid::new_v4(), "Ha again", &[" ha "], &[Band::Ha]),
    ];
    let invalid = catalog.save_rig_filters(rig.id, &ambiguous, 2).await.unwrap_err();
    assert_eq!(kind(&invalid), "invalid_input", "one FILTER value names one filter");
    assert_previous(&catalog.rig_filters(rig.id).await.unwrap(), 2, &["Ha", "OIII", "SII"]);

    drop(catalog);
    let reopened = Catalog::open(&fx.db).await.unwrap();
    assert_previous(&reopened.rig_filters(rig.id).await.unwrap(), 2, &["Ha", "OIII", "SII"]);
}

/// Spec 047 FR-010c: a filter written with bands only reads back with the
/// named passbands and the same bands; a filter with no passband and no band
/// is refused naming `passbands`; a custom line with no band saves.
#[tokio::test]
async fn bands_migrate_to_named_passbands_and_a_bandless_custom_filter_saves() {
    use platevault_model::passband::{Passband, HA, OIII};
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let rig = redcat(&catalog).await;
    let (duo, ar) = (Uuid::new_v4(), Uuid::new_v4());
    let mut custom = filter(ar, "ArIII", &["ArIII"], &[]);
    custom.passbands = vec![Passband { centre_nm: 713.6, fwhm_nm: 7.0 }];
    let list = [filter(duo, "Duo", &["Duo"], &[Band::Oiii, Band::Ha]), custom];
    catalog.save_rig_filters(rig.id, &list, 0).await.unwrap();

    let read = catalog.rig_filters(rig.id).await.unwrap().filters;
    assert_eq!(read[0].bands, [Band::Ha, Band::Oiii]);
    assert_eq!(read[0].passbands, [HA, OIII]);
    assert_eq!(read[1].bands, []);
    assert_eq!(read[1].passbands, [Passband { centre_nm: 713.6, fwhm_nm: 7.0 }]);
    let record = catalog.filter_records().await.unwrap().into_iter().find(|r| r.id == duo).unwrap();
    assert_eq!(record.passbands, [HA, OIII]);

    let none = [filter(Uuid::new_v4(), "Nothing", &["Nothing"], &[])];
    let refused = catalog.save_rig_filters(rig.id, &none, 1).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input");
    assert!(format!("{refused:?}").contains("passbands"), "{refused:?}");
}

/// x39a3.16: a filter sent with bands and no passbands (the shape written
/// before passbands) is refused naming `passbands`; nothing is stored, so no
/// user data changes and no passband is invented from the bands.
#[tokio::test]
async fn bands_only_input_is_refused_and_stores_nothing() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let rig = redcat(&catalog).await;
    let mut old = filter(Uuid::new_v4(), "Ha", &["Ha"], &[Band::Ha]);
    old.passbands = vec![];

    let refused = catalog.save_rig_filters(rig.id, &[old], 0).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input");
    assert!(format!("{refused:?}").contains("passbands"), "{refused:?}");
    assert_eq!(catalog.rig_filters(rig.id).await.unwrap().filters, []);
    assert_eq!(catalog.filter_records().await.unwrap(), []);
}
