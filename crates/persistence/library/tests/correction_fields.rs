// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A refused capture correction names the field of its request that failed
//! (spec 063 FR-045, SC-015): the empty list, or the correction's `field`,
//! `value` or `assetId` by position, and changes nothing.
#![cfg(unix)]

mod support;

use persistence_library::Catalog;
use platevault_model::{CorrectionInput, LibraryError, LibraryErrorCode};
use support::*;

fn named(error: &LibraryError) -> String {
    assert_eq!(error.code(), LibraryErrorCode::InvalidInput, "{error:?}");
    error.field().unwrap_or_else(|| panic!("{error:?} names no field")).to_string()
}

#[tokio::test]
async fn a_refused_correction_names_the_failing_field_of_its_request() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"Ha_001.fits");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits"]).await;
    let asset =
        by_name(&catalog.location_assets(location.id).await.unwrap(), "Ha_001.fits").clone();
    let expected = [expected(&asset)];
    let filter = |field: &str, asset_id| CorrectionInput {
        asset_id,
        field: field.into(),
        value: serde_json::json!("OIII"),
    };

    let exposure =
        |value| CorrectionInput { asset_id: asset.id, field: "exposureSeconds".into(), value };
    let cases: [(Vec<CorrectionInput>, &str); 6] = [
        (vec![exposure(serde_json::json!("long"))], "corrections.0.value"),
        (
            vec![filter("filter", asset.id), exposure(serde_json::json!(-1.0))],
            "corrections.1.value",
        ),
        (Vec::new(), "corrections"),
        (vec![filter("filter", asset.id), filter("raw", asset.id)], "corrections.1.field"),
        (vec![filter("filter", uuid::Uuid::new_v4())], "corrections.0.assetId"),
        (vec![filter("filter", asset.id), filter("filter", asset.id)], "corrections.1.field"),
    ];
    for (corrections, field) in cases {
        let preview = catalog.preview_correction(&expected, &corrections, group).await.unwrap_err();
        assert_eq!(named(&preview), field, "preview of {corrections:?}");
        let apply =
            catalog.apply_correction_and_regroup(&expected, &corrections, group).await.unwrap_err();
        assert_eq!(named(&apply), field, "apply of {corrections:?}");
    }
    let no_expected = [filter("filter", asset.id)];
    let error = catalog.preview_correction(&[], &no_expected, group).await.unwrap_err();
    assert_eq!(named(&error), "expected", "a correction names the assets it expects");
    let twice = [expected[0].clone(), expected[0].clone()];
    let error = catalog.preview_correction(&twice, &no_expected, group).await.unwrap_err();
    assert_eq!(named(&error), "expected.1.assetId", "each expected asset once");
    let unchanged = catalog.asset(asset.id).await.unwrap();
    assert_eq!(
        (unchanged.effective.filter.as_deref(), unchanged.decision_revision),
        (Some("Ha"), 0)
    );
}
