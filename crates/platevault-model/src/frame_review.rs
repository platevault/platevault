// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Frame review wire types (spec 067, PIX contract version 1).
//!
//! Every value names its units and source. A JSON number is always finite: a
//! non-finite sample is the string `NaN`, `Infinity` or `-Infinity` through
//! [`sample_number`], and an unknown value is `null` with a reason.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::{
    ApplicableQuality, Asset, Availability, ExpectedAsset, ImageFormat, LibraryError,
    NamingFallback, NativePath, ObservationFingerprint, Quality, Revision,
};

/// Largest preview tile side.
pub const MAX_TILE_SIDE: u32 = 1024;
/// Largest preview level; level k averages 2^k blocks.
pub const MAX_TILE_LEVEL: u8 = 8;
/// Longest side of a thumbnail, in rendered samples.
pub const THUMBNAIL_SIDE: u32 = 256;
/// Version of the thumbnail render pipeline. A cached thumbnail made by an
/// earlier version is decoded again once (PIX-FR-30): 2 added the colour tile.
pub const THUMBNAIL_PIPELINE: u32 = 2;
/// Largest sample readout side.
pub const MAX_SAMPLE_SIDE: u32 = 64;
/// Smallest comparison region side.
pub const MIN_COMPARE_SIZE: u32 = 16;

/// Serde helper for an `f64` that may be non-finite: finite values are JSON
/// numbers, NaN and the infinities are the strings `NaN`, `Infinity` and
/// `-Infinity`.
pub mod sample_number {
    /// The wire shape [`serialize`] writes: a finite JSON number or the name
    /// of a non-finite value. Exists only for the IPC type derives.
    #[cfg(feature = "wire")]
    #[derive(specta::Type, schemars::JsonSchema)]
    #[serde(untagged)]
    pub enum Wire {
        Finite(f64),
        NonFinite(NonFinite),
    }

    /// The strings [`serialize`] writes for NaN and the infinities.
    #[cfg(feature = "wire")]
    #[derive(specta::Type, schemars::JsonSchema)]
    pub enum NonFinite {
        #[serde(rename = "NaN")]
        NaN,
        #[serde(rename = "Infinity")]
        Infinity,
        #[serde(rename = "-Infinity")]
        NegativeInfinity,
    }

    use std::fmt;

    use serde::{de, Deserializer, Serializer};

    /// # Errors
    ///
    /// Forwards the serializer's error.
    pub fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        if value.is_nan() {
            serializer.serialize_str("NaN")
        } else if value.is_infinite() {
            serializer.serialize_str(if value.is_sign_positive() {
                "Infinity"
            } else {
                "-Infinity"
            })
        } else {
            serializer.serialize_f64(*value)
        }
    }

    /// # Errors
    ///
    /// Refuses any string other than the three non-finite names.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        deserializer.deserialize_any(SampleVisitor)
    }

    struct SampleVisitor;

    impl de::Visitor<'_> for SampleVisitor {
        type Value = f64;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a finite number or \"NaN\", \"Infinity\" or \"-Infinity\"")
        }

        fn visit_f64<E: de::Error>(self, value: f64) -> Result<f64, E> {
            Ok(value)
        }

        #[allow(clippy::cast_precision_loss)]
        fn visit_i64<E: de::Error>(self, value: i64) -> Result<f64, E> {
            Ok(value as f64)
        }

        #[allow(clippy::cast_precision_loss)]
        fn visit_u64<E: de::Error>(self, value: u64) -> Result<f64, E> {
            Ok(value as f64)
        }

        fn visit_str<E: de::Error>(self, value: &str) -> Result<f64, E> {
            match value {
                "NaN" => Ok(f64::NAN),
                "Infinity" => Ok(f64::INFINITY),
                "-Infinity" => Ok(f64::NEG_INFINITY),
                other => Err(E::invalid_value(de::Unexpected::Str(other), &self)),
            }
        }
    }
}

/// An `f64` carried in [`sample_number`] form.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SampleNumber(
    #[cfg_attr(feature = "wire", specta(type = sample_number::Wire), schemars(with = "sample_number::Wire"))]
    #[serde(with = "sample_number")]
    pub f64,
);

#[cfg(feature = "wire")]
wire_as!(StoredNumber => sample_number::Wire);

/// A stored sample: integers stay JSON integers, floats use [`sample_number`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StoredNumber {
    Integer(i64),
    Float(f64),
}

