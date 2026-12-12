// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A camera's Mono or OSC kind and sensor geometry live on the camera (J15 S2,
//! spec 072 PLAN-EQ-FR-02/05; astro_plan-p7vfk, schema version 35):
//! - a camera no rig mounts saves and reads them back after a reopen, and
//!   refuses a zero, negative or non-finite value;
//! - a rig whose latest version mounts the camera reads them from the camera,
//!   and saving the rig's own values never changes the camera;
//! - a version 34 catalog takes each value the rigs mounting the camera agree
//!   on, and leaves it unknown where they disagree or none has one.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SCHEMA_VERSION};
use platevault_model::{
    AssociationState, Camera, ColorKind, Equipment, LibraryError, OpticsSignature, Provenance,
    RigVersion, RotatorPresence,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;
use time::macros::date;
use uuid::Uuid;

fn camera(model: &str) -> Camera {
    Camera {
        id: Uuid::new_v4(),
        model: model.into(),
        alias: None,
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    }
}

fn geometry(camera: &Camera) -> (Option<ColorKind>, Option<f64>, Option<u32>, Option<u32>) {
    (camera.color_kind, camera.pixel_size_um, camera.sensor_width_px, camera.sensor_height_px)
}

fn rig(name: &str) -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: name.into(),
        camera: Some("ASI2600MM".into()),
        telescope: None,
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(5.0),
        sensor_width_px: Some(4000),
        sensor_height_px: Some(3000),
        color_kind: Some(ColorKind::Osc),
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

fn rig_geometry(rig: &Equipment) -> (Option<ColorKind>, Option<f64>, Option<u32>, Option<u32>) {
    (rig.color_kind, rig.pixel_size_um, rig.sensor_width_px, rig.sensor_height_px)
}

#[tokio::test]
async fn an_unused_camera_keeps_its_kind_and_sensor_through_a_reopen() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let unused = Camera {
        color_kind: Some(ColorKind::Mono),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        ..camera("ASI2600MM")
    };
    let saved = catalog.save_cameras(std::slice::from_ref(&unused)).await.unwrap().remove(0);
    let expected = (Some(ColorKind::Mono), Some(3.76), Some(6248), Some(4176));
    assert_eq!(geometry(&saved), expected);
    assert!(catalog.list_equipment().await.unwrap().is_empty(), "no rig mounts it");
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(geometry(&reopened.camera(unused.id).await.unwrap()), expected);

    // An edit can clear a value back to unknown.
    let cleared = Camera { pixel_size_um: None, ..saved };
    let cleared = reopened.save_cameras(&[cleared]).await.unwrap().remove(0);
    assert_eq!(cleared.pixel_size_um, None);
    assert_eq!(reopened.camera(unused.id).await.unwrap().pixel_size_um, None);
}

#[tokio::test]
async fn a_camera_refuses_a_pixel_size_or_sensor_size_that_is_not_positive() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    for (bad, field) in [
        (Camera { pixel_size_um: Some(0.0), ..camera("A") }, "0.pixelSizeUm"),
        (Camera { pixel_size_um: Some(-3.76), ..camera("A") }, "0.pixelSizeUm"),
        (Camera { pixel_size_um: Some(f64::NAN), ..camera("A") }, "0.pixelSizeUm"),
        (Camera { sensor_width_px: Some(0), ..camera("A") }, "0.sensorWidthPx"),
        (Camera { sensor_height_px: Some(0), ..camera("A") }, "0.sensorHeightPx"),
    ] {
        let error = catalog.save_cameras(&[bad]).await.unwrap_err();
        assert!(
            matches!(&error, LibraryError::InvalidField { .. } if format!("{error:?}").contains(field)),
            "{field}: {error:?}"
        );
    }
    assert!(catalog.cameras().await.unwrap().is_empty(), "nothing was saved");
}

