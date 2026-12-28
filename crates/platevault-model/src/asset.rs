#![allow(clippy::wildcard_imports)] // pure move: the parent module's imports are shared
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum LocationRole {
    Captures,
    Calibration,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Availability {
    Available,
    Offline,
    Missing,
    Unreadable,
    IdentityConflict,
    /// A copy of a retired location: history only. It is never offered as an
    /// input, counted as available or included in any integration total.
    Retired,
    /// A frame moved to the OS Trash (LIB-FR-18): its record, identity, digest,
    /// last-observed metadata and quality history are kept, and every query and
    /// total excludes it. The catalog's `live_assets` view leaves these rows out.
    Trashed,
}
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Quality {
    #[default]
    Unreviewed,
    Usable,
    Unusable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ApplicableQuality {
    Unreviewed,
    Usable,
    Unusable,
    ChangedContent {
        previous: Quality,
    },
    /// A decided asset whose rehash in a readable scan has not finished.
    VerificationPending {
        previous: Quality,
    },
    /// Copies of one logical capture carry conflicting explicit decisions; the
    /// capture counts as neither Usable nor Unreviewed (D16).
    Conflicting,
    /// Copies of one logical capture (duplicate candidates or aliased copies)
    /// whose SHA-256 differ. The capture counts once in captured integration,
    /// neither Usable nor Unreviewed, and neither copy substitutes for the other.
    ConflictingCopies,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImageFormat {
    Fits,
    Xisf,
    Unsupported,
}

/// Whether a location still takes part in the library. A Retired location left
/// through a reviewed Retire location; it is never reselected, rescanned or
/// remapped, and its root no longer blocks registering an overlapping folder.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum LocationLifecycle {
    Active,
    Retired,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Location {
    pub id: Uuid,
    pub name: String,
    pub path: NativePath,
    pub role: LocationRole,
    pub identity: FileIdentity,
    pub decision_revision: Revision,
    /// Last-observed access state; a retired location keeps the one it had.
    pub availability: Availability,
    /// Free bytes on the location's volume when the list was read; `None`
    /// when unknown: offline, or its root or volume cannot be probed. Records
    /// the catalog returns without a probe report `None` too.
    pub free_bytes: Option<u64>,
    /// Used bytes on the location's volume (its capacity less its free
    /// blocks) when the list was read; `None` exactly when
    /// [`Self::free_bytes`] is.
    pub used_bytes: Option<u64>,
    /// Free space is under the low-space share of the volume's capacity;
    /// `None` exactly when [`Self::free_bytes`] is.
    pub low_space: Option<bool>,
    pub last_observed_at: Option<String>,
    pub lifecycle: LocationLifecycle,
    /// The kind of volume the root is on, as observed when it was registered
    /// or last remapped (LIB-FR-01).
    pub volume_kind: VolumeKind,
}

impl Location {
    /// Whether an archive may write here (STO-FR-06): an Active Captures
    /// location. A Calibration location is another library's
    /// folder. The one rule the picker, both archive reviews, the Default
    /// setter and the settings save share.
    #[must_use]
    pub fn is_archive_destination(&self) -> bool {
        self.lifecycle == LocationLifecycle::Active && self.role == LocationRole::Captures
    }
}

/// Serialization adapter over the canonical `metadata_core` extractor contract.
/// Raw values survive separately; non-finite/invalid scalars remain unknown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CaptureMetadata {
    pub raw: BTreeMap<String, String>,
    pub image_type: Option<String>,
    pub filter: Option<String>,
    pub object: Option<String>,
    pub camera: Option<String>,
    pub camera_id: Option<String>,
    pub telescope: Option<String>,
    pub exposure_seconds: Option<f64>,
    pub gain: Option<f64>,
    pub offset: Option<i64>,
    pub binning_x: Option<u32>,
    pub binning_y: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub readout_mode: Option<String>,
    pub set_temperature_c: Option<f64>,
    pub measured_temperature_c: Option<f64>,
    pub date_obs: Option<String>,
    pub date_local: Option<String>,
    pub site_longitude_deg: Option<f64>,
    pub site_latitude_deg: Option<f64>,
    pub ra_deg: Option<f64>,
    pub dec_deg: Option<f64>,
    pub wcs_ra_deg: Option<f64>,
    pub wcs_dec_deg: Option<f64>,
    pub sky_rotation_deg: Option<f64>,
    pub mechanical_rotation_deg: Option<f64>,
    pub focal_length_mm: Option<f64>,
    pub pixel_size_um: Option<f64>,
    /// Integration count: `STACKCNT`, else `NCOMBINE`. Absent stays `None`, never 0.
    #[serde(default)]
    pub stack_count: Option<u32>,
    /// The user's framing label ([`FRAMING_LABEL_FIELD`]): lights of one night
    /// and key with the same label are one framing whatever their pointing
    /// (D-W107). No header holds it; only a correction sets it, when the user
    /// merges or splits sessions.
    #[serde(default)]
    pub framing_label: Option<String>,
    /// Fields read from the file name, not the header (lower confidence): the
    /// keyword matching setting filled them. Empty when every value is from
    /// the file's own metadata.
    #[serde(default)]
    pub path_sourced: Vec<metadata_core::MatchField>,
}

fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite()).map(|v| if v == 0.0 { 0.0 } else { v })
}
fn decimal(value: Option<&str>) -> Option<f64> {
    finite(value?.trim().parse().ok())
}
fn integer(value: Option<&str>) -> Option<u32> {
    value?.trim().parse().ok()
}

