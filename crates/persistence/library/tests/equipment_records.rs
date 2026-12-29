// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Standalone telescope, reducer and filter records (astro-plan-wre19.16;
//! spec 072 PLAN-EQ-FR-01, -05, -06; D-W87, D-W155). Each record has an id
//! and a revision and is listed, created, edited and deleted on its own. A
//! rig version names its telescope and reducer by id and a rig's filter list
//! selects filter records, so one filter can serve several rigs. A delete is
//! refused while a rig or rig version refers to the record, and writes
//! nothing: no cascade.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use std::collections::BTreeMap;

use calibration_support::dump_tables;

use persistence_library::Catalog;
use platevault_model::{
    AssociationState, Band, ColorKind, Equipment, FilterRecord, FilterRecordEdit, FilterRemoval,
    LibraryError, OpticsSignature, Provenance, Reducer, RigFilter, RigVersion, RotatorPresence,
    Telescope,
};
use support::{kind, Fixture};
use time::macros::date;
use uuid::Uuid;

async fn open() -> (Fixture, Catalog) {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    (fx, catalog)
}

async fn rig(catalog: &Catalog, name: &str) -> Equipment {
    let equipment = Equipment {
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
    };
    catalog.save_equipment(&equipment, None).await.unwrap()
}

fn telescope(name: &str, focal_length_mm: Option<f64>) -> Telescope {
    Telescope { id: Uuid::new_v4(), name: name.into(), focal_length_mm, revision: 0 }
}

fn reducer(name: &str, factor: f64) -> Reducer {
    Reducer { id: Uuid::new_v4(), name: name.into(), factor, revision: 0 }
}

fn filter_record(name: &str, values: &[&str], bands: &[Band]) -> FilterRecord {
    FilterRecord {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(bands),
        id: Uuid::new_v4(),
        name: name.into(),
        match_values: values.iter().map(|value| (*value).to_owned()).collect(),
        bands: bands.to_vec(),
        revision: 0,
    }
}

fn as_rig_filter(record: &FilterRecord) -> RigFilter {
    RigFilter {
        curve_override: false,
        passbands: record.passbands.clone(),
        id: record.id,
        name: record.name.clone(),
        match_values: record.match_values.clone(),
        bands: record.bands.clone(),
    }
}

/// Every row of the equipment tables, for "nothing was written" checks.
async fn dump(fx: &Fixture) -> BTreeMap<String, Vec<String>> {
    dump_tables(
        &fx.db,
        &[
            "telescopes",
            "reducers",
            "filters",
            "deleted_equipment_records",
            "rig_filter_lists",
            "rig_filters",
            "rig_versions",
        ],
    )
    .await
}

async fn add_version(
    catalog: &Catalog,
    rig: &Equipment,
    telescope_id: Option<Uuid>,
    reducer_id: Option<Uuid>,
) -> RigVersion {
    let version = RigVersion {
        id: Uuid::new_v4(),
        rig_id: rig.id,
        valid_from: date!(2026 - 10 - 01),
        optics: OpticsSignature::new(None, telescope_id, Some(250.0), reducer_id).unwrap(),
        rotator: RotatorPresence::Absent,
    };
    catalog.add_rig_version(&version).await.unwrap()
}

