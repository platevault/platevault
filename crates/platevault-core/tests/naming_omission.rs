// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Missing naming tokens (STO-IMP-FR-07, owner ruling 2026-12-10): a token with
//! no value drops, with one adjacent separator, inside its own path component.
//! This is the only rule: there is no setting, per template or global. Literal
//! text stays, a component left empty drops, and a template that names no
//! folder at all is refused as a destination.

use std::path::Path;
use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::{LibraryError, NamingFrameType, NamingMetadata};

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

/// Resolve `template` against `sample` through the Settings preview.
fn path(template: &str, sample: NamingMetadata) -> String {
    Library::preview_naming(NamingFrameType::Light, template, Some(sample)).unwrap().relative_path
}

#[test]
fn a_space_separator_is_kept_and_drops_with_a_missing_token() {
    assert_eq!(path("{target} {filter} {exposure}", metadata()), "M42 Ha 300s");
    let no_filter = NamingMetadata { filter: None, ..metadata() };
    assert_eq!(path("{target} {filter} {exposure}", no_filter), "M42 300s");
    let no_target = NamingMetadata { target: None, ..metadata() };
    assert_eq!(path("{target} {filter}/{exposure}", no_target), "Ha/300s");
}

#[test]
fn missing_token_in_the_middle_drops_with_the_separator_before_it() {
    let no_filter = NamingMetadata { filter: None, ..metadata() };
    assert_eq!(path("{target}_{filter}_{exposure}", no_filter.clone()), "M42_300s");
    assert_eq!(path("{target}/{filter}/{date}/", no_filter), "M42/2026-10-04");
}

#[test]
fn missing_token_at_the_start_drops_with_the_separator_after_it() {
    let no_target = NamingMetadata { target: None, ..metadata() };
    assert_eq!(path("{target}_{filter}_{exposure}", no_target.clone()), "Ha_300s");
    assert_eq!(path("{target}/{filter}/light/", no_target), "Ha/light");
}

#[test]
fn missing_token_at_the_end_drops_with_the_separator_before_it() {
    let no_exposure = NamingMetadata { exposure: None, ..metadata() };
    assert_eq!(path("{target}_{filter}_{exposure}", no_exposure.clone()), "M42_Ha");
    assert_eq!(path("{target}/{exposure}/", no_exposure), "M42");
}

#[test]
fn a_folder_boundary_survives_when_its_child_keeps_content() {
    let no_filter = NamingMetadata { filter: None, ..metadata() };
    assert_eq!(path("{target}/{filter}_{exposure}", no_filter.clone()), "M42/300s");
    assert_eq!(path("{target}/{exposure}_{filter}", no_filter), "M42/300s");
}

#[test]
fn a_missing_token_after_a_token_takes_the_separator_after_it() {
    let no_filter = NamingMetadata { filter: None, ..metadata() };
    assert_eq!(path("{target}{filter}_", no_filter.clone()), "M42");
    assert_eq!(path("{target}{filter}", no_filter), "M42");
}

#[test]
fn several_missing_tokens_in_a_row_leave_no_doubled_separator() {
    let sample = NamingMetadata { filter: None, camera: None, gain: None, ..metadata() };
    assert_eq!(path("{target}_{filter}_{camera}_{gain}_{exposure}", sample.clone()), "M42_300s");
    assert_eq!(path("{filter}_{camera}_{target}", sample.clone()), "M42");
    assert_eq!(path("{target}_{filter}_{camera}", sample), "M42");
}

#[test]
fn literal_text_stays_and_empty_components_drop() {
    let empty = NamingMetadata::default();
    assert_eq!(path("light/{target}_{filter}/", empty.clone()), "light");
    assert_eq!(path("{target}_{filter}/light/", empty.clone()), "light");
    assert_eq!(path("lights-{filter}/{target}", empty), "lights");
}

#[test]
fn a_sample_with_no_name_previews_empty_with_the_tokens_left_out() {
    let resolved = Library::preview_naming(
        NamingFrameType::Light,
        "{filter}_{gain}",
        Some(NamingMetadata::default()),
    )
    .unwrap();
    assert_eq!(resolved.relative_path, "");
    assert_eq!(resolved.omitted, ["filter", "gain"]);
}

#[tokio::test]
async fn a_destination_that_names_no_folder_is_refused_naming_its_tokens() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    library.save_naming_template(NamingFrameType::Light, "{filter}_{gain}").await.unwrap();
    match library.resolve_naming(NamingFrameType::Light, &NamingMetadata::default()).await {
        Err(LibraryError::InvalidField { message, .. }) => {
            assert!(message.contains("no folder"), "{message:?}");
            assert!(message.contains("filter, gain"), "{message:?}");
        }
        other => panic!("a destination that names no folder must be refused, got {other:?}"),
    }
}

#[test]
fn a_folder_left_as_spaces_by_a_missing_token_drops() {
    assert_eq!(path("{target}/ {filter} /light", metadata()), "M42/Ha/light");
    let no_filter = NamingMetadata { filter: None, ..metadata() };
    assert_eq!(path("{target}/ {filter} /light", no_filter), "M42/light");
    let resolved = Library::preview_naming(
        NamingFrameType::Light,
        "{camera}   {gain}",
        Some(NamingMetadata::default()),
    )
    .unwrap();
    assert_eq!(resolved.relative_path, "");
    assert_eq!(resolved.omitted, ["camera", "gain"]);
}

#[test]
fn a_literal_blank_folder_is_still_refused() {
    let refused =
        Library::preview_naming(NamingFrameType::Light, "{target}/ /light", Some(metadata()));
    assert!(matches!(refused, Err(LibraryError::InvalidField { .. })), "{refused:?}");
}

