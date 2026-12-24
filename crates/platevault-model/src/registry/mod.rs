// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The typed code registry: values the UI needs and the library owns (ADR
//! 0012). A value lives once, as Rust, and reaches the client through
//! [`exports`], which `library_shell.rs` registers as named constants of the
//! generated bindings. Nothing here is read from a data file.
//!
//! Add an entry by writing the value as a Rust constant in its own module and
//! adding one `(NAME, value)` line to [`exports`].

use serde_json::Value;

use crate::workflow_settings::StorageSettings;

/// Every registry value the bindings export, as `(constant name, value)`.
///
/// A value is serialised with serde, so a struct constant reads back in the
/// shape of its generated type, camelCase fields and renames included.
///
/// # Panics
/// A registry value that cannot serialise to JSON; the unit test below
/// serialises every entry, so this cannot reach a release.
#[must_use]
pub fn exports() -> Vec<(&'static str, Value)> {
    vec![("LOW_SPACE_PERCENT", to_json(&StorageSettings::LOW_SPACE_PERCENT))]
}

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("a registry value serialises to JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow_settings::MoonAvoidance;

    /// The struct-shape spike of astro_plan-ucop7: a struct constant serialises
    /// in the shape of its generated type. `MoonAvoidance` generates as an
    /// object with the band keys `L R G B Ha SII OIII` (SII and OIII are serde
    /// renames of `sii` and `oiii`), each value a `{ distanceDeg, widthDays }`
    /// curve; `to_json` keeps both.
    #[test]
    fn a_struct_constant_serialises_in_the_shape_of_its_generated_type() {
        let value = to_json(&MoonAvoidance::default());
        let bands = value.as_object().unwrap();
        let mut keys: Vec<&str> = bands.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["B", "G", "Ha", "L", "OIII", "R", "SII"]);
        for curve in bands.values() {
            let mut fields: Vec<&str> =
                curve.as_object().unwrap().keys().map(String::as_str).collect();
            fields.sort_unstable();
            assert_eq!(fields, ["distanceDeg", "widthDays"]);
        }
    }

    #[test]
    fn the_low_space_range_exports_its_bounds() {
        let exports = exports();
        let (_, value) = exports.iter().find(|(k, _)| *k == "LOW_SPACE_PERCENT").unwrap();
        assert_eq!(*value, serde_json::json!({ "start": 1, "end": 50 }));
    }

    #[test]
    fn export_names_are_unique() {
        let exports = exports();
        let mut names: Vec<&str> = exports.iter().map(|(k, _)| *k).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), exports.len());
    }
}
