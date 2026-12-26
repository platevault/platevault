#![allow(clippy::wildcard_imports)] // pure move: the parent module's imports are shared
use super::*;

/// A display stretch in plane units (linear) or normalized units (MTF).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Stretch {
    Linear { black: f64, white: f64 },
    Mtf { shadows: f64, midtones: f64, highlights: f64 },
    Auto,
}

impl Stretch {
    /// # Errors
    ///
    /// `InvalidInput` naming the field for non-finite points, `black >=
    /// white`, `shadows >= highlights`, points outside `[0, 1]` or midtones
    /// outside `(0, 1)`.
    pub fn validate(&self) -> Result<(), LibraryError> {
        match *self {
            Self::Linear { black, white } => {
                if !black.is_finite() {
                    return Err(LibraryError::invalid_field(
                        "black",
                        "stretch black must be finite",
                    ));
                }
                if !white.is_finite() {
                    return Err(LibraryError::invalid_field(
                        "white",
                        "stretch white must be finite",
                    ));
                }
                if black >= white {
                    return Err(LibraryError::invalid_field(
                        "black",
                        "stretch black must be below white",
                    ));
                }
            }
            Self::Mtf { shadows, midtones, highlights } => {
                if !(midtones > 0.0 && midtones < 1.0) {
                    return Err(LibraryError::invalid_field(
                        "midtones",
                        "stretch midtones must lie strictly between 0 and 1",
                    ));
                }
                if !(0.0..=1.0).contains(&shadows) {
                    return Err(LibraryError::invalid_field(
                        "shadows",
                        "stretch shadows must lie in [0, 1]",
                    ));
                }
                if !(0.0..=1.0).contains(&highlights) {
                    return Err(LibraryError::invalid_field(
                        "highlights",
                        "stretch highlights must lie in [0, 1]",
                    ));
                }
                if shadows >= highlights {
                    return Err(LibraryError::invalid_field(
                        "shadows",
                        "stretch shadows must be below highlights",
                    ));
                }
            }
            Self::Auto => {}
        }
        Ok(())
    }
}

/// Which stretch was requested.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum StretchKind {
    Linear,
    Mtf,
    Auto,
}

/// The mapping a tile applied: `x = clamp((v - black) / (white - black))`
/// in plane units, then the midtones transfer of `(x - shadows) /
/// (highlights - shadows)`, clamped to `[0, 1]`, scaled to 0..255.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct AppliedStretch {
    pub kind: StretchKind,
    pub black: f64,
    pub white: f64,
    pub shadows: f64,
    pub midtones: f64,
    pub highlights: f64,
}

impl AppliedStretch {
    /// The request this rendering answers. An Auto rendering answers Auto,
    /// whatever points it resolved from the bytes.
    #[must_use]
    pub fn request(&self) -> Stretch {
        match self.kind {
            StretchKind::Auto => Stretch::Auto,
            StretchKind::Linear => Stretch::Linear { black: self.black, white: self.white },
            StretchKind::Mtf => Stretch::Mtf {
                shadows: self.shadows,
                midtones: self.midtones,
                highlights: self.highlights,
            },
        }
    }

    /// Whether this rendering shows `requested`: the one comparison a
    /// thumbnail cache uses to read and to write. Points compare by value, so
    /// `-0.0` and `0.0` are the same stretch.
    #[must_use]
    pub fn shows(&self, requested: &Stretch) -> bool {
        self.request() == *requested
    }
}

fn check_side(field: &str, value: u32, min: u32, max: u32) -> Result<(), LibraryError> {
    if value < min || value > max {
        return Err(LibraryError::invalid_field(
            field,
            format!("{field} must lie in [{min}, {max}], got {value}"),
        ));
    }
    Ok(())
}

/// A display tile request in level coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TileRequest {
    pub asset_id: Uuid,
    pub sha256: String,
    pub plane: u32,
    pub level: u8,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub stretch: Stretch,
}

