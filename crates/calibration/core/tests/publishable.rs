// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! The crate must stand alone outside its source monorepo: its own name,
//! licence and README, and public docs that cite nothing only that monorepo
//! can resolve.

use std::fs;
use std::path::{Path, PathBuf};

const MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn package_metadata_is_publishable() {
    assert_eq!(env!("CARGO_PKG_NAME"), "calibration-match");
    assert_eq!(env!("CARGO_PKG_LICENSE"), "MPL-2.0");
    assert!(!env!("CARGO_PKG_DESCRIPTION").is_empty(), "description is required by crates.io");
    assert_eq!(calibration_match::CRATE_NAME, env!("CARGO_PKG_NAME"));
}

#[test]
fn readme_and_licence_ship_with_the_crate() {
    let readme = fs::read_to_string(Path::new(MANIFEST_DIR).join("README.md")).unwrap();
    assert!(readme.contains("calibration-match"));
    let licence = fs::read_to_string(Path::new(MANIFEST_DIR).join("LICENSE")).unwrap();
    assert!(licence.contains("Mozilla Public License Version 2.0"));
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// True when a doc line points at the source monorepo: a spec, a spec
/// requirement, task, research or guard id, a user story, an issue number,
/// or the host app's own layers.
fn cites_monorepo(doc: &str) -> bool {
    let lower = doc.to_ascii_lowercase();
    let words = [
        "spec ",
        "specs/",
        "issue",
        "tauri",
        "data-model",
        "invariant 3",
        "inbox",
        "contract",
        "settings",
        "matching_settings_revision",
        "candidateevidence",
    ];
    if words.iter().any(|w| lower.contains(w)) {
        return true;
    }
    let digit_at = |i: usize| doc.as_bytes().get(i).is_some_and(u8::is_ascii_digit);
    doc.char_indices().any(|(i, _)| {
        let rest = &doc[i..];
        let word_start = !doc[..i].chars().next_back().is_some_and(char::is_alphanumeric);
        (rest.starts_with("FR-") && digit_at(i + 3))
            || (rest.starts_with('#') && digit_at(i + 1))
            || (rest.starts_with("R-") && digit_at(i + 2))
            || (word_start && short_id(rest))
    })
}

/// An uppercase id such as `T201`, `US4` or `E5`: one or two capitals, then
/// digits, then the end of the word.
fn short_id(rest: &str) -> bool {
    let caps = rest.chars().take_while(char::is_ascii_uppercase).count();
    if !(1..=2).contains(&caps) {
        return false;
    }
    let tail = &rest[caps..];
    let digits = tail.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && !tail[digits..].chars().next().is_some_and(char::is_alphanumeric)
}

#[test]
fn public_docs_cite_no_monorepo_specs() {
    let mut files = Vec::new();
    rust_files(&Path::new(MANIFEST_DIR).join("src"), &mut files);
    let mut hits = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        for (n, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            let doc = trimmed.strip_prefix("//!").or_else(|| trimmed.strip_prefix("///"));
            if doc.is_some_and(cites_monorepo) {
                hits.push(format!("{}:{}: {}", file.display(), n + 1, trimmed));
            }
        }
    }
    assert!(hits.is_empty(), "public docs cite monorepo specs:\n{}", hits.join("\n"));
}

#[test]
fn sources_carry_the_crate_licence() {
    let mut files = Vec::new();
    // Only what `cargo package` ships: never `target/` or `OUT_DIR`.
    for dir in ["src", "tests"] {
        rust_files(&Path::new(MANIFEST_DIR).join(dir), &mut files);
    }
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("SPDX-License-Identifier: MPL-2.0"),
            "{} lacks the MPL-2.0 SPDX header",
            file.display()
        );
    }
}
