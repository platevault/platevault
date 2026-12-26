// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! User-configurable keyword matching for capture metadata that headers omit.
//!
//! PixInsight's WBPP keeps a key/value register per file. It fills the
//! register from the FITS header, then (with "smart naming override") scans the
//! file path for `KEY-value` / `KEY_value` tokens, and a user-defined list of
//! grouping keywords decides which keys matter. Sources:
//! <https://pixinsight.com/forum/index.php?threads/how-wbpp-retrieves-the-information-of-files-in-the-session.18806/>
//! and <https://pixinsight.com/forum/index.php?threads/wbpp-wont-group-bias-frames-with-different-gain-separately.23116/>.
//!
//! This module mirrors that model for the values calibration matching needs:
//! each [`MatchField`] has an ordered list of keys; a key is looked up as a
//! token in the file name when the header left the field empty. A value read
//! this way is lower confidence than a header value, so [`apply_path_keywords`]
//! reports which fields it filled (`RawFileMetadata::path_sourced`).
//!
//! Precedence, highest first, per field: a FITS header keyword; an XISF
//! `FITSKeyword` (the same thing); an XISF native Property (see
//! `metadata_xisf`, which fills only what the keywords left empty); a
//! file-name token. With [`KeywordMatching::path_overrides_header`] on
//! (WBPP's "smart naming override"), a file-name value replaces whichever of
//! those the file carried, so the order flips to name, keyword, Property.
//!
//! The rules are the library's workflow setting `keywordMatching`
//! (`platevault_model::WorkflowSettings`). The library installs them with
//! [`set_active`] when it opens, reads or saves that document; the extractors
//! read [`active`]. A change applies to files read afterwards: files already
//! scanned keep what they stored until they are rescanned.
//!
//! shortcut: only the file name is scanned (WBPP scans the full path); the
//! active config is process-wide, so tests that call [`set_active`] must live
//! in their own test binary or pass a config to [`apply_path_keywords`].

use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

use crate::RawFileMetadata;

/// A capture value that may come from a file-name token.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MatchField {
    /// Frame kind. Keys are words (`dark`), the value is the matched word.
    ImageType,
    /// Exposure in seconds.
    Exposure,
    /// Camera gain setting.
    Gain,
    /// Camera offset.
    Offset,
    /// Target (set) sensor temperature, Celsius.
    SetTemp,
    /// Measured sensor temperature, Celsius.
    CcdTemp,
    /// Square binning factor.
    Binning,
    /// Filter name.
    Filter,
}

/// Ordered keys that locate one field in a file name. Matching is
/// case-insensitive; the last matching token wins, as in WBPP.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct KeywordRule {
    pub field: MatchField,
    pub keys: Vec<String>,
}

/// The keyword-to-meaning mapping, with seeded defaults.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct KeywordMatching {
    /// Let a file-name value replace a header value (WBPP "smart naming
    /// override"). Off by default: the header is the better source.
    pub path_overrides_header: bool,
    /// Read a bare `<number>C` token (`44C`) as the sensor temperature, the
    /// way Dwarf names its raw masters.
    pub bare_celsius_token: bool,
    pub rules: Vec<KeywordRule>,
}

/// Bounds on what a user may type, so a saved document stays small.
const MAX_KEYS_PER_FIELD: usize = 32;
const MAX_KEY_CHARS: usize = 32;

fn rule(field: MatchField, keys: &[&str]) -> KeywordRule {
    KeywordRule { field, keys: keys.iter().map(|k| (*k).to_owned()).collect() }
}

