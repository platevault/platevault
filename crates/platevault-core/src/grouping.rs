// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Pure capture grouping: one session candidate per canonical [`CaptureKey`]
//! and, for lights, per framing (D-W107).
//!
//! The key is derived only from the effective capture evidence the caller
//! passes in ([`Asset::effective`]: observed header values overlaid with
//! catalog corrections). OBJECT, Target associations, measured sensor
//! temperature, mechanical rotator angle and pointing remain per-frame evidence
//! and never enter the key. Unknown values are encoded explicitly and listed as
//! provisional evidence; nothing falls back to the clock, app settings or zero.
//! Pointing and rotation split a key's lights into framings within the
//! framing margins in force at intake; the framing joins the session's
//! identity beside the key. A session the catalog already holds keeps its
//! frames and its own limits whatever the margins now ([`Intake`]).

pub mod coverage;
mod framing;

pub use coverage::{coverage_certified, Coverage, CoverageSide};
pub(crate) use framing::framing_offset;
pub use framing::PairMemo;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use time::{Date, Duration, Month, PrimitiveDateTime, Time, UtcOffset};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::{
    Asset, CaptureKey, CaptureMetadata, FieldOfView, FramingMargins, GroupingResult,
    ImageTypeEvidence, NativePath, SessionCandidate, StandingSession,
};

/// Version prefix of the canonical key encoding.
const KEY_VERSION: &str = "capture-v1";

/// Night is the header `DATE-LOC` calendar date under a local-noon boundary.
pub const BASIS_DATE_LOC: &str = "date-loc-noon";
/// Night is `DATE-OBS` read in the selected Site's IANA zone under a
/// local-noon boundary (the single rule, `sessions::observing_night_in_zone`).
pub const BASIS_SITE_ZONE: &str = "site-zone-noon";
/// Night is `DATE-OBS` shifted by the header site longitude (east positive)
/// under a mean-solar-noon boundary.
pub const BASIS_LONGITUDE: &str = "longitude-mean-solar-noon";
/// Provisional: the UTC calendar date of `DATE-OBS`; no local-night evidence.
pub const BASIS_UTC: &str = "utc-date-provisional";

/// Group assets into metadata-homogeneous session candidates around the
/// catalog's `standing` sessions: each keeps its members, and a frame joins
/// it within its own recorded split limits (D-W107). The other frames split
/// by framing within `margins`, the limits of the intake bringing them in. A
/// standing session whose members no longer share its capture key stands no
/// longer: its frames are grouped afresh. With no standing sessions, every
/// key's lights split within `margins`.
///
/// Pure and deterministic: the result depends only on each asset's ID, file
/// name and effective metadata, never on input order, storage or the current
/// time. Sessions are ordered by key, then framing, and their asset IDs
/// ascending.
#[must_use]
pub fn regroup_assets(
    assets: &[Asset],
    standing: &[StandingSession],
    margins: &FramingMargins,
) -> GroupingResult {
    let names = file_names(assets.iter());
    group_frames(&frames(assets.iter(), &names), standing, margins, Rig::None)
}

/// [`regroup_assets`] once a rig is confirmed for the sessions holding
/// `assets`: their membership is recomputed from scratch on the rig's
/// `field`, so frames share a session only when every pair of them is
/// certified to cover each other (PRJ-FR-31).
#[must_use]
pub fn regroup_on_rig(
    assets: &[Asset],
    standing: &[StandingSession],
    margins: &FramingMargins,
    field: FieldOfView,
) -> GroupingResult {
    let names = file_names(assets.iter());
    group_frames(&frames(assets.iter(), &names), standing, margins, Rig::All(field))
}

