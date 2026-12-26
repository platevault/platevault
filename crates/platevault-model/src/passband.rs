// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Filter passbands (spec 047 FR-010a to FR-010d, D-W183): the only filter
//! input of the Moon and sky model. A filter is a list of top-hat passbands,
//! each a centre and a full width at half maximum. No filter class, name or
//! product id reaches the model.
//!
//! The standard lines, widths, named passbands and standard filters are typed
//! constants exported to TypeScript through [`crate::registry::exports`]
//! (ADR 0012). Values follow `specs/047-targets-planner-moon-filters/data-model.md`
//! ("Filter passbands").

use serde::{Deserialize, Serialize};

use crate::LibraryError;

/// A passband centre accepted from the user, in nm (FR-010c).
pub const PASSBAND_CENTRE_MIN_NM: f64 = 300.0;
/// See [`PASSBAND_CENTRE_MIN_NM`].
pub const PASSBAND_CENTRE_MAX_NM: f64 = 1100.0;
/// A passband width accepted from the user, in nm (FR-010c).
pub const PASSBAND_FWHM_MIN_NM: f64 = 0.5;
/// See [`PASSBAND_FWHM_MIN_NM`].
pub const PASSBAND_FWHM_MAX_NM: f64 = 400.0;
/// Passbands per filter (FR-010a).
pub const MAX_PASSBANDS: usize = 8;
/// A centre outside this range saves and shows "model estimate": the Moon and
/// sky tables are tuned inside it (FR-010c).
pub const MODEL_TUNED_CENTRE_MIN_NM: f64 = 400.0;
/// See [`MODEL_TUNED_CENTRE_MIN_NM`].
pub const MODEL_TUNED_CENTRE_MAX_NM: f64 = 750.0;

/// A passband centre within this of a standard line reads as that line.
const LINE_MATCH_NM: f64 = 0.05;

/// One top-hat passband, in nm. Stored on the filter record as JSON.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Passband {
    // Required: rendered `number`, not specta's `number | null` for `f64`.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub centre_nm: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub fwhm_nm: f64,
}

/// A passband entered as minimum and maximum edges. It converts to a
/// [`Passband`] on input and is never stored (FR-010a).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PassbandEdges {
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub min_nm: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub max_nm: f64,
}

impl PassbandEdges {
    /// The passband between the edges: centre (min + max) / 2, FWHM max - min.
    /// `index` names the entry in a failure's field path.
    ///
    /// # Errors
    /// `InvalidInput` naming `passbands.<index>.minNm` for a non-finite
    /// minimum and `passbands.<index>.maxNm` for a non-finite maximum or one
    /// not above the minimum. It does not check the ranges: run
    /// [`validate_passbands`] on the result.
    pub fn to_passband(self, index: usize) -> Result<Passband, LibraryError> {
        if !self.min_nm.is_finite() {
            return Err(field_error(index, "minNm", "is not a finite number"));
        }
        if !self.max_nm.is_finite() || self.max_nm <= self.min_nm {
            return Err(field_error(index, "maxNm", "is not a finite number above minNm"));
        }
        Ok(Passband {
            centre_nm: f64::midpoint(self.min_nm, self.max_nm),
            fwhm_nm: self.max_nm - self.min_nm,
        })
    }
}

impl Passband {
    /// The lower edge in nm.
    #[must_use]
    pub fn min_nm(&self) -> f64 {
        self.centre_nm - self.fwhm_nm / 2.0
    }

    /// The upper edge in nm.
    #[must_use]
    pub fn max_nm(&self) -> f64 {
        self.centre_nm + self.fwhm_nm / 2.0
    }

    /// Short display name for the summary line (FR-010d): a named broadband
    /// passband reads "L 400 to 700 nm", a standard line at a width reads
    /// "Ha 7 nm", any other passband "<centre> nm, <width> nm wide".
    #[must_use]
    pub fn display_name(&self) -> String {
        if let Some(named) = NAMED_PASSBANDS.iter().find(|n| n.passband == *self) {
            if named.broadband {
                return format!("{} {} to {} nm", named.name, self.min_nm(), self.max_nm());
            }
            return format!("{} {} nm", named.name, self.fwhm_nm);
        }
        match STANDARD_LINES
            .iter()
            .find(|line| (line.centre_nm - self.centre_nm).abs() < LINE_MATCH_NM)
        {
            Some(line) => format!("{} {} nm", line.name, self.fwhm_nm),
            None => format!("{} nm, {} nm wide", self.centre_nm, self.fwhm_nm),
        }
    }
}