impl TileRequest {
    /// # Errors
    ///
    /// `InvalidInput` naming `width`, `height`, `level` or the stretch field.
    pub fn validate(&self) -> Result<(), LibraryError> {
        check_side("width", self.width, 1, MAX_TILE_SIDE)?;
        check_side("height", self.height, 1, MAX_TILE_SIDE)?;
        if self.level > MAX_TILE_LEVEL {
            return Err(LibraryError::invalid_field(
                "level",
                format!("level must lie in [0, {MAX_TILE_LEVEL}], got {}", self.level),
            ));
        }
        self.stretch.validate().map_err(|error| error.within_field("stretch"))
    }
}

/// The five comparison regions request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionsRequest {
    pub asset_id: Uuid,
    pub sha256: String,
    pub plane: u32,
    pub size: u32,
    pub stretch: Stretch,
}

impl RegionsRequest {
    /// # Errors
    ///
    /// `InvalidInput` naming `size` or the stretch field.
    pub fn validate(&self) -> Result<(), LibraryError> {
        check_side("size", self.size, MIN_COMPARE_SIZE, MAX_TILE_SIDE)?;
        self.stretch.validate().map_err(|error| error.within_field("stretch"))
    }
}

/// A sample readout request at full resolution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleRequest {
    pub asset_id: Uuid,
    pub sha256: String,
    pub plane: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl SampleRequest {
    /// # Errors
    ///
    /// `InvalidInput` naming `width` or `height` outside 1 to 64.
    pub fn validate(&self) -> Result<(), LibraryError> {
        check_side("width", self.width, 1, MAX_SAMPLE_SIDE)?;
        check_side("height", self.height, 1, MAX_SAMPLE_SIDE)
    }
}

/// A star cutout request bound to the record's measured bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CutoutRequest {
    pub asset_id: Uuid,
    pub measurement_id: Uuid,
    pub star: u32,
    pub sha256: String,
}

/// A rendered display tile (PIX-FR-30): base64 8-bit `data` and, when any
/// output pixel is masked, base64 category codes `masks` (0 valid, 1 NaN,
/// 2 +Inf, 3 -Inf, 4 BLANK, 5 saturated), one per output pixel, not per
/// channel. `channels` is 1 for a gray tile and 3 for the display-only colour
/// tile of a CFA frame, whose `data` is interleaved R, G, B, so `data` holds
/// `width * height * channels` bytes. For a colour tile `level`, `x`, `y`,
/// `width` and `height` are in the colour grid (half the plane size per axis
/// before binning). Preview tiles are memory-only; only a [`FrameThumbnail`]'s
/// image is cached.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PreviewTile {
    pub plane: u32,
    pub level: u8,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub applied_stretch: AppliedStretch,
    pub channels: u8,
    pub data: String,
    pub masks: Option<String>,
}

/// Valid-sample statistics of one plane in plane units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlaneSummary {
    pub valid: u64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub median: Option<f64>,
    pub mad: Option<f64>,
    /// Counts of the valid samples in equal bins over `[min, max]` of the
    /// linear plane (the last bin holds `max`); empty without valid samples.
    /// A display stretch never changes it (PIX-FR-03).
    pub histogram: Vec<u32>,
}

/// One previewable plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanePreview {
    pub index: u32,
    pub basis: PlaneBasis,
    pub masks: MaskCounts,
    pub statistics: PlaneSummary,
}

/// A frame opened for preview after a verified contained read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FramePreview {
    pub asset_id: Uuid,
    /// The SHA-256 of the decoded bytes; tile requests name it.
    pub sha256: String,
    pub fingerprint: ObservationFingerprint,
    pub container: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub sample_format: SampleFormat,
    pub scaling: Scaling,
    pub blank: Option<i64>,
    pub saturation: SaturationBasis,
    pub planes: Vec<PlanePreview>,
    /// Whether the decoded digest equals the valid record's basis.
    pub matches_record: bool,
}