/// [`regroup_assets`] where some standing sessions have a confirmed rig:
/// `fields` maps each of their assets to that rig's field. Such a session's
/// membership is recomputed from scratch on its field, and a new frame of its
/// capture key is grouped on that field when the key's standing sessions
/// know one field only (PRJ-FR-31).
#[must_use]
pub(crate) fn regroup_on_rigs(
    assets: &[Asset],
    standing: &[StandingSession],
    margins: &FramingMargins,
    fields: &HashMap<Uuid, FieldOfView>,
    memo: Option<&PairMemo>,
) -> GroupingResult {
    let names = file_names(assets.iter());
    group_frames(&frames(assets.iter(), &names), standing, margins, Rig::Known(fields, memo))
}

/// The rig fields a grouping knows.
#[derive(Clone, Copy)]
pub(crate) enum Rig<'f> {
    /// Intake without a rig: no coverage is measured.
    None,
    /// Every session and new frame is on this field.
    All(FieldOfView),
    /// The field of a standing session's assets, by asset id, and the pair
    /// verdicts one scan measured so far.
    Known(&'f HashMap<Uuid, FieldOfView>, Option<&'f PairMemo>),
}

fn file_names<'a>(assets: impl Iterator<Item = &'a Asset>) -> Vec<String> {
    assets.map(|asset| file_name(&asset.relative_path)).collect()
}

fn frames<'a>(assets: impl Iterator<Item = &'a Asset>, names: &'a [String]) -> Vec<Frame<'a>> {
    assets
        .zip(names)
        .map(|(asset, name)| Frame { id: asset.id, name, metadata: &asset.effective })
        .collect()
}

/// Intake's grouping inside a catalog regroup, within these margins: the
/// catalog's standing sessions keep their frames ([`regroup_assets`]).
#[derive(Clone, Copy)]
pub struct Intake<'a>(pub &'a FramingMargins);

impl persistence_library::Grouping for Intake<'_> {
    fn group(&mut self, assets: &[Asset], standing: &[StandingSession]) -> GroupingResult {
        regroup_assets(assets, standing, self.0)
    }

    /// The order [`regroup_assets`] assigns frames in.
    fn capture_order(&self, assets: &[&Asset]) -> Vec<usize> {
        let names = file_names(assets.iter().copied());
        framing::capture_order(&frames(assets.iter().copied(), &names))
    }
}

/// The regroup of a session whose rig was just confirmed, on that rig's field
/// ([`regroup_on_rig`]).
#[derive(Clone, Copy)]
pub struct OnRig<'a> {
    pub margins: &'a FramingMargins,
    pub field: FieldOfView,
}

impl persistence_library::Grouping for OnRig<'_> {
    fn group(&mut self, assets: &[Asset], standing: &[StandingSession]) -> GroupingResult {
        regroup_on_rig(assets, standing, self.margins, self.field)
    }

    fn capture_order(&self, assets: &[&Asset]) -> Vec<usize> {
        Intake(self.margins).capture_order(assets)
    }
}

/// Intake where the catalog's sessions with a confirmed rig are grouped on
/// that rig's field ([`regroup_on_rigs`]).
#[derive(Clone, Copy)]
pub struct OnRigs<'a> {
    pub margins: &'a FramingMargins,
    pub fields: &'a HashMap<Uuid, FieldOfView>,
    /// The pair verdicts one scan measured, shared by its batches; `None`
    /// measures every pair again.
    pub memo: Option<&'a PairMemo>,
}

impl persistence_library::Grouping for OnRigs<'_> {
    fn group(&mut self, assets: &[Asset], standing: &[StandingSession]) -> GroupingResult {
        regroup_on_rigs(assets, standing, self.margins, self.fields, self.memo)
    }

    fn capture_order(&self, assets: &[&Asset]) -> Vec<usize> {
        Intake(self.margins).capture_order(assets)
    }
}

/// One frame as grouping reads it: a catalogued asset, or an import item the
/// import review groups before anything is written.
#[derive(Clone, Copy)]
pub(crate) struct Frame<'a> {
    pub(crate) id: Uuid,
    /// The file name; it orders frames captured at the same instant.
    pub(crate) name: &'a str,
    pub(crate) metadata: &'a CaptureMetadata,
}

