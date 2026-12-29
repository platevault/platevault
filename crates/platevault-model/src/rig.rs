// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Rig (optical train) filter lists and field of view (spec 072 PLAN-EQ-FR-01..06).
//!
//! A rig is a saved [`crate::Equipment`]. Mono or OSC comes from its camera,
//! never from the filter list. Each filter names the FITS FILTER values it
//! matches and the bands it passes.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::passband::{derive_bands, validate_passbands, Passband};
use crate::{comparison_key, comparison_key as filter_key, Equipment, LibraryError, Revision};

/// Whether a camera captures through a colour filter array.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ColorKind {
    Mono,
    /// One-shot colour: captures R, G and B without a filter.
    Osc,
}

/// A band a filter passes, in the order the Targets Filters strip lists them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Band {
    L,
    R,
    G,
    B,
    Ha,
    #[serde(rename = "SII")]
    Sii,
    #[serde(rename = "OIII")]
    Oiii,
}

impl Band {
    /// Every band, in the order the Filters strip lists them.
    pub const ALL: [Self; 7] =
        [Self::L, Self::R, Self::G, Self::B, Self::Ha, Self::Sii, Self::Oiii];

    /// The row of [`Self::ALL`] that holds this band. No wildcard arm: a new
    /// variant fails to compile here until it is placed.
    const fn index(self) -> usize {
        match self {
            Self::L => 0,
            Self::R => 1,
            Self::G => 2,
            Self::B => 3,
            Self::Ha => 4,
            Self::Sii => 5,
            Self::Oiii => 6,
        }
    }

    /// Whether the band is a narrowband line (Ha, SII or OIII).
    #[must_use]
    pub const fn is_narrowband(self) -> bool {
        matches!(self, Self::Ha | Self::Sii | Self::Oiii)
    }
}

const _: () = {
    let mut i = 0;
    while i < Band::ALL.len() {
        assert!(Band::ALL[i].index() == i);
        i += 1;
    }
};

/// One filter on a rig's list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RigFilter {
    pub id: Uuid,
    pub name: String,
    /// FITS FILTER values this filter matches, compared trimmed, NFC-normalized
    /// and case-insensitively.
    pub match_values: Vec<String>,
    /// The filter's top-hat passbands, 1 to 8 (spec 047 FR-010c). The only
    /// stored description of what the filter passes. Required: input with
    /// bands and no passbands is refused.
    pub passbands: Vec<Passband>,
    /// Bands derived from the passbands, in [`Band`] order; may be empty
    /// (`ArIII`). Recomputed on save; any value sent is ignored.
    pub bands: Vec<Band>,
    /// Grade this filter by its bands' Moon curves instead of the physical
    /// model (spec 047 FR-030, PLAN-EQ-FR-01). Off by default; a filter that
    /// passes no band has no curve and cannot turn it on.
    #[serde(default)]
    pub curve_override: bool,
}

impl RigFilter {
    /// Whether a FITS FILTER value names this filter: one of its own values,
    /// or an alias of the built-in filter one of them names (F-33).
    #[must_use]
    pub fn matches(&self, value: &str) -> bool {
        self.match_values.iter().any(|candidate| crate::same_filter(value, candidate))
    }

    /// As [`Self::matches`], also counting the user's own aliases of the
    /// built-in filters.
    #[must_use]
    pub fn matches_in(&self, aliases: &crate::FilterAliases, value: &str) -> bool {
        self.match_values.iter().any(|candidate| aliases.same(value, candidate))
    }
}

/// A rig's durable filter list. `revision` is 0 until the list is first saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RigFilters {
    pub equipment_id: Uuid,
    pub revision: Revision,
    pub filters: Vec<RigFilter>,
}

/// Angular field of view of a rig's sensor at its focal length.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FieldOfView {
    pub width_deg: f64,
    pub height_deg: f64,
}

/// A rig with what its camera and filter list capture.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Rig {
    pub equipment: Equipment,
    pub filters: RigFilters,
    /// Bands the rig captures: R, G and B for an OSC camera, plus every band
    /// its filters pass, in [`Band`] order.
    pub bands: Vec<Band>,
    /// `None` when the sensor size, pixel size or focal length is unknown.
    pub field_of_view: Option<FieldOfView>,
}

/// One FILTER value observed on live frames of sessions confirmed to a rig.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RigFilterValue {
    pub value: String,
    pub session_ids: Vec<Uuid>,
}