/// The read-only summary of a filter: its passbands' display names joined by
/// " + ", for example "Ha 7 nm + OIII 7 nm" (FR-010d).
#[must_use]
pub fn passband_summary(passbands: &[Passband]) -> String {
    passbands.iter().map(Passband::display_name).collect::<Vec<_>>().join(" + ")
}

/// Two passbands of one filter that overlap. Not an error: they merge for the
/// calculation (FR-010c).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PassbandOverlap {
    pub first: usize,
    pub second: usize,
}

fn field_error(index: usize, field: &str, what: &str) -> LibraryError {
    let path = format!("passbands.{index}.{field}");
    LibraryError::invalid_field(&path, format!("{path} {what}"))
}

/// The one passband validation (FR-010c): 1 to [`MAX_PASSBANDS`] passbands,
/// each centre finite and inside 300 to 1100 nm, each FWHM finite and inside
/// 0.5 to 400 nm. These are the only ranges; there is no rule on the edges.
/// Returns the overlapping pairs as a warning value.
///
/// # Errors
/// `InvalidInput` naming `passbands`, `passbands.<i>.centreNm` or
/// `passbands.<i>.fwhmNm`.
pub fn validate_passbands(passbands: &[Passband]) -> Result<Vec<PassbandOverlap>, LibraryError> {
    if passbands.is_empty() || passbands.len() > MAX_PASSBANDS {
        return Err(LibraryError::invalid_field(
            "passbands",
            format!("passbands needs 1 to {MAX_PASSBANDS} passbands, got {}", passbands.len()),
        ));
    }
    for (i, p) in passbands.iter().enumerate() {
        if !(PASSBAND_CENTRE_MIN_NM..=PASSBAND_CENTRE_MAX_NM).contains(&p.centre_nm) {
            return Err(field_error(
                i,
                "centreNm",
                &format!(
                    "{} is not a finite wavelength from {PASSBAND_CENTRE_MIN_NM} to \
                     {PASSBAND_CENTRE_MAX_NM} nm",
                    p.centre_nm
                ),
            ));
        }
        if !(PASSBAND_FWHM_MIN_NM..=PASSBAND_FWHM_MAX_NM).contains(&p.fwhm_nm) {
            return Err(field_error(
                i,
                "fwhmNm",
                &format!(
                    "{} is not a finite width from {PASSBAND_FWHM_MIN_NM} to \
                     {PASSBAND_FWHM_MAX_NM} nm",
                    p.fwhm_nm
                ),
            ));
        }
    }
    let mut overlaps = Vec::new();
    for (i, a) in passbands.iter().enumerate() {
        for (j, b) in passbands.iter().enumerate().skip(i + 1) {
            if a.min_nm() < b.max_nm() && b.min_nm() < a.max_nm() {
                overlaps.push(PassbandOverlap { first: i, second: j });
            }
        }
    }
    Ok(overlaps)
}

// ---------------------------------------------------------------------------
// Registry constants
// ---------------------------------------------------------------------------

/// A standard emission or airglow line (FR-010b(a)).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type))]
pub struct StandardLine {
    pub id: &'static str,
    /// Display name: "Ha", "OIII".
    pub name: &'static str,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub centre_nm: f64,
}

const fn line(id: &'static str, name: &'static str, centre_nm: f64) -> StandardLine {
    StandardLine { id, name, centre_nm }
}

/// The standard lines (spec 047 FR-010b(a)); 672.4 is the SII doublet centre.
pub const STANDARD_LINES: [StandardLine; 13] = [
    line("HEII_468_6", "HeII", 468.6),
    line("HBETA_486_1", "Hβ", 486.1),
    line("OIII_495_9", "OIII", 495.9),
    line("OIII_500_7", "OIII", 500.7),
    line("NAD_589_3", "Na D", 589.3),
    line("OI_630_0", "OI", 630.0),
    line("NII_654_8", "NII", 654.8),
    line("HA_656_3", "Ha", 656.3),
    line("NII_658_4", "NII", 658.4),
    line("SII_671_6", "SII", 671.6),
    line("SII_672_4", "SII", 672.4),
    line("SII_673_1", "SII", 673.1),
    line("ARIII_713_6", "ArIII", 713.6),
];

/// The standard widths (FWHM, nm; spec 047 FR-010b(b), owner ruling
/// 2026-12-24).
pub const STANDARD_WIDTHS_NM: [f64; 12] =
    [3.0, 4.0, 5.0, 6.0, 7.0, 8.5, 10.0, 12.0, 15.0, 18.0, 24.0, 35.0];