/// The file name of a path, for capture order.
pub(crate) fn file_name(path: &NativePath) -> String {
    path.relative_path()
        .ok()
        .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// [`regroup_assets`] over frames.
pub(crate) fn group_frames<'a>(
    frames: &[Frame<'a>],
    standing: &'a [StandingSession],
    margins: &FramingMargins,
    rig: Rig<'_>,
) -> GroupingResult {
    let mut buckets: BTreeMap<CaptureKey, Bucket> = BTreeMap::new();
    for (index, frame) in frames.iter().enumerate() {
        let capture = derive(frame.metadata, None);
        let bucket = buckets.entry(capture.key).or_insert_with(|| Bucket {
            date_basis: capture.date_basis,
            lights: capture.light,
            members: Vec::new(),
            notes: Vec::new(),
        });
        bucket.members.push(index);
        bucket.notes.push(capture.provisional);
    }
    let mut sessions = Vec::new();
    for (key, bucket) in buckets {
        let local: Vec<Frame<'a>> = bucket.members.iter().map(|&index| frames[index]).collect();
        let splits = if bucket.lights {
            let standing = standing_in(&key, &local, standing, rig);
            // A frame already on a confirmed rig keeps that rig's field even
            // when its session no longer stands (every member changed); a
            // frame new to the catalog takes the key's field when the key's
            // standing sessions and mapped frames know exactly one.
            let new_fields: Vec<Option<FieldOfView>> = match rig {
                Rig::None => vec![None; local.len()],
                Rig::All(field) => vec![Some(field); local.len()],
                Rig::Known(known, _) => {
                    let mut fields = standing
                        .iter()
                        .filter_map(|session| session.field)
                        .chain(local.iter().filter_map(|frame| known.get(&frame.id).copied()));
                    let key_field =
                        fields.next().filter(|first| fields.all(|field| field == *first));
                    local.iter().map(|frame| known.get(&frame.id).copied().or(key_field)).collect()
                }
            };
            let memo = match rig {
                Rig::Known(_, memo) => memo,
                Rig::None | Rig::All(_) => None,
            };
            framing::split(&local, &standing, margins, &new_fields, memo)
        } else {
            vec![framing::Split {
                members: (0..local.len()).collect(),
                framing: None,
                notes: BTreeSet::new(),
            }]
        };
        let mut candidates: Vec<SessionCandidate> = splits
            .into_iter()
            .map(|split| {
                let mut provisional = split.notes;
                let mut asset_ids = BTreeSet::new();
                for member in split.members {
                    asset_ids.insert(local[member].id);
                    provisional.extend(bucket.notes[member].iter().cloned());
                }
                SessionCandidate {
                    key: key.clone(),
                    asset_ids: asset_ids.into_iter().collect(),
                    provisional: provisional.into_iter().collect(),
                    date_basis: bucket.date_basis.map(str::to_owned),
                    framing: split.framing,
                }
            })
            .collect();
        candidates.sort_by_key(|candidate| {
            (
                candidate.framing.as_ref().map_or(u32::MAX, |framing| framing.ordinal),
                candidate.asset_ids.first().copied(),
            )
        });
        sessions.extend(candidates);
    }
    GroupingResult { sessions }
}

/// The standing sessions of `key` among its frames `local`, as members of
/// `local`. A session with a member outside them no longer shares one key:
/// it stands no longer, and its members are split afresh.
fn standing_in<'a>(
    key: &CaptureKey,
    local: &[Frame<'_>],
    standing: &'a [StandingSession],
    rig: Rig<'_>,
) -> Vec<framing::Standing<'a>> {
    let position: HashMap<Uuid, usize> =
        local.iter().enumerate().map(|(index, frame)| (frame.id, index)).collect();
    standing
        .iter()
        .filter(|session| &session.key == key)
        .filter_map(|session| {
            let members = session
                .asset_ids
                .iter()
                .map(|id| position.get(id).copied())
                .collect::<Option<Vec<usize>>>()?;
            let field = match rig {
                Rig::None => None,
                Rig::All(field) => Some(field),
                Rig::Known(fields, _) => {
                    session.asset_ids.iter().find_map(|id| fields.get(id).copied())
                }
            };
            Some(framing::Standing { members, framing: session.framing.as_ref(), field })
        })
        .collect()
}

