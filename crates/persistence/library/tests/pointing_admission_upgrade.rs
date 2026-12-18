// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Version 33 (D-W124, J28 S13): a version 32 catalog's admission trigger,
//! which also required an agreeing `OBJECT` alias and took the camera field
//! holding the Target's centre as geometry, is replaced by the one that admits
//! a Suggested Target only on a footprint holding the pointing; and a Target's
//! angular size is stored.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SCHEMA_VERSION};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

/// The recorded version and the `project_sessions_admit_ready` trigger's SQL.
async fn version_and_trigger(db: &Path) -> (i64, String) {
    let mut conn = raw(db).await;
    let version = sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    let trigger = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type = 'trigger' \
         AND name = 'project_sessions_admit_ready'",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    (version, trigger)
}

#[tokio::test]
async fn a_version_32_catalog_upgrades_to_the_footprint_only_admission_trigger() {
    let fx = Fixture::new();
    let options = SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v32.sql")).execute(&mut conn).await.unwrap();
    conn.close().await.unwrap();
    let (version, old) = version_and_trigger(&fx.db).await;
    assert_eq!(version, 32, "the fixture records its own version");
    assert!(old.contains("'alias'"), "version 32 required an agreeing alias: {old}");

    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let (version, upgraded) = version_and_trigger(&fx.db).await;
    // The chain runs 32 -> ... -> SCHEMA_VERSION; assert the recorded version is the latest.
    assert_eq!(version, SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 39, "this chain ends at 39");
    assert!(!upgraded.contains("'alias'"), "no alias requirement survives: {upgraded}");
    assert!(old.contains("'coordinates'"), "version 32 took the centre in field: {old}");
    assert!(
        !upgraded.contains("'coordinates'"),
        "only a footprint holding the pointing admits: {upgraded}"
    );

    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    assert_eq!(version_and_trigger(&fresh.db).await.1, upgraded, "same as a fresh catalog");

    // A second open changes nothing.
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    assert_eq!(version_and_trigger(&fx.db).await, (SCHEMA_VERSION, upgraded));
}

/// Version 33 also stores a Target's angular size: a saved extent reads back
/// after a reopen, and a version 32 catalog gains the columns, empty.
#[tokio::test]
async fn a_saved_targets_extent_survives_a_reopen_and_a_version_32_upgrade() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut sized = support::target("NGC 7000", "ngc 7000");
    sized.angular_size = Some(platevault_model::AngularSize {
        major_arcmin: 120.0,
        minor_arcmin: Some(100.0),
        pa_deg: Some(15.0),
    });
    let round = support::target("Round", "round");
    let mut round_sized = round.clone();
    round_sized.angular_size =
        Some(platevault_model::AngularSize { major_arcmin: 5.0, minor_arcmin: None, pa_deg: None });
    let saved = catalog.save_target(&sized, None).await.unwrap();
    assert_eq!(saved.candidate.angular_size, sized.angular_size, "the save returns it");
    catalog.save_target(&round, None).await.unwrap();
    catalog.save_target(&round_sized, Some(1)).await.unwrap();
    let mut invalid = support::target("Invalid", "invalid");
    invalid.angular_size =
        Some(platevault_model::AngularSize { major_arcmin: 0.0, minor_arcmin: None, pa_deg: None });
    assert!(catalog.save_target(&invalid, None).await.is_err(), "a zero extent is refused");
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let read = |id| {
        let reopened = &reopened;
        async move { reopened.target(id).await.unwrap().candidate.angular_size }
    };
    assert_eq!(read(sized.id).await, sized.angular_size);
    assert_eq!(read(round.id).await, round_sized.angular_size, "an update stores the new extent");
    reopened.close().await.unwrap();

    let old = Fixture::new();
    let options = SqliteConnectOptions::new().filename(&old.db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v32.sql")).execute(&mut conn).await.unwrap();
    conn.close().await.unwrap();
    let upgraded = Catalog::open(&old.db).await.unwrap();
    let saved = upgraded.save_target(&sized, None).await.unwrap();
    assert_eq!(saved.candidate.angular_size, sized.angular_size, "the upgraded columns hold it");
    upgraded.close().await.unwrap();
}