/// A named single passband (FR-010b(c)). `verified` is false for every row:
/// no maker publishes edges for them, so they are conventions.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type))]
pub struct NamedPassband {
    pub id: &'static str,
    /// Display name: "L", "Ha".
    pub name: &'static str,
    pub passband: Passband,
    /// Shown as edges ("L 400 to 700 nm") rather than as a width.
    pub broadband: bool,
    pub verified: bool,
}

const fn pb(centre_nm: f64, fwhm_nm: f64) -> Passband {
    Passband { centre_nm, fwhm_nm }
}

const fn named(
    id: &'static str,
    name: &'static str,
    passband: Passband,
    broadband: bool,
) -> NamedPassband {
    NamedPassband { id, name, passband, broadband, verified: false }
}

pub const L: Passband = pb(550.0, 300.0);
pub const R: Passband = pb(645.0, 110.0);
pub const G: Passband = pb(545.0, 90.0);
pub const B: Passband = pb(450.0, 100.0);
pub const HA: Passband = pb(656.3, 7.0);
pub const SII: Passband = pb(672.4, 7.0);
pub const OIII: Passband = pb(500.7, 7.0);

/// The named passband of `band`. No wildcard arm: a new `Band` fails to
/// compile here until it has one.
#[must_use]
pub const fn band_passband(band: crate::Band) -> Passband {
    match band {
        crate::Band::L => L,
        crate::Band::R => R,
        crate::Band::G => G,
        crate::Band::B => B,
        crate::Band::Ha => HA,
        crate::Band::Sii => SII,
        crate::Band::Oiii => OIII,
    }
}

/// The named passbands of `bands`, one per distinct band in [`crate::Band`]
/// order: the FR-010c migration of a filter that has bands and no passbands.
#[must_use]
pub fn legacy_passbands(bands: &[crate::Band]) -> Vec<Passband> {
    let mut sorted = bands.to_vec();
    sorted.sort();
    sorted.dedup();
    sorted.into_iter().map(band_passband).collect()
}

/// A passband edge within this of a broadband window edge is that window.
const WINDOW_EDGE_NM: f64 = 0.5;

/// The seven fixed bands of a filter, derived from its passbands (FR-010c),
/// in [`crate::Band`] order and possibly empty (`Hβ`, `ArIII`).
///
/// A passband whose edges are those of the L, R, G or B window gives that
/// band alone. Any other passband gives Ha when it contains 656.3 nm, SII for
/// 671.6 or 673.1 nm, OIII for 495.9 or 500.7 nm.
// shortcut: a broadband window matches by edges within 0.5 nm and then gives no
// line band, so L (which contains Ha) migrates to [L] and not [L, Ha]; upgrade
// if a wide custom passband should also count for the lines it covers.
#[must_use]
pub fn derive_bands(passbands: &[Passband]) -> Vec<crate::Band> {
    use crate::Band;
    let mut bands = std::collections::BTreeSet::new();
    for p in passbands {
        let window = [Band::L, Band::R, Band::G, Band::B].into_iter().find(|b| {
            let w = band_passband(*b);
            (p.min_nm() - w.min_nm()).abs() <= WINDOW_EDGE_NM
                && (p.max_nm() - w.max_nm()).abs() <= WINDOW_EDGE_NM
        });
        if let Some(band) = window {
            bands.insert(band);
            continue;
        }
        let contains = |nm: f64| p.min_nm() <= nm && nm <= p.max_nm();
        for (band, lines) in [
            (Band::Ha, &[656.3][..]),
            (Band::Sii, &[671.6, 673.1][..]),
            (Band::Oiii, &[495.9, 500.7][..]),
        ] {
            if lines.iter().any(|nm| contains(*nm)) {
                bands.insert(band);
            }
        }
    }
    bands.into_iter().collect()
}

/// The seven named passbands (spec 047 data-model, "Named passbands").
pub const NAMED_PASSBANDS: [NamedPassband; 7] = [
    named("L", "L", L, true),
    named("R", "R", R, true),
    named("G", "G", G, true),
    named("B", "B", B, true),
    named("HA", "Ha", HA, false),
    named("SII", "SII", SII, false),
    named("OIII", "OIII", OIII, false),
];