/// FILTER values seen on one rig's confirmed sessions.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RigFilterValues {
    pub equipment_id: Uuid,
    pub rig_name: String,
    pub values: Vec<RigFilterValue>,
}

/// FILTER values as the writer keeps them: trimmed, empty values dropped and
/// a value whose comparison key repeats kept at its first spelling. The Edit
/// filters dialog asks the library for this (`library_normalize_filter_values`)
/// instead of applying its own Unicode tables, so its no-op test is the
/// writer's on any webview.
#[must_use]
pub fn writer_match_values(values: &[String]) -> Vec<String> {
    let mut keys = HashSet::new();
    values
        .iter()
        .filter(|value| {
            let key = filter_key(value);
            !key.is_empty() && keys.insert(key)
        })
        .map(|value| value.trim().to_owned())
        .collect()
}

/// The longest filter name a list saves, so a filter chip or column never
/// overflows (F-33 owner note: users add their own filters).
pub const MAX_FILTER_NAME_CHARS: usize = 24;

/// Validate a filter list for saving and return it normalized: names and
/// values trimmed, repeated values of one filter dropped, bands deduplicated in
/// [`Band`] order.
///
/// # Errors
/// `InvalidInput` for an empty name, a name longer than
/// [`MAX_FILTER_NAME_CHARS`], an empty match value, a filter with no passband
/// (field `passbands`) or an invalid one (`passbands.<i>.centreNm`),
/// a repeated filter id, a FILTER value that two filters both list, or a
/// `curveOverride` on a filter that passes no band.
pub fn normalize_rig_filters(filters: &[RigFilter]) -> Result<Vec<RigFilter>, LibraryError> {
    let mut ids = HashSet::new();
    let mut owners: HashMap<String, &str> = HashMap::new();
    let mut normalized = Vec::with_capacity(filters.len());
    for (index, filter) in filters.iter().enumerate() {
        let invalid = |field: &str, message: String| {
            Err(LibraryError::invalid_field(&format!("{index}.{field}"), message))
        };
        let name = filter.name.trim();
        if name.is_empty() {
            return invalid("name", "a filter name is empty".into());
        }
        if name.chars().count() > MAX_FILTER_NAME_CHARS {
            return invalid(
                "name",
                format!("a filter name is at most {MAX_FILTER_NAME_CHARS} characters"),
            );
        }
        if !ids.insert(filter.id) {
            return invalid("id", format!("filter {} is listed twice", filter.id));
        }
        let passbands = filter.passbands.clone();
        if passbands.is_empty() {
            return invalid("passbands", format!("filter {name} has no passband"));
        }
        if let Err(error) = validate_passbands(&passbands) {
            return match error {
                LibraryError::InvalidField { field, message } => {
                    invalid(&field.to_string(), format!("filter {name}: {message}"))
                }
                other => Err(other),
            };
        }
        let bands = derive_bands(&passbands);
        let curve_override = filter.curve_override;
        if curve_override && bands.is_empty() {
            return invalid(
                "curveOverride",
                format!("filter {name} passes no band, so it has no Moon curve to override with"),
            );
        }
        let mut match_values = Vec::with_capacity(filter.match_values.len());
        let mut own = HashSet::new();
        for (value_index, value) in filter.match_values.iter().enumerate() {
            let field = format!("matchValues.{value_index}");
            let key = filter_key(value);
            if key.is_empty() {
                return invalid(&field, format!("filter {name} has an empty FILTER value"));
            }
            if !own.insert(key.clone()) {
                continue;
            }
            if let Some(other) = owners.insert(key, name) {
                return invalid(
                    &field,
                    format!("FILTER value {} is matched by both {other} and {name}", value.trim()),
                );
            }
            match_values.push(value.trim().to_owned());
        }
        normalized.push(RigFilter {
            id: filter.id,
            name: name.to_owned(),
            match_values,
            passbands,
            bands,
            curve_override,
        });
    }
    Ok(normalized)
}

/// A FILTER value a rig's Not now set aside (PLAN-EQ-FR-04, PLAN-EQ-AC-04):
/// Settings → Equipment lists it under Hidden instead of as a notice. It
/// changes no filter list, session or observation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RigHiddenFilter {
    pub equipment_id: Uuid,
    pub value: String,
}

#[cfg(test)]
mod filter_aliases {
    use super::{Band, RigFilter};