impl From<&RawFileMetadata> for CaptureMetadata {
    fn from(raw: &RawFileMetadata) -> Self {
        let mut evidence = BTreeMap::new();
        for (key, value) in [
            ("IMAGETYP", &raw.image_typ),
            ("FILTER", &raw.filter),
            ("OBJECT", &raw.object),
            ("EXPTIME", &raw.exposure),
            ("GAIN", &raw.gain),
            ("XBINNING", &raw.x_binning),
            ("YBINNING", &raw.y_binning),
            ("NAXIS1", &raw.naxis1),
            ("NAXIS2", &raw.naxis2),
            ("INSTRUME", &raw.instrume),
            ("CAMERAID", &raw.cameraid),
            ("TELESCOP", &raw.telescop),
            ("DATE-OBS", &raw.date_obs),
            ("DATE-LOC", &raw.date_loc),
            ("READOUTM", &raw.readout_mode),
        ] {
            if let Some(value) = value {
                evidence.insert(key.into(), value.clone());
            }
        }
        if let Some(geometry) = &raw.native_geometry_raw {
            evidence.insert("XISF:geometry".into(), geometry.clone());
        }
        let (width, height) = match raw.native_geometry {
            Some(metadata_core::NativeGeometry::Planar { width, height, .. }) => {
                (Some(width), Some(height))
            }
            Some(
                metadata_core::NativeGeometry::Unsupported
                | metadata_core::NativeGeometry::Malformed,
            ) => (None, None),
            None => (integer(raw.naxis1.as_deref()), integer(raw.naxis2.as_deref())),
        };
        Self {
            raw: evidence,
            image_type: raw.image_typ.clone(),
            filter: raw.filter.clone(),
            object: raw.object.clone(),
            camera: raw.instrume.clone(),
            camera_id: raw.cameraid.clone(),
            telescope: raw.telescop.clone(),
            exposure_seconds: decimal(raw.exposure.as_deref()).filter(|v| *v >= 0.0),
            gain: decimal(raw.gain.as_deref()),
            offset: raw.offset,
            binning_x: integer(raw.x_binning.as_deref()),
            binning_y: integer(raw.y_binning.as_deref()),
            width,
            height,
            readout_mode: raw.readout_mode.clone(),
            set_temperature_c: finite(raw.set_temp_c),
            measured_temperature_c: finite(raw.ccd_temp_c),
            date_obs: raw.date_obs.clone(),
            date_local: raw.date_loc.clone(),
            site_longitude_deg: finite(raw.observer_long),
            site_latitude_deg: finite(raw.observer_lat),
            ra_deg: finite(raw.ra_deg),
            dec_deg: finite(raw.dec_deg),
            wcs_ra_deg: finite(raw.wcs_ra_deg),
            wcs_dec_deg: finite(raw.wcs_dec_deg),
            sky_rotation_deg: finite(raw.wcs_rotation_deg.or(raw.sky_rotation_deg)),
            mechanical_rotation_deg: finite(raw.rotator_angle_deg),
            focal_length_mm: finite(raw.focal_length_mm),
            pixel_size_um: finite(raw.pixel_size_um),
            stack_count: raw.stack_count,
            framing_label: None,
            path_sourced: raw.path_sourced.clone(),
        }
    }
}

/// The frame type capture evidence records in its effective IMAGETYP: the one
/// classification that capture grouping keys sessions by and integration totals
/// count light frames by.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ImageTypeEvidence<'a> {
    /// No IMAGETYP was recorded.
    Absent,
    /// IMAGETYP is blank.
    Blank,
    /// A frame type of the shared IMAGETYP normalization table.
    Known(FrameType),
    /// Trimmed NFC text that names no recognised frame type.
    Unclassified(Cow<'a, str>),
}