impl Default for KeywordMatching {
    fn default() -> Self {
        Self {
            path_overrides_header: false,
            bare_celsius_token: true,
            rules: vec![
                // Off by default: a file name is not evidence of frame type
                // (`light_sub_0001.fits` must stay unclassified without IMAGETYP).
                // A user opts in with `with_keys(ImageType, &["bias", ...])`.
                rule(MatchField::ImageType, &[]),
                // `EXPOSURE-300.00s` (WBPP), `exp_120.000000` (Dwarf).
                rule(MatchField::Exposure, &["EXPOSURE", "EXPTIME", "EXP"]),
                rule(MatchField::Gain, &["GAIN"]),
                rule(MatchField::Offset, &["OFFSET"]),
                rule(MatchField::SetTemp, &["SET-TEMP", "SETTEMP", "TEMPERATURE", "TEMP"]),
                rule(MatchField::CcdTemp, &["CCD-TEMP"]),
                rule(MatchField::Binning, &["BINNING", "XBINNING", "BIN"]),
                rule(MatchField::Filter, &["FILTER"]),
            ],
        }
    }
}

impl KeywordMatching {
    /// Replace the keys of `field` (adds the rule when absent).
    #[must_use]
    pub fn with_keys(mut self, field: MatchField, keys: &[&str]) -> Self {
        let keys: Vec<String> = keys.iter().map(|k| (*k).to_owned()).collect();
        match self.rules.iter_mut().find(|r| r.field == field) {
            Some(r) => r.keys = keys,
            None => self.rules.push(KeywordRule { field, keys }),
        }
        self
    }

    /// Reject keys that cannot be matched as a token: empty, or containing
    /// `_` (the token separator) or whitespace.
    ///
    /// # Errors
    /// A message naming the first bad key.
    pub fn validate(&self) -> Result<(), String> {
        for rule in &self.rules {
            if rule.keys.len() > MAX_KEYS_PER_FIELD {
                return Err(format!("at most {MAX_KEYS_PER_FIELD} keywords per field"));
            }
        }
        for key in self.rules.iter().flat_map(|r| &r.keys) {
            if key.trim().is_empty() || key.contains('_') || key.contains(char::is_whitespace) {
                return Err(format!("keyword `{key}` must be non-empty without `_` or spaces"));
            }
            if key.chars().count() > MAX_KEY_CHARS {
                return Err(format!("keyword `{key}` is longer than {MAX_KEY_CHARS} characters"));
            }
        }
        Ok(())
    }
}

/// Fill the fields of `meta` that the header left empty from `path`'s file
/// name, per `config`. Returns (and records in `meta.path_sourced`) the fields
/// filled this way.
pub fn apply_path_keywords(
    meta: &mut RawFileMetadata,
    path: &Path,
    config: &KeywordMatching,
) -> Vec<MatchField> {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let tokens: Vec<&str> = stem.split('_').filter(|t| !t.is_empty()).collect();
    let mut filled = Vec::new();
    for rule in &config.rules {
        let Some(value) = last_value(&tokens, rule) else { continue };
        if set_field(meta, rule.field, &value, config.path_overrides_header) {
            filled.push(rule.field);
        }
    }
    if config.bare_celsius_token && !filled.contains(&MatchField::CcdTemp) {
        let temp = tokens.iter().rev().find_map(|t| bare_celsius(t));
        if let Some(t) = temp {
            if meta.ccd_temp_c.is_none() && meta.set_temp_c.is_none() {
                meta.ccd_temp_c = Some(t);
                filled.push(MatchField::CcdTemp);
            }
        }
    }
    meta.path_sourced.extend(filled.iter().copied());
    filled
}

fn bare_celsius(token: &str) -> Option<f64> {
    let digits = token.strip_suffix(['C', 'c'])?;
    (digits.chars().any(|c| c.is_ascii_digit())).then(|| digits.parse().ok()).flatten()
}

/// The value of the last token in `tokens` that one of `rule`'s keys names.
fn last_value(tokens: &[&str], rule: &KeywordRule) -> Option<String> {
    let mut found = None;
    for (i, token) in tokens.iter().enumerate() {
        if rule.field == MatchField::ImageType {
            // WBPP searches words as substrings (`masterDark`); within one
            // token the word that ends last wins.
            let token = token.to_ascii_lowercase();
            let hit = rule
                .keys
                .iter()
                .filter_map(|k| token.rfind(&k.to_ascii_lowercase()).map(|at| (at, k)))
                .max_by_key(|(at, _)| *at);
            if let Some((_, key)) = hit {
                found = Some(key.clone());
            }
            continue;
        }
        for key in &rule.keys {
            if token.eq_ignore_ascii_case(key) {
                if let Some(next) = tokens.get(i + 1) {
                    found = Some((*next).to_owned());
                }
            } else if let Some(rest) = strip_key(token, key) {
                found = Some(rest.to_owned());
            }
        }
    }
    found
}

