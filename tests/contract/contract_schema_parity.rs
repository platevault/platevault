// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

mod spec062_portable_contracts;

use std::{collections::BTreeSet, fs, path::PathBuf};

use contracts_core::{ErrorSeverity, OperationEventType, OperationStatus, ResponseStatus};
use serde_json::Value;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("contract test package should live under tests/contract")
        .to_path_buf()
}

fn envelope_schema() -> Value {
    let path = repo_root().join("packages/contracts/schemas/envelope.schema.json");
    let contents = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("failed to read envelope schema at {}: {error}", path.display());
    });

    serde_json::from_str(&contents).expect("envelope schema should be valid JSON")
}

fn generated_typescript() -> String {
    let path = repo_root().join("packages/contracts/src/generated/envelope.d.ts");
    fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "failed to read generated TypeScript declarations at {}: {error}; run pnpm --filter @astro-plan/contracts build",
            path.display()
        );
    })
}

fn enum_values(schema: &Value, definition_name: &str) -> BTreeSet<String> {
    schema["$defs"][definition_name]["enum"]
        .as_array()
        .unwrap_or_else(|| panic!("{definition_name} should define enum values"))
        .iter()
        .map(|value| {
            value
                .as_str()
                .unwrap_or_else(|| panic!("{definition_name} enum values should be strings"))
                .to_owned()
        })
        .collect()
}

fn serialized_values<T: serde::Serialize>(values: &[T]) -> BTreeSet<String> {
    values
        .iter()
        .map(|value| {
            serde_json::to_value(value)
                .expect("contract enum should serialize")
                .as_str()
                .expect("contract enum should serialize to a string")
                .to_owned()
        })
        .collect()
}

#[test]
fn rust_enum_serialization_matches_json_schema_enums() {
    let schema = envelope_schema();

    assert_eq!(
        enum_values(&schema, "ErrorSeverity"),
        serialized_values(&[
            ErrorSeverity::Info,
            ErrorSeverity::Warning,
            ErrorSeverity::Blocking,
            ErrorSeverity::Fatal,
        ])
    );
    assert_eq!(
        enum_values(&schema, "OperationStatus"),
        serialized_values(&[
            OperationStatus::Queued,
            OperationStatus::Running,
            OperationStatus::Cancelling,
            OperationStatus::Cancelled,
            OperationStatus::Completed,
            OperationStatus::Failed,
        ])
    );
    assert_eq!(
        enum_values(&schema, "OperationEventType"),
        serialized_values(&[
            OperationEventType::Progress,
            OperationEventType::DiscoveredItemBatch,
            OperationEventType::ExtractedMetadataBatch,
            OperationEventType::FailedFileBatch,
            OperationEventType::CandidateBatch,
            OperationEventType::ObservedArtifactBatch,
            OperationEventType::ItemStarted,
            OperationEventType::ItemApplied,
            OperationEventType::ItemFailed,
            OperationEventType::Warning,
            OperationEventType::Completed,
            OperationEventType::Failed,
            OperationEventType::Custom,
        ])
    );
    assert_eq!(
        BTreeSet::from(["ok".to_owned(), "error".to_owned()]),
        serialized_values(&[ResponseStatus::Ok, ResponseStatus::Error])
    );
}

#[test]
fn generated_typescript_exposes_schema_contract_names() {
    let declarations = generated_typescript();

    for expected in [
        "export interface RequestEnvelope",
        "export interface OkResponseEnvelope",
        "export interface ErrorResponseEnvelope",
        "export interface OperationHandle",
        "export interface OperationEvent",
        "export interface ContractError",
        "export type ErrorSeverity = \"info\" | \"warning\" | \"blocking\" | \"fatal\";",
        "export type OperationStatus = \"queued\" | \"running\" | \"cancelling\" | \"cancelled\" | \"completed\" | \"failed\";",
    ] {
        assert!(
            declarations.contains(expected),
            "generated TypeScript declaration missing expected fragment: {expected}"
        );
    }
}

/// Spec 006 T001 copied its two contracts into `packages/contracts/schemas/` as
/// build-time mirrors, which makes the spec file and the mirror two records of
/// one contract with nothing holding them together. They came apart: pagination
/// (`limit`, `offset`, `hasMore`) was added to the mirror and to three Rust
/// crates, and the spec copy never got it (`astro-plan-9aq6`).
///
/// Compares parsed JSON, so formatting and key order are free to differ.
#[test]
fn spec_contracts_match_their_packages_contracts_mirrors() {
    let root = repo_root();

    for stem in ["inventory.list", "inventory.session.review"] {
        let spec_path =
            root.join(format!("specs/006-inventory-library-lifecycle/contracts/{stem}.json"));
        let mirror_path = root.join(format!("packages/contracts/schemas/{stem}.schema.json"));

        let spec: Value = serde_json::from_str(
            &fs::read_to_string(&spec_path)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", spec_path.display())),
        )
        .unwrap_or_else(|error| panic!("{} is not valid JSON: {error}", spec_path.display()));

        let mirror: Value =
            serde_json::from_str(&fs::read_to_string(&mirror_path).unwrap_or_else(|error| {
                panic!("failed to read {}: {error}", mirror_path.display())
            }))
            .unwrap_or_else(|error| panic!("{} is not valid JSON: {error}", mirror_path.display()));

        let mut differences = Vec::new();
        collect_json_differences(&spec, &mirror, "", &mut differences);

        assert!(
            differences.is_empty(),
            "{stem}: the spec contract and its packages/contracts mirror disagree at \
             {} location(s):\n{}\n\nThe mirror is what tests/contract validates and what the \
             TypeScript declarations are generated from, so port the change into {} rather \
             than reverting the mirror.",
            differences.len(),
            differences.join("\n"),
            spec_path.display()
        );
    }
}

/// Records the JSON pointers at which `spec` and `mirror` disagree.
///
/// Whole-value equality is enough to fail the assertion but not to act on it:
/// these contracts are ~6 KB each, and printing both sides buries a
/// three-field difference. Recurses into objects so the message names the
/// pointer, and stops at the first differing scalar or array.
fn collect_json_differences(spec: &Value, mirror: &Value, at: &str, out: &mut Vec<String>) {
    let here = if at.is_empty() { "(root)".to_owned() } else { at.to_owned() };

    match (spec, mirror) {
        (Value::Object(spec_map), Value::Object(mirror_map)) => {
            for (key, spec_value) in spec_map {
                match mirror_map.get(key) {
                    Some(mirror_value) => {
                        collect_json_differences(
                            spec_value,
                            mirror_value,
                            &format!("{at}/{key}"),
                            out,
                        );
                    }
                    None => out.push(format!("  {at}/{key}: in the spec copy only")),
                }
            }
            for key in mirror_map.keys().filter(|key| !spec_map.contains_key(*key)) {
                out.push(format!("  {at}/{key}: in the mirror only"));
            }
        }
        _ if spec != mirror => out.push(format!("  {here}: values differ")),
        _ => {}
    }
}