#[tokio::test]
async fn telescopes_are_created_listed_edited_and_deleted() {
    let (_fx, catalog) = open().await;
    assert_eq!(catalog.telescopes().await.unwrap(), Vec::<Telescope>::new());
    let created = catalog.save_telescope(&telescope("  RedCat 51 ", Some(250.0))).await.unwrap();
    assert_eq!((created.name.as_str(), created.revision), ("RedCat 51", 1), "trimmed, revision 1");
    let esprit = catalog.save_telescope(&telescope("Esprit 100", None)).await.unwrap();
    let listed = catalog.telescopes().await.unwrap();
    assert_eq!(
        listed.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["Esprit 100", "RedCat 51"],
        "listed by name"
    );

    let edited = catalog
        .save_telescope(&Telescope { focal_length_mm: Some(550.0), ..esprit.clone() })
        .await
        .unwrap();
    assert_eq!((edited.focal_length_mm, edited.revision), (Some(550.0), 2));
    let stale = catalog.save_telescope(&esprit).await.unwrap_err();
    assert_eq!(kind(&stale), "conflict", "an edit at a stale revision is refused");

    let stale = catalog.delete_telescope(esprit.id, 1).await.unwrap_err();
    assert_eq!(kind(&stale), "conflict");
    catalog.delete_telescope(esprit.id, 2).await.unwrap();
    assert_eq!(catalog.telescopes().await.unwrap(), [created]);
    let gone = catalog.delete_telescope(esprit.id, 2).await.unwrap_err();
    assert_eq!(kind(&gone), "not_found");
}

#[tokio::test]
async fn invalid_records_are_refused_naming_the_field() {
    let (_fx, catalog) = open().await;
    for (bad, field) in [
        (catalog.save_telescope(&telescope(" ", None)).await, "name"),
        (catalog.save_telescope(&telescope("RedCat", Some(0.0))).await, "focalLengthMm"),
    ] {
        let LibraryError::InvalidField { field: got, .. } = bad.unwrap_err() else {
            panic!("an invalid telescope names its field");
        };
        assert_eq!(got.as_str(), field);
    }
    for (bad, field) in [
        (catalog.save_reducer(&reducer("", 0.8)).await, "name"),
        (catalog.save_reducer(&reducer("0.8x", -1.0)).await, "factor"),
        (catalog.save_reducer(&reducer("0.8x", f64::NAN)).await, "factor"),
    ] {
        let LibraryError::InvalidField { field: got, .. } = bad.unwrap_err() else {
            panic!("an invalid reducer names its field");
        };
        assert_eq!(got.as_str(), field);
    }
    let bad = catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[])).await.unwrap_err();
    assert_eq!(kind(&bad), "invalid_input", "a filter passes at least one band");
    assert_eq!(catalog.telescopes().await.unwrap(), Vec::<Telescope>::new());
    assert_eq!(catalog.reducers().await.unwrap(), Vec::<Reducer>::new());
    assert_eq!(catalog.filter_records().await.unwrap(), Vec::<FilterRecord>::new());
}

#[tokio::test]
async fn reducers_and_filters_have_crud() {
    let (_fx, catalog) = open().await;
    let reducer = catalog.save_reducer(&reducer("RedCat 0.8x", 0.8)).await.unwrap();
    assert_eq!(catalog.reducers().await.unwrap(), std::slice::from_ref(&reducer));
    let edited = catalog.save_reducer(&Reducer { factor: 0.75, ..reducer.clone() }).await.unwrap();
    assert_eq!((edited.factor, edited.revision), (0.75, 2));
    catalog.delete_reducer(reducer.id, 2).await.unwrap();
    assert_eq!(catalog.reducers().await.unwrap(), Vec::<Reducer>::new());

    let ha = catalog
        .save_filter_record(&filter_record(" Ha 7nm ", &["Ha", "Halpha", "ha"], &[Band::Ha]))
        .await
        .unwrap();
    assert_eq!(ha.name, "Ha 7nm");
    assert_eq!(ha.match_values, ["Ha", "Halpha"], "repeated values are dropped");
    assert_eq!(catalog.filter_records().await.unwrap(), std::slice::from_ref(&ha));
    catalog.delete_filter_record(ha.id, 1).await.unwrap();
    assert_eq!(catalog.filter_records().await.unwrap(), Vec::<FilterRecord>::new());
}

