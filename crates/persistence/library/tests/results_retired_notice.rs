// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! LIB-FR-32 / LIB-AC-48: the open that retires a stored Results location
//! records one notice for it, naming the location and the master candidates in
//! it that no adoption took in. The notice stays until dismissed and is never
//! recorded again.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use calibration_support::*;
use persistence_library::Catalog;
use platevault_model::{CaptureMetadata, LocationRole};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqliteConnection};
use support::*;
use uuid::Uuid;

fn master(date: &str, filter: &str) -> CaptureMetadata {
    let mut metadata = with_train(calibration_frame("Flat", Some(filter), 2.0, date));
    metadata.stack_count = Some(30);
    metadata
}

async fn store_role_results(fx: &Fixture, id: Uuid) {
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&fx.db))
        .await
        .unwrap();
    sqlx::query("UPDATE locations SET role = 'results' WHERE id = ?1")
        .bind(id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
}

#[tokio::test]
async fn a_retired_results_location_leaves_one_notice_with_its_unadopted_masters() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let (location, root) = location_at(&catalog, &fx, "Work/Results", LocationRole::Captures).await;
    scan_frames(
        &catalog,
        &location,
        vec![
            frame(&root, "master_Ha.fit", master("2026-09-18", "Ha")),
            frame(&root, "master_OIII.fit", master("2026-09-19", "OIII")),
            frame(&root, "master_SII.fit", master("2026-09-20", "SII")),
        ],
    )
    .await;
    assert_eq!(
        catalog.retired_results_notices(&TestRules).await.unwrap().len(),
        0,
        "no notice before the Results location is retired"
    );
    drop(catalog);
    store_role_results(&fx, location.id).await;

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let notices = catalog.retired_results_notices(&TestRules).await.unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].location_id, location.id);
    assert_eq!(notices[0].name, location.name);
    assert_eq!(notices[0].masters_not_adopted, 3);

    drop(catalog);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(
        catalog.retired_results_notices(&TestRules).await.unwrap().len(),
        1,
        "opening again keeps the undismissed notice and adds no second"
    );

    catalog.dismiss_retired_results_notice(location.id).await.unwrap();
    catalog.dismiss_retired_results_notice(location.id).await.unwrap();
    assert_eq!(
        catalog.retired_results_notices(&TestRules).await.unwrap().len(),
        0,
        "a dismissed notice is gone"
    );
    drop(catalog);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert!(
        catalog.retired_results_notices(&TestRules).await.unwrap().is_empty(),
        "a dismissed notice does not come back on the next open"
    );
}

#[tokio::test]
async fn a_location_with_no_notice_cannot_be_dismissed() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert!(catalog.dismiss_retired_results_notice(Uuid::new_v4()).await.is_err());
}
