// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A camera's Mono or OSC kind and sensor geometry live on the camera (J15 S2,
//! spec 072 PLAN-EQ-FR-02/05; astro_plan-p7vfk):
//! - a camera no rig mounts saves and reads them back after a reopen, and
//!   refuses a zero, negative or non-finite value;
//! - a rig whose latest version mounts the camera reads them from the camera,
//!   and saving the rig's own values never changes the camera.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::Catalog;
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

    // A stored fallback no u32 holds (a version 35 rig could keep one) is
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

async fn exec(conn: &mut SqliteConnection, sql: &'static str, binds: &[&str]) {
    let mut query = sqlx::query(sql);
    for bind in binds {
        query = query.bind((*bind).to_owned());
    }
    query.execute(&mut *conn).await.unwrap();
}

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}
