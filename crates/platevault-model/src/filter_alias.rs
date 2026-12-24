// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Built-in filters and the FITS FILTER spellings each one stands for
//! (F-33, owner design note 2026-12-23). L, R, G, B, Ha, SII and OIII ship
//! with aliases seeded from WBPP's filter-name rules, so a session whose
//! header says LUM counts toward an L goal and matches a rig's L filter.
//! A value that no built-in claims is compared exactly, as before: a user's
//! own filter keeps its own name and FILTER values.

use crate::comparison_key;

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

#[cfg(test)]
mod tests {
    use super::{built_in_filter, same_filter, BUILT_IN_FILTERS};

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
