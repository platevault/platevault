// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Submitted equipment and rig writes (PLAN-EQ-FR-06): a retry of a write
//! that committed returns its recorded result and writes nothing, whatever
//! another writer changed since; a fresh submit with the same fields is a
//! new write; an id sent again with another request is refused.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use std::collections::BTreeMap;

use calibration_support::dump_tables;
use persistence_library::{Catalog, Submission};
use platevault_model::{
    AssociationState, Band, Camera, ColorKind, Equipment, FilterRecord, FilterRecordEdit,
    FilterRemoval, LibraryError, Provenance, Reducer, RigFilter, Telescope,
};
use support::Fixture;
use uuid::Uuid;

async fn open() -> (Fixture, Catalog) {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    (fx, catalog)
}

fn equipment(name: &str) -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: name.into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some(name.into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: Some(ColorKind::Mono),
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

/// A submission of `command` whose request is `request`, as the IPC layer
/// builds one from the caller's raw input.
fn submit(id: Uuid, command: &str, request: &str) -> Submission {
    Submission::new(id, command, &request).unwrap()
}

async fn dump(fx: &Fixture) -> BTreeMap<String, Vec<String>> {
    dump_tables(
        &fx.db,
        &[
            "equipment",
            "cameras",
            "telescopes",
            "reducers",
            "filters",
            "rig_filter_lists",
            "rig_filters",
            "equipment_submissions",
        ],
    )
    .await
}

fn new_filter(name: &str) -> RigFilter {
    RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::Oiii]),
        id: Uuid::new_v4(),
        name: name.into(),
        match_values: vec![name.into()],
        bands: vec![Band::Oiii],
    }
}

/// The IPC create shape: each call of the command mints a fresh record id
/// (`id: null`), so only the submission id tells a retry from a new submit.
/// A retry of a committed create writes nothing and answers the same record;
/// a fresh submit with identical fields is a second record. Run for every
/// standalone create: telescope, reducer, filter, camera and rig.
#[tokio::test]
async fn a_repeated_create_is_one_record_and_a_fresh_identical_one_is_two() {
    let (fx, catalog) = open().await;
    let (s1, s2) = (Uuid::new_v4(), Uuid::new_v4());

    let telescope = || Telescope {
        id: Uuid::new_v4(),
        name: "RedCat 51".into(),
        focal_length_mm: Some(250.0),
        revision: 0,
    };
    let sub = submit(s1, "library_save_telescope", "redcat");
    let first = catalog.save_telescope_as(&telescope(), Some(&sub)).await.unwrap();
    let before = dump(&fx).await;
    let again = catalog.save_telescope_as(&telescope(), Some(&sub)).await.unwrap();
    assert_eq!(again, first, "the retry answers the recorded telescope");
    assert_eq!(dump(&fx).await, before, "the retry wrote nothing");
    let fresh = submit(s2, "library_save_telescope", "redcat");
    catalog.save_telescope_as(&telescope(), Some(&fresh)).await.unwrap();
    assert_eq!(catalog.telescopes().await.unwrap().len(), 2, "a fresh submit is a new telescope");

    let reducer = || Reducer { id: Uuid::new_v4(), name: "0.8x".into(), factor: 0.8, revision: 0 };
    let (r1, r2) = (Uuid::new_v4(), Uuid::new_v4());
    let sub = submit(r1, "library_save_reducer", "0.8x");
    let first = catalog.save_reducer_as(&reducer(), Some(&sub)).await.unwrap();
    assert_eq!(catalog.save_reducer_as(&reducer(), Some(&sub)).await.unwrap(), first);
    assert_eq!(catalog.reducers().await.unwrap().len(), 1, "a retry is one reducer");
    catalog
        .save_reducer_as(&reducer(), Some(&submit(r2, "library_save_reducer", "0.8x")))
        .await
        .unwrap();
    assert_eq!(catalog.reducers().await.unwrap().len(), 2);

    let filter_named = |name: &str| FilterRecord {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::Ha]),
        id: Uuid::new_v4(),
        name: name.into(),
        match_values: vec!["Ha".into()],
        bands: vec![Band::Ha],
        revision: 0,
    };
    let (f1, f2) = (Uuid::new_v4(), Uuid::new_v4());
    let sub = submit(f1, "library_save_filter", "ha");
    let first = catalog.save_filter_record_as(&filter_named("Ha"), Some(&sub)).await.unwrap();
    assert_eq!(
        catalog.save_filter_record_as(&filter_named("Ha"), Some(&sub)).await.unwrap(),
        first
    );
    assert_eq!(catalog.filter_records().await.unwrap().len(), 1, "a retry is one filter");
    // A name is unique (F-33), so the second is a different filter, told apart by its own submission.
    catalog
        .save_filter_record_as(
            &filter_named("Ha 3nm"),
            Some(&submit(f2, "library_save_filter", "ha")),
        )
        .await
        .unwrap();
    assert_eq!(catalog.filter_records().await.unwrap().len(), 2);

    let camera = |alias: &str| Camera {
        id: Uuid::new_v4(),
        model: "ASI2600MM".into(),
        alias: Some(alias.into()),
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    };
    let (c1, c2) = (Uuid::new_v4(), Uuid::new_v4());
    let sub = submit(c1, "library_save_camera", "cam");
    let first = catalog.save_cameras_as(&[camera("a")], Some(&sub)).await.unwrap();
    assert_eq!(catalog.save_cameras_as(&[camera("a")], Some(&sub)).await.unwrap(), first);
    assert_eq!(catalog.cameras().await.unwrap().len(), 1, "a retry is one camera");
    catalog
        .save_cameras_as(&[camera("b")], Some(&submit(c2, "library_save_camera", "cam b")))
        .await
        .unwrap();
    assert_eq!(catalog.cameras().await.unwrap().len(), 2);

    let (e1, e2) = (Uuid::new_v4(), Uuid::new_v4());
    let sub = submit(e1, "library_save_equipment", "redcat");
    let first = catalog.save_equipment_as(&equipment("RedCat"), None, Some(&sub)).await.unwrap();
    let again = catalog.save_equipment_as(&equipment("RedCat"), None, Some(&sub)).await.unwrap();
    assert_eq!(
        (again.id, again.decision_revision),
        (first.id, first.decision_revision),
        "the retry answers the recorded rig"
    );
    assert_eq!(catalog.list_equipment().await.unwrap().len(), 1, "a retry is one rig");
    catalog
        .save_equipment_as(
            &equipment("RedCat"),
            None,
            Some(&submit(e2, "library_save_equipment", "redcat")),
        )
        .await
        .unwrap();
    assert_eq!(catalog.list_equipment().await.unwrap().len(), 2, "a fresh submit is a new rig");
}

