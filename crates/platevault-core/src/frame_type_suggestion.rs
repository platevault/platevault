// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Heuristic frame-type suggestion (spec 053, research doc 078).
//!
//! When `IMAGETYP` is missing, unmapped or wrong, an opt-in, sampled pass
//! measures each frame's background level and suggests `light`, `dark`,
//! `flat` or `bias` with a confidence and the measured reason. It rests only
//! on the sampled median level, the sampled range and the exposure (FR-002):
//! never on headers, names or folders. A suggestion is advisory; accepting it
//! is the caller's explicit action, recorded with `heuristic_suggestion`
//! provenance and its confidence (FR-010). `dark_flat` is never suggested
//! (FR-013): [`SuggestedFrameType`] has no such variant.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use metadata_core::FrameType;
use platevault_pixels::level::{sample_level, LevelSample, SampleGrid, MIN_VALID_SAMPLES};
use platevault_pixels::{Container, PixelError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::grouping::OnRigs;
use crate::library::{blocking, ConfirmedCorrection, Library};
use crate::{Asset, Availability, CorrectionInput, ExpectedAsset, ImageTypeEvidence, LibraryError};

/// The classification provenance of an accepted suggestion (FR-010), distinct
/// from `imagetyp_header`, `xisf_property` and `manual_override`.
pub const HEURISTIC_SUGGESTION: &str = "heuristic_suggestion";

/// Median at or above this fraction of full scale on a raw sub: flat (FR-003).
/// A lower bound, not a window: bright panels read higher.
pub const FLAT_MIN_FRACTION: f64 = 0.40;
/// Below this fraction a frame is not a flat; 20-40% is the empty dead zone.
pub const NOT_FLAT_MAX_FRACTION: f64 = 0.20;
/// A sampled maximum at or below this means normalized [0,1] data (FR-005).
pub const NORMALIZED_MAX: f64 = 1.5;
/// Exposure at or below this is "at the camera minimum" when the camera's own
/// minimum is unknown.
pub const BIAS_MAX_EXPOSURE_S: f64 = 0.01;
/// Flats in the research corpus ran 0.1-7 s. A flat-level frame exposed
/// longer than this is still a high-confidence flat (FR-003: the level is a
/// lower bound, exposure only a confirmer), but its reason says so.
pub const FLAT_MAX_EXPOSURE_S: f64 = 60.0;
/// Sampled values below this rule out normalized [0,1] data.
pub const NORMALIZED_MIN: f64 = -0.5;
/// Float data above [0,1] is read against a 16-bit container.
/// shortcut: assumes 16-bit raws stored as floats; upgrade when a float raw
/// records its own range (research 078 open item #1).
const FLOAT_RAW_FULL_SCALE: f64 = 65535.0;

/// A type the heuristic may suggest. No `dark_flat` (FR-013).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SuggestedFrameType {
    Light,
    Dark,
    Flat,
    Bias,
}

impl SuggestedFrameType {
    #[must_use]
    pub const fn frame_type(self) -> FrameType {
        match self {
            Self::Light => FrameType::Light,
            Self::Dark => FrameType::Dark,
            Self::Flat => FrameType::Flat,
            Self::Bias => FrameType::Bias,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.frame_type().as_str()
    }
}

/// How sure the suggestion is (Constitution §II).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Confidence {
    Low,
    Medium,
    High,
}

impl Confidence {
    /// The value persisted with an accepted suggestion, in [0, 1].
    #[must_use]
    pub const fn score(self) -> f64 {
        match self {
            Self::High => 0.9,
            Self::Medium => 0.6,
            Self::Low => 0.3,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

/// What the measurement points to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict {
    /// One type.
    Type(SuggestedFrameType),
    /// Several types the measurement cannot tell apart, such as "light or
    /// dark"; never resolved by guessing (FR-004).
    OneOf(Vec<SuggestedFrameType>),
    /// Normalized data: a master or processed frame; no raw type (FR-005).
    MasterOrProcessed,
}

/// The inputs of one suggestion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measured {
    /// Sampled level of the first plane.
    pub level: LevelSample,
    /// `EXPTIME` in seconds, when the frame records one.
    pub exposure_s: Option<f64>,
    /// The camera's minimum exposure, when known.
    pub camera_min_exposure_s: Option<f64>,
}

/// One frame's advisory suggestion (FR-006).
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub verdict: Verdict,
    pub confidence: Confidence,
    /// The measured reason, for the user.
    pub reason: String,
    /// Median as a fraction of full scale; `None` for normalized data.
    pub median_fraction: Option<f64>,
    pub measured: Measured,
}

/// An accepted suggestion, as it is recorded (FR-010).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AcceptedSuggestion {
    pub frame_type: FrameType,
    /// Always [`HEURISTIC_SUGGESTION`].
    pub evidence_source: &'static str,
    pub confidence: f64,
}

impl Suggestion {
    /// The types this suggestion proposes; empty for a master.
    #[must_use]
    pub fn candidates(&self) -> Vec<SuggestedFrameType> {
        match &self.verdict {
            Verdict::Type(kind) => vec![*kind],
            Verdict::OneOf(kinds) => kinds.clone(),
            Verdict::MasterOrProcessed => Vec::new(),
        }
    }