#[tokio::test]
async fn a_rig_reads_the_kind_and_sensor_of_the_camera_its_latest_version_mounts() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mounted = Camera {
        color_kind: Some(ColorKind::Mono),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: None,
        ..camera("ASI2600MM")
    };
    let mounted = catalog.save_cameras(&[mounted]).await.unwrap().remove(0);
    let saved = catalog.save_equipment(&rig("RedCat"), None).await.unwrap();
    assert_eq!(
        rig_geometry(&saved),
        (Some(ColorKind::Osc), Some(5.0), Some(4000), Some(3000)),
        "a rig without a camera keeps its own values"
    );

    let version = RigVersion {
        id: Uuid::new_v4(),
        rig_id: saved.id,
        valid_from: date!(2026 - 01 - 01),
        optics: OpticsSignature::new(Some(mounted.id), None, Some(250.0), None).unwrap(),
        rotator: RotatorPresence::Absent,
    };
    catalog.add_rig_version(&version).await.unwrap();
    let read = catalog.equipment(saved.id).await.unwrap();
    assert_eq!(
        rig_geometry(&read),
        (Some(ColorKind::Mono), Some(3.76), Some(6248), Some(3000)),
        "the camera is the source; the rig's value stands only where the camera has none"
    );
    let listed = catalog.list_equipment().await.unwrap();
    assert_eq!(rig_geometry(&listed[0]), rig_geometry(&read), "the list reads the same");

    // Saving the rig's own values leaves the camera as it was.
    // Saving the rig keeps its stored fallback too: the height the camera
    // lacks stays the rig's 3000.
    let edit = Equipment {
        pixel_size_um: Some(9.0),
        color_kind: Some(ColorKind::Osc),
        sensor_height_px: Some(1),
        ..read.clone()
    };
    let after = catalog.save_equipment(&edit, Some(read.decision_revision)).await.unwrap();
    assert_eq!(rig_geometry(&after), rig_geometry(&read), "a mounted rig's save moves no value");
    assert_eq!(geometry(&catalog.camera(mounted.id).await.unwrap()), geometry(&mounted));

    // A later version that mounts another camera is the one the rig reads.
    let other = Camera {
        color_kind: Some(ColorKind::Osc),
        pixel_size_um: Some(2.9),
        sensor_width_px: Some(3096),
        sensor_height_px: Some(2080),
        ..camera("ASI585MC")
    };
    let other = catalog.save_cameras(&[other]).await.unwrap().remove(0);
    let remount = RigVersion {
        id: Uuid::new_v4(),
        valid_from: date!(2026 - 06 - 01),
        optics: OpticsSignature::new(Some(other.id), None, Some(250.0), None).unwrap(),
        ..version
    };
    catalog.add_rig_version(&remount).await.unwrap();
    assert_eq!(
        rig_geometry(&catalog.equipment(saved.id).await.unwrap()),
        (Some(ColorKind::Osc), Some(2.9), Some(3096), Some(2080)),
        "the latest version's camera is the source"
    );

    // A stored fallback no u32 holds (a version 34 rig could keep one) is
    // kept as it is, never read back: renaming the rig still saves.
    let mut conn = raw(&fx.db).await;
    exec(
        &mut conn,
        "UPDATE equipment SET sensor_width_px = 4294967296 WHERE id = ?1",
        &[&saved.id.to_string()],
    )
    .await;
    let current = catalog.equipment(saved.id).await.unwrap();
    let renamed = Equipment { name: "RedCat 51".into(), ..current.clone() };
    let renamed = catalog.save_equipment(&renamed, Some(current.decision_revision)).await.unwrap();
    assert_eq!(renamed.name, "RedCat 51");
    let width: i64 = sqlx::query_scalar("SELECT sensor_width_px FROM equipment WHERE id = ?1")
        .bind(saved.id.to_string())
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(width, 4_294_967_296, "the fallback is kept as stored");
    conn.close().await.unwrap();
}

// ── Version 33 upgrade ───────────────────────────────────────────────────────

const AT: &str = "2026-01-01T00:00:00Z";

async fn exec(conn: &mut SqliteConnection, sql: &'static str, binds: &[&str]) {
    let mut query = sqlx::query(sql);
    for bind in binds {
        query = query.bind((*bind).to_owned());
    }
    query.execute(&mut *conn).await.unwrap();
}

async fn v34_camera(conn: &mut SqliteConnection, id: Uuid, model: &str, alias: &str) {
    exec(
        conn,
        "INSERT INTO cameras (id, model, model_key, alias, alias_key, no_darks, no_bias, \
         revision, updated_at) VALUES (?1, ?2, lower(?2), ?3, lower(?3), 0, 0, 1, ?4)",
        &[&id.to_string(), model, alias, AT],
    )
    .await;
}

/// A rig with `geometry` (kind, pixel size, width, height; `""` is unknown)
/// and one version mounting `camera` from `valid_from`.
async fn v34_rig(
    conn: &mut SqliteConnection,
    camera: Uuid,
    valid_from: &str,
    geometry: [&str; 4],
) -> Uuid {
    let id = Uuid::new_v4();
    exec(
        conn,
        "INSERT INTO equipment (id, name, camera, color_kind, pixel_size_um, sensor_width_px, \
         sensor_height_px, state, provenance, decision_revision, updated_at) \
         VALUES (?1, ?1, 'ASI2600MM', nullif(?2, ''), CAST(nullif(?3, '') AS REAL), \
         CAST(nullif(?4, '') AS INTEGER), CAST(nullif(?5, '') AS INTEGER), 'confirmed', \
         '{\"source\":\"user\"}', 1, ?6)",
        &[&id.to_string(), geometry[0], geometry[1], geometry[2], geometry[3], AT],
    )
    .await;
    v34_version(conn, id, camera, valid_from).await;
    id
}