impl Serialize for StoredNumber {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Integer(value) => serializer.serialize_i64(*value),
            Self::Float(value) => sample_number::serialize(value, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for StoredNumber {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Integer(i64),
            Float(SampleNumber),
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Integer(value) => Self::Integer(value),
            Wire::Float(SampleNumber(value)) => Self::Float(value),
        })
    }
}

/// Unavailable-value and failure reasons used on the wire.
pub mod reasons {
    pub const NO_FITTED_STARS: &str = "no_fitted_stars";
    /// On a measured star count: more candidates were found than were kept, so the count is a floor.
    pub const STARS_CAPPED: &str = "stars_capped";
    /// `snr_mean_mrs` invalid reasons (PIX-FR-20, PIX-AC-45 to PIX-AC-47).
    pub const SNR_CORRELATED_NOISE: &str = "snr_correlated_noise";
    pub const SNR_STRONG_GRADIENT: &str = "snr_strong_gradient";
    pub const SNR_NO_SIGNAL: &str = "snr_no_signal";
    pub const SNR_TRAIL_OR_BRIGHT_ARTEFACT: &str = "snr_trail_or_bright_artefact";
    pub const CFA_STAR_METRICS_UNQUALIFIED: &str = "cfa_star_metrics_unqualified";
    pub const MULTICHANNEL_UNQUALIFIED: &str = "multichannel_unqualified";
    pub const UNSUPPORTED_FORMAT: &str = "unsupported_format";
    pub const MALFORMED_DATA: &str = "malformed_data";
    pub const RETIRED: &str = "retired";
    pub const TRASHED: &str = "trashed";
    pub const MISSING_UNITS: &str = "missing_units";
    pub const NO_DECLARED_UNITS: &str = "no_declared_units";
    pub const CIRCULAR_PSF: &str = "circular_psf";
    pub const NOT_SUPPORTED: &str = "not_supported";
    pub const UNKNOWN_COLUMN: &str = "unknown_column";
    pub const DECISION_NOT_IMPORTED: &str = "decision_not_imported";
    pub const DUPLICATE_ASSET_MATCH: &str = "duplicate_asset_match";
    pub const DEFAULT_SUBFRAME_SCALE: &str = "default_subframe_scale";
    pub const UNPARSED_VALUE: &str = "unparsed_value";
    pub const EMPTY_VALUE: &str = "empty_value";
}

/// A measurement method and its version.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MeasurementMethod {
    pub name: String,
    pub version: u32,
}

impl MeasurementMethod {
    #[must_use]
    pub fn new(name: impl Into<String>, version: u32) -> Self {
        Self { name: name.into(), version }
    }
}

/// Where CFA evidence was recorded.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum CfaSource {
    BayerpatKeyword,
    ColorFilterArray,
}

/// CFA evidence as recorded; absent values are `null`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CfaEvidence {
    pub pattern: Option<String>,
    pub x_offset: Option<i64>,
    pub y_offset: Option<i64>,
    pub row_order: Option<String>,
    pub source: CfaSource,
}

/// The plane a value was measured on or a preview shows.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum PlaneBasis {
    Mono,
    CfaMosaic(CfaEvidence),
    #[serde(rename_all = "camelCase")]
    Channel {
        index: u32,
        count: u32,
        color_space: Option<String>,
    },
}

/// Where a saturation level came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SaturationSource {
    SaturateKeyword,
    XisfBounds,
    TypeMaximum,
    Unknown,
}

/// A saturation level in plane units with its source, `null` when unknown.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SaturationBasis {
    pub level: Option<f64>,
    pub source: SaturationSource,
}

/// The stored sample type.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SampleFormat {
    Uint8,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Int64,
    Float32,
    Float64,
}

/// `value = zero + scale * stored`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Scaling {
    pub zero: f64,
    pub scale: f64,
}

/// Masked samples per category.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MaskCounts {
    pub nan: u64,
    pub pos_inf: u64,
    pub neg_inf: u64,
    pub blank: u64,
    pub saturated: u64,
}

impl MaskCounts {
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.nan + self.pos_inf + self.neg_inf + self.blank + self.saturated
    }
}

/// What a decode recorded about the measured plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DecodedBasis {
    /// The measured plane; for a multi-channel refusal, the first channel.
    pub plane: PlaneBasis,
    pub plane_count: u32,
    pub sample_format: SampleFormat,
    pub scaling: Scaling,
    pub blank: Option<i64>,
    pub width: u32,
    pub height: u32,
    pub saturation: SaturationBasis,
}