    /// Whether the frame's recorded `labeled` type contradicts this
    /// measurement strongly enough to flag (FR-008): a high-confidence
    /// verdict whose candidates exclude it. A flag only asks for review; no
    /// caller re-types the frame.
    #[must_use]
    pub fn contradicts(&self, labeled: FrameType) -> bool {
        self.confidence == Confidence::High
            && !self.candidates().iter().any(|kind| kind.frame_type() == labeled)
    }

    /// Only a high-confidence single type may be pre-selected for batch
    /// acceptance; everything else needs an explicit choice.
    #[must_use]
    pub fn preselect(&self) -> bool {
        self.confidence == Confidence::High && matches!(self.verdict, Verdict::Type(_))
    }

    /// Records the user's explicit acceptance of `choice`. `None` when
    /// `choice` is not one of the candidates.
    #[must_use]
    pub fn accept(&self, choice: SuggestedFrameType) -> Option<AcceptedSuggestion> {
        self.candidates().contains(&choice).then(|| AcceptedSuggestion {
            frame_type: choice.frame_type(),
            evidence_source: HEURISTIC_SUGGESTION,
            confidence: self.confidence.score(),
        })
    }
}

/// Applies the research 078 §3 rules to one measurement.
///
/// # Errors
///
/// The reason, when `measured` holds fewer than [`MIN_VALID_SAMPLES`] valid
/// samples (the sampler's own floor) or a non-finite or
/// inconsistent level: no rule applies, so nothing is suggested.
pub fn suggest(measured: Measured) -> Result<Suggestion, String> {
    use SuggestedFrameType::{Bias, Dark, Flat, Light};
    let level = measured.level;
    let finite = level.median.is_finite() && level.min.is_finite() && level.max.is_finite();
    if level.samples < MIN_VALID_SAMPLES
        || !finite
        || !(level.min <= level.median && level.median <= level.max)
    {
        return Err(format!(
            "no valid measurement: {} samples (at least {MIN_VALID_SAMPLES} needed), median {}, \
             range {} to {}",
            level.samples, level.median, level.min, level.max
        ));
    }
    let exposure = measured.exposure_s.filter(|value| value.is_finite() && *value >= 0.0);
    let exposure_text = exposure
        .map_or_else(|| "exposure unknown".to_owned(), |value| format!("exposure {value} s"));
    let build = |verdict, confidence, median_fraction, reason: String| Suggestion {
        verdict,
        confidence,
        reason,
        median_fraction,
        measured,
    };
    // The measured range alone, never BITPIX or the container's range: float
    // data and integers scaled by BSCALE into [0, 1] are both normalized
    // (research 078 §4.3).
    if level.min >= NORMALIZED_MIN && level.max <= NORMALIZED_MAX {
        return Ok(build(
            Verdict::MasterOrProcessed,
            Confidence::Medium,
            None,
            format!(
                "sampled range {:.3} to {:.3} lies in the normalized range \
                 [{NORMALIZED_MIN}, {NORMALIZED_MAX}]: normalized master or processed frame, \
                 raw level rule not applied",
                level.min, level.max
            ),
        ));
    }
    let full_scale = level.full_scale.unwrap_or(FLOAT_RAW_FULL_SCALE);
    if !full_scale.is_finite() || full_scale <= 0.0 {
        return Ok(build(
            Verdict::OneOf(vec![Light, Dark, Flat, Bias]),
            Confidence::Low,
            None,
            format!("scaled full scale {full_scale} is not positive: no level rule applies"),
        ));
    }
    let fraction = level.median / full_scale;
    let measured_text = format!(
        "median {:.1}% of full scale ({:.0} of {full_scale:.0}), {exposure_text}",
        fraction * 100.0,
        level.median
    );
    let (verdict, confidence, conclusion) = if fraction >= FLAT_MIN_FRACTION {
        if exposure.is_some_and(|value| value > FLAT_MAX_EXPOSURE_S) {
            (
                Verdict::Type(Flat),
                Confidence::High,
                "flat, at an unusually long exposure for a flat",
            )
        } else {
            (Verdict::Type(Flat), Confidence::High, "flat")
        }
    } else if fraction >= NOT_FLAT_MAX_FRACTION {
        (
            Verdict::OneOf(vec![Flat, Light]),
            Confidence::Low,
            "between 20% and 40%: faint flat or bright light",
        )
    } else {
        let bias_limit = measured
            .camera_min_exposure_s
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map_or(BIAS_MAX_EXPOSURE_S, |minimum| (minimum * 2.0).max(minimum + 0.001));
        match exposure {
            Some(value) if value <= bias_limit => (
                Verdict::Type(Bias),
                Confidence::Medium,
                "low level at the camera minimum exposure: bias",
            ),
            Some(_) => {
                (Verdict::OneOf(vec![Light, Dark]), Confidence::Low, "low level: light or dark")
            }
            None => (
                Verdict::OneOf(vec![Light, Dark, Bias]),
                Confidence::Low,
                "low level without an exposure: light, dark or bias",
            ),
        }
    };
    Ok(build(verdict, confidence, Some(fraction), format!("{measured_text}; {conclusion}")))
}

/// Asks for the opt-in deep classify of one session (FR-011). The pass runs
/// only when a caller builds this for a session the user chose.
#[derive(Clone, Debug)]
pub struct DeepClassifyRequest {
    pub session_id: String,
    pub grid: SampleGrid,
    pub camera_min_exposure_s: Option<f64>,
}

/// One frame to measure.
#[derive(Clone, Debug)]
pub struct FrameToMeasure {
    pub path: PathBuf,
    pub exposure_s: Option<f64>,
}