impl CaptureMetadata {
    /// Classify the effective IMAGETYP: trimmed NFC text looked up in the shared
    /// normalization table.
    #[must_use]
    pub fn image_type_evidence(&self) -> ImageTypeEvidence<'_> {
        static TABLE: LazyLock<ImageTypNormalizationTable> = LazyLock::new(v1_normalization_table);
        let Some(value) = self.image_type.as_deref() else {
            return ImageTypeEvidence::Absent;
        };
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return ImageTypeEvidence::Blank;
        }
        let text = if unicode_normalization::is_nfc(trimmed) {
            Cow::Borrowed(trimmed)
        } else {
            use unicode_normalization::UnicodeNormalization;
            Cow::Owned(trimmed.nfc().collect())
        };
        match TABLE.normalize(&text) {
            Some(frame) => ImageTypeEvidence::Known(frame),
            None => ImageTypeEvidence::Unclassified(text),
        }
    }

    /// Whether this is a light frame, by [`Self::image_type_evidence`]. `None`
    /// when IMAGETYP is absent, blank or names no recognised frame type: such a
    /// frame is unknown evidence, neither light nor calibration.
    #[must_use]
    pub fn is_light(&self) -> Option<bool> {
        match self.image_type_evidence() {
            ImageTypeEvidence::Known(frame) => Some(frame == FrameType::Light),
            ImageTypeEvidence::Absent
            | ImageTypeEvidence::Blank
            | ImageTypeEvidence::Unclassified(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Asset {
    pub id: Uuid,
    pub location_id: Uuid,
    pub relative_path: NativePath,
    pub fingerprint: ObservationFingerprint,
    pub observation_revision: Revision,
    pub decision_revision: Revision,
    pub format: ImageFormat,
    pub availability: Availability,
    pub observed: CaptureMetadata,
    pub effective: CaptureMetadata,
    pub quality: Quality,
    pub quality_basis: Option<ObservationFingerprint>,
    /// The latest readable scan has not finished rehashing this decided asset.
    #[serde(default)]
    pub verification_pending: bool,
    pub last_observed_at: String,
    /// When this asset's current bytes were last hashed against its record: at
    /// review, inspection, a readable rescan or a verified remap (D19).
    #[serde(default)]
    pub last_verified_at: Option<String>,
}

impl Asset {
    /// The capture metadata the Target match reads: the effective values, with
    /// the observed OBJECT standing in when the effective one is blank (a Dwarf
    /// frame whose catalog record names the object but whose effective copy
    /// does not).
    ///
    /// shortcut: a correction that deliberately cleared OBJECT is overridden
    /// here; upgrade by recording the clear as an explicit correction value.
    #[must_use]
    pub fn target_frame(&self) -> CaptureMetadata {
        let mut frame = self.effective.clone();
        let blank = |o: &Option<String>| o.as_deref().is_none_or(|v| v.trim().is_empty());
        if blank(&frame.object) && !blank(&self.observed.object) {
            frame.object.clone_from(&self.observed.object);
        }
        frame
    }

    #[must_use]
    pub fn applicable_quality(&self) -> ApplicableQuality {
        if self.quality != Quality::Unreviewed
            && !self.quality_basis.as_ref().is_some_and(|basis| {
                basis.content_sha256.is_some() && basis.equivalent(&self.fingerprint)
            })
        {
            return ApplicableQuality::ChangedContent { previous: self.quality };
        }
        if self.quality != Quality::Unreviewed && self.verification_pending {
            return ApplicableQuality::VerificationPending { previous: self.quality };
        }
        match self.quality {
            Quality::Unreviewed => ApplicableQuality::Unreviewed,
            Quality::Usable => ApplicableQuality::Usable,
            Quality::Unusable => ApplicableQuality::Unusable,
        }
    }
}

/// Applicable quality of one logical capture from all of its physical copies
/// (D16). An applicable decision on any copy applies to the capture. Explicit
/// decisions that are applicable, or still pending their rehash, and disagree make
/// it `Conflicting`. A decision whose bytes changed never speaks for these bytes,
/// and a decision speaks for the shared digest only after every copy carrying it
/// finished its rehash: until then the capture is verification pending.
#[must_use]
pub fn logical_quality(copies: &[&Asset]) -> ApplicableQuality {
    let qualities: Vec<ApplicableQuality> =
        copies.iter().map(|copy| copy.applicable_quality()).collect();
    let explicit = |wanted: Quality| {
        qualities.iter().any(|quality| match quality {
            ApplicableQuality::Usable => wanted == Quality::Usable,
            ApplicableQuality::Unusable => wanted == Quality::Unusable,
            ApplicableQuality::VerificationPending { previous } => *previous == wanted,
            _ => false,
        })
    };
    if explicit(Quality::Usable) && explicit(Quality::Unusable) {
        return ApplicableQuality::Conflicting;
    }
    let unproven = copies.iter().any(|copy| copy.verification_pending);
    for (decided, previous) in [
        (ApplicableQuality::Usable, Quality::Usable),
        (ApplicableQuality::Unusable, Quality::Unusable),
    ] {
        if qualities.contains(&decided) {
            return if unproven {
                ApplicableQuality::VerificationPending { previous }
            } else {
                decided
            };
        }
    }
    let pending =
        qualities.iter().find(|q| matches!(q, ApplicableQuality::VerificationPending { .. }));
    let changed = qualities.iter().find(|q| matches!(q, ApplicableQuality::ChangedContent { .. }));
    pending.or(changed).copied().unwrap_or(ApplicableQuality::Unreviewed)
}