/// A rig version names its telescope and reducer by id; neither can be
/// deleted while it does, and the refused delete writes nothing.
#[tokio::test]
async fn a_telescope_or_reducer_a_rig_version_uses_is_not_deleted() {
    let (fx, catalog) = open().await;
    let redcat = rig(&catalog, "RedCat").await;
    let scope = catalog.save_telescope(&telescope("RedCat 51", Some(250.0))).await.unwrap();
    let flattener = catalog.save_reducer(&reducer("0.8x", 0.8)).await.unwrap();
    let version = add_version(&catalog, &redcat, Some(scope.id), Some(flattener.id)).await;
    assert_eq!(version.optics.telescope_id, Some(scope.id));
    assert_eq!(version.optics.reducer_id, Some(flattener.id));
    assert_eq!(catalog.rig_versions(redcat.id).await.unwrap(), [version]);

    let before = dump(&fx).await;
    let refused = catalog.delete_telescope(scope.id, 1).await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "invalid input: telescope RedCat 51 is used by 1 rig version(s)"
    );
    let refused = catalog.delete_reducer(flattener.id, 1).await.unwrap_err();
    assert_eq!(refused.to_string(), "invalid input: reducer 0.8x is used by 1 rig version(s)");
    assert_eq!(dump(&fx).await, before, "a refused delete writes nothing");
    assert_eq!(catalog.telescopes().await.unwrap(), [scope]);
    assert_eq!(catalog.reducers().await.unwrap(), [flattener]);
}

#[tokio::test]
async fn a_rig_version_naming_an_unknown_telescope_or_reducer_is_refused() {
    let (_fx, catalog) = open().await;
    let redcat = rig(&catalog, "RedCat").await;
    for optics in [
        OpticsSignature::new(None, Some(Uuid::new_v4()), None, None).unwrap(),
        OpticsSignature::new(None, None, None, Some(Uuid::new_v4())).unwrap(),
    ] {
        let version = RigVersion {
            id: Uuid::new_v4(),
            rig_id: redcat.id,
            valid_from: date!(2026 - 10 - 01),
            optics,
            rotator: RotatorPresence::Absent,
        };
        let error = catalog.add_rig_version(&version).await.unwrap_err();
        assert_eq!(kind(&error), "not_found");
    }
    assert_eq!(catalog.rig_versions(redcat.id).await.unwrap(), Vec::<RigVersion>::new());
}

/// Filters stop being per-rig only: two rigs select one filter record, an
/// edit of the record shows on both, and it cannot be deleted while a rig
/// selects it.
#[tokio::test]
async fn rigs_share_filter_records_and_a_selected_filter_is_not_deleted() {
    let (fx, catalog) = open().await;
    let (redcat, esprit) = (rig(&catalog, "RedCat").await, rig(&catalog, "Esprit").await);
    let ha = catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[Band::Ha])).await.unwrap();
    catalog.save_rig_filters(redcat.id, &[as_rig_filter(&ha)], 0).await.unwrap();
    catalog.save_rig_filters(esprit.id, &[as_rig_filter(&ha)], 0).await.unwrap();

    let ha =
        catalog.save_filter_record(&FilterRecord { name: "Ha 3nm".into(), ..ha }).await.unwrap();
    for rig in [redcat.id, esprit.id] {
        let filters = catalog.rig_filters(rig).await.unwrap();
        assert_eq!(filters.filters, [as_rig_filter(&ha)], "the edit shows on every rig");
        assert_eq!(filters.revision, 1, "editing the record changes no rig's list");
    }

    let before = dump(&fx).await;
    let refused = catalog.delete_filter_record(ha.id, ha.revision).await.unwrap_err();
    assert_eq!(refused.to_string(), "invalid input: filter Ha 3nm is used by 2 rig(s)");
    assert_eq!(dump(&fx).await, before, "a refused delete writes nothing");

    catalog.save_rig_filters(redcat.id, &[], 1).await.unwrap();
    catalog.delete_equipment(esprit.id, esprit.decision_revision).await.unwrap();
    assert_eq!(
        catalog.filter_records().await.unwrap(),
        std::slice::from_ref(&ha),
        "the record outlives rigs"
    );
    catalog.delete_filter_record(ha.id, ha.revision).await.unwrap();
}