/// What a measurement was computed from: the observed fingerprint with
/// `contentSha256` set to the SHA-256 of the measured bytes, the container
/// and, when the data decoded, the plane basis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct InputBasis {
    pub fingerprint: ObservationFingerprint,
    pub container: ImageFormat,
    pub decoded: Option<DecodedBasis>,
}

impl InputBasis {
    /// The SHA-256 of the measured bytes.
    #[must_use]
    pub fn sha256(&self) -> Option<&str> {
        self.fingerprint.content_sha256.as_deref()
    }
}

/// A built-in frame metric.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MetricId {
    StarCount,
    FittedStarCount,
    FwhmMedian,
    EccentricityMedian,
    HfrMedian,
    BackgroundMedian,
    BackgroundNoise,
    /// Whole-image SNR `snr_mean_mrs` (PIX-FR-20), dimensionless. Unavailable with the invalid reason when the definition does not hold.
    SnrMeanMrs,
    /// The SNR's sky: median of all valid samples, in plane units.
    SnrSky,
    /// The SNR's noise `N_mrs`, in plane units.
    SnrNoise,
    /// The SNR's signal: mean minus sky, in plane units.
    SnrSignal,
}

impl MetricId {
    /// Display labels keep FWHM and HFR distinct; no metric is relabelled.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::StarCount => "Stars",
            Self::FittedStarCount => "Fitted stars",
            Self::FwhmMedian => "FWHM (Gaussian fit)",
            Self::EccentricityMedian => "Eccentricity",
            Self::HfrMedian => "HFR (half-flux radius)",
            Self::BackgroundMedian => "Background median",
            Self::BackgroundNoise => "Background noise",
            Self::SnrMeanMrs => "SNR (mean, MRS)",
            Self::SnrSky => "SNR sky",
            Self::SnrNoise => "SNR noise (MRS)",
            Self::SnrSignal => "SNR signal",
        }
    }
}

/// Units as declared; values are never converted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Units {
    Count,
    Px,
    Dimensionless,
    Deg,
    Dn,
    Normalized,
    DataUnit,
    Arcsec,
    #[serde(rename = "e-")]
    Electrons,
}

/// Whether a metric carries a value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MetricState {
    Measured,
    Unavailable,
}

/// The import format of an external measurement file.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportFormat {
    SubframeSelectorCsv,
}

/// Who computed a value.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ValueSource {
    BuiltIn {
        method: String,
        version: u32,
    },
    #[serde(rename_all = "camelCase")]
    Imported {
        format: ImportFormat,
        module_version: Option<String>,
        psf_type: Option<String>,
    },
}

/// One built-in frame metric with its units and source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MetricValue {
    pub metric: MetricId,
    pub label: String,
    pub value: Option<f64>,
    pub units: Units,
    pub state: MetricState,
    pub reason: Option<String>,
    pub source: ValueSource,
}

impl MetricValue {
    fn built_in(method: &MeasurementMethod) -> ValueSource {
        ValueSource::BuiltIn { method: method.name.clone(), version: method.version }
    }

    /// A measured value. A non-finite value is recorded unavailable instead.
    #[must_use]
    pub fn measured(
        metric: MetricId,
        units: Units,
        value: f64,
        method: &MeasurementMethod,
    ) -> Self {
        if !value.is_finite() {
            return Self::unavailable(metric, units, "non_finite_result", method);
        }
        Self {
            metric,
            label: metric.label().to_owned(),
            value: Some(value),
            units,
            state: MetricState::Measured,
            reason: None,
            source: Self::built_in(method),
        }
    }

    #[must_use]
    pub fn unavailable(
        metric: MetricId,
        units: Units,
        reason: &str,
        method: &MeasurementMethod,
    ) -> Self {
        Self {
            metric,
            label: metric.label().to_owned(),
            value: None,
            units,
            state: MetricState::Unavailable,
            reason: Some(reason.to_owned()),
            source: Self::built_in(method),
        }
    }
}

/// The fit state of a detected star.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum StarState {
    Fitted,
    Failed,
    NotFitted,
}

/// Why a star has no fitted shape (R8).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum StarReason {
    Saturated,
    TooManyMaskedSamples,
    NoConvergence,
    SigmaOutOfRange,
    CenterMoved,
    NearEdge,
}