/// A cached, display-only decode of a frame (PIX-FR-12, D-W40): plane 0 under
/// the auto display stretch, fit within the thumbnail side. It is bound to the
/// SHA-256 of the bytes it was decoded from and the observation they were read
/// under, and is never an input to measurement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FrameThumbnail {
    pub asset_id: Uuid,
    pub sha256: String,
    pub fingerprint: ObservationFingerprint,
    pub image: PreviewTile,
    pub decoded_at: String,
}

/// A frame's thumbnail as frame review shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ThumbnailState {
    /// Cached for the frame's current observation and recorded digest.
    Ready { thumbnail: Box<FrameThumbnail> },
    /// Not decoded for the current bytes yet; a decode is under way.
    Pending,
    /// The decode failed, with its stable library failure code and safe
    /// structured localization parameters; raw diagnostic text is log-only.
    Unreadable { code: crate::LibraryErrorCode, parameters: MeasurementFailureParameters },
    /// Not thumbnailed: a Retired or Trashed frame, or an unavailable copy
    /// without a cached thumbnail, named by its availability.
    Unavailable { reason: String },
}

/// One requested frame's thumbnail state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ThumbnailEntry {
    pub asset_id: Uuid,
    #[serde(flatten)]
    pub state: ThumbnailState,
}

/// A sample's validity category.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SampleCategory {
    Valid,
    Nan,
    PosInf,
    NegInf,
    Blank,
    Saturated,
}

/// One sample as stored, scaled and categorised; never replaced.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SampleValue {
    pub x: u32,
    pub y: u32,
    pub stored: StoredNumber,
    #[cfg_attr(feature = "wire", specta(type = sample_number::Wire), schemars(with = "sample_number::Wire"))]
    #[serde(with = "sample_number")]
    pub value: f64,
    pub category: SampleCategory,
}

/// Observed, fitted and residual arrays of one star's fit box, row-major.
/// A failed star returns only the observed array.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct StarCutouts {
    pub asset_id: Uuid,
    pub measurement_id: Uuid,
    pub star: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub observed: Vec<SampleNumber>,
    pub fitted: Option<Vec<f64>>,
    pub residual: Option<Vec<SampleNumber>>,
}

/// The stars of a frame's valid record, or its state when none exists.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FrameStars {
    pub asset_id: Uuid,
    pub state: FrameState,
    pub measurement_id: Option<Uuid>,
    pub stars: Vec<StarRecord>,
}

/// A half-open pixel rectangle of a frame, in storage pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FrameZone {
    pub x0: f64,
    pub y0: f64,
    pub width: f64,
    pub height: f64,
}

/// One detected star inside a zone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ZoneStar {
    pub index: u32,
    pub x: f64,
    pub y: f64,
    pub state: StarState,
    pub fwhm_px: Option<f64>,
    pub eccentricity: Option<f64>,
    pub angle_deg: Option<f64>,
}

/// The summary of one zone. Every median and the mean angle are null below
/// three fitted stars. There is no noise value: the stars carry none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ZoneSummary {
    pub zone: FrameZone,
    /// Fitted and failed stars inside the zone.
    pub stars: Vec<ZoneStar>,
    pub fitted_count: u64,
    pub fwhm_px: Option<f64>,
    pub eccentricity: Option<f64>,
    pub hfr_px: Option<f64>,
    pub background: Option<f64>,
    /// Mean major-axis angle in `[0, 180)`.
    pub angle_deg: Option<f64>,
}

/// Per-zone summaries of a frame's valid record, in the order of the zones
/// asked for; empty zones when the frame has no valid record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FrameTiles {
    pub asset_id: Uuid,
    pub measurement_id: Option<Uuid>,
    pub tiles: Vec<ZoneSummary>,
}

/// Disclosure of one frame: identity, header evidence, the built-in record
/// and every imported value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FrameDetail {
    pub asset: Asset,
    pub state: FrameState,
    pub record: Option<MeasurementRecord>,
    pub imported: Vec<ImportedValue>,
}