/// A standard multi-band filter (FR-010b(d)). `aliases` are FITS FILTER
/// comparison keys (trimmed, NFC, lowercase) that pre-select the constant in
/// the unknown-filter dialog. They are data for a UI step and never a model
/// input.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type))]
pub struct StandardFilter {
    pub id: &'static str,
    pub name: &'static str,
    pub passbands: &'static [Passband],
    pub aliases: &'static [&'static str],
    /// True only for a width read on the maker's page and a centre at or
    /// better than nominal.
    pub verified: bool,
}

/// The standard filters (spec 047 data-model, "Standard filters"). Products
/// with no published width or edges ship no constant.
pub const STANDARD_FILTERS: [StandardFilter; 7] = [
    StandardFilter {
        id: "L_EXTREME",
        name: "L-eXtreme",
        passbands: &[pb(656.3, 7.0), pb(500.7, 7.0)],
        aliases: &["l-extreme", "lextreme", "l extreme"],
        verified: true,
    },
    StandardFilter {
        id: "L_ULTIMATE",
        name: "L-Ultimate",
        passbands: &[pb(656.3, 3.0), pb(500.7, 3.0)],
        aliases: &["l-ultimate", "lultimate", "l ultimate"],
        verified: false,
    },
    StandardFilter {
        id: "L_ENHANCE",
        name: "L-eNhance",
        passbands: &[pb(656.3, 10.0), pb(500.7, 24.0), pb(486.1, 24.0)],
        aliases: &["l-enhance", "lenhance", "l enhance"],
        verified: false,
    },
    StandardFilter {
        id: "ALP_T_5",
        name: "ALP-T 5 nm",
        passbands: &[pb(656.3, 5.0), pb(500.7, 5.0)],
        aliases: &["alp-t", "alpt", "alp-t 5nm", "alp-t 5 nm"],
        verified: false,
    },
    StandardFilter {
        id: "ALP_T_3",
        name: "ALP-T 3 nm",
        passbands: &[pb(656.3, 3.0), pb(500.7, 3.0)],
        aliases: &["alp-t 3nm", "alp-t 3 nm"],
        verified: true,
    },
    StandardFilter {
        id: "DUO_BAND",
        name: "Duo-band",
        passbands: &[pb(656.3, 15.0), pb(500.7, 35.0)],
        aliases: &["duo-band", "duoband", "duo band"],
        verified: true,
    },
    StandardFilter {
        id: "TRIAD",
        name: "Triad Ultra",
        passbands: &[pb(486.1, 5.0), pb(500.7, 4.0), pb(656.3, 4.0), pb(672.4, 4.0)],
        aliases: &["triad", "triad ultra", "triad-ultra"],
        verified: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn invalid_field(result: Result<impl std::fmt::Debug, LibraryError>) -> String {
        match result.expect_err("must be rejected") {
            LibraryError::InvalidField { field, message } => format!("{field}: {message}"),
            other => panic!("not InvalidField: {other:?}"),
        }
    }

    #[test]
    fn centre_and_fwhm_ranges_are_inclusive_and_name_the_field() {
        for (centre, fwhm) in [(300.0, 400.0), (1100.0, 0.5), (656.3, 7.0)] {
            assert!(validate_passbands(&[pb(centre, fwhm)]).is_ok(), "{centre}/{fwhm}");
        }
        for (centre, field) in [(299.9, "centreNm"), (1100.1, "centreNm"), (f64::NAN, "centreNm")] {
            let message = invalid_field(validate_passbands(&[HA, pb(centre, 7.0)]));
            assert!(message.contains(&format!("passbands.1.{field}")), "{message}");
        }
        for fwhm in [0.49, 400.1, f64::INFINITY, f64::NAN] {
            let message = invalid_field(validate_passbands(&[pb(656.3, fwhm)]));
            assert!(message.contains("passbands.0.fwhmNm"), "{message}");
        }
    }

    #[test]
    fn a_filter_has_one_to_eight_passbands() {
        assert!(invalid_field(validate_passbands(&[])).contains("passbands"));
        let nine = [HA; 9];
        assert!(invalid_field(validate_passbands(&nine)).contains("1 to 8"));
        assert!(validate_passbands(&[HA; 8]).is_ok());
    }

    #[test]
    fn edges_convert_to_centre_and_width_and_reject_inverted_input() {
        let p = PassbandEdges { min_nm: 652.8, max_nm: 659.8 }.to_passband(0).unwrap();
        assert!((p.centre_nm - 656.3).abs() < 1e-9 && (p.fwhm_nm - 7.0).abs() < 1e-9);
        for (min, max) in [(660.0, 650.0), (650.0, 650.0), (650.0, f64::NAN)] {
            let message = invalid_field(PassbandEdges { min_nm: min, max_nm: max }.to_passband(2));
            assert!(message.contains("passbands.2.maxNm"), "{message}");
        }
        let message =
            invalid_field(PassbandEdges { min_nm: f64::NAN, max_nm: 650.0 }.to_passband(0));
        assert!(message.contains("passbands.0.minNm"), "{message}");
    }

    #[test]
    fn overlap_is_a_warning_value_and_touching_edges_do_not_overlap() {
        // L-eNhance: Hβ 24 nm and OIII 24 nm overlap (data-model note).
        let enhance = STANDARD_FILTERS.iter().find(|f| f.id == "L_ENHANCE").unwrap();
        assert_eq!(
            validate_passbands(enhance.passbands).unwrap(),
            vec![PassbandOverlap { first: 1, second: 2 }]
        );
        let touching = [pb(500.0, 10.0), pb(510.0, 10.0)];
        assert_eq!(validate_passbands(&touching).unwrap().len(), 0);
    }

    #[test]
    fn every_standard_constant_passes_the_validation() {
        for filter in &STANDARD_FILTERS {
            validate_passbands(filter.passbands).unwrap_or_else(|e| panic!("{}: {e:?}", filter.id));
        }
        for named in &NAMED_PASSBANDS {
            validate_passbands(&[named.passband]).unwrap();
            assert!(!named.verified);
        }
    }

    #[test]
    fn standard_filter_widths_and_lines_are_registry_values() {
        for filter in &STANDARD_FILTERS {
            for p in filter.passbands {
                assert!(
                    STANDARD_WIDTHS_NM.contains(&p.fwhm_nm),
                    "{} width {}",
                    filter.id,
                    p.fwhm_nm
                );
                assert!(
                    STANDARD_LINES
                        .iter()
                        .any(|l| (l.centre_nm - p.centre_nm).abs() < LINE_MATCH_NM),
                    "{} centre {}",
                    filter.id,
                    p.centre_nm
                );
            }
        }
        assert_eq!(STANDARD_WIDTHS_NM.len(), 12);
    }

    #[test]
    fn named_passband_edges_match_the_data_model() {
        let edges: Vec<(f64, f64)> =
            [L, R, G, B].iter().map(|p| (p.min_nm(), p.max_nm())).collect();
        assert_eq!(edges, [(400.0, 700.0), (590.0, 700.0), (500.0, 590.0), (400.0, 500.0)]);
    }

    #[test]
    fn bands_round_trip_through_the_named_passbands() {
        use crate::Band;
        for bands in [vec![Band::Ha, Band::Oiii], Band::ALL.to_vec(), vec![Band::L]] {
            assert_eq!(derive_bands(&legacy_passbands(&bands)), bands);
        }
        assert_eq!(legacy_passbands(&[Band::Ha, Band::Ha]), vec![HA]);
    }

    #[test]
    fn a_passband_with_no_line_or_window_has_no_band() {
        assert_eq!(derive_bands(&[pb(713.6, 7.0)]), vec![]);
        assert_eq!(derive_bands(&[pb(486.1, 5.0)]), vec![]);
        let triad = STANDARD_FILTERS.iter().find(|f| f.id == "TRIAD").unwrap();
        assert_eq!(
            derive_bands(triad.passbands),
            vec![crate::Band::Ha, crate::Band::Sii, crate::Band::Oiii]
        );
    }

    #[test]
    fn summary_joins_display_names() {
        let duo = STANDARD_FILTERS.iter().find(|f| f.id == "L_EXTREME").unwrap();
        assert_eq!(passband_summary(duo.passbands), "Ha 7 nm + OIII 7 nm");
        assert_eq!(passband_summary(&[L]), "L 400 to 700 nm");
        assert_eq!(passband_summary(&[pb(656.3, 8.5)]), "Ha 8.5 nm");
        assert_eq!(passband_summary(&[pb(600.0, 10.0)]), "600 nm, 10 nm wide");
    }

    #[test]
    fn filter_aliases_are_unique_comparison_keys() {
        let mut seen = std::collections::HashSet::new();
        for filter in &STANDARD_FILTERS {
            for alias in filter.aliases {
                assert_eq!(crate::comparison_key(alias), *alias);
                assert!(seen.insert(*alias), "{alias} is listed twice");
                assert_eq!(crate::built_in_filter(alias), None, "{alias} is a built-in alias");
            }
        }
    }
}