/// A submission id sent again with another request, or for another
/// command, is refused and writes nothing.
#[tokio::test]
async fn a_submission_id_reused_for_another_request_is_refused() {
    let (fx, catalog) = open().await;
    let id = Uuid::new_v4();
    let telescope =
        Telescope { id: Uuid::new_v4(), name: "RedCat".into(), focal_length_mm: None, revision: 0 };
    catalog
        .save_telescope_as(&telescope, Some(&submit(id, "library_save_telescope", "a")))
        .await
        .unwrap();
    let before = dump(&fx).await;
    for sub in [submit(id, "library_save_telescope", "b"), submit(id, "library_save_reducer", "a")]
    {
        let error = catalog
            .save_telescope_as(&Telescope { id: Uuid::new_v4(), ..telescope.clone() }, Some(&sub))
            .await
            .unwrap_err();
        assert!(matches!(error, LibraryError::InvalidInput(_)), "{error:?}");
    }
    assert_eq!(dump(&fx).await, before, "nothing was written");
}

/// A refused write records no submission: the same id then saves the
/// corrected request.
#[tokio::test]
async fn a_refused_write_records_no_submission() {
    let (_fx, catalog) = open().await;
    let id = Uuid::new_v4();
    let blank =
        Telescope { id: Uuid::new_v4(), name: " ".into(), focal_length_mm: None, revision: 0 };
    catalog
        .save_telescope_as(&blank, Some(&submit(id, "library_save_telescope", "blank")))
        .await
        .unwrap_err();
    let named = Telescope { name: "RedCat".into(), ..blank };
    catalog
        .save_telescope_as(&named, Some(&submit(id, "library_save_telescope", "named")))
        .await
        .unwrap();
    assert_eq!(catalog.telescopes().await.unwrap().len(), 1);
}