/// The frames of one key, with each frame's provisional notes.
struct Bucket {
    date_basis: Option<&'static str>,
    /// The key's frame type is light: only lights split by framing.
    lights: bool,
    members: Vec<usize>,
    notes: Vec<Vec<String>>,
}

struct Capture {
    key: CaptureKey,
    date_basis: Option<&'static str>,
    light: bool,
    provisional: Vec<String>,
}

fn derive(meta: &CaptureMetadata, site_zone: Option<&str>) -> Capture {
    let mut key =
        KeyWriter { key: KEY_VERSION.to_owned(), provisional: Vec::new(), raw: &meta.raw };

    match meta.image_type_evidence() {
        ImageTypeEvidence::Known(frame) => key.known("type", frame.as_str()),
        ImageTypeEvidence::Unclassified(text) => {
            key.known("type", &format!("unclassified:{text}"));
            key.note(format!("type: IMAGETYP {text:?} is not a recognised frame type"));
        }
        ImageTypeEvidence::Blank => key.unknown("type", "IMAGETYP is blank"),
        ImageTypeEvidence::Absent => key.unknown_from_header("type", Some("IMAGETYP")),
    }

    let night = night(meta, site_zone);
    key.provisional.extend(night.notes);
    match night.value {
        Some((date, basis)) => key.known("night", &format!("{date}@{basis}")),
        None => key.unknown("night", "no usable DATE-LOC or DATE-OBS"),
    }

    key.text("camera", meta.camera.as_deref(), Some("INSTRUME"));
    key.text("camera_id", meta.camera_id.as_deref(), Some("CAMERAID"));
    key.text("telescope", meta.telescope.as_deref(), Some("TELESCOP"));
    key.decimal("focal_length_mm", meta.focal_length_mm, None);
    key.text("filter", meta.filter.as_deref(), Some("FILTER"));
    key.decimal("exposure_s", meta.exposure_seconds.filter(|v| *v >= 0.0), Some("EXPTIME"));
    key.decimal("gain", meta.gain, Some("GAIN"));
    match meta.offset {
        Some(offset) => key.known("offset", &offset.to_string()),
        None => key.unknown_from_header("offset", None),
    }
    key.integer("binning_x", meta.binning_x, Some("XBINNING"));
    key.integer("binning_y", meta.binning_y, Some("YBINNING"));
    key.integer("width", meta.width, Some("NAXIS1"));
    key.integer("height", meta.height, Some("NAXIS2"));
    key.text("readout", meta.readout_mode.as_deref(), Some("READOUTM"));
    key.decimal("set_temp_c", meta.set_temperature_c, None);
    stacked_light(meta, &mut key);

    Capture {
        key: CaptureKey(key.key),
        date_basis: night.value.map(|(_, basis)| basis),
        light: meta.is_light() == Some(true),
        provisional: key.provisional,
    }
}