/// What the pass made of one frame.
#[derive(Clone, Debug, PartialEq)]
pub enum FrameOutcome {
    Suggested(Suggestion),
    /// No suggestion: unreadable, unsupported or too small; never a
    /// fabricated type.
    CouldNotMeasure(String),
    /// The pass was canceled before this frame.
    Skipped,
}

/// One session's deep-classify results, in frame order.
#[derive(Clone, Debug, PartialEq)]
pub struct DeepClassifyReport {
    pub session_id: String,
    pub outcomes: Vec<FrameOutcome>,
}

/// Measures each frame with a sampled read and suggests its type. A frame it
/// cannot measure is reported, not guessed; cancellation skips the rest.
#[must_use]
pub fn deep_classify(
    request: &DeepClassifyRequest,
    frames: &[FrameToMeasure],
    canceled: &AtomicBool,
) -> DeepClassifyReport {
    let outcomes = frames
        .iter()
        .map(|frame| {
            if canceled.load(Ordering::Acquire) {
                return FrameOutcome::Skipped;
            }
            match measure(&frame.path, request.grid, canceled) {
                Ok(level) => match suggest(Measured {
                    level,
                    exposure_s: frame.exposure_s,
                    camera_min_exposure_s: request.camera_min_exposure_s,
                }) {
                    Ok(suggestion) => FrameOutcome::Suggested(suggestion),
                    Err(reason) => FrameOutcome::CouldNotMeasure(reason),
                },
                Err(PixelError::Canceled) => FrameOutcome::Skipped,
                Err(error) => FrameOutcome::CouldNotMeasure(error.to_string()),
            }
        })
        .collect();
    DeepClassifyReport { session_id: request.session_id.clone(), outcomes }
}

fn container(path: &Path) -> Option<Container> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "fits" | "fit" | "fts" => Some(Container::Fits),
        "xisf" => Some(Container::Xisf),
        _ => None,
    }
}

fn measure(
    path: &Path,
    grid: SampleGrid,
    canceled: &AtomicBool,
) -> Result<LevelSample, PixelError> {
    let container = container(path).ok_or_else(|| {
        PixelError::Unsupported("only FITS and XISF pixel data can be sampled".into())
    })?;
    // Unbuffered: each patch row is one short positioned read, and a buffer
    // would refill on every seek (FR-011).
    let mut file = File::open(path)?;
    sample_level(container, &mut file, grid, canceled)
}

/// The `IMAGETYP` a frame records, as the shared normalization table reads
/// it: what the user would call unknown, unmapped or labeled (FR-001). On
/// `FrameSuggestionRow::imagetyp` it is the header's, which a catalog
/// correction never changes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RecordedImageType {
    Absent,
    Blank,
    /// A normalized type: `light`, `dark`, `bias` or `flat`.
    Known {
        frame_type: String,
    },
    /// Text that names no recognised type.
    Unrecognised {
        text: String,
    },
}

/// What the pass made of one frame, for the review surface.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum FrameSuggestion {
    Suggested {
        /// The proposed types; empty for a master or processed frame.
        candidates: Vec<SuggestedFrameType>,
        master_or_processed: bool,
        confidence: Confidence,
        /// The value persisted if the user accepts (FR-010), in [0, 1].
        confidence_score: f64,
        reason: String,
        /// Median as a fraction of full scale; `None` for normalized data.
        median_fraction: Option<f64>,
        /// Eligible for batch acceptance (FR-009).
        preselect: bool,
        /// The recorded `IMAGETYP` contradicts a strong measurement (FR-008).
        disagrees_with_imagetyp: bool,
    },
    /// Unreadable, unsupported, missing, too small or canceled: never a
    /// fabricated type.
    CouldNotMeasure { reason: String },
}

/// One frame of a session with its recorded `IMAGETYP` and its suggestion.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FrameSuggestionRow {
    pub asset_id: Uuid,
    /// The header's `IMAGETYP`, as the file records it.
    pub imagetyp: RecordedImageType,
    /// The type the catalog records now, a correction overlaid on the header:
    /// what an Accept replaces.
    pub recorded: RecordedImageType,
    pub suggestion: FrameSuggestion,
}

/// A session's deep-classify result, in the session's asset order.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionFrameSuggestions {
    pub session_id: Uuid,
    pub frames: Vec<FrameSuggestionRow>,
}