/// `rest` of `token` when it reads `KEY-rest` or `KEY=rest` (key compared
/// case-insensitively).
fn strip_key<'a>(token: &'a str, key: &str) -> Option<&'a str> {
    let head = token.get(..key.len())?;
    let rest = token.get(key.len()..)?;
    let rest = rest.strip_prefix(['-', '='])?;
    (head.eq_ignore_ascii_case(key) && !rest.is_empty()).then_some(rest)
}

/// Number from `300.00s`, `-10.0`, `44C`: a unit letter suffix is dropped.
fn number(value: &str) -> Option<f64> {
    let v = value.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    v.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn set_field(meta: &mut RawFileMetadata, field: MatchField, value: &str, over: bool) -> bool {
    fn put<T>(slot: &mut Option<T>, v: Option<T>, over: bool) -> bool {
        match v {
            Some(v) if over || slot.is_none() => {
                *slot = Some(v);
                true
            }
            _ => false,
        }
    }
    let text = |n: f64| Some(n.to_string());
    match field {
        MatchField::ImageType => {
            let mut word = value.to_ascii_lowercase();
            word[..1].make_ascii_uppercase();
            put(&mut meta.image_typ, Some(word), over)
        }
        MatchField::Exposure => {
            put(&mut meta.exposure, number(value).filter(|n| *n >= 0.0).and_then(text), over)
        }
        MatchField::Gain => {
            put(&mut meta.gain, number(value).filter(|n| *n >= 0.0).and_then(text), over)
        }
        #[allow(clippy::cast_possible_truncation)]
        MatchField::Offset => put(
            &mut meta.offset,
            number(value).filter(|n| n.fract() == 0.0).map(|n| n as i64),
            over,
        ),
        MatchField::SetTemp => put(&mut meta.set_temp_c, number(value), over),
        MatchField::CcdTemp => put(&mut meta.ccd_temp_c, number(value), over),
        MatchField::Binning => {
            let n = number(value).filter(|n| n.fract() == 0.0 && *n >= 1.0).and_then(text);
            let x = put(&mut meta.x_binning, n.clone(), over);
            put(&mut meta.y_binning, n, over) || x
        }
        MatchField::Filter => put(&mut meta.filter, Some(value.to_owned()), over),
    }
}

/// `meta` with the [`active`] config applied to `path`.
#[must_use]
pub fn with_path_keywords(mut meta: RawFileMetadata, path: &Path) -> RawFileMetadata {
    apply_path_keywords(&mut meta, path, &active());
    meta
}

static ACTIVE: OnceLock<RwLock<Arc<KeywordMatching>>> = OnceLock::new();

fn active_cell() -> &'static RwLock<Arc<KeywordMatching>> {
    ACTIVE.get_or_init(|| RwLock::new(Arc::new(KeywordMatching::default())))
}

/// The config the extractors apply.
#[must_use]
pub fn active() -> Arc<KeywordMatching> {
    active_cell().read().map_or_else(|e| e.into_inner().clone(), |g| g.clone())
}