/// Fit warnings (R8).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum StarWarning {
    Saturated,
    MaskedSamplesExcluded,
    NearEdge,
    Blended,
    SaturationUnknown,
}

/// The fitted PSF model.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum StarModel {
    EllipticalGaussian,
}

/// One detected star in 0-based storage pixels. A failed or unfitted star
/// has no width or radius value. For a fitted star `peak` and
/// `localBackground` are the fitted amplitude and constant, so the model is
/// reproducible from the record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct StarRecord {
    pub index: u32,
    pub x: f64,
    pub y: f64,
    pub state: StarState,
    pub reasons: Vec<StarReason>,
    pub warnings: Vec<StarWarning>,
    pub peak: f64,
    pub flux: f64,
    pub local_background: f64,
    /// Half side of the fit box in pixels.
    pub box_radius: u32,
    pub model: Option<StarModel>,
    pub fwhm_major_px: Option<f64>,
    pub fwhm_minor_px: Option<f64>,
    pub fwhm_px: Option<f64>,
    pub eccentricity: Option<f64>,
    pub position_angle_deg: Option<f64>,
    pub hfr_px: Option<f64>,
}

/// A stable category for a failed frame measurement.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MeasurementFailureCode {
    UnsupportedFormat,
    MalformedData,
    MultichannelUnqualified,
}

impl MeasurementFailureCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedFormat => "unsupported_format",
            Self::MalformedData => "malformed_data",
            Self::MultichannelUnqualified => "multichannel_unqualified",
        }
    }
}

/// Safe structured localisation data; raw diagnostics never cross IPC.
pub type MeasurementFailureParameters = BTreeMap<String, String>;

/// The outcome of measuring one frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MeasurementOutcome {
    Measured {
        metrics: Vec<MetricValue>,
        stars: Vec<StarRecord>,
        masks: MaskCounts,
        /// Only the brightest candidates were kept.
        truncated: bool,
    },
    Failed {
        code: MeasurementFailureCode,
        parameters: MeasurementFailureParameters,
    },
}

/// A cached measurement of one asset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MeasurementRecord {
    pub id: Uuid,
    pub asset_id: Uuid,
    pub run_id: Uuid,
    pub method: MeasurementMethod,
    pub dequeue_sequence: u64,
    pub basis: InputBasis,
    #[serde(flatten)]
    pub outcome: MeasurementOutcome,
    pub measured_at: String,
}

/// Derived frame state; never stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum FrameStateKind {
    Cached,
    // Queued in a measurement run; only the run's own queue sets it.
    Pending,
    // A hash of the current bytes is owed before its record can read valid;
    // not a measurement run's membership (PIX-AC-10).
    Verifying,
    Failed,
    Unavailable,
    NotMeasured,
}

/// Whether a cached value was verified against the current file.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Verification {
    Current,
    LastObserved,
}

/// The basis summary shown with a frame state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FrameBasis {
    pub fingerprint: ObservationFingerprint,
    pub plane: Option<PlaneBasis>,
    pub saturation: Option<SaturationBasis>,
}

/// One frame's measurement state with built-in and imported values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FrameState {
    pub asset_id: Uuid,
    pub state: FrameStateKind,
    pub reason: Option<String>,
    pub availability: Availability,
    pub measurement_id: Option<Uuid>,
    pub measured_at: Option<String>,
    pub verification: Option<Verification>,
    pub basis: Option<FrameBasis>,
    pub values: Vec<MetricValue>,
    pub imported: Vec<ImportedValue>,
    /// Built-in measurements of other bytes, newest first; history, never current.
    pub earlier: Vec<EarlierMeasurement>,
}

/// A built-in measurement kept for bytes the frame no longer has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct EarlierMeasurement {
    pub measurement_id: Uuid,
    pub measured_at: String,
    /// The SHA-256 of the bytes it measured; its basis.
    pub sha256: Option<String>,
}

/// A measurement run's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RunState {
    Running,
    Completed,
    Canceled,
    Interrupted,
    Failed,
}

/// A source that could not be measured: offline, unreadable, retired or
/// changed while being read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RunIssue {
    pub asset_id: Uuid,
    /// The stable machine code for the failure.
    pub kind: crate::LibraryErrorCode,
    /// Safe structured display parameters; raw diagnostic text is log-only.
    pub parameters: MeasurementFailureParameters,
}

