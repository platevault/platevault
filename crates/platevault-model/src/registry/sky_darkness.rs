// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Site sky darkness (spec 063 FR-044a, contract `plan-criteria-ipc.md` v5,
//! "Bortle classes"): the nine Bortle classes with their SQM ranges, the
//! assumed class and the SQM override range. Exported as `BORTLE_CLASSES`,
//! `ASSUMED_BORTLE_CLASS` and `SQM_OVERRIDE_RANGE`. The UI holds no copy.
//! Sources: `docs/research/bortle-sqm-sources.md`.

use serde::Serialize;

/// The class a site reads when it sets neither a class nor an override, and
/// the default of the library's `assumedBortleClass` setting.
pub const ASSUMED_BORTLE_CLASS: u8 = 5;

/// A range of SQM values (magnitudes per square arcsecond).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "wire", derive(specta::Type))]
pub struct SqmRange {
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub min: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub max: f64,
}

/// The SQM a site may enter as a measured override, both bounds valid.
pub const SQM_OVERRIDE_RANGE: SqmRange = SqmRange { min: 16.0, max: 22.5 };

/// One Bortle class. `sqm_min` is `None` for classes 8 and 9, which read
/// "below 18.0": the sources give them one range.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type))]
pub struct BortleClass {
    pub class: u8,
    /// i18n key of the one-line name (Bortle's, Sky & Telescope, Feb 2001).
    pub label_key: &'static str,
    /// i18n key of the one-line hint.
    pub hint_key: &'static str,
    pub sqm_min: Option<f64>,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub sqm_max: f64,
    /// What a site of this class reads as its SQM. Class 5 is the owner's 20.0.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub representative_sqm: f64,
}

const fn class(
    class: u8,
    label_key: &'static str,
    hint_key: &'static str,
    sqm_min: Option<f64>,
    sqm_max: f64,
    representative_sqm: f64,
) -> BortleClass {
    BortleClass { class, label_key, hint_key, sqm_min, sqm_max, representative_sqm }
}

/// The nine classes in class order (contract v5, "Bortle classes").
pub const BORTLE_CLASSES: [BortleClass; 9] = [
    class(1, "bortle.1.label", "bortle.1.hint", Some(21.75), 22.0, 21.9),
    class(2, "bortle.2.label", "bortle.2.hint", Some(21.6), 21.75, 21.7),
    class(3, "bortle.3.label", "bortle.3.hint", Some(21.3), 21.6, 21.45),
    class(4, "bortle.4.label", "bortle.4.hint", Some(20.3), 21.3, 20.8),
    class(5, "bortle.5.label", "bortle.5.hint", Some(19.25), 20.3, 20.0),
    class(6, "bortle.6.label", "bortle.6.hint", Some(18.5), 19.25, 18.9),
    class(7, "bortle.7.label", "bortle.7.hint", Some(18.0), 18.5, 18.25),
    class(8, "bortle.8.label", "bortle.8.hint", None, 18.0, 17.5),
    class(9, "bortle.9.label", "bortle.9.hint", None, 18.0, 16.5),
];

/// The representative SQM of `class`. A class outside 1 to 9 reads as the
/// nearest class: storage refuses one, so this only guards a bad setting.
#[must_use]
pub fn representative_sqm(class: u8) -> f64 {
    BORTLE_CLASSES[usize::from(class.clamp(1, 9)) - 1].representative_sqm
}

#[cfg(test)]
mod tests {
    use super::{representative_sqm, ASSUMED_BORTLE_CLASS, BORTLE_CLASSES};

    #[test]
    fn table_is_in_class_order_with_ranges_that_meet_and_representatives_inside() {
        for (i, c) in BORTLE_CLASSES.iter().enumerate() {
            assert_eq!(usize::from(c.class), i + 1);
            let min = c.sqm_min.unwrap_or(f64::NEG_INFINITY);
            assert!(
                (min..=c.sqm_max).contains(&c.representative_sqm),
                "class {}: {} outside {min}..{}",
                c.class,
                c.representative_sqm,
                c.sqm_max
            );
        }
        // Brighter class k+1 starts where class k ends, from class 1 to 8;
        // class 9 shares class 8's range.
        for pair in BORTLE_CLASSES[..8].windows(2) {
            assert_eq!(pair[0].sqm_min, Some(pair[1].sqm_max), "class {}", pair[1].class);
        }
        assert_eq!(BORTLE_CLASSES[7].sqm_max, BORTLE_CLASSES[8].sqm_max);
        assert_eq!(representative_sqm(ASSUMED_BORTLE_CLASS), 20.0);
    }
}