/// Replace the config the extractors apply.
///
/// # Errors
/// [`KeywordMatching::validate`] rejected `config`; the active one is kept.
pub fn set_active(config: KeywordMatching) -> Result<(), String> {
    config.validate()?;
    *active_cell().write().unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(config);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn run(name: &str, cfg: &KeywordMatching) -> (RawFileMetadata, Vec<MatchField>) {
        let mut meta = RawFileMetadata::default();
        let filled = apply_path_keywords(&mut meta, &PathBuf::from(name), cfg);
        (meta, filled)
    }

    #[test]
    fn wbpp_master_dark_name_yields_gain_offset_temp_exposure() {
        let (m, filled) = run(
            "masterDark_BIN-1_EXPOSURE-300.00s_GAIN-100_SET-TEMP--10.0_OFFSET-50.xisf",
            &KeywordMatching::default(),
        );
        assert_eq!(m.exposure.as_deref(), Some("300"));
        assert_eq!(m.gain.as_deref(), Some("100"));
        assert_eq!(m.offset, Some(50));
        assert_eq!(m.set_temp_c, Some(-10.0));
        assert_eq!(m.x_binning.as_deref(), Some("1"));
        assert_eq!(m.y_binning.as_deref(), Some("1"));
        assert_eq!(m.image_typ, None);
        assert!(filled.contains(&MatchField::Gain));
        assert_eq!(m.path_sourced, filled);
    }

    #[test]
    fn dwarf_raw_master_name_yields_exposure_gain_bin_and_temperature() {
        let (m, _) =
            run("dark_exp_120.000000_gain_60_bin_1_44C_stack_9.xisf", &KeywordMatching::default());
        assert_eq!(m.exposure.as_deref(), Some("120"));
        assert_eq!(m.gain.as_deref(), Some("60"));
        assert_eq!(m.x_binning.as_deref(), Some("1"));
        assert_eq!(m.ccd_temp_c, Some(44.0));
    }

    #[test]
    fn image_type_from_the_name_is_opt_in() {
        let cfg = KeywordMatching::default()
            .with_keys(MatchField::ImageType, &["bias", "dark", "flat", "light"]);
        let (m, _) = run("masterDark_GAIN-100.xisf", &cfg);
        assert_eq!(m.image_typ.as_deref(), Some("Dark"));
    }

    #[test]
    fn header_values_win_unless_path_override_is_on() {
        let mut meta = RawFileMetadata { gain: Some("120".into()), ..Default::default() };
        let name = PathBuf::from("masterDark_GAIN-100.xisf");
        apply_path_keywords(&mut meta, &name, &KeywordMatching::default());
        assert_eq!(meta.gain.as_deref(), Some("120"));
        let over = KeywordMatching { path_overrides_header: true, ..KeywordMatching::default() };
        apply_path_keywords(&mut meta, &name, &over);
        assert_eq!(meta.gain.as_deref(), Some("100"));
    }

    #[test]
    fn user_keys_replace_the_seeded_ones() {
        let cfg = KeywordMatching::default().with_keys(MatchField::Gain, &["ISO"]);
        let (m, _) = run("flat_GAIN-100_ISO-800.fits", &cfg);
        assert_eq!(m.gain.as_deref(), Some("800"));
        let (m, _) = run("flat_GAIN-100.fits", &cfg);
        assert_eq!(m.gain, None);
    }

    #[test]
    fn last_matching_token_wins() {
        let (m, _) = run("GAIN-10_GAIN-20.fits", &KeywordMatching::default());
        assert_eq!(m.gain.as_deref(), Some("20"));
    }

    #[test]
    fn non_numeric_and_negative_values_are_ignored() {
        let (m, _) = run("GAIN-high_EXPOSURE--5_OFFSET-1.5.fits", &KeywordMatching::default());
        assert_eq!((m.gain, m.exposure, m.offset), (None, None, None));
    }

    #[test]
    fn validate_rejects_unmatchable_keys() {
        assert!(KeywordMatching::default().validate().is_ok());
        let bad = KeywordMatching::default().with_keys(MatchField::Gain, &["A_B"]);
        assert!(bad.validate().is_err());
        assert!(set_active(bad).is_err());
    }

    #[test]
    fn config_round_trips_through_json() {
        let cfg = KeywordMatching::default().with_keys(MatchField::Filter, &["FILT"]);
        let back: KeywordMatching =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back, cfg);
    }
}