/// Run counters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RunCounters {
    pub requested: u64,
    pub already_cached: u64,
    pub measured: u64,
    pub failed: u64,
    pub unavailable: u64,
    pub remaining: u64,
}

/// A durable measurement run.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MeasurementRun {
    pub operation_id: Uuid,
    pub revision: Revision,
    pub state: RunState,
    pub method: MeasurementMethod,
    pub counters: RunCounters,
    pub issues: Vec<RunIssue>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

/// The `pix_measurement_progress` event payload. Events can be lost; status
/// and frame-state reads are the durable truth.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MeasurementProgress {
    pub operation_id: Uuid,
    pub revision: Revision,
    pub state: RunState,
    pub counters: RunCounters,
    pub asset_id: Option<Uuid>,
    pub frame_state: Option<FrameState>,
}

/// Whether a stored record applies to the asset's current content identity
/// (R12, PIX-FR-01). Derived on read, never stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordValidity {
    /// No record for this asset and method name.
    Absent,
    /// Not Retired, the method version is current and the asset's verified
    /// content identity equals the record's digest.
    Valid,
    /// As Valid, but the identity awaits a rehash of the current bytes: Review
    /// frames opened, or a scan owes one. Never Valid until it completes.
    Verifying,
    /// The record's basis or method version no longer applies, or the asset's
    /// current content identity is unknown or other bytes'.
    Stale,
}

/// The wire name of an availability, used as an `unavailable` reason.
#[must_use]
pub const fn availability_reason(availability: Availability) -> &'static str {
    match availability {
        Availability::Available => "available",
        Availability::Offline => "offline",
        Availability::Missing => "missing",
        Availability::Unreadable => "unreadable",
        Availability::IdentityConflict => "identity_conflict",
        Availability::Retired => reasons::RETIRED,
        Availability::Trashed => reasons::TRASHED,
    }
}

impl FrameState {
    /// Derives the state on read (data model "Frame state"): Retired or Trashed reads
    /// unavailable; a valid measured record is cached (current, or last
    /// observed for an unavailable copy); a valid failed record is failed;
    /// another unavailable copy is unavailable; a queued frame is pending;
    /// otherwise not measured. A stale record supplies no value. Imported
    /// values attach beside the state and never change it.
    #[must_use]
    pub fn derive(
        asset: &Asset,
        record: Option<&MeasurementRecord>,
        validity: RecordValidity,
        pending: bool,
        imported: Vec<ImportedValue>,
    ) -> Self {
        let mut state = Self {
            asset_id: asset.id,
            state: FrameStateKind::NotMeasured,
            reason: None,
            availability: asset.availability,
            measurement_id: None,
            measured_at: None,
            verification: None,
            basis: None,
            values: Vec::new(),
            imported,
            earlier: Vec::new(),
        };
        let valid = record.filter(|_| validity == RecordValidity::Valid);
        if matches!(asset.availability, Availability::Retired | Availability::Trashed) {
            state.state = FrameStateKind::Unavailable;
            state.reason = Some(availability_reason(asset.availability).to_owned());
            return state;
        }
        if let Some(record) = valid {
            state.measurement_id = Some(record.id);
            state.measured_at = Some(record.measured_at.clone());
            state.basis = Some(FrameBasis {
                fingerprint: record.basis.fingerprint.clone(),
                plane: record.basis.decoded.as_ref().map(|decoded| decoded.plane.clone()),
                saturation: record.basis.decoded.as_ref().map(|decoded| decoded.saturation),
            });
            match &record.outcome {
                MeasurementOutcome::Measured { metrics, .. } => {
                    state.state = FrameStateKind::Cached;
                    state.verification = Some(if asset.availability == Availability::Available {
                        Verification::Current
                    } else {
                        Verification::LastObserved
                    });
                    state.values.clone_from(metrics);
                }
                MeasurementOutcome::Failed { code, .. } => {
                    state.state = FrameStateKind::Failed;
                    state.reason = Some(code.as_str().to_owned());
                }
            }
            return state;
        }
        if asset.availability != Availability::Available {
            state.state = FrameStateKind::Unavailable;
            state.reason = Some(availability_reason(asset.availability).to_owned());
        } else if pending {
            state.state = FrameStateKind::Pending;
        } else if validity == RecordValidity::Verifying {
            state.state = FrameStateKind::Verifying;
        }
        state
    }
}

mod import_review;
mod preview;
mod review_list;
pub use import_review::*;
pub use preview::*;
pub use review_list::*;
