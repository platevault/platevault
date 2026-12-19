// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The one pass-through rule for stored JSON (063 FR-029, PR #2428 r8): an
//! edit is a patch over the raw stored text, so every key and value it
//! doesn't touch comes back byte for byte, and an Undo writes the raw
//! before-image back exactly.
#![cfg(unix)]

mod support;

use persistence_library::{patch_stored, Catalog, SettingsAttempt, WORKFLOW_SETTINGS_ID};
use platevault_model::WorkflowSettings;
use proptest::prelude::*;
use serde_json::json;
use sqlx::Connection;
use support::Fixture;

/// Number spellings a value-level rewrite would change.
const NUMBERS: &[&str] = &["1.2300e2", "123.0", "1E2", "-0.0", "0.10", "12345678901234567890"];

fn raw_value() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        prop::sample::select(NUMBERS).prop_map(str::to_owned),
        "[a-z ]{0,6}".prop_map(|text| format!("\"{text}\"")),
        Just("null".to_owned()),
        Just("true".to_owned()),
    ];
    leaf.prop_recursive(2, 8, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..3)
                .prop_map(|items| format!("[ {} ]", items.join(" ,"))),
            prop::collection::vec(("[a-z]{1,4}", inner), 0..3).prop_map(|entries| {
                let body: Vec<_> =
                    entries.iter().map(|(key, value)| format!("\"{key}\" : {value}")).collect();
                format!("{{ {} }}", body.join(",\n  "))
            }),
        ]
    })
}

/// Unknown entries as raw text, keys a newer build added.
fn unknown_entries(prefix: &str) -> impl Strategy<Value = Vec<(String, String)>> {
    let key = proptest::string::string_regex(&format!("{prefix}[a-z]{{1,5}}")).unwrap();
    prop::collection::vec((key, raw_value()), 1..4).prop_map(|mut entries| {
        entries.sort();
        entries.dedup_by(|a, b| a.0 == b.0);
        entries
    })
}

fn entry((key, raw): &(String, String)) -> String {
    format!("\"{key}\":  {raw}")
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Every untouched entry keeps its bytes; a no-op edit keeps the whole text.
    #[test]
    fn patch_keeps_every_untouched_entry_byte_for_byte(
        unknown in unknown_entries("zz"),
        nested in unknown_entries("yy"),
        a in 0u32..4,
        pretty in any::<bool>(),
    ) {
        let sep = if pretty { ",\n    " } else { "," };
        let inner: Vec<_> = nested.iter().map(entry).collect();
        let known = [
            "\"a\": 1".to_owned(),
            format!("\"b\": {{\"c\": \"x\", {}}}", inner.join(sep)),
            "\"list\": [{\"role\": \"r1\", \"v\": 1.50e1}, {\"role\": \"r2\", \"v\": 2}]".to_owned(),
        ];
        let mut all: Vec<String> = known.to_vec();
        all.extend(unknown.iter().map(entry));
        let text = format!("{{\n    {}\n}}\n", all.join(sep));
        let stored: serde_json::Value = serde_json::from_str(&text).unwrap();

        // The writer's view: known keys only, the list reordered.
        let edit = |a: u32| json!({
            "a": a, "b": {"c": "x"},
            "list": [{"role": "r1", "v": 15.0}, {"role": "r2", "v": 2}],
        });
        let same = patch_stored(Some(&text), &edit(1), &[]).unwrap();
        prop_assert_eq!(&same, &text, "a no-op edit keeps the document byte for byte");

        let out = patch_stored(Some(&text), &edit(a), &[]).unwrap();
        let back: serde_json::Value = serde_json::from_str(&out).unwrap();
        let mut expected = stored;
        expected["a"] = json!(a);
        prop_assert_eq!(back, expected);
        for untouched in unknown.iter().chain(&nested) {
            prop_assert!(out.contains(&entry(untouched)), "{} lost from {}", entry(untouched), out);
        }
        prop_assert!(out.contains("{\"role\": \"r1\", \"v\": 1.50e1}"), "{out}");

        // Reordered keyed elements keep their own bytes.
        let swapped = json!({
            "a": 1, "b": {"c": "x"},
            "list": [{"role": "r2", "v": 2}, {"role": "r1", "v": 15.0}],
        });
        let out = patch_stored(Some(&text), &swapped, &[]).unwrap();
        prop_assert!(out.contains("[{\"role\": \"r2\", \"v\": 2}, {\"role\": \"r1\", \"v\": 1.50e1}]"), "{out}");

        // A retired key goes; the others stay as they were.
        let out = patch_stored(Some(&text), &edit(1), &[unknown[0].0.as_str()]).unwrap();
        prop_assert!(!out.contains(&entry(&unknown[0])), "{out}");
        for kept in &unknown[1..] {
            prop_assert!(out.contains(&entry(kept)), "{out}");
        }
        serde_json::from_str::<serde_json::Value>(&out).unwrap();
    }
}

fn workflow_attempt() -> SettingsAttempt {
    SettingsAttempt {
        action: "workflow_settings_save".into(),
        subject_id: Some(WORKFLOW_SETTINGS_ID),
        label: "Workflow settings".into(),
        retry: None,
    }
}

async fn stored(fx: &Fixture) -> String {
    let mut conn =
        sqlx::sqlite::SqliteConnection::connect(&format!("sqlite://{}", fx.db.display()))
            .await
            .unwrap();
    sqlx::query_scalar("SELECT settings FROM workflow_settings WHERE id = 1")
        .fetch_one(&mut conn)
        .await
        .unwrap()
}