/// A rig list save creates the records of new filters (the unknown-filter
/// prompt's "Add `Halpha` to `RedCat`") and selects known ones by id: what
/// the list carries for a known filter never changes its record, which
/// `save_filter_record` edits.
#[tokio::test]
async fn a_rig_list_save_creates_new_filter_records_and_selects_known_ones_by_id() {
    let (_fx, catalog) = open().await;
    let (redcat, esprit) = (rig(&catalog, "RedCat").await, rig(&catalog, "Esprit").await);
    let halpha = RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::Ha]),
        id: Uuid::new_v4(),
        name: "Halpha".into(),
        match_values: vec!["Halpha".into()],
        bands: vec![Band::Ha],
    };
    catalog.save_rig_filters(redcat.id, std::slice::from_ref(&halpha), 0).await.unwrap();
    let records = catalog.filter_records().await.unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!((records[0].id, records[0].revision), (halpha.id, 1), "a new filter is a record");

    catalog.save_rig_filters(esprit.id, std::slice::from_ref(&halpha), 0).await.unwrap();
    assert_eq!(catalog.filter_records().await.unwrap(), records, "selecting writes no record");

    let renamed = RigFilter { name: "Ha".into(), ..halpha.clone() };
    let saved =
        catalog.save_rig_filters(redcat.id, std::slice::from_ref(&renamed), 1).await.unwrap();
    assert_eq!(
        saved.filters,
        std::slice::from_ref(&halpha),
        "the list shows the record, not the input"
    );
    assert_eq!(catalog.filter_records().await.unwrap(), records, "a rig save edits no record");
    assert_eq!(catalog.rig_filters(esprit.id).await.unwrap().filters, [halpha]);
}

/// A rig list read before another edit of a shared filter, then saved with a
/// second filter added, keeps that edit: the save selects the filter by id.
#[tokio::test]
async fn a_stale_rig_list_save_keeps_a_shared_filter_edit() {
    let (_fx, catalog) = open().await;
    let (redcat, esprit) = (rig(&catalog, "RedCat").await, rig(&catalog, "Esprit").await);
    let ha = catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[Band::Ha])).await.unwrap();
    catalog.save_rig_filters(redcat.id, &[as_rig_filter(&ha)], 0).await.unwrap();
    catalog.save_rig_filters(esprit.id, &[as_rig_filter(&ha)], 0).await.unwrap();
    let opened = catalog.rig_filters(redcat.id).await.unwrap();

    let renamed =
        catalog.save_filter_record(&FilterRecord { name: "Ha 3nm".into(), ..ha }).await.unwrap();
    let oiii = RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::Oiii]),
        id: Uuid::new_v4(),
        name: "OIII".into(),
        match_values: vec!["OIII".into()],
        bands: vec![Band::Oiii],
    };
    let mut list = opened.filters.clone();
    list.push(oiii.clone());
    let saved = catalog.save_rig_filters(redcat.id, &list, opened.revision).await.unwrap();

    assert_eq!(saved.filters, [as_rig_filter(&renamed), oiii.clone()], "the rename survives");
    let records = catalog.filter_records().await.unwrap();
    assert_eq!(records.iter().find(|r| r.id == renamed.id), Some(&renamed));
    assert_eq!(records.iter().find(|r| r.id == oiii.id).map(|r| r.revision), Some(1));
    assert_eq!(catalog.rig_filters(esprit.id).await.unwrap().filters, [as_rig_filter(&renamed)]);
}

