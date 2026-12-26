// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! LIB-FR-32 / LIB-AC-48: a catalog holding a location stored with the dropped
//! `results` role opens, retires that location once and keeps its frames as
//! Retired history.
#![cfg(unix)]

mod support;

use persistence_library::Catalog;
use platevault_model::{Availability, LocationLifecycle};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqliteConnection};
use support::*;

#[tokio::test]
async fn a_stored_results_location_is_retired_once_when_the_catalog_opens() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"ha");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits"]).await;
    drop(catalog);
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&fx.db))
        .await
        .unwrap();
    sqlx::query("UPDATE locations SET role = 'results' WHERE id = ?1")
        .bind(location.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let retired = catalog.location(location.id).await.unwrap();
    assert_eq!(retired.lifecycle, LocationLifecycle::Retired);
    assert_eq!(retired.decision_revision, location.decision_revision + 1);
    let frames = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].availability, Availability::Retired);

    drop(catalog);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(
        catalog.location(location.id).await.unwrap().decision_revision,
        retired.decision_revision
    );
}