    fn filter(name: &str, bands: Vec<Band>) -> RigFilter {
        RigFilter {
            curve_override: false,
            id: uuid::Uuid::new_v4(),
            name: name.into(),
            match_values: vec![name.into()],
            passbands: crate::passband::legacy_passbands(&bands),
            bands,
        }
    }

    /// F-33: a rig filter listed as L matches the LUM a header writes, and Ha
    /// matches H-alpha; a value that is another filter's alias does not match.
    #[test]
    fn a_rig_filter_matches_its_built_in_aliases_only() {
        let l = filter("L", vec![Band::L]);
        for value in ["L", "lum", "LUM", "Luminance", "Clear"] {
            assert!(l.matches(value), "{value} is L");
        }
        for value in ["R", "RED", "Ha", "", "LRGB"] {
            assert!(!l.matches(value), "{value} is not L");
        }
        let ha = filter("Ha", vec![Band::Ha]);
        assert!(ha.matches("H-alpha") && ha.matches("Halpha"), "H-alpha is Ha");
        assert!(!ha.matches("OIII"));
        // A user's own value stays exact: no alias joins it to anything else.
        let own = filter("Ha 3nm", vec![Band::Ha]);
        assert!(own.matches("ha 3nm") && !own.matches("Ha"));
        let aliases = crate::FilterAliases::new([("Lumi 2", "L")]);
        assert!(l.matches_in(&aliases, "lumi 2") && !l.matches(" lumi 2"));
        assert!(!ha.matches_in(&aliases, "Lumi 2"));
    }

    /// Spec 047 FR-030: a filter that passes no band (`ArIII`) has no curve, so
    /// its override cannot be turned on; one that passes a band keeps the flag.
    #[test]
    fn a_curve_override_needs_a_band() {
        let mut ha = filter("Ha", vec![Band::Ha]);
        ha.curve_override = true;
        assert!(super::normalize_rig_filters(&[ha]).unwrap()[0].curve_override);
        let mut ariii = filter("ArIII", vec![]);
        ariii.passbands = vec![crate::passband::Passband { centre_nm: 713.0, fwhm_nm: 7.0 }];
        ariii.curve_override = true;
        let refused = super::normalize_rig_filters(&[ariii]).unwrap_err();
        assert!(
            matches!(&refused, crate::LibraryError::InvalidField { field, .. } if field.to_string().ends_with("curveOverride")),
            "{refused:?}"
        );
    }

    /// F-33: a filter name is at most `MAX_FILTER_NAME_CHARS` characters,
    /// counted as characters and after trimming; no exemption for any name.
    #[test]
    fn a_filter_name_over_the_cap_is_refused() {
        let at_cap = "é".repeat(super::MAX_FILTER_NAME_CHARS);
        assert!(
            super::normalize_rig_filters(&[filter(&format!(" {at_cap} "), vec![Band::L])]).is_ok()
        );
        let over = format!("{at_cap}x");
        let refused = super::normalize_rig_filters(&[filter(&over, vec![Band::L])]).unwrap_err();
        assert!(matches!(refused, crate::LibraryError::InvalidField { .. }), "{refused:?}");
    }
}

/// The writer's text rules as the Edit filters dialog must apply them
/// (`apps/desktop-ui/src/features/settings/rig-filter-text.ts`): every
/// character `str::trim` strips, and the comparison key of a sample set of
/// strings around case, composition and whitespace. The dialog's tests check
/// its own trim and key against this file, so the two cannot drift apart.
/// Run with `PLATEVAULT_WRITE_FIXTURES=1` to rewrite it after a rule change.
#[cfg(test)]
mod writer_text_rules {
    use super::{filter_key, writer_match_values};

    #[test]
    fn the_dialog_s_values_are_kept_as_the_writer_keeps_them() {
        let typed: Vec<String> =
            ["He\u{301}", " Hé ", "", " ", "HÉ", "\u{16EBB}", "\u{16EA0}", "IR"]
                .map(String::from)
                .into();
        assert_eq!(writer_match_values(&typed), ["He\u{301}", "\u{16EBB}", "IR"]);
    }