#[test]
fn mixed_separators_drop_only_the_adjacent_one() {
    let no_filter = NamingMetadata { filter: None, ..metadata() };
    assert_eq!(path("{target}-{filter}_{exposure}", no_filter.clone()), "M42_300s");
    assert_eq!(path("{filter}-{target}_{date}", no_filter), "M42_2026-10-04");
}

#[test]
fn missing_tokens_are_reported_and_no_fallback_is_written() {
    let sample = NamingMetadata { filter: None, date: None, ..metadata() };
    let resolved =
        Library::preview_naming(NamingFrameType::Light, "{target}_{filter}_{date}", Some(sample))
            .unwrap();
    assert_eq!(resolved.relative_path, "M42");
    assert_eq!(resolved.omitted, ["filter", "date"]);
    assert!(resolved.fallbacks.is_empty(), "{:?}", resolved.fallbacks);

    let resolved =
        Library::preview_naming(NamingFrameType::Light, "{target}_{filter}", Some(metadata()))
            .unwrap();
    assert_eq!(resolved.relative_path, "M42_Ha");
    assert_eq!(resolved.omitted, [] as [String; 0]);
}

#[test]
fn a_value_sanitization_empties_counts_as_missing() {
    let blank = NamingMetadata { filter: Some("   ".into()), ..metadata() };
    let resolved = Library::preview_naming(
        NamingFrameType::Light,
        "{target}_{filter}_{exposure}",
        Some(blank),
    )
    .unwrap();
    assert_eq!(resolved.relative_path, "M42_300s");
    assert_eq!(resolved.omitted, ["filter"]);
}

#[test]
fn an_unsafe_value_stays_an_error_not_an_omission() {
    let unsafe_target = NamingMetadata { target: Some("..".into()), ..metadata() };
    match Library::preview_naming(NamingFrameType::Light, "{target}/{filter}", Some(unsafe_target))
    {
        Err(LibraryError::InvalidField { message, .. }) => {
            assert!(!message.contains("no folder"), "{message:?}");
        }
        other => panic!("an unsafe value must be refused, got {other:?}"),
    }
}

#[tokio::test]
async fn a_fresh_catalog_omits_missing_tokens_after_save_and_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    let sample = NamingMetadata { filter: None, ..metadata() };
    // The default template, with nothing saved: no fallback folder.
    let resolved = library.resolve_naming(NamingFrameType::Light, &sample).await.unwrap();
    assert_eq!(resolved.relative_path, "M42/2026-10-04/light");

    library
        .save_naming_template(NamingFrameType::Light, "{target}_{filter}_{exposure}")
        .await
        .unwrap();
    drop(library);
    let library = open(temp.path()).await;
    let resolved = library.resolve_naming(NamingFrameType::Light, &sample).await.unwrap();
    assert_eq!(resolved.relative_path, "M42_300s");
    assert_eq!(resolved.omitted, ["filter"]);
}

#[tokio::test]
async fn preview_and_destination_resolve_the_same_name() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    let template = "{target}/{filter}_{exposure}";
    let sample = NamingMetadata { filter: Some(" ".into()), ..metadata() };
    library.save_naming_template(NamingFrameType::Light, template).await.unwrap();
    let preview =
        Library::preview_naming(NamingFrameType::Light, template, Some(sample.clone())).unwrap();
    let destination = library.resolve_naming(NamingFrameType::Light, &sample).await.unwrap();
    assert_eq!(preview.relative_path, "M42/300s");
    assert_eq!(preview, destination);
}

/// Templates with no token that name no folder even at every fallback, or
/// whose only folders are separators (`-`, `_`, spaces).
const NO_FOLDER_TEMPLATES: [&str; 13] =
    ["/", "//", "///", " / ", "", "   ", "\t", "-", "_", " - / _ ", "-/_", "--", "_ -"];

#[test]
fn punctuation_inside_a_name_stays_valid() {
    for template in ["-dark-", "_x_", "a - b/_c", "{filter}-"] {
        Library::preview_naming(NamingFrameType::Dark, template, Some(metadata()))
            .unwrap_or_else(|error| panic!("{template:?} must preview: {error:?}"));
    }
}

#[tokio::test]
async fn punctuation_inside_a_name_saves() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    library.save_naming_template(NamingFrameType::Dark, "-dark-").await.unwrap();
}

#[test]
fn a_template_that_never_names_a_folder_fails_preview() {
    for template in NO_FOLDER_TEMPLATES {
        for sample in [None, Some(metadata()), Some(NamingMetadata::default())] {
            let refused = Library::preview_naming(NamingFrameType::Dark, template, sample);
            assert!(
                matches!(refused, Err(LibraryError::InvalidField { .. })),
                "{template:?} must fail preview, got {refused:?}"
            );
        }
    }
}

#[test]
fn a_lone_token_stays_valid_when_only_the_sample_lacks_it() {
    let resolved = Library::preview_naming(NamingFrameType::Dark, "{filter}", None).unwrap();
    assert_eq!(resolved.relative_path, "");
    assert_eq!(resolved.omitted, ["filter"]);
}

#[tokio::test]
async fn a_template_that_never_names_a_folder_fails_save_and_keeps_the_override() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    library.save_naming_template(NamingFrameType::Dark, "{filter}").await.unwrap();
    for template in NO_FOLDER_TEMPLATES {
        let refused = library.save_naming_template(NamingFrameType::Dark, template).await;
        assert!(
            matches!(refused, Err(LibraryError::InvalidField { .. })),
            "{template:?} must fail save, got {refused:?}"
        );
        let dark = library
            .naming_templates()
            .await
            .unwrap()
            .into_iter()
            .find(|t| t.frame_type == NamingFrameType::Dark)
            .unwrap();
        assert_eq!(dark.template, "{filter}", "{template:?} replaced the override");
        assert!(dark.overridden);
    }
}