async fn store(fx: &Fixture, text: &str) {
    let mut conn =
        sqlx::sqlite::SqliteConnection::connect(&format!("sqlite://{}", fx.db.display()))
            .await
            .unwrap();
    sqlx::query("UPDATE workflow_settings SET settings = ?1 WHERE id = 1")
        .bind(text)
        .execute(&mut conn)
        .await
        .unwrap();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    /// Workflow settings: a save keeps every unknown entry's bytes, a no-op
    /// save keeps the whole document, and the Undo restores it exactly.
    #[test]
    fn workflow_saves_and_undo_pass_unknown_bytes_through(
        unknown in unknown_entries("zz"),
        nested in unknown_entries("yy"),
    ) {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fx = Fixture::new();
            let catalog = Catalog::open(&fx.db).await.unwrap();
            let default = WorkflowSettings::default();
            let mut changed = default.clone();
            changed.calibration.keep_raw_frames = !default.calibration.keep_raw_frames;
            catalog.save_workflow_settings_undoable(0, &changed, &workflow_attempt()).await.unwrap();

            // A newer build's entries, pretty-printed, numbers spelled its way.
            let pretty = serde_json::to_string_pretty(
                &serde_json::from_str::<serde_json::Value>(&stored(&fx).await).unwrap(),
            )
            .unwrap();
            let inner: Vec<_> = nested.iter().map(entry).collect();
            let outer: Vec<_> = unknown.iter().map(entry).collect();
            let text = pretty
                .replacen("\"calibration\": {", &format!("\"calibration\": {{{},", inner.join(",")), 1)
                .trim_end()
                .strip_suffix('}')
                .map(|head| format!("{head},{}\n}}", outer.join(",\n  ")))
                .unwrap();
            store(&fx, &text).await;
            let at = catalog.workflow_settings().await.unwrap().1;

            // No-op save: the bytes stay (r7 F4).
            catalog.save_workflow_settings_undoable(at, &changed, &workflow_attempt()).await.unwrap();
            assert_eq!(stored(&fx).await, text);

            let (_, _, undo) = catalog
                .save_workflow_settings_undoable(at + 1, &default, &workflow_attempt())
                .await
                .unwrap();
            let saved = stored(&fx).await;
            for untouched in unknown.iter().chain(&nested) {
                assert!(saved.contains(&entry(untouched)), "{} lost from {saved}", entry(untouched));
            }
            catalog.undo(&undo.unwrap()).await.unwrap();
            assert_eq!(stored(&fx).await, text, "the Undo restores the raw before-image");
            catalog.close().await.unwrap();
        });
    }
}

/// r7 F3: a first save's Undo leaves a document the previous reader (a plain
/// decode) accepts, and the next save drops the marker.
#[tokio::test]
async fn a_first_save_undo_writes_a_marker_every_reader_accepts() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let default = WorkflowSettings::default();
    let mut changed = default.clone();
    changed.calibration.keep_raw_frames = !default.calibration.keep_raw_frames;
    let (_, _, undo) =
        catalog.save_workflow_settings_undoable(0, &changed, &workflow_attempt()).await.unwrap();
    catalog.undo(&undo.unwrap()).await.unwrap();
    let text = stored(&fx).await;
    let previous: WorkflowSettings = serde_json::from_str(&text).expect("the previous reader");
    assert_eq!(previous, default);
    assert_eq!(catalog.workflow_settings().await.unwrap(), (default.clone(), 2));
    catalog.save_workflow_settings_undoable(2, &changed, &workflow_attempt()).await.unwrap();
    assert!(!stored(&fx).await.contains(persistence_library::ABSENT_KEY));
}

/// r8 break-it: a key held twice is never spliced (the old value is the last
/// one), so the output stays valid JSON; an untouched float stored as an
/// integer keeps its spelling.
#[test]
fn duplicate_keys_and_integer_spelled_floats() {
    use persistence_library::patch_text;
    for (stored, next) in [
        (r#"{"a":{"x":1},"a":[1]}"#, json!({"a": [2]})),
        (r#"{"p":{"a":{"x":1},"a":[1]},"q":1}"#, json!({"p": {"a": [2]}, "q": 1})),
        (r#"{"a":[9],"a":[1,2,3]}"#, json!({"a": [1, 2, 4]})),
        (r#"{"a":"s","a":{"x":1}}"#, json!({"a": {"x": 2}})),
        (
            r#"{"c":[{"role":"x","u":1}],"c":[{"role":"y"},{"role":"x","u":2}]}"#,
            json!({"c": [{"role": "x"}]}),
        ),
    ] {
        let out = patch_text(stored, &next);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&out).unwrap(),
            next,
            "{stored} -> {out}"
        );
    }
    assert_eq!(
        patch_text(r#"{"f":123, "g":1}"#, &json!({"f": 123.0, "g": 2})),
        r#"{"f":123, "g":2}"#
    );
}

/// r8 break-it: the absent marker reads as this build's defaults, whatever
/// values it carries.
#[tokio::test]
async fn the_absent_marker_reads_as_this_builds_defaults() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let default = WorkflowSettings::default();
    let mut changed = default.clone();
    changed.calibration.keep_raw_frames = !default.calibration.keep_raw_frames;
    catalog.save_workflow_settings_undoable(0, &changed, &workflow_attempt()).await.unwrap();
    let mut marker: serde_json::Value = serde_json::from_str(&stored(&fx).await).unwrap();
    marker[persistence_library::ABSENT_KEY] = json!(true);
    store(&fx, &marker.to_string()).await;
    assert_eq!(catalog.workflow_settings().await.unwrap().0, default);
}
