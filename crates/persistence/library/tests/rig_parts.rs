// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A rig is made of saved parts (rc.4 F-20, astro_plan-era7p): a save names its
//! camera, telescope and reducer by id and unknown ids are refused. Rigs saved
//! with names no record holds are listed, and an update cannot silently erase
//! such a name.
#![cfg(unix)]

mod support;

use persistence_library::Catalog;
use platevault_model::{
    AssociationState, Camera, ColorKind, Equipment, LibraryError, Provenance, Reducer, Telescope,
    UnlinkedRig,
};
use support::Fixture;
use uuid::Uuid;

fn rig(name: &str, camera: Option<&str>, telescope: Option<&str>) -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: name.into(),
        camera: camera.map(Into::into),
        telescope: telescope.map(Into::into),
        focal_length_mm: Some(250.0),
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

struct Parts {
    camera: Camera,
    telescope: Telescope,
    reducer: Reducer,
}

async fn open() -> (Fixture, Catalog, Parts) {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let camera = Camera {
        id: Uuid::new_v4(),
        model: "ASI2600MM Pro".into(),
        alias: Some("Mono 1".into()),
        no_darks: false,
        no_bias: false,
        color_kind: Some(ColorKind::Mono),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        revision: 0,
    };
    let camera = catalog.save_cameras(&[camera]).await.unwrap().remove(0);
    let telescope =
        Telescope { id: Uuid::new_v4(), name: "C925".into(), focal_length_mm: None, revision: 0 };
    let telescope = catalog.save_telescope(&telescope).await.unwrap();
    let reducer = Reducer { id: Uuid::new_v4(), name: "x0.63".into(), factor: 0.63, revision: 0 };
    let reducer = catalog.save_reducer(&reducer).await.unwrap();
    (fx, catalog, Parts { camera, telescope, reducer })
}

fn refused_field(error: &LibraryError) -> String {
    format!("{error:?}")
}

#[tokio::test]
async fn known_ids_return_their_records() {
    let (_fx, catalog, parts) = open().await;
    let (camera, telescope) = catalog
        .rig_parts(
            Uuid::new_v4(),
            false,
            Some(parts.camera.id),
            Some(parts.telescope.id),
            Some(parts.reducer.id),
        )
        .await
        .unwrap();
    assert_eq!(camera.unwrap().model, "ASI2600MM Pro");
    assert_eq!(telescope.unwrap().name, "C925");
    let (none_camera, none_telescope) =
        catalog.rig_parts(Uuid::new_v4(), false, None, None, None).await.unwrap();
    assert!(none_camera.is_none() && none_telescope.is_none(), "a rig may have no parts");
}

#[tokio::test]
async fn an_unknown_camera_telescope_or_reducer_id_is_refused() {
    let (_fx, catalog, parts) = open().await;
    let ghost = Uuid::new_v4();
    let rig_id = Uuid::new_v4();
    let camera = catalog.rig_parts(rig_id, false, Some(ghost), None, None).await.unwrap_err();
    assert!(matches!(&camera, LibraryError::NotFound(what) if what == &format!("camera {ghost}")));
    let telescope = catalog
        .rig_parts(rig_id, false, Some(parts.camera.id), Some(ghost), None)
        .await
        .unwrap_err();
    assert!(
        matches!(&telescope, LibraryError::NotFound(what) if what == &format!("telescope {ghost}"))
    );
    let reducer = catalog.rig_parts(rig_id, false, None, None, Some(ghost)).await.unwrap_err();
    assert!(
        matches!(&reducer, LibraryError::NotFound(what) if what == &format!("reducer {ghost}"))
    );
    // A camera id is not a telescope id: a record of the other kind is unknown.
    let crossed =
        catalog.rig_parts(rig_id, false, None, Some(parts.camera.id), None).await.unwrap_err();
    assert!(matches!(crossed, LibraryError::NotFound(_)));
}

#[tokio::test]
async fn name_only_rigs_are_listed_and_matched_rigs_are_not() {
    let (_fx, catalog, _parts) = open().await;
    let by_model = catalog
        .save_equipment(&rig("By model", Some("asi2600mm pro "), Some("c925")), None)
        .await
        .unwrap();
    let by_alias =
        catalog.save_equipment(&rig("By alias", Some("Mono 1"), None), None).await.unwrap();
    let ghost_camera = catalog
        .save_equipment(&rig("Ghost camera", Some("ASI294MC"), Some("C925")), None)
        .await
        .unwrap();
    let ghost_telescope =
        catalog.save_equipment(&rig("Ghost scope", None, Some("RedCat")), None).await.unwrap();
    let flagged = catalog.unlinked_rigs().await.unwrap();
    assert_eq!(
        flagged,
        vec![
            UnlinkedRig {
                rig_id: ghost_camera.id,
                name: "Ghost camera".into(),
                camera: Some("ASI294MC".into()),
                telescope: None,
            },
            UnlinkedRig {
                rig_id: ghost_telescope.id,
                name: "Ghost scope".into(),
                camera: None,
                telescope: Some("RedCat".into()),
            },
        ]
    );
    assert!(flagged.iter().all(|f| f.rig_id != by_model.id && f.rig_id != by_alias.id));
    // Listing writes nothing: the rigs keep their names.
    assert_eq!(
        catalog.equipment(ghost_camera.id).await.unwrap().camera.as_deref(),
        Some("ASI294MC")
    );
}

#[tokio::test]
async fn an_update_cannot_erase_a_name_no_record_holds() {
    let (_fx, catalog, parts) = open().await;
    let legacy = catalog
        .save_equipment(&rig("Legacy", Some("ASI294MC"), Some("RedCat")), None)
        .await
        .unwrap();

    let camera =
        catalog.rig_parts(legacy.id, true, None, Some(parts.telescope.id), None).await.unwrap_err();
    assert!(refused_field(&camera).contains("cameraId"), "{camera:?}");
    let telescope =
        catalog.rig_parts(legacy.id, true, Some(parts.camera.id), None, None).await.unwrap_err();
    assert!(refused_field(&telescope).contains("telescopeId"), "{telescope:?}");

    // Picking saved parts is the way out, and a create names no stored rig.
    catalog
        .rig_parts(legacy.id, true, Some(parts.camera.id), Some(parts.telescope.id), None)
        .await
        .unwrap();
    catalog.rig_parts(legacy.id, false, None, None, None).await.unwrap();

    // A rig whose names match records may drop them: nothing is lost.
    let linked = catalog
        .save_equipment(&rig("Linked", Some("ASI2600MM Pro"), Some("C925")), None)
        .await
        .unwrap();
    catalog.rig_parts(linked.id, true, None, None, None).await.unwrap();
}