/// A filter record edit that would make two filters of a rig match one
/// FILTER value (the rule a rig list save keeps) saves nothing: the record,
/// its revision and every rig stay as they were.
#[tokio::test]
async fn a_filter_record_edit_that_makes_a_rig_list_ambiguous_is_refused() {
    let (fx, catalog) = open().await;
    let (redcat, esprit) = (rig(&catalog, "RedCat").await, rig(&catalog, "Esprit").await);
    let ha = catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[Band::Ha])).await.unwrap();
    let oiii =
        catalog.save_filter_record(&filter_record("OIII", &["OIII"], &[Band::Oiii])).await.unwrap();
    catalog
        .save_rig_filters(redcat.id, &[as_rig_filter(&ha), as_rig_filter(&oiii)], 0)
        .await
        .unwrap();
    catalog.save_rig_filters(esprit.id, &[as_rig_filter(&oiii)], 0).await.unwrap();
    let rigs_before = (
        catalog.rig_filters(redcat.id).await.unwrap(),
        catalog.rig_filters(esprit.id).await.unwrap(),
    );
    let before = dump(&fx).await;

    let edit = FilterRecord { match_values: vec!["OIII".into(), "ha".into()], ..oiii.clone() };
    let error = catalog.save_filter_record(&edit).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input");
    assert_eq!(
        error.to_string(),
        "invalid input: rig RedCat: FILTER value ha is matched by both Ha and OIII"
    );

    assert_eq!(dump(&fx).await, before, "a refused edit writes nothing");
    let records = catalog.filter_records().await.unwrap();
    assert_eq!(records.iter().find(|r| r.id == oiii.id), Some(&oiii), "record and revision kept");
    assert_eq!(
        (
            catalog.rig_filters(redcat.id).await.unwrap(),
            catalog.rig_filters(esprit.id).await.unwrap()
        ),
        rigs_before
    );
}

fn rename(record: &FilterRecord, name: &str) -> FilterRecordEdit {
    FilterRecordEdit {
        id: record.id,
        name: Some(name.into()),
        revision: record.revision,
        ..FilterRecordEdit::default()
    }
}

/// PLAN-EQ-FR-06: a removal read before another writer renamed the record
/// is a conflict inside the write, and the rig keeps the renamed filter. The
/// rename does not move the list revision, so only the removal's record
/// revision can catch it. Over the record as read now, the removal saves.
#[tokio::test]
async fn a_removal_read_before_a_rename_is_a_conflict_and_keeps_the_filter() {
    let (fx, catalog) = open().await;
    let redcat = rig(&catalog, "RedCat").await;
    let ha = catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[Band::Ha])).await.unwrap();
    catalog.save_rig_filters(redcat.id, &[as_rig_filter(&ha)], 0).await.unwrap();
    // The dialog reads Ha; another writer then renames it.
    let read = FilterRemoval { id: ha.id, revision: ha.revision };
    let renamed = catalog
        .save_filter_record(&FilterRecord { name: "H-alpha".into(), ..ha.clone() })
        .await
        .unwrap();
    let before = dump(&fx).await;

    let error = catalog
        .save_rig_filters_editing_as(redcat.id, &[], 1, &[], &[read], &[], None)
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");
    assert_eq!(dump(&fx).await, before, "a refused removal writes nothing");
    assert_eq!(catalog.rig_filters(redcat.id).await.unwrap().filters, [as_rig_filter(&renamed)]);

    let still_listed = catalog
        .save_rig_filters_editing_as(redcat.id, &[as_rig_filter(&ha)], 1, &[], &[read], &[], None)
        .await
        .unwrap_err();
    assert_eq!(kind(&still_listed), "invalid_input", "{still_listed}");

    let current = FilterRemoval { id: ha.id, revision: renamed.revision };
    let saved = catalog
        .save_rig_filters_editing_as(redcat.id, &[], 1, &[], &[current], &[], None)
        .await
        .unwrap();
    assert_eq!(saved.filters, Vec::<RigFilter>::new());
}