/// Runs the opt-in deep classify over one session's recorded frames (FR-001,
/// FR-011) and pairs each suggestion with the frame's recorded `IMAGETYP`
/// (FR-008). Read-only: the catalog and the files are only read, and nothing
/// is applied (FR-007, FR-012).
///
/// shortcut: measures every recorded asset, so a copy of one capture in two
/// locations is measured twice, and passes no camera minimum exposure, so bias
/// uses the default limit; upgrade when the review shows copies twice or a
/// rig records its camera minimum.
///
/// # Errors
/// `NotFound` for an unknown session and the catalog's read failures. A frame
/// that cannot be measured is a [`FrameSuggestion::CouldNotMeasure`] row, not
/// an error.
pub async fn suggest_for_session(
    library: &Library,
    session_id: Uuid,
) -> Result<SessionFrameSuggestions, LibraryError> {
    let catalog = library.catalog();
    let detail = catalog.session(session_id).await?;
    // A root this host cannot decode degrades its own frames only; a catalog
    // read failure still fails the call.
    let mut roots: HashMap<Uuid, Result<PathBuf, String>> = HashMap::new();
    let mut paths: Vec<Result<PathBuf, String>> = Vec::with_capacity(detail.assets.len());
    for asset in &detail.assets {
        if asset.availability != Availability::Available {
            paths.push(Err(format!("the frame is {:?}", asset.availability)));
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = roots.entry(asset.location_id) {
            let location = catalog.location(asset.location_id).await?;
            slot.insert(location.path.to_path_buf().map_err(|error| error.to_string()));
        }
        paths.push(match (&roots[&asset.location_id], asset.relative_path.relative_path()) {
            (Ok(root), Ok(relative)) => Ok(root.join(relative)),
            (Err(reason), _) => Err(format!("the location's path cannot be read here: {reason}")),
            (Ok(_), Err(error)) => Err(error.to_string()),
        });
    }
    let frames: Vec<FrameToMeasure> = detail
        .assets
        .iter()
        .zip(&paths)
        .filter_map(|(asset, path)| {
            path.as_ref().ok().map(|path| FrameToMeasure {
                path: path.clone(),
                exposure_s: asset.effective.exposure_seconds,
            })
        })
        .collect();
    let request = DeepClassifyRequest {
        session_id: session_id.to_string(),
        grid: SampleGrid::DEFAULT,
        camera_min_exposure_s: None,
    };
    let report =
        blocking(move || Ok(deep_classify(&request, &frames, &AtomicBool::new(false)))).await?;
    let mut outcomes = report.outcomes.into_iter();
    let rows = detail
        .assets
        .iter()
        .zip(paths)
        .map(|(asset, path)| {
            let outcome = match path {
                Ok(_) => outcomes.next().unwrap_or(FrameOutcome::Skipped),
                Err(reason) => FrameOutcome::CouldNotMeasure(reason),
            };
            row(asset, outcome)
        })
        .collect();
    Ok(SessionFrameSuggestions { session_id, frames: rows })
}

/// The user's explicit accept of one frame's suggested type (FR-007).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FrameTypeChoice {
    pub asset_id: Uuid,
    /// One of the types the frame's suggestion proposes.
    pub frame_type: SuggestedFrameType,
    /// The user knowingly replaces the type the frame already records (FR-007).
    pub replace_recorded: bool,
}

/// Records the user's accepted frame types for frames of one session (spec
/// 053 FR-007, FR-009, FR-010).
///
/// Each frame is measured again now, so the type and the confidence recorded
/// are the library's own reading and never a caller's claim; a type the
/// measurement does not propose is refused. A recorded value is replaced only
/// for a choice with `replace_recorded`. The type is a catalog correction
/// with source `heuristic_suggestion` and the suggestion's confidence, so it
/// regroups the frames like any correction; the file is not written. Every
/// choice is applied or none.
///
/// # Errors
/// `NotFound` for an unknown session; `InvalidInput` for no choices, a frame
/// outside the session or twice, a type the measurement does not propose, a
/// frame already at the type, a recorded type replaced without
/// `replace_recorded`, or a regroup that replaces a session an open Project
/// holds; `Conflict` for stale `expected`.
pub async fn apply_for_session(
    library: &Library,
    session_id: Uuid,
    expected: &[ExpectedAsset],
    choices: &[FrameTypeChoice],
) -> Result<ConfirmedCorrection, LibraryError> {
    if choices.is_empty() {
        return Err(LibraryError::invalid_field("choices", "no frame types chosen"));
    }
    let detail = library.catalog().session(session_id).await?;
    let members: HashMap<Uuid, &Asset> =
        detail.assets.iter().map(|asset| (asset.id, asset)).collect();
    if let Some(stray) = expected.iter().find(|item| !members.contains_key(&item.asset_id)) {
        return Err(LibraryError::invalid_field(
            "expected",
            format!("frame {} is not in session {session_id}", stray.asset_id),
        ));
    }
    let report = suggest_for_session(library, session_id).await?;
    let rows: HashMap<Uuid, &FrameSuggestionRow> =
        report.frames.iter().map(|row| (row.asset_id, row)).collect();
    let mut corrections = Vec::with_capacity(choices.len());
    let mut confidence = std::collections::BTreeMap::new();
    for (index, choice) in choices.iter().enumerate() {
        let refuse = |message: String| {
            Err(LibraryError::invalid_field(&format!("choices.{index}"), message))
        };
        let asset = choice.asset_id;
        let (Some(frame), Some(row)) = (members.get(&asset), rows.get(&asset)) else {
            return refuse(format!("frame {asset} is not in session {session_id}"));
        };
        if confidence.contains_key(&asset) {
            return refuse(format!("frame {asset} is chosen twice"));
        }
        let FrameSuggestion::Suggested { candidates, confidence_score, .. } = &row.suggestion
        else {
            return refuse(format!("frame {asset} could not be measured"));
        };
        if !candidates.contains(&choice.frame_type) {
            return refuse(format!(
                "frame {asset} is not suggested as {}",
                choice.frame_type.as_str()
            ));
        }
        match frame.effective.image_type_evidence() {
            ImageTypeEvidence::Known(recorded) if recorded == choice.frame_type.frame_type() => {
                return refuse(format!("frame {asset} already records this type"));
            }
            ImageTypeEvidence::Known(_) | ImageTypeEvidence::Unclassified(_)
                if !choice.replace_recorded =>
            {
                return refuse(format!("frame {asset} records a type; replacing it is explicit"));
            }
            // No recorded type, or one the user chose to replace.
            _ => {}
        }
        confidence.insert(asset, *confidence_score);
        corrections.push(CorrectionInput {
            asset_id: asset,
            field: "imageType".to_owned(),
            value: serde_json::Value::String(image_type_text(choice.frame_type).to_owned()),
        });
    }
    library.refuse_undeliverable(expected, &corrections, None).await?;
    let margins = library.framing_margins().await?;
    let fields = library.rig_fields().await?;
    let outcome = library
        .catalog()
        .apply_suggested_corrections(
            session_id,
            expected,
            &corrections,
            &confidence,
            OnRigs { margins: &margins, fields: &fields, memo: None },
        )
        .await?;
    let association_refresh = match library.refresh_sessions(&outcome).await {
        Ok(()) => None,
        Err(error) => Some(error.response(Some(session_id), None)),
    };
    Ok(ConfirmedCorrection { outcome, association_refresh })
}

