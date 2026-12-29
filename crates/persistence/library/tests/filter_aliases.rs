// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The user's own aliases of the built-in filters (F-33 part 2; spec 072
//! PLAN-EQ-FR-04a). Built-in filters ship with seeded aliases the user keeps;
//! the user adds, edits and removes their own aliases, resets them, and sees
//! the FILTER values no configured filter claims as unmapped.
#![cfg(unix)]

mod support;

use persistence_library::Catalog;
use platevault_model::{Band, FilterRecord, LibraryError};
use support::Fixture;
use uuid::Uuid;

async fn open() -> (Fixture, Catalog) {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    (fx, catalog)
}

fn record(name: &str, values: &[&str]) -> FilterRecord {
    FilterRecord {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::L]),
        id: Uuid::new_v4(),
        name: name.into(),
        match_values: values.iter().map(|v| (*v).into()).collect(),
        bands: vec![Band::L],
        revision: 0,
    }
}

fn invalid(error: &LibraryError, field: &str) {
    assert!(
        matches!(error, LibraryError::InvalidField { field: f, .. } if f.as_str() == field),
        "{error:?}"
    );
}

#[tokio::test]
async fn built_ins_list_with_seeded_aliases_and_the_users_own() {
    let (_fx, catalog) = open().await;
    let listed = catalog.built_in_filters().await.unwrap();
    let names: Vec<_> = listed.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["L", "R", "G", "B", "Ha", "SII", "OIII"]);
    assert!(
        listed[0].seeded_aliases.contains(&"lum".to_owned()) && listed[0].user_aliases.is_empty()
    );

    catalog.add_built_in_alias("L", "  Lumi 2 ").await.unwrap();
    let l = &catalog.built_in_filters().await.unwrap()[0];
    assert_eq!(l.user_aliases, ["Lumi 2"]);
    assert!(l.seeded_aliases.contains(&"lum".to_owned()), "seeded aliases stay");
    assert!(catalog.filter_aliases().await.unwrap().same("lumi 2", "LUM"));
}

#[tokio::test]
async fn an_alias_is_refused_when_blank_long_taken_or_claimed_elsewhere() {
    let (_fx, catalog) = open().await;
    invalid(&catalog.add_built_in_alias("L", "  ").await.unwrap_err(), "alias");
    invalid(&catalog.add_built_in_alias("L", &"x".repeat(25)).await.unwrap_err(), "alias");
    invalid(&catalog.add_built_in_alias("Nope", "Foo").await.unwrap_err(), "filter");
    // A seeded alias of another built-in, a built-in's own name, and the same alias twice.
    invalid(&catalog.add_built_in_alias("R", "Lum").await.unwrap_err(), "alias");
    invalid(&catalog.add_built_in_alias("R", "ha").await.unwrap_err(), "alias");
    catalog.add_built_in_alias("L", "Lumi 2").await.unwrap();
    invalid(&catalog.add_built_in_alias("R", "LUMI 2").await.unwrap_err(), "alias");
    invalid(&catalog.add_built_in_alias("L", "lumi 2").await.unwrap_err(), "alias");
    // A user filter's name or FILTER value.
    catalog.save_filter_record(&record("Hb 3nm", &["Hb 3nm", "Hbeta"])).await.unwrap();
    invalid(&catalog.add_built_in_alias("B", "hbeta").await.unwrap_err(), "alias");
}

#[tokio::test]
async fn removing_and_resetting_clear_only_the_users_aliases() {
    let (_fx, catalog) = open().await;
    for alias in ["One", "Two"] {
        catalog.add_built_in_alias("Ha", alias).await.unwrap();
    }
    catalog.add_built_in_alias("R", "Rouge").await.unwrap();
    catalog.remove_built_in_alias("Ha", "one").await.unwrap();
    let listed = catalog.built_in_filters().await.unwrap();
    assert_eq!(listed[4].user_aliases, ["Two"]);
    catalog.reset_built_in_aliases("Ha").await.unwrap();
    let listed = catalog.built_in_filters().await.unwrap();
    assert!(
        listed[4].user_aliases.is_empty()
            && listed[4].seeded_aliases.contains(&"halpha".to_owned())
    );
    assert_eq!(listed[1].user_aliases, ["Rouge"], "another filter's aliases stay");
}

#[tokio::test]
async fn a_new_filter_name_is_unique_without_regard_to_case() {
    let (_fx, catalog) = open().await;
    catalog.save_filter_record(&record("Hb 3nm", &["Hb 3nm"])).await.unwrap();
    invalid(&catalog.save_filter_record(&record(" HB 3NM ", &["x"])).await.unwrap_err(), "name");
    // An edit keeps its own name.
    let mut saved = catalog.filter_records().await.unwrap().remove(0);
    saved.match_values.push("Hbeta".into());
    catalog.save_filter_record(&saved).await.unwrap();
}

#[tokio::test]
async fn renaming_a_filter_to_another_filters_name_is_refused() {
    let (_fx, catalog) = open().await;
    catalog.save_filter_record(&record("Aa", &["a"])).await.unwrap();
    catalog.save_filter_record(&record("Bb", &["b"])).await.unwrap();
    let mut bb = catalog.filter_records().await.unwrap().remove(1);
    assert_eq!(bb.name, "Bb");
    bb.name = "aa".into();
    invalid(&catalog.save_filter_record(&bb).await.unwrap_err(), "name");
    bb.name = "Cc".into();
    catalog.save_filter_record(&bb).await.unwrap();
    // A case-only change of its own name is not a clash.
    bb = catalog.filter_records().await.unwrap().remove(1);
    bb.name = "CC".into();
    catalog.save_filter_record(&bb).await.unwrap();
}

#[tokio::test]
async fn a_filter_record_cannot_claim_a_user_alias_and_aliases_and_names_share_one_namespace() {
    let (_fx, catalog) = open().await;
    catalog.add_built_in_alias("L", "Lumi 2").await.unwrap();
    invalid(&catalog.save_filter_record(&record("LUMI 2", &["x"])).await.unwrap_err(), "name");
    invalid(
        &catalog.save_filter_record(&record("Other", &["lumi 2"])).await.unwrap_err(),
        "matchValues",
    );
    // An edit of an existing record onto the alias is refused too.
    catalog.save_filter_record(&record("Other", &["o"])).await.unwrap();
    let mut other = catalog.filter_records().await.unwrap().remove(0);
    other.match_values.push(" Lumi 2 ".into());
    invalid(&catalog.save_filter_record(&other).await.unwrap_err(), "matchValues");
    // The reverse order stays refused, and a built-in's own name is still the user's to reuse.
    invalid(&catalog.add_built_in_alias("R", "other").await.unwrap_err(), "alias");
    catalog.save_filter_record(&record("Ha", &["Ha"])).await.unwrap();
}