/// A light frame that is itself an integration of several (astro_plan-4k8ql).
///
/// The rule reads header evidence only, never a file name: an integration
/// count (`STACKCNT`, else `NCOMBINE`, else `NIMAGES`) above 1, or, with no
/// count at all, a `master` token in `IMAGETYP`. That is the rule calibration
/// masters use ([`crate::calibration`]); a present count decides alone. Such a
/// frame gets a `stacked=...` part in its key, so it never joins the sessions
/// of the single exposures it shares every other value with, and a note that
/// says what it looks like. The note reaches the user through the Sessions
/// list (`session.provisional`).
///
/// Known gap (shortcut): a stack that carries none of these keywords, such as
/// a Dwarf `stacked-*.fits`, is not caught. Other markers (total `EXPTIME`
/// against per-sub `EXPOSURE`, a three-axis image from a raw camera, the
/// stacker named in `SWCREATE`, a cropped size) are not in the stored
/// metadata. Add them when the extractors keep those keywords.
fn stacked_light(meta: &CaptureMetadata, key: &mut KeyWriter<'_>) {
    // `Master Light` is no recognised frame type, so it is not `is_light`.
    let master_light = meta.image_type.as_deref().is_some_and(is_master_light);
    if meta.is_light() != Some(true) && !master_light {
        return;
    }
    match meta.stack_count {
        Some(count) if count > 1 => {
            key.known("stacked", &count.to_string());
            key.note(format!(
                "stack: looks like a stacked image of {count} frames, not a single light"
            ));
        }
        None if master_light => {
            key.known("stacked", "master");
            key.note(
                "stack: looks like a stacked image (IMAGETYP says master), not a single light"
                    .to_owned(),
            );
        }
        _ => {}
    }
}

/// `IMAGETYP` naming a master of lights (`Master Light`, `MasterLight`, bare
/// `Master`), not a master dark, flat or bias.
fn is_master_light(image_type: &str) -> bool {
    let lower = image_type.to_ascii_lowercase();
    let tokens: Vec<&str> =
        lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    crate::calibration::has_master_token(image_type)
        && (tokens == ["master"]
            || tokens
                .iter()
                .any(|t| matches!(*t, "light" | "lights" | "masterlight" | "masterlights")))
}

/// Builds the injective `capture-v1|name=value|name?` encoding.
///
/// Known values are escaped so `|` and `%` inside text can never forge a field
/// boundary; an unknown field is `name?` and records why it is unknown.
struct KeyWriter<'a> {
    key: String,
    provisional: Vec<String>,
    raw: &'a BTreeMap<String, String>,
}

impl KeyWriter<'_> {
    fn known(&mut self, name: &str, value: &str) {
        self.key.push('|');
        self.key.push_str(name);
        self.key.push('=');
        for character in value.chars() {
            match character {
                '%' => self.key.push_str("%25"),
                '|' => self.key.push_str("%7C"),
                other => self.key.push(other),
            }
        }
    }

    fn unknown(&mut self, name: &str, reason: &str) {
        self.key.push('|');
        self.key.push_str(name);
        self.key.push('?');
        self.note(format!("{name}: unknown; {reason}"));
    }

    fn unknown_from_header(&mut self, name: &str, header: Option<&str>) {
        let reason = match header {
            Some(header) => match self.raw.get(header) {
                Some(value) => format!("header {header}={value:?} is not usable"),
                None => format!("header {header} is absent"),
            },
            None => "not recorded".to_owned(),
        };
        self.unknown(name, &reason);
    }

    fn note(&mut self, note: String) {
        self.provisional.push(note);
    }

    fn text(&mut self, name: &str, value: Option<&str>, header: Option<&str>) {
        match value.map(canonical_text) {
            Some(Some(text)) => self.known(name, &text),
            Some(None) => self.unknown(name, "value is blank"),
            None => self.unknown_from_header(name, header),
        }
    }

    fn decimal(&mut self, name: &str, value: Option<f64>, header: Option<&str>) {
        match value.and_then(canonical_decimal) {
            Some(text) => self.known(name, &text),
            None => self.unknown_from_header(name, header),
        }
    }

    fn integer(&mut self, name: &str, value: Option<u32>, header: Option<&str>) {
        match value {
            Some(value) => self.known(name, &value.to_string()),
            None => self.unknown_from_header(name, header),
        }
    }
}