/// The `IMAGETYP` text a suggested type is recorded as.
const fn image_type_text(frame_type: SuggestedFrameType) -> &'static str {
    match frame_type {
        SuggestedFrameType::Light => "Light",
        SuggestedFrameType::Dark => "Dark",
        SuggestedFrameType::Flat => "Flat",
        SuggestedFrameType::Bias => "Bias",
    }
}

fn row(asset: &Asset, outcome: FrameOutcome) -> FrameSuggestionRow {
    // The header's value, never a catalog correction: `observed` is what the
    // file records, `effective` overlays the user's corrections on it.
    let evidence = asset.observed.image_type_evidence();
    let labeled = match &evidence {
        ImageTypeEvidence::Known(frame) => Some(*frame),
        ImageTypeEvidence::Absent
        | ImageTypeEvidence::Blank
        | ImageTypeEvidence::Unclassified(_) => None,
    };
    let imagetyp = recorded_image_type(evidence);
    // What the catalog records now, normalised as the apply path reads it.
    let recorded = recorded_image_type(asset.effective.image_type_evidence());
    let suggestion = match outcome {
        FrameOutcome::Suggested(suggestion) => FrameSuggestion::Suggested {
            candidates: suggestion.candidates(),
            master_or_processed: suggestion.verdict == Verdict::MasterOrProcessed,
            confidence: suggestion.confidence,
            confidence_score: suggestion.confidence.score(),
            preselect: suggestion.preselect(),
            disagrees_with_imagetyp: labeled.is_some_and(|frame| suggestion.contradicts(frame)),
            median_fraction: suggestion.median_fraction,
            reason: suggestion.reason,
        },
        FrameOutcome::CouldNotMeasure(reason) => FrameSuggestion::CouldNotMeasure { reason },
        FrameOutcome::Skipped => {
            FrameSuggestion::CouldNotMeasure { reason: "the pass was canceled".to_owned() }
        }
    };
    FrameSuggestionRow { asset_id: asset.id, imagetyp, recorded, suggestion }
}

