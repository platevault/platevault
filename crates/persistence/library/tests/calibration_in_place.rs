// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! In-place adoption (spec 068 CAL-FR-06, astro_plan-8zmy6): a master that
//! already lies inside an active, online Calibration location is registered
//! where it lies, with no copy and no file write. A master anywhere else stays
//! a candidate and needs its reviewed Add to calibration library.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use calibration_support::*;
use persistence_library::{Catalog, InputQuery};
use platevault_model::{InputForm, LocationRole, MasterOrigin};
use support::*;

async fn forms(catalog: &Catalog, form: InputForm) -> Vec<String> {
    let query = InputQuery { form: Some(form), ..InputQuery::default() };
    let rows = catalog.calibration_inputs(&query, &TestRules).await.unwrap();
    rows.into_iter()
        .map(|row| {
            row.origin.map_or_else(String::new, |o| match o {
                MasterOrigin::Location { relative_path, .. } => relative_path.display(),
                _ => String::new(),
            })
        })
        .collect()
}

/// The fixture's files other than the catalog's own database files.
fn files(root: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, (u64, String)> {
    tree(root)
        .into_iter()
        .filter(|(path, _)| !path.to_string_lossy().starts_with("catalog"))
        .collect()
}

fn master(date: &str) -> platevault_model::CaptureMetadata {
    let mut metadata = with_train(calibration_frame("Flat", Some("Ha"), 2.0, date));
    metadata.stack_count = Some(30);
    metadata
}

#[tokio::test]
async fn a_master_inside_a_calibration_location_is_adopted_where_it_lies() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let (calibration, calibration_root) =
        location_at(&catalog, &fx, "Astro-T7/Calibration", LocationRole::Calibration).await;
    let (results, results_root) =
        location_at(&catalog, &fx, "Work/Processing", LocationRole::Captures).await;
    scan_frames(
        &catalog,
        &calibration,
        vec![frame(&calibration_root, "masters/master_flat_Ha.fit", master("2026-09-18"))],
    )
    .await;
    scan_frames(
        &catalog,
        &results,
        vec![frame(&results_root, "out/master_flat_OIII.fit", master("2026-09-19"))],
    )
    .await;
    let before = files(fx.temp.path());

    let adopted = catalog.adopt_masters_in_place(&TestRules, DiskProbe).await.unwrap();

    assert_eq!(adopted.len(), 1, "only the master inside the Calibration location");
    assert_eq!(forms(&catalog, InputForm::Master).await, ["masters/master_flat_Ha.fit"]);
    assert_eq!(
        forms(&catalog, InputForm::Candidate).await,
        ["out/master_flat_OIII.fit"],
        "a master outside Calibration keeps its reviewed Add"
    );
    assert_eq!(files(fx.temp.path()), before, "adopting in place writes no file");
    assert!(
        catalog.adopt_masters_in_place(&TestRules, DiskProbe).await.unwrap().is_empty(),
        "a second pass adopts nothing again"
    );
    assert_eq!(forms(&catalog, InputForm::Master).await.len(), 1);
}