/// Trimmed NFC text; blank text is not evidence.
fn canonical_text(value: &str) -> Option<String> {
    let text: String = value.trim().nfc().collect();
    (!text.is_empty()).then_some(text)
}

/// Shortest round-trip decimal of a finite value, with negative zero folded
/// into zero so `-0`, `0` and `0.0` share one encoding.
fn canonical_decimal(value: f64) -> Option<String> {
    // Adding positive zero maps -0.0 to +0.0 and leaves every other value as is.
    value.is_finite().then(|| (value + 0.0).to_string())
}

struct Night {
    value: Option<(Date, &'static str)>,
    notes: Vec<String>,
}

/// The capture key a frame of `meta` groups under, as indexing derives it.
pub(crate) fn capture_key(meta: &CaptureMetadata, site_zone: Option<&str>) -> CaptureKey {
    derive(meta, site_zone).key
}

/// The observing night sessions are keyed by, for naming templates' `{date}`.
pub(crate) fn observing_night(meta: &CaptureMetadata, site_zone: Option<&str>) -> Option<Date> {
    night(meta, site_zone).value.map(|(date, _)| date)
}

/// When a frame was captured, for capture order: `DATE-OBS` in UTC, else
/// `DATE-LOC`; `None` without a time of day.
fn capture_instant(meta: &CaptureMetadata) -> Option<PrimitiveDateTime> {
    let parse = |raw: Option<&str>| match parse_header_time(raw?)? {
        HeaderTime::DateTime(time, offset) => to_utc(time, offset),
        HeaderTime::Date(_) => None,
    };
    parse(meta.date_obs.as_deref()).or_else(|| parse(meta.date_local.as_deref()))
}

/// Header-derived observing night; never consults the clock.
///
/// Precedence: `DATE-LOC` with a time of day (local noon boundary), then
/// `DATE-OBS` in the Site zone when known (the one rule), else plus site
/// longitude (mean solar noon, only for a Site with no zone), then the provisional UTC
/// date of `DATE-OBS`. Skipped evidence is named in the notes.
fn night(meta: &CaptureMetadata, site_zone: Option<&str>) -> Night {
    let mut notes = Vec::new();
    if let Some(raw) = meta.date_local.as_deref() {
        match parse_header_time(raw) {
            Some(HeaderTime::DateTime(local, _)) => {
                if let Some(date) = noon_night(local) {
                    return Night { value: Some((date, BASIS_DATE_LOC)), notes };
                }
                notes.push(format!("night: DATE-LOC={raw:?} is outside the supported date range"));
            }
            Some(HeaderTime::Date(_)) => {
                notes.push(format!(
                    "night: DATE-LOC={raw:?} has no time of day for the noon boundary"
                ));
            }
            None => notes.push(format!("night: DATE-LOC={raw:?} is not a valid date-time")),
        }
    }

    let observed = meta.date_obs.as_deref().map(|raw| (raw, parse_header_time(raw)));
    let utc = match observed {
        Some((_, Some(HeaderTime::DateTime(time, offset)))) => to_utc(time, offset),
        _ => None,
    };
    if let Some(utc) = utc {
        // The Site's own zone first: the one observing-night rule. The
        // longitude rule below only serves a Site with no zone yet, and its
        // distinct basis tag marks those keys for re-keying.
        if let Some(zone) = site_zone {
            match sessions::observing_night_in_zone(utc.assume_utc(), zone) {
                Ok(date) => return Night { value: Some((date, BASIS_SITE_ZONE)), notes },
                Err(error) => notes.push(format!("night: site zone {zone:?}: {error}")),
            }
        }
        match meta.site_longitude_deg.map(east_longitude) {
            Some(Some(longitude)) => {
                let shift = Duration::seconds_f64(longitude * 240.0);
                if let Some(date) = utc.checked_add(shift).and_then(noon_night) {
                    return Night { value: Some((date, BASIS_LONGITUDE)), notes };
                }
            }
            Some(None) => notes.push("night: site longitude is outside -180..360 degrees".into()),
            None => {}
        }
    }

    match observed {
        Some((_, Some(HeaderTime::Date(date)))) => provisional_utc(date, notes),
        Some((_, Some(HeaderTime::DateTime(..)))) => {
            if let Some(utc) = utc {
                provisional_utc(utc.date(), notes)
            } else {
                notes.push("night: DATE-OBS is outside the supported date range".into());
                Night { value: None, notes }
            }
        }
        Some((raw, None)) => {
            notes.push(format!("night: DATE-OBS={raw:?} is not a valid date-time"));
            Night { value: None, notes }
        }
        None => Night { value: None, notes },
    }
}

fn provisional_utc(date: Date, mut notes: Vec<String>) -> Night {
    notes.push("night: provisional UTC date; no DATE-LOC time or site longitude".into());
    Night { value: Some((date, BASIS_UTC)), notes }
}

/// The calendar date whose noon starts the night containing `time`.
fn noon_night(time: PrimitiveDateTime) -> Option<Date> {
    time.checked_sub(Duration::hours(12)).map(PrimitiveDateTime::date)
}

/// Longitude in `-180..=180`, accepting the `0..360` east-positive form.
fn east_longitude(degrees: f64) -> Option<f64> {
    if !(-180.0..=360.0).contains(&degrees) {
        return None;
    }
    Some(if degrees > 180.0 { degrees - 360.0 } else { degrees })
}

fn to_utc(time: PrimitiveDateTime, offset: Option<UtcOffset>) -> Option<PrimitiveDateTime> {
    let Some(offset) = offset else {
        return Some(time);
    };
    let shift = Duration::seconds(i64::from(offset.whole_seconds()));
    time.checked_sub(shift)
}

enum HeaderTime {
    Date(Date),
    DateTime(PrimitiveDateTime, Option<UtcOffset>),
}

/// Parse FITS/ISO `YYYY-MM-DD[(T| )HH:MM[:SS[.fff…]]][Z|±HH[:]MM]`.
///
/// FITS single quotes are tolerated. Fractions beyond nanoseconds are
/// truncated; anything else malformed (including leap second 60) is `None`.
fn parse_header_time(raw: &str) -> Option<HeaderTime> {
    let text = raw.trim().trim_matches('\'').trim();
    let bytes = text.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = i32::try_from(digits(&bytes[0..4])?).ok()?;
    let month = Month::try_from(u8::try_from(digits(&bytes[5..7])?).ok()?).ok()?;
    let day = u8::try_from(digits(&bytes[8..10])?).ok()?;
    let date = Date::from_calendar_date(year, month, day).ok()?;
    if bytes.len() == 10 {
        return Some(HeaderTime::Date(date));
    }
    if !matches!(bytes[10], b'T' | b' ') {
        return None;
    }

    let mut rest = &bytes[11..];
    let hour = take_two(&mut rest)?;
    expect(&mut rest, b':')?;
    let minute = take_two(&mut rest)?;
    let mut second = 0;
    let mut nanos = 0_u32;
    if rest.first() == Some(&b':') {
        rest = &rest[1..];
        second = take_two(&mut rest)?;
        if rest.first() == Some(&b'.') {
            rest = &rest[1..];
            let length = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
            if length == 0 {
                return None;
            }
            let mut scale = 100_000_000_u32;
            for byte in &rest[..length.min(9)] {
                nanos += u32::from(byte - b'0') * scale;
                scale /= 10;
            }
            rest = &rest[length..];
        }
    }
    let time = Time::from_hms_nano(hour, minute, second, nanos).ok()?;

    let offset = match rest {
        [] => None,
        [b'Z' | b'z'] => Some(UtcOffset::UTC),
        [sign @ (b'+' | b'-'), zone @ ..] => {
            let mut zone = zone;
            let hours = i8::try_from(take_two(&mut zone)?).ok()?;
            if zone.first() == Some(&b':') {
                zone = &zone[1..];
            }
            let minutes = i8::try_from(take_two(&mut zone)?).ok()?;
            // `time` accepts offset hours through 25; a real zone stops at 23.
            if !zone.is_empty() || hours > 23 {
                return None;
            }
            let sign = if *sign == b'-' { -1 } else { 1 };
            Some(UtcOffset::from_hms(sign * hours, sign * minutes, 0).ok()?)
        }
        _ => return None,
    };
    Some(HeaderTime::DateTime(PrimitiveDateTime::new(date, time), offset))
}

fn digits(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0_u32, |value, byte| {
        byte.is_ascii_digit().then(|| value * 10 + u32::from(byte - b'0'))
    })
}