/// PLAN-EQ-FR-06: a save that takes a filter off the rig without naming it
/// as a removal has no record revision to check, so it could drop a rename
/// saved after the caller's read. It is a conflict, and nothing is written.
#[tokio::test]
async fn a_deselection_with_no_expected_revision_is_a_conflict_and_keeps_the_filter() {
    let (fx, catalog) = open().await;
    let redcat = rig(&catalog, "RedCat").await;
    let ha = catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[Band::Ha])).await.unwrap();
    let oiii =
        catalog.save_filter_record(&filter_record("OIII", &["OIII"], &[Band::Oiii])).await.unwrap();
    let both = [as_rig_filter(&ha), as_rig_filter(&oiii)];
    catalog.save_rig_filters(redcat.id, &both, 0).await.unwrap();
    let renamed = catalog
        .save_filter_record(&FilterRecord { name: "OIII 3nm".into(), ..oiii.clone() })
        .await
        .unwrap();
    let before = dump(&fx).await;

    let error = catalog
        .save_rig_filters_editing_as(redcat.id, &[as_rig_filter(&ha)], 1, &[], &[], &[], None)
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");
    assert_eq!(dump(&fx).await, before, "an unnamed deselection writes nothing");
    assert_eq!(
        catalog.rig_filters(redcat.id).await.unwrap().filters,
        [as_rig_filter(&ha), as_rig_filter(&renamed)]
    );

    let current = FilterRemoval { id: oiii.id, revision: renamed.revision };
    let saved = catalog
        .save_rig_filters_editing_as(
            redcat.id,
            &[as_rig_filter(&ha)],
            1,
            &[],
            &[current],
            &[],
            None,
        )
        .await
        .unwrap();
    assert_eq!(saved.filters, [as_rig_filter(&ha)]);
}

/// A record edit saved with a rig's list commits with it: every rig selecting
/// the record shows the edit, and only the edited fields change.
#[tokio::test]
async fn a_record_edit_saved_with_a_rig_list_reaches_every_rig() {
    let (_fx, catalog) = open().await;
    let (redcat, esprit) = (rig(&catalog, "RedCat").await, rig(&catalog, "Esprit").await);
    let ha = catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[Band::Ha])).await.unwrap();
    catalog.save_rig_filters(redcat.id, &[as_rig_filter(&ha)], 0).await.unwrap();
    catalog.save_rig_filters(esprit.id, &[as_rig_filter(&ha)], 0).await.unwrap();

    let saved = catalog
        .save_rig_filters_editing(
            redcat.id,
            &[as_rig_filter(&ha)],
            1,
            &[rename(&ha, "Ha 3nm")],
            &[],
        )
        .await
        .unwrap();

    let renamed = FilterRecord { name: "Ha 3nm".into(), revision: 2, ..ha };
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.filters, [as_rig_filter(&renamed)]);
    assert_eq!(catalog.filter_records().await.unwrap(), std::slice::from_ref(&renamed));
    assert_eq!(catalog.rig_filters(esprit.id).await.unwrap().filters, [as_rig_filter(&renamed)]);
}

/// PLAN-EQ-FR-06 (spec 072): a refused list save keeps the last saved state.
/// A rename of a shared filter saved with a list the library refuses (a new
/// filter matching a FILTER value another filter matches), a rename read at a
/// stale revision, and an edit that makes another rig's list ambiguous each
/// write nothing: no record, no revision, no rig's list.
#[tokio::test]
async fn a_refused_list_save_writes_no_record_edit_and_no_rig() {
    let (fx, catalog) = open().await;
    let (redcat, esprit) = (rig(&catalog, "RedCat").await, rig(&catalog, "Esprit").await);
    let ha = catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[Band::Ha])).await.unwrap();
    let oiii =
        catalog.save_filter_record(&filter_record("OIII", &["OIII"], &[Band::Oiii])).await.unwrap();
    catalog.save_rig_filters(redcat.id, &[as_rig_filter(&ha)], 0).await.unwrap();
    catalog
        .save_rig_filters(esprit.id, &[as_rig_filter(&ha), as_rig_filter(&oiii)], 0)
        .await
        .unwrap();
    let rigs = || async {
        (
            catalog.rig_filters(redcat.id).await.unwrap(),
            catalog.rig_filters(esprit.id).await.unwrap(),
        )
    };
    let (rigs_before, records_before, before) =
        (rigs().await, catalog.filter_records().await.unwrap(), dump(&fx).await);

    let duplicate = RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::Ha]),
        id: Uuid::new_v4(),
        name: "Ha too".into(),
        match_values: vec!["ha".into()],
        bands: vec![Band::Ha],
    };
    let list = [as_rig_filter(&ha), duplicate];
    let error = catalog
        .save_rig_filters_editing(redcat.id, &list, 1, &[rename(&ha, "Ha 3nm")], &[list[1].id])
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");

    let stale = FilterRecordEdit { revision: 0, ..rename(&ha, "Ha 3nm") };
    let error = catalog
        .save_rig_filters_editing(redcat.id, &[as_rig_filter(&ha)], 1, &[stale], &[])
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");

    let widened = FilterRecordEdit {
        id: ha.id,
        match_values: Some(vec!["Ha".into(), "OIII".into()]),
        revision: ha.revision,
        ..FilterRecordEdit::default()
    };
    let error = catalog
        .save_rig_filters_editing(redcat.id, &[as_rig_filter(&ha)], 1, &[widened], &[])
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid input: rig Esprit: FILTER value OIII is matched by both Ha and OIII"
    );

    assert_eq!(dump(&fx).await, before, "a refused save writes nothing");
    assert_eq!(catalog.filter_records().await.unwrap(), records_before, "records and revisions");
    assert_eq!(rigs().await, rigs_before, "both rigs and their revisions");
}

