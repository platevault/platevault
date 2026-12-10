// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Left-out naming tokens (STO-IMP-FR-07, owner ruling 2026-12-10): a token the
//! user set to be left out drops, with one adjacent separator, when its value is
//! unavailable; every other missing token still writes its fallback. The set is
//! global (not per template) and persists in the catalog.

use std::path::Path;
use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::{LibraryError, NamingFallback, NamingFrameType, NamingMetadata};

async fn open(path: &Path) -> Arc<Library> {
    Library::open(&path.join("library.sqlite"), None).await.unwrap()
}

fn metadata() -> NamingMetadata {
    NamingMetadata {
        target: Some("M42".into()),
        filter: Some("Ha".into()),
        date: Some("2026-10-04".into()),
        frame_type: Some("light".into()),
        exposure: Some("300s".into()),
        ..NamingMetadata::default()
    }
}

fn omit(tokens: &[&str]) -> Vec<String> {
    tokens.iter().map(|token| (*token).to_owned()).collect()
}

/// Resolve `template` against `sample` with `omitted` left out.
fn path(template: &str, sample: NamingMetadata, omitted: &[&str]) -> String {
    Library::preview_naming(NamingFrameType::Light, template, Some(sample), &omit(omitted))
        .unwrap()
        .relative_path
}

#[test]
fn missing_token_in_the_middle_drops_with_the_separator_before_it() {
    let no_filter = NamingMetadata { filter: None, ..metadata() };
    assert_eq!(path("{target}_{filter}_{exposure}", no_filter.clone(), &["filter"]), "M42_300s");
    assert_eq!(path("{target}/{filter}/{date}/", no_filter, &["filter"]), "M42/2026-10-04");
}

#[test]
fn missing_token_at_the_start_drops_with_the_separator_after_it() {
    let no_target = NamingMetadata { target: None, ..metadata() };
    assert_eq!(path("{target}_{filter}_{exposure}", no_target.clone(), &["target"]), "Ha_300s");
    assert_eq!(path("{target}/{filter}/light/", no_target, &["target"]), "Ha/light");
}

#[test]
fn missing_token_at_the_end_drops_with_the_separator_before_it() {
    let no_exposure = NamingMetadata { exposure: None, ..metadata() };
    assert_eq!(path("{target}_{filter}_{exposure}", no_exposure.clone(), &["exposure"]), "M42_Ha");
    assert_eq!(path("{target}/{exposure}/", no_exposure, &["exposure"]), "M42");
}

#[test]
fn several_missing_tokens_in_a_row_leave_no_doubled_separator() {
    let sample = NamingMetadata { filter: None, camera: None, gain: None, ..metadata() };
    let omitted = ["filter", "camera", "gain"];
    assert_eq!(
        path("{target}_{filter}_{camera}_{gain}_{exposure}", sample.clone(), &omitted),
        "M42_300s"
    );
    assert_eq!(path("{filter}_{camera}_{target}", sample.clone(), &omitted), "M42");
    assert_eq!(path("{target}_{filter}_{camera}", sample, &omitted), "M42");
}

#[test]
fn every_token_missing_keeps_the_literals_or_is_refused() {
    let empty = NamingMetadata::default();
    let omitted = ["target", "filter"];
    assert_eq!(path("light/{target}_{filter}/", empty.clone(), &omitted), "light");
    assert_eq!(path("{target}_{filter}/light/", empty.clone(), &omitted), "light");
    match Library::preview_naming(
        NamingFrameType::Light,
        "{target}_{filter}/",
        Some(empty),
        &omit(&omitted),
    ) {
        Err(LibraryError::InvalidInput(message)) => {
            assert!(message.contains("left out"), "{message:?}");
        }
        other => panic!("an all-omitted template must be refused, got {other:?}"),
    }
}

#[test]
fn mixed_separators_drop_only_the_adjacent_one() {
    let no_filter = NamingMetadata { filter: None, ..metadata() };
    assert_eq!(path("{target}-{filter}_{exposure}", no_filter.clone(), &["filter"]), "M42_300s");
    assert_eq!(path("{filter}-{target}_{date}", no_filter, &["filter"]), "M42_2026-10-04");
}

#[test]
fn omission_reports_left_out_tokens_and_keeps_other_fallbacks() {
    let sample = NamingMetadata { filter: None, date: None, ..metadata() };
    let resolved = Library::preview_naming(
        NamingFrameType::Light,
        "{target}_{filter}_{date}",
        Some(sample),
        &omit(&["filter"]),
    )
    .unwrap();
    assert_eq!(resolved.relative_path, "M42_undated");
    assert_eq!(resolved.omitted, ["filter"]);
    assert_eq!(
        resolved.fallbacks,
        [NamingFallback { token: "date".into(), value: "undated".into() }]
    );

    // A left-out token that has a value is written as usual.
    let resolved = Library::preview_naming(
        NamingFrameType::Light,
        "{target}_{filter}",
        Some(metadata()),
        &omit(&["filter"]),
    )
    .unwrap();
    assert_eq!(resolved.relative_path, "M42_Ha");
    assert_eq!(resolved.omitted, [] as [String; 0]);
}

#[tokio::test]
async fn left_out_tokens_round_trip_and_drive_resolve() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    assert_eq!(library.naming_omitted_tokens().await.unwrap(), [] as [String; 0]);

    // Saved in token order, without duplicates or surrounding whitespace.
    let saved =
        library.save_naming_omitted_tokens(&omit(&["filter", " target ", "filter"])).await.unwrap();
    assert_eq!(saved, ["target", "filter"]);

    drop(library);
    let library = open(temp.path()).await;
    assert_eq!(library.naming_omitted_tokens().await.unwrap(), ["target", "filter"]);

    library
        .save_naming_template(NamingFrameType::Light, "{target}_{filter}_{date}/")
        .await
        .unwrap();
    let sample = NamingMetadata { filter: None, ..metadata() };
    let resolved = library.resolve_naming(NamingFrameType::Light, &sample).await.unwrap();
    assert_eq!(resolved.relative_path, "M42_2026-10-04");
    assert_eq!(resolved.omitted, ["filter"]);

    // Clearing the set brings the fallback back.
    assert_eq!(library.save_naming_omitted_tokens(&[]).await.unwrap(), [] as [String; 0]);
    let resolved = library.resolve_naming(NamingFrameType::Light, &sample).await.unwrap();
    assert_eq!(resolved.relative_path, "M42_nofilter_2026-10-04");
}

#[tokio::test]
async fn unknown_left_out_token_refused_and_nothing_stored() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    library.save_naming_omitted_tokens(&omit(&["gain"])).await.unwrap();
    for bad in ["telescope", "", "{filter}"] {
        match library.save_naming_omitted_tokens(&omit(&["filter", bad])).await {
            Err(LibraryError::InvalidInput(message)) => {
                assert!(message.contains("unknown token"), "{message:?}");
            }
            other => panic!("{bad:?} must be refused, got {other:?}"),
        }
    }
    assert_eq!(library.naming_omitted_tokens().await.unwrap(), ["gain"]);
}