fn take_two(rest: &mut &[u8]) -> Option<u8> {
    let (head, tail) = rest.split_at_checked(2)?;
    *rest = tail;
    u8::try_from(digits(head)?).ok()
}

fn expect(rest: &mut &[u8], byte: u8) -> Option<()> {
    let (first, tail) = rest.split_first()?;
    if *first != byte {
        return None;
    }
    *rest = tail;
    Some(())
}

#[cfg(test)]
mod offset_tests {
    use super::capture_instant;
    use crate::CaptureMetadata;
    use time::macros::datetime;

    fn instant(date_obs: &str) -> Option<time::PrimitiveDateTime> {
        let meta = CaptureMetadata {
            date_obs: Some(date_obs.into()),
            date_local: Some("2026-09-01T20:00:00".into()),
            ..CaptureMetadata::default()
        };
        capture_instant(&meta)
    }

    #[test]
    fn an_offset_past_23_hours_falls_back_to_date_loc() {
        let local = Some(datetime!(2026-09-01 20:00:00));
        assert_eq!(instant("2026-09-01T12:00:00+25:00"), local);
        assert_eq!(instant("2026-09-01T12:00:00-24:00"), local);
        assert_eq!(instant("2026-09-01T12:00:00+2400"), local);
    }

    #[test]
    fn a_23_59_offset_is_a_real_zone() {
        assert_eq!(instant("2026-09-01T12:00:00+23:59"), Some(datetime!(2026-08-31 12:01:00)));
        assert_eq!(instant("2026-09-01T12:00:00-2359"), Some(datetime!(2026-09-02 11:59:00)));
    }
}