    const FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/desktop-ui/src/features/settings/__fixtures__/writer-text-rules.json"
    );

    fn samples() -> Vec<String> {
        let ranges = [
            0x20..0x250,
            0x370..0x530,
            0x1E00..0x2000,
            0x2100..0x2190,
            0xFB00..0xFB07,
            0xFF21..0xFF5B,
            0x1_0400..0x1_0450,
        ];
        let mut samples: Vec<String> =
            ranges.into_iter().flatten().filter_map(char::from_u32).map(String::from).collect();
        samples.extend((0x300..0x370).filter_map(char::from_u32).map(|mark| format!("e{mark}")));
        samples.extend(
            [
                " H\u{e9} ",
                "He\u{301}",
                "A\u{30A}",
                "\u{212B}",
                "\u{212A}",
                "\u{2126}",
                "\u{39F}\u{394}\u{39F}\u{3A3}",
                "\u{3A3}\u{391}",
                "\u{1100}\u{1161}\u{11A8}",
                "\u{FEFF}Ha",
                "\u{85}Ha\u{85}",
                "\u{3000}Ha\u{2028}",
                "\u{200B}Ha\u{200B}",
                "Ha\r\n3nm",
                "\u{130}",
                "\u{1E9E}",
            ]
            .map(str::to_owned),
        );
        samples
    }

    fn rules() -> String {
        let whitespace: Vec<u32> = (0..=0x10_FFFF)
            .filter_map(char::from_u32)
            .filter(|c| c.to_string().trim().is_empty())
            .map(u32::from)
            .collect();
        let keys: Vec<[String; 2]> = samples()
            .into_iter()
            .map(|sample| {
                let key = filter_key(&sample);
                [sample, key]
            })
            .collect();
        let json = serde_json::json!({ "whitespace": whitespace, "keys": keys });
        format!("{}\n", serde_json::to_string(&json).expect("rules serialize"))
    }

    #[test]
    fn the_dialog_fixture_matches_the_writer() {
        let rules = rules();
        if std::env::var_os("PLATEVAULT_WRITE_FIXTURES").is_some() {
            std::fs::write(FIXTURE, &rules).expect("fixture written");
        }
        let saved = std::fs::read_to_string(FIXTURE).unwrap_or_default();
        // Compare values, not bytes: a Windows checkout may end the file with
        // CRLF, and serde_json's key order depends on enabled features.
        let parse = |text: &str| serde_json::from_str::<serde_json::Value>(text).ok();
        assert!(
            parse(&saved).is_some() && parse(&saved) == parse(&rules),
            "{FIXTURE} is stale; rerun with PLATEVAULT_WRITE_FIXTURES=1 and update the dialog"
        );
    }
}

impl UnlinkedRig {
    /// What of `rig`'s saved camera and telescope names no record holds (a
    /// camera by model or alias), compared as user text; `None` when the rig
    /// is fully linked.
    #[must_use]
    pub fn of(
        rig: &Equipment,
        cameras: &[crate::Camera],
        telescopes: &[crate::Telescope],
    ) -> Option<Self> {
        let camera = rig.camera.clone().filter(|name| {
            let key = comparison_key(name);
            !cameras.iter().any(|camera| {
                camera.model_key() == key || camera.alias_key().is_some_and(|alias| alias == key)
            })
        });
        let telescope = rig.telescope.clone().filter(|name| {
            let key = comparison_key(name);
            !telescopes.iter().any(|telescope| comparison_key(&telescope.name) == key)
        });
        (camera.is_some() || telescope.is_some()).then(|| Self {
            rig_id: rig.id,
            name: rig.name.clone(),
            camera,
            telescope,
        })
    }
}

/// A rig saved with a camera or telescope name that matches no saved record,
/// as rigs saved before a rig's parts were required to be records hold them
/// (rc.4 F-20). Listed so they can be fixed by picking a saved part.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct UnlinkedRig {
    pub rig_id: Uuid,
    pub name: String,
    /// The saved camera name no camera record has as model or alias.
    pub camera: Option<String>,
    /// The saved telescope name no telescope record has.
    pub telescope: Option<String>,
}

#[cfg(test)]
mod bands_only_input {
    use super::RigFilter;

    /// x39a3.16: the pre-passband shape (bands, no passbands) no longer reads.
    #[test]
    fn a_filter_with_bands_and_no_passbands_is_refused() {
        let old = serde_json::json!({
            "id": "6f1c9f0e-7f5c-4a52-9f64-2a2f0c8f3a11",
            "name": "Ha",
            "matchValues": ["Ha"],
            "bands": ["Ha"],
        });
        let error = serde_json::from_value::<RigFilter>(old).unwrap_err().to_string();
        assert!(error.contains("passbands"), "{error}");
    }
}