fn recorded_image_type(evidence: ImageTypeEvidence<'_>) -> RecordedImageType {
    match evidence {
        ImageTypeEvidence::Absent => RecordedImageType::Absent,
        ImageTypeEvidence::Blank => RecordedImageType::Blank,
        ImageTypeEvidence::Known(frame) => {
            RecordedImageType::Known { frame_type: frame.as_str().to_owned() }
        }
        ImageTypeEvidence::Unclassified(text) => {
            RecordedImageType::Unrecognised { text: text.into_owned() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suggested(measured: Measured) -> Suggestion {
        suggest(measured).unwrap()
    }

    fn empty(median: f64, min: f64, max: f64, samples: usize) -> Measured {
        Measured {
            level: LevelSample { median, min, max, samples, full_scale: Some(65535.0) },
            exposure_s: Some(0.0),
            camera_min_exposure_s: None,
        }
    }

    #[test]
    fn an_empty_measurement_is_no_suggestion() {
        let reason = suggest(empty(f64::NAN, f64::NAN, f64::NAN, 0)).unwrap_err();
        assert!(reason.contains("no valid"), "{reason}");
    }

    #[test]
    fn fewer_than_the_sampler_floor_is_no_suggestion() {
        let bright = |samples| Measured {
            level: LevelSample {
                median: 65535.0,
                min: 65535.0,
                max: 65535.0,
                samples,
                full_scale: None,
            },
            exposure_s: Some(0.0),
            camera_min_exposure_s: None,
        };
        for samples in [1, MIN_VALID_SAMPLES - 1] {
            let reason = suggest(bright(samples)).unwrap_err();
            assert!(reason.contains(&format!("{samples} samples")), "{reason}");
        }
        let suggestion = suggest(bright(MIN_VALID_SAMPLES)).unwrap();
        assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
    }

    #[test]
    fn a_nan_measurement_is_no_suggestion() {
        assert!(suggest(empty(f64::NAN, f64::NAN, f64::NAN, 4096)).is_err());
        assert!(suggest(empty(f64::NAN, 0.0, 100.0, 4096)).is_err());
        assert!(suggest(empty(50.0, f64::NEG_INFINITY, 100.0, 4096)).is_err());
        assert!(suggest(empty(50.0, 0.0, f64::INFINITY, 4096)).is_err());
        assert!(suggest(empty(150.0, 0.0, 100.0, 4096)).is_err());
    }

    #[test]
    fn a_valid_low_level_at_zero_exposure_is_still_a_bias() {
        let suggestion = suggest(empty(50.0, 40.0, 60.0, 4096)).unwrap();
        assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Bias));
    }

    fn level(median: f64, max: f64, full_scale: Option<f64>) -> LevelSample {
        LevelSample { median, min: median * 0.9, max, samples: 4096, full_scale }
    }

    fn raw(median: f64, exposure_s: Option<f64>) -> Measured {
        Measured {
            level: level(median, median * 1.3, Some(65535.0)),
            exposure_s,
            camera_min_exposure_s: None,
        }
    }

    #[test]
    fn at_or_above_40_percent_is_a_high_confidence_flat_with_the_level_as_reason() {
        let suggestion = suggested(raw(0.51 * 65535.0, Some(0.5)));
        assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
        assert_eq!(suggestion.confidence, Confidence::High);
        assert!(suggestion.reason.contains("51.0%"), "{}", suggestion.reason);
        assert!(suggestion.reason.contains("0.5 s"), "{}", suggestion.reason);
        assert!(suggestion.preselect());
    }

    #[test]
    fn the_flat_threshold_is_a_lower_bound_not_a_window() {
        let boundary = suggested(raw(0.40 * 65535.0, Some(2.0)));
        assert_eq!(boundary.verdict, Verdict::Type(SuggestedFrameType::Flat));
        let bright = suggested(raw(0.92 * 65535.0, Some(2.0)));
        assert_eq!(bright.verdict, Verdict::Type(SuggestedFrameType::Flat));
        assert_eq!(bright.confidence, Confidence::High);
    }

    #[test]
    fn a_flat_level_without_an_exposure_is_still_a_flat() {
        let suggestion = suggested(raw(0.5 * 65535.0, None));
        assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
        assert_eq!(suggestion.confidence, Confidence::High);
    }

    #[test]
    fn a_flat_level_at_a_long_exposure_is_a_flat_whose_reason_says_so() {
        let suggestion = suggested(raw(0.5 * 65535.0, Some(300.0)));
        assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
        assert_eq!(suggestion.confidence, Confidence::High);
        assert!(suggestion.reason.contains("unusually long"), "{}", suggestion.reason);
    }

    #[test]
    fn integers_scaled_into_the_unit_range_are_normalized() {
        // I16 with BZERO 0.5 and BSCALE 1/65535: full scale 1.0.
        let suggestion = suggested(Measured {
            level: LevelSample {
                median: 0.03,
                min: 0.01,
                max: 0.8,
                samples: 4096,
                full_scale: Some(1.0),
            },
            exposure_s: Some(2.0),
            camera_min_exposure_s: None,
        });
        assert_eq!(suggestion.verdict, Verdict::MasterOrProcessed);
    }

    #[test]
    fn a_nonpositive_full_scale_suggests_nothing_in_particular() {
        // I16 with BZERO -32768: the scaled maximum is -1.
        let suggestion = suggested(Measured {
            level: LevelSample {
                median: -500.0,
                min: -600.0,
                max: -400.0,
                samples: 4096,
                full_scale: Some(-1.0),
            },
            exposure_s: Some(1.0),
            camera_min_exposure_s: None,
        });
        assert_eq!(suggestion.confidence, Confidence::Low);
        assert_eq!(suggestion.candidates().len(), 4);
        assert!(!suggestion.preselect());
        assert!(suggestion.median_fraction.is_none());
    }

    #[test]
    fn unit_range_data_in_a_wider_integer_container_is_normalized() {
        // I16 with BSCALE 1/1024: full scale about 32, values 0.5.
        let suggestion = suggested(Measured {
            level: LevelSample {
                median: 0.5,
                min: 0.5,
                max: 0.5,
                samples: 4096,
                full_scale: Some(32.0),
            },
            exposure_s: Some(1.0),
            camera_min_exposure_s: None,
        });
        assert_eq!(suggestion.verdict, Verdict::MasterOrProcessed);
    }

    #[test]
    fn negative_float_data_is_not_called_normalized() {
        let suggestion = suggested(Measured {
            level: LevelSample {
                median: -5.0,
                min: -20.0,
                max: -1.0,
                samples: 4096,
                full_scale: None,
            },
            exposure_s: Some(120.0),
            camera_min_exposure_s: None,
        });
        assert_ne!(suggestion.verdict, Verdict::MasterOrProcessed);
    }

    #[test]
    fn the_20_to_40_percent_dead_zone_is_low_confidence_flat_or_light() {
        let suggestion = suggested(raw(0.30 * 65535.0, Some(1.0)));
        assert_eq!(
            suggestion.verdict,
            Verdict::OneOf(vec![SuggestedFrameType::Flat, SuggestedFrameType::Light])
        );
        assert_eq!(suggestion.confidence, Confidence::Low);
    }

    #[test]
    fn low_level_at_the_camera_minimum_is_a_medium_confidence_bias() {
        let suggestion = suggested(raw(0.002 * 65535.0, Some(0.0)));
        assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Bias));
        assert_eq!(suggestion.confidence, Confidence::Medium);
        assert!(!suggestion.preselect());
    }

    #[test]
    fn a_known_camera_minimum_sets_the_bias_exposure() {
        let mut measured = raw(0.002 * 65535.0, Some(0.032));
        measured.camera_min_exposure_s = Some(0.032);
        assert_eq!(suggested(measured).verdict, Verdict::Type(SuggestedFrameType::Bias));
        measured.exposure_s = Some(1.0);
        assert_ne!(suggested(measured).verdict, Verdict::Type(SuggestedFrameType::Bias));
    }

    #[test]
    fn low_level_at_a_long_exposure_is_low_confidence_light_or_dark() {
        for median in [0.0025, 0.009, 0.067, 0.19] {
            let suggestion = suggested(raw(median * 65535.0, Some(300.0)));
            assert_eq!(
                suggestion.verdict,
                Verdict::OneOf(vec![SuggestedFrameType::Light, SuggestedFrameType::Dark]),
                "median {median}"
            );
            assert_eq!(suggestion.confidence, Confidence::Low);
            assert!(!suggestion.preselect());
        }
    }

    #[test]
    fn low_level_without_an_exposure_cannot_rule_out_bias() {
        let suggestion = suggested(raw(0.003 * 65535.0, None));
        assert_eq!(
            suggestion.verdict,
            Verdict::OneOf(vec![
                SuggestedFrameType::Light,
                SuggestedFrameType::Dark,
                SuggestedFrameType::Bias
            ])
        );
        assert_eq!(suggestion.confidence, Confidence::Low);
    }

    #[test]
    fn normalized_data_is_a_master_and_skips_the_raw_rule() {
        // A master flat reads ~3.5% on the [0,1] scale: never a raw type.
        let suggestion = suggested(Measured {
            level: level(0.035, 0.9, None),
            exposure_s: Some(2.0),
            camera_min_exposure_s: None,
        });
        assert_eq!(suggestion.verdict, Verdict::MasterOrProcessed);
        assert!(suggestion.median_fraction.is_none());
        assert_eq!(suggestion.candidates(), Vec::new());
        assert!(suggestion.reason.contains("[-0.5, 1.5]"), "{}", suggestion.reason);
    }

    #[test]
    fn float_raw_data_is_read_against_a_16_bit_container() {
        let suggestion = suggested(Measured {
            level: level(33000.0, 40000.0, None),
            exposure_s: Some(1.0),
            camera_min_exposure_s: None,
        });
        assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
    }

    #[test]
    fn dark_flat_is_never_suggested() {
        for median in [0.0, 0.001, 0.01, 0.1, 0.25, 0.4, 0.6, 1.0] {
            for exposure in [None, Some(0.0), Some(0.5), Some(5.0), Some(600.0)] {
                let suggestion = suggested(raw(median * 65535.0, exposure));
                assert!(suggestion
                    .candidates()
                    .iter()
                    .all(|kind| kind.frame_type() != FrameType::DarkFlat));
            }
        }
    }

    #[test]
    fn accepting_records_heuristic_suggestion_provenance_and_confidence() {
        let flat = suggested(raw(0.5 * 65535.0, Some(1.0)));
        let accepted = flat.accept(SuggestedFrameType::Flat).unwrap();
        assert_eq!(accepted.frame_type, FrameType::Flat);
        assert_eq!(accepted.evidence_source, "heuristic_suggestion");
        assert!((accepted.confidence - 0.9).abs() < f64::EPSILON);
        assert!(flat.accept(SuggestedFrameType::Light).is_none());

        let either = suggested(raw(0.005 * 65535.0, Some(120.0)));
        let dark = either.accept(SuggestedFrameType::Dark).unwrap();
        assert_eq!(dark.frame_type, FrameType::Dark);
        assert!((dark.confidence - 0.3).abs() < f64::EPSILON);
    }

    #[test]
    fn only_a_high_confidence_measurement_contradicts_a_recorded_type() {
        let flat = suggested(raw(0.5 * 65535.0, Some(1.0)));
        assert!(flat.contradicts(FrameType::Light));
        assert!(flat.contradicts(FrameType::Dark));
        assert!(!flat.contradicts(FrameType::Flat));
        // Medium and low confidence never flag: bias, light-or-dark, master.
        let bias = suggested(raw(0.002 * 65535.0, Some(0.0)));
        assert!(!bias.contradicts(FrameType::Light));
        let either = suggested(raw(0.005 * 65535.0, Some(120.0)));
        assert!(!either.contradicts(FrameType::Flat));
        let master = suggested(Measured {
            level: level(0.035, 0.9, None),
            exposure_s: Some(2.0),
            camera_min_exposure_s: None,
        });
        assert!(!master.contradicts(FrameType::Light));
    }

    mod pass {
        use super::super::*;
        use platevault_pixels::fixtures::{quantize, write_fits, FitsImage};
        use platevault_pixels::{SampleFormat, Scaling};

        fn write(dir: &Path, name: &str, level: f64) -> PathBuf {
            let scaling = Scaling { zero: 32768.0, scale: 1.0 };
            let samples = quantize(&vec![level; 400 * 300], SampleFormat::I16, scaling);
            let bytes = write_fits(&FitsImage {
                width: 400,
                height: 300,
                channels: 1,
                samples: &samples,
                scaling,
                blank: None,
                cards: &[],
            })
            .unwrap();
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }

        fn request() -> DeepClassifyRequest {
            DeepClassifyRequest {
                session_id: "session-1".into(),
                grid: SampleGrid::DEFAULT,
                camera_min_exposure_s: None,
            }
        }

        #[test]
        fn the_pass_suggests_each_measurable_frame_and_reports_the_rest() {
            let dir = tempfile::tempdir().unwrap();
            let flat = write(dir.path(), "a.fits", 33000.0);
            let light = write(dir.path(), "b.fit", 400.0);
            let broken = dir.path().join("c.fits");
            std::fs::write(&broken, b"not a fits file").unwrap();
            let raw = dir.path().join("d.cr3");
            std::fs::write(&raw, b"raw").unwrap();
            let frames = [
                FrameToMeasure { path: flat, exposure_s: Some(1.5) },
                FrameToMeasure { path: light, exposure_s: Some(300.0) },
                FrameToMeasure { path: broken, exposure_s: Some(1.0) },
                FrameToMeasure { path: raw, exposure_s: Some(1.0) },
                FrameToMeasure { path: dir.path().join("missing.fits"), exposure_s: None },
            ];
            let report = deep_classify(&request(), &frames, &AtomicBool::new(false));
            assert_eq!(report.session_id, "session-1");
            let outcomes = report.outcomes;
            assert_eq!(outcomes.len(), 5);
            let FrameOutcome::Suggested(first) = &outcomes[0] else { panic!("{outcomes:?}") };
            assert_eq!(first.verdict, Verdict::Type(SuggestedFrameType::Flat));
            let FrameOutcome::Suggested(second) = &outcomes[1] else { panic!("{outcomes:?}") };
            assert_eq!(second.confidence, Confidence::Low);
            for outcome in &outcomes[2..] {
                assert!(matches!(outcome, FrameOutcome::CouldNotMeasure(_)), "{outcome:?}");
            }
        }

        #[test]
        fn a_negative_full_scale_frame_gets_no_preferred_type() {
            let dir = tempfile::tempdir().unwrap();
            let scaling = Scaling { zero: -32768.0, scale: 1.0 };
            let samples = quantize(&vec![-500.0; 400 * 300], SampleFormat::I16, scaling);
            let bytes = write_fits(&FitsImage {
                width: 400,
                height: 300,
                channels: 1,
                samples: &samples,
                scaling,
                blank: None,
                cards: &[],
            })
            .unwrap();
            let path = dir.path().join("signed.fits");
            std::fs::write(&path, bytes).unwrap();
            let frames = [FrameToMeasure { path, exposure_s: Some(1.0) }];
            let report = deep_classify(&request(), &frames, &AtomicBool::new(false));
            let FrameOutcome::Suggested(suggestion) = &report.outcomes[0] else {
                panic!("{:?}", report.outcomes)
            };
            assert_eq!(suggestion.candidates().len(), 4);
            assert!(!suggestion.preselect());
        }

        #[test]
        fn integer_zeros_scaled_into_the_unit_range_are_a_master() {
            let dir = tempfile::tempdir().unwrap();
            let scaling = Scaling { zero: -32767.0, scale: 1.0 };
            let samples = quantize(&vec![0.0; 400 * 300], SampleFormat::I16, scaling);
            let bytes = write_fits(&FitsImage {
                width: 400,
                height: 300,
                channels: 1,
                samples: &samples,
                scaling,
                blank: None,
                cards: &[],
            })
            .unwrap();
            let path = dir.path().join("zeros.fits");
            std::fs::write(&path, bytes).unwrap();
            let frames = [FrameToMeasure { path, exposure_s: Some(1.0) }];
            let report = deep_classify(&request(), &frames, &AtomicBool::new(false));
            let FrameOutcome::Suggested(suggestion) = &report.outcomes[0] else {
                panic!("{:?}", report.outcomes)
            };
            assert_eq!(suggestion.verdict, Verdict::MasterOrProcessed);
        }

        #[test]
        fn one_bright_pixel_in_a_one_pixel_grid_is_no_suggestion() {
            // (412, 55) is where a 1x1 grid of 1-sample patches reads on a
            // 512x512 plane; every other pixel is NaN.
            let mut values = vec![f64::NAN; 512 * 512];
            values[55 * 512 + 412] = 65535.0;
            let samples = quantize(&values, SampleFormat::F64, Scaling::IDENTITY);
            let bytes = write_fits(&FitsImage {
                width: 512,
                height: 512,
                channels: 1,
                samples: &samples,
                scaling: Scaling::IDENTITY,
                blank: None,
                cards: &[],
            })
            .unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("one.fits");
            std::fs::write(&path, bytes).unwrap();
            let request = DeepClassifyRequest {
                grid: SampleGrid { patches_x: 1, patches_y: 1, patch: 1 },
                ..request()
            };
            let frames = [FrameToMeasure { path, exposure_s: Some(0.0) }];
            let report = deep_classify(&request, &frames, &AtomicBool::new(false));
            let FrameOutcome::CouldNotMeasure(reason) = &report.outcomes[0] else {
                panic!("{:?}", report.outcomes)
            };
            assert_ne!(reason, "");
        }

        #[test]
        fn a_canceled_pass_skips_the_frames_it_did_not_reach() {
            let dir = tempfile::tempdir().unwrap();
            let flat = write(dir.path(), "a.fits", 33000.0);
            let frames = [FrameToMeasure { path: flat, exposure_s: Some(1.0) }];
            let report = deep_classify(&request(), &frames, &AtomicBool::new(true));
            assert_eq!(report.outcomes, vec![FrameOutcome::Skipped]);
        }
    }
}