async fn v34_version(conn: &mut SqliteConnection, rig: Uuid, camera: Uuid, valid_from: &str) {
    let optics = format!("{{\"cameraId\":\"{camera}\"}}");
    exec(
        conn,
        "INSERT INTO rig_versions (id, equipment_id, valid_from, camera_id, optics, rotator, \
         created_at) VALUES (?1, ?2, ?3, ?4, ?5, 'absent', ?6)",
        &[
            &Uuid::new_v4().to_string(),
            &rig.to_string(),
            valid_from,
            &camera.to_string(),
            &optics,
            AT,
        ],
    )
    .await;
}

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

/// `cameras` columns as `pragma_table_info` lists them.
async fn camera_columns(db: &Path) -> Vec<(String, String, i64)> {
    let mut conn = raw(db).await;
    let columns =
        sqlx::query_as("SELECT name, type, \"notnull\" FROM pragma_table_info('cameras')")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    columns
}

#[tokio::test]
async fn a_version_34_catalog_takes_the_geometry_its_rigs_agree_on() {
    let fx = Fixture::new();
    let options = SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v34.sql")).execute(&mut conn).await.unwrap();
    let (agreed, split, unused, remounted, unholdable) =
        (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    v34_camera(&mut conn, agreed, "ASI2600MM", "A").await;
    v34_camera(&mut conn, split, "ASI2600MM", "B").await;
    v34_camera(&mut conn, unused, "ASI2600MM", "C").await;
    v34_camera(&mut conn, remounted, "ASI2600MM", "D").await;
    v34_camera(&mut conn, unholdable, "ASI2600MM", "E").await;
    // Two rigs agree on everything but the height, which only one gives.
    v34_rig(&mut conn, agreed, "2026-01-01", ["mono", "3.76", "6248", "4176"]).await;
    v34_rig(&mut conn, agreed, "2026-01-01", ["mono", "3.76", "6248", ""]).await;
    // Two rigs agree on the kind only.
    v34_rig(&mut conn, split, "2026-01-01", ["osc", "3.76", "6248", "4176"]).await;
    v34_rig(&mut conn, split, "2026-01-01", ["osc", "4.63", "4144", "2822"]).await;
    // Rigs agree on a width no u32 holds, and disagree on the pixel size by
    // a value below zero that version 34 kept: every value counts.
    v34_rig(&mut conn, unholdable, "2026-01-01", ["mono", "3.76", "4294967296", ""]).await;
    v34_rig(&mut conn, unholdable, "2026-01-01", ["mono", "-1", "4294967296", ""]).await;
    // An infinite pixel size every rig agrees on is not one the camera holds.
    let infinite = Uuid::new_v4();
    v34_camera(&mut conn, infinite, "ASI2600MM", "F").await;
    v34_rig(&mut conn, infinite, "2026-01-01", ["", "1e999", "", ""]).await;
    // A rig that once mounted `remounted` now mounts `agreed`: only its latest
    // version counts, so `remounted` takes nothing from it.
    let moved = v34_rig(&mut conn, remounted, "2026-01-01", ["mono", "3.76", "6248", "4176"]).await;
    v34_version(&mut conn, moved, agreed, "2026-06-01").await;
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let read = |id| {
        let catalog = &catalog;
        async move { catalog.camera(id).await.unwrap() }
    };
    let agreed_camera = read(agreed).await;
    assert_eq!(
        geometry(&agreed_camera),
        (Some(ColorKind::Mono), Some(3.76), Some(6248), Some(4176)),
        "three rigs mount it now and agree on each value one of them gives"
    );
    assert_eq!(agreed_camera.revision, 1, "the backfill does not bump the revision");
    assert_eq!(geometry(&read(split).await), (Some(ColorKind::Osc), None, None, None));
    assert_eq!(geometry(&read(unused).await), (None, None, None, None), "no rig");
    assert_eq!(
        geometry(&read(unholdable).await),
        (Some(ColorKind::Mono), None, None, None),
        "a width no u32 holds, and a pixel size the rigs disagree on, stay unknown"
    );
    assert_eq!(geometry(&read(infinite).await), (None, None, None, None), "infinite");
    assert_eq!(geometry(&read(remounted).await), (None, None, None, None), "superseded");
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    assert_eq!(version, SCHEMA_VERSION, "upgraded to the current version");

    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    assert_eq!(camera_columns(&fx.db).await, camera_columns(&fresh.db).await, "as a fresh one");

    // A second open changes nothing.
    let again = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(
        geometry(&again.camera(split).await.unwrap()),
        (Some(ColorKind::Osc), None, None, None)
    );
    again.close().await.unwrap();
}
