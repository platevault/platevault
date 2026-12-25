// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Built-in filters and the FITS FILTER spellings each one stands for
//! (F-33, owner design note 2026-12-23). L, R, G, B, Ha, SII and OIII ship
//! with aliases seeded from WBPP's filter-name rules, so a session whose
//! header says LUM counts toward an L goal and matches a rig's L filter.
//! A value that no built-in claims is compared exactly, as before: a user's
//! own filter keeps its own name and FILTER values.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{comparison_key, LibraryError, MAX_FILTER_NAME_CHARS};

/// Each built-in filter's name and its aliases, as comparison keys
/// (trimmed, NFC, lowercase). No alias appears twice.
const BUILT_IN_FILTERS: &[(&str, &[&str])] = &[
    ("L", &["l", "lum", "luminance", "clear"]),
    ("R", &["r", "red"]),
    ("G", &["g", "green"]),
    ("B", &["b", "blue"]),
    ("Ha", &["ha", "h-alpha", "halpha", "h", "h-a", "hydrogen alpha"]),
    ("SII", &["sii", "s2", "s-ii", "s"]),
    ("OIII", &["oiii", "o3", "o-iii", "o"]),
];

/// The built-in filter a FILTER value names, by its aliases; `None` for a
/// value no built-in claims.
#[must_use]
pub fn built_in_filter(value: &str) -> Option<&'static str> {
    let key = comparison_key(value);
    BUILT_IN_FILTERS
        .iter()
        .find(|(_, aliases)| aliases.contains(&key.as_str()))
        .map(|(name, _)| *name)
}

/// Whether two FILTER values name the same filter: the same text compared
/// trimmed, NFC and case-insensitively, or aliases of one built-in filter.
#[must_use]
pub fn same_filter(a: &str, b: &str) -> bool {
    let key = comparison_key(a);
    if key.is_empty() {
        return false;
    }
    key == comparison_key(b)
        || built_in_filter(a).is_some_and(|name| built_in_filter(b) == Some(name))
}

/// The built-in filter names, in display order.
pub fn built_in_filter_names() -> impl Iterator<Item = &'static str> {
    BUILT_IN_FILTERS.iter().map(|(name, _)| *name)
}

/// The aliases a built-in ships with, as comparison keys; empty for a name
/// that is not built in.
#[must_use]
pub fn seeded_aliases(name: &str) -> &'static [&'static str] {
    BUILT_IN_FILTERS.iter().find(|(built_in, _)| *built_in == name).map_or(&[], |(_, a)| a)
}

/// A built-in filter as Settings shows it: the aliases it ships with (kept,
/// never edited) and the user's own (added, edited and removed by the user,
/// and cleared by a reset).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct BuiltInFilter {
    pub name: String,
    pub seeded_aliases: Vec<String>,
    pub user_aliases: Vec<String>,
}

/// The user's own aliases of built-in filters, read from the catalog. A
/// FILTER value that a built-in's own alias or one of these names is that
/// built-in.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FilterAliases {
    by_key: HashMap<String, &'static str>,
}

impl FilterAliases {
    /// From `(alias, built-in name)` rows; a row naming no built-in is dropped.
    pub fn new<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let by_key = rows
            .into_iter()
            .filter_map(|(alias, name)| {
                let built_in = built_in_filter_names().find(|n| *n == name)?;
                Some((comparison_key(alias), built_in))
            })
            .collect();
        Self { by_key }
    }

    /// The built-in filter a value names, by seeded or user alias.
    #[must_use]
    pub fn built_in(&self, value: &str) -> Option<&'static str> {
        built_in_filter(value).or_else(|| self.by_key.get(&comparison_key(value)).copied())
    }

    /// The built-in filter a value names as one of the user's own aliases.
    #[must_use]
    pub fn user_alias(&self, value: &str) -> Option<&'static str> {
        self.by_key.get(&comparison_key(value)).copied()
    }

    /// As [`same_filter`], also counting the user's aliases.
    #[must_use]
    pub fn same(&self, a: &str, b: &str) -> bool {
        let key = comparison_key(a);
        if key.is_empty() {
            return false;
        }
        key == comparison_key(b)
            || self.built_in(a).is_some_and(|name| self.built_in(b) == Some(name))
    }
}

/// A user alias as saved: trimmed, not blank and at most
/// [`MAX_FILTER_NAME_CHARS`] characters.
///
/// # Errors
/// `InvalidInput` naming `alias` when blank or too long.
pub fn checked_alias(alias: &str) -> Result<String, LibraryError> {
    let alias = alias.trim();
    if alias.is_empty() {
        return Err(LibraryError::invalid_field("alias", "an alias is blank"));
    }
    if alias.chars().count() > MAX_FILTER_NAME_CHARS {
        return Err(LibraryError::invalid_field(
            "alias",
            format!("an alias is at most {MAX_FILTER_NAME_CHARS} characters"),
        ));
    }
    Ok(alias.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{built_in_filter, checked_alias, same_filter, FilterAliases, BUILT_IN_FILTERS};

    #[test]
    fn a_users_alias_joins_its_built_in_and_no_other_filter() {
        let own = FilterAliases::new([("Lumi 2", "L"), ("Nothing", "nope")]);
        assert!(own.same("lumi 2", "L") && own.same("LUM", "Lumi 2"));
        assert!(!own.same("Lumi 2", "R") && !own.same("Nothing", "L"));
        assert!(!same_filter("Lumi 2", "L"), "the shared table knows no user alias");
    }

    #[test]
    fn an_alias_is_trimmed_and_capped() {
        assert_eq!(checked_alias("  Lumi 2 ").unwrap(), "Lumi 2");
        assert!(checked_alias("  ").is_err() && checked_alias(&"x".repeat(25)).is_err());
        assert!(checked_alias(&"x".repeat(24)).is_ok());
    }

    #[test]
    fn every_alias_names_one_built_in_and_each_built_in_names_itself() {
        let mut seen = std::collections::HashSet::new();
        for (name, aliases) in BUILT_IN_FILTERS {
            assert_eq!(built_in_filter(name), Some(*name));
            for alias in *aliases {
                assert!(seen.insert(*alias), "{alias} is listed twice");
            }
        }
    }

    #[test]
    fn aliases_join_and_unknown_values_stay_exact() {
        assert!(same_filter("LUM", "L") && same_filter(" Luminance ", "lum"));
        assert!(same_filter("H-alpha", "Ha") && same_filter("O3", "OIII"));
        assert!(!same_filter("L", "R") && !same_filter("", ""));
        assert!(same_filter("Ha 3nm", "HA 3NM") && !same_filter("Ha 3nm", "Ha"));
    }
}