/// Save adds `OIII 3nm` to a rig and commits, but its reply is lost. Another
/// writer renames the record; a third save deselects it from the rig. The
/// retry of the first save, with no edit, answers the list it saved and
/// writes nothing: the rename and the deselection stay.
#[tokio::test]
async fn a_retry_after_a_lost_reply_keeps_a_later_rename_and_deselection() {
    let (fx, catalog) = open().await;
    let rig = catalog.save_equipment(&equipment("RedCat"), None).await.unwrap();
    let oiii = new_filter("OIII 3nm");
    let first = submit(Uuid::new_v4(), "rig_filters_save", "add OIII");
    let saved = catalog
        .save_rig_filters_editing_as(
            rig.id,
            std::slice::from_ref(&oiii),
            0,
            &[],
            &[],
            &[oiii.id],
            Some(&first),
        )
        .await
        .unwrap();

    // Another writer renames the shared record.
    let record = catalog.filter_records().await.unwrap().remove(0);
    let renamed = catalog
        .save_filter_record_as(
            &FilterRecord { name: "Saved elsewhere".into(), ..record.clone() },
            Some(&submit(Uuid::new_v4(), "library_save_filter", "rename")),
        )
        .await
        .unwrap();
    let before = dump(&fx).await;
    let retried = catalog
        .save_rig_filters_editing_as(
            rig.id,
            std::slice::from_ref(&oiii),
            0,
            &[],
            &[],
            &[oiii.id],
            Some(&first),
        )
        .await
        .unwrap();
    assert_eq!(retried, saved, "the retry answers what the first save saved");
    assert_eq!(dump(&fx).await, before, "the retry wrote nothing");
    assert_eq!(
        catalog.filter_records().await.unwrap(),
        std::slice::from_ref(&renamed),
        "the rename stays"
    );

    // Another writer deselects the filter and keeps its record.
    catalog
        .save_rig_filters_editing_as(
            rig.id,
            &[],
            saved.revision,
            &[],
            &[FilterRemoval { id: oiii.id, revision: renamed.revision }],
            &[],
            Some(&submit(Uuid::new_v4(), "rig_filters_save", "deselect")),
        )
        .await
        .unwrap();
    let before = dump(&fx).await;
    catalog
        .save_rig_filters_editing_as(
            rig.id,
            std::slice::from_ref(&oiii),
            0,
            &[],
            &[],
            &[oiii.id],
            Some(&first),
        )
        .await
        .unwrap();
    assert_eq!(dump(&fx).await, before, "the retry wrote nothing");
    assert!(catalog.rig_filters(rig.id).await.unwrap().filters.is_empty(), "not selected again");

    // Even with the record deleted, the retry neither recreates it under its
    // retired id nor is refused: it answers the recorded save.
    catalog.delete_filter_record(renamed.id, renamed.revision).await.unwrap();
    let before = dump(&fx).await;
    let retried = catalog
        .save_rig_filters_editing_as(
            rig.id,
            std::slice::from_ref(&oiii),
            0,
            &[],
            &[],
            &[oiii.id],
            Some(&first),
        )
        .await
        .unwrap();
    assert_eq!(retried, saved);
    assert_eq!(dump(&fx).await, before, "the retired id is not created again");
}

/// Without a submission the same lost-reply retry is the old behaviour: the
/// stale list revision is a conflict, never a second write. Kept so the
/// submission is what makes the retry succeed, not a weaker check.
#[tokio::test]
async fn an_edit_with_the_retried_payload_but_a_new_submission_conflicts() {
    let (_fx, catalog) = open().await;
    let rig = catalog.save_equipment(&equipment("RedCat"), None).await.unwrap();
    let oiii = new_filter("OIII 3nm");
    catalog
        .save_rig_filters_editing_as(
            rig.id,
            std::slice::from_ref(&oiii),
            0,
            &[],
            &[],
            &[oiii.id],
            Some(&submit(Uuid::new_v4(), "rig_filters_save", "a")),
        )
        .await
        .unwrap();
    let record = catalog.filter_records().await.unwrap().remove(0);
    let edit = FilterRecordEdit {
        curve_override: None,
        passbands: None,
        id: record.id,
        name: Some("x".into()),
        match_values: None,
        revision: record.revision,
    };
    let error = catalog
        .save_rig_filters_editing_as(
            rig.id,
            std::slice::from_ref(&oiii),
            0,
            &[edit],
            &[],
            &[],
            Some(&submit(Uuid::new_v4(), "rig_filters_save", "a")),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, LibraryError::Conflict { .. }), "{error:?}");
    assert_eq!(catalog.filter_records().await.unwrap(), [record]);
}