#[cfg(test)]
mod site_zone_tests {
    use super::{night, BASIS_LONGITUDE, BASIS_SITE_ZONE};
    use crate::CaptureMetadata;
    use time::macros::date;

    fn meta(date_obs: &str) -> CaptureMetadata {
        CaptureMetadata {
            date_obs: Some(date_obs.to_owned()),
            site_longitude_deg: Some(151.2),
            ..CaptureMetadata::default()
        }
    }

    #[test]
    fn site_zone_names_the_night_and_beats_the_longitude_rule() {
        // 15:00Z on Dec 22 is 02:00 Dec 23 in Sydney (+11, DST): night of Dec 22.
        let found = night(&meta("2026-12-22T15:00:00"), Some("Australia/Sydney"));
        assert_eq!(found.value, Some((date!(2026 - 12 - 22), BASIS_SITE_ZONE)));
    }

    #[test]
    fn no_zone_keeps_the_marked_longitude_fallback() {
        let found = night(&meta("2026-12-22T15:00:00"), None);
        assert_eq!(found.value.map(|(_, basis)| basis), Some(BASIS_LONGITUDE));
    }

    #[test]
    fn unknown_zone_is_noted_and_falls_back() {
        let found = night(&meta("2026-12-22T15:00:00"), Some("Not/AZone"));
        assert_eq!(found.value.map(|(_, basis)| basis), Some(BASIS_LONGITUDE));
        assert!(found.notes.iter().any(|n| n.contains("Not/AZone")));
    }
}