/// A filter record deleted after the caller read it (taken off its last rig,
/// then deleted) is a recoverable conflict at revision 0, never `NotFound`:
/// both an edit of it and a selection of its old id. Neither creates it again
/// under that id, and a refused save writes nothing. A filter sent as new
/// (named in `created`) is still created; an unknown rig stays `NotFound`.
#[tokio::test]
async fn a_filter_deleted_since_it_was_read_is_a_conflict_and_is_never_recreated() {
    let (fx, catalog) = open().await;
    let (redcat, esprit) = (rig(&catalog, "RedCat").await, rig(&catalog, "Esprit").await);
    let ha = catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[Band::Ha])).await.unwrap();
    catalog.save_rig_filters(esprit.id, &[as_rig_filter(&ha)], 0).await.unwrap();
    // Elsewhere: unlinked from its last rig, then deleted explicitly.
    catalog.save_rig_filters(esprit.id, &[], 1).await.unwrap();
    catalog.delete_filter_record(ha.id, ha.revision).await.unwrap();
    let before = dump(&fx).await;

    let edit = catalog
        .save_rig_filters_editing(
            redcat.id,
            &[as_rig_filter(&ha)],
            0,
            &[rename(&ha, "Ha 3nm")],
            &[],
        )
        .await
        .unwrap_err();
    assert!(matches!(edit, LibraryError::Conflict { id, current: 0, .. } if id == ha.id), "{edit}");
    let selected = catalog
        .save_rig_filters_editing(redcat.id, &[as_rig_filter(&ha)], 0, &[], &[])
        .await
        .unwrap_err();
    assert!(
        matches!(selected, LibraryError::Conflict { id, current: 0, .. } if id == ha.id),
        "{selected}"
    );
    assert_eq!(dump(&fx).await, before, "a refused save writes nothing");
    assert!(catalog.filter_records().await.unwrap().is_empty(), "the deleted record stays deleted");

    let missing_rig = catalog
        .save_rig_filters_editing(
            Uuid::new_v4(),
            &[as_rig_filter(&ha)],
            0,
            &[rename(&ha, "x")],
            &[],
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&missing_rig), "not_found", "{missing_rig}");

    let new = RigFilter { id: Uuid::new_v4(), ..as_rig_filter(&ha) };
    let saved = catalog
        .save_rig_filters_editing(redcat.id, std::slice::from_ref(&new), 0, &[], &[new.id])
        .await
        .unwrap();
    assert_eq!(saved.filters, [new]);
}

#[tokio::test]
async fn a_deleted_record_id_is_never_created_again() {
    let (fx, catalog) = open().await;
    let redcat = rig(&catalog, "RedCat").await;
    let old_t = catalog.save_telescope(&telescope("RedCat 51", None)).await.unwrap();
    let old_r = catalog.save_reducer(&reducer("0.8x", 0.8)).await.unwrap();
    let old_f =
        catalog.save_filter_record(&filter_record("Ha", &["Ha"], &[Band::Ha])).await.unwrap();
    catalog.delete_telescope(old_t.id, old_t.revision).await.unwrap();
    catalog.delete_reducer(old_r.id, old_r.revision).await.unwrap();
    catalog.delete_filter_record(old_f.id, old_f.revision).await.unwrap();
    let before = dump(&fx).await;

    // A replacement under a deleted id would start at revision 1 again, where
    // a delayed delete or edit read from the old record would reach it.
    let t = catalog
        .save_telescope(&Telescope { name: "Esprit 100".into(), revision: 0, ..old_t.clone() })
        .await
        .unwrap_err();
    assert!(matches!(t, LibraryError::Conflict { id, current: 0, .. } if id == old_t.id), "{t}");
    let r = catalog
        .save_reducer(&Reducer { name: "0.7x".into(), revision: 0, ..old_r.clone() })
        .await
        .unwrap_err();
    assert!(matches!(r, LibraryError::Conflict { id, current: 0, .. } if id == old_r.id), "{r}");
    let f = catalog
        .save_filter_record(&FilterRecord { name: "OIII".into(), revision: 0, ..old_f.clone() })
        .await
        .unwrap_err();
    assert!(matches!(f, LibraryError::Conflict { id, current: 0, .. } if id == old_f.id), "{f}");
    let listed = RigFilter { name: "OIII".into(), ..as_rig_filter(&old_f) };
    let list =
        catalog.save_rig_filters(redcat.id, std::slice::from_ref(&listed), 0).await.unwrap_err();
    assert!(
        matches!(list, LibraryError::Conflict { id, current: 0, .. } if id == old_f.id),
        "{list}"
    );
    assert_eq!(dump(&fx).await, before, "a refused create writes nothing");

    // The delayed delete and edit from the old lifetime find nothing to reach.
    let replacement = catalog.save_telescope(&telescope("Esprit 100", None)).await.unwrap();
    let delete = catalog.delete_telescope(old_t.id, 1).await.unwrap_err();
    assert_eq!(kind(&delete), "not_found", "{delete}");
    let edit = catalog.save_telescope(&Telescope { name: "x".into(), ..old_t }).await.unwrap_err();
    assert_eq!(kind(&edit), "not_found", "{edit}");
    assert_eq!(catalog.telescopes().await.unwrap(), [replacement], "the other record is unchanged");
}

/// Spec 047 FR-030: a filter's curve override is stored with its record, read
/// back with the record and in every rig list that selects it, and an edit
/// that leaves it out keeps it.
#[tokio::test]
async fn a_filters_curve_override_is_stored_and_survives_an_edit_that_omits_it() {
    let (_fx, catalog) = open().await;
    let flagged =
        FilterRecord { curve_override: true, ..filter_record("Ha", &["Ha"], &[Band::Ha]) };
    let saved = catalog.save_filter_record(&flagged).await.unwrap();
    assert!(saved.curve_override);
    assert!(catalog.filter_records().await.unwrap()[0].curve_override);
    let rig = rig(&catalog, "Rig").await;
    catalog.save_rig_filters(rig.id, &[as_rig_filter(&saved)], 0).await.unwrap();
    let listed = catalog.rig_filters(rig.id).await.unwrap();
    assert!(listed.filters[0].curve_override, "the rig list shows the record's flag");
    catalog
        .save_rig_filters_editing(
            rig.id,
            &[as_rig_filter(&saved)],
            1,
            &[rename(&saved, "Ha 3nm")],
            &[],
        )
        .await
        .unwrap();
    assert!(catalog.filter_records().await.unwrap()[0].curve_override, "an omitted flag is kept");
}
