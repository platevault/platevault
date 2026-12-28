// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Pixel crate to wire model
pub(super) fn failed_outcome(error: &PixelError) -> MeasurementOutcome {
    let code = match error {
        PixelError::Unsupported(_) => MeasurementFailureCode::UnsupportedFormat,
        PixelError::Malformed(_) => MeasurementFailureCode::MalformedData,
        _ => unreachable!("only Unsupported and Malformed errors are retained as failed outcomes"),
    };
    tracing::warn!(%error, code = ?code, "frame measurement failure recorded");
    MeasurementOutcome::Failed { code, parameters: MeasurementFailureParameters::default() }
}
// ---------------------------------------------------------------------------

pub(super) fn pixel_error(error: PixelError) -> LibraryError {
    match error {
        PixelError::Unsupported(feature) => LibraryError::UnsupportedFormat(feature),
        PixelError::Malformed(structure) => LibraryError::MetadataUnreadable(structure),
        PixelError::Io(error) => LibraryError::SourceUnavailable(error.to_string()),
        PixelError::InvalidRegion(region) => LibraryError::InvalidInput(region),
        PixelError::Canceled => LibraryError::Canceled,
    }
}

pub(super) const fn container_of(format: ImageFormat) -> Option<px::Container> {
    match format {
        ImageFormat::Fits => Some(px::Container::Fits),
        ImageFormat::Xisf => Some(px::Container::Xisf),
        ImageFormat::Unsupported => None,
    }
}

pub(super) const fn format_of(container: Option<px::Container>) -> ImageFormat {
    match container {
        Some(px::Container::Fits) => ImageFormat::Fits,
        Some(px::Container::Xisf) => ImageFormat::Xisf,
        None => ImageFormat::Unsupported,
    }
}

pub(super) const fn sample_format(format: px::SampleFormat) -> SampleFormat {
    match format {
        px::SampleFormat::U8 => SampleFormat::Uint8,
        px::SampleFormat::I16 => SampleFormat::Int16,
        px::SampleFormat::U16 => SampleFormat::Uint16,
        px::SampleFormat::I32 => SampleFormat::Int32,
        px::SampleFormat::U32 => SampleFormat::Uint32,
        px::SampleFormat::I64 => SampleFormat::Int64,
        px::SampleFormat::F32 => SampleFormat::Float32,
        px::SampleFormat::F64 => SampleFormat::Float64,
    }
}

pub(super) const fn scaling(scaling: px::Scaling) -> Scaling {
    Scaling { zero: scaling.zero, scale: scaling.scale }
}

pub(super) const fn saturation(saturation: px::Saturation) -> SaturationBasis {
    let source = match saturation.source {
        px::SaturationSource::SaturateKeyword => SaturationSource::SaturateKeyword,
        px::SaturationSource::XisfBounds => SaturationSource::XisfBounds,
        px::SaturationSource::TypeMaximum => SaturationSource::TypeMaximum,
        px::SaturationSource::Unknown => SaturationSource::Unknown,
    };
    SaturationBasis { level: saturation.level, source }
}

pub(super) const fn mask_counts(masks: px::MaskCounts) -> MaskCounts {
    MaskCounts {
        nan: masks.nan,
        pos_inf: masks.pos_inf,
        neg_inf: masks.neg_inf,
        blank: masks.blank,
        saturated: masks.saturated,
    }
}

pub(super) fn plane_basis(kind: &px::PlaneKind) -> PlaneBasis {
    match kind {
        px::PlaneKind::Mono => PlaneBasis::Mono,
        px::PlaneKind::CfaMosaic(evidence) => PlaneBasis::CfaMosaic(CfaEvidence {
            pattern: evidence.pattern.clone(),
            x_offset: evidence.x_offset,
            y_offset: evidence.y_offset,
            row_order: evidence.row_order.clone(),
            source: match evidence.source {
                px::CfaSource::BayerpatKeyword => CfaSource::BayerpatKeyword,
                px::CfaSource::ColorFilterArray => CfaSource::ColorFilterArray,
            },
        }),
        px::PlaneKind::Channel { index, count, color_space } => {
            PlaneBasis::Channel { index: *index, count: *count, color_space: color_space.clone() }
        }
    }
}

/// The measured plane; for a multi-channel refusal, the first channel.
pub(super) fn decoded_basis(image: &px::DecodedImage) -> Result<DecodedBasis, LibraryError> {
    let plane = image
        .planes
        .first()
        .ok_or_else(|| LibraryError::MetadataUnreadable("the image has no plane".into()))?;
    Ok(DecodedBasis {
        plane: plane_basis(&plane.kind),
        plane_count: u32::try_from(image.planes.len()).unwrap_or(u32::MAX),
        sample_format: sample_format(image.evidence.sample_format),
        scaling: scaling(plane.scaling),
        blank: plane.blank,
        width: plane.width,
        height: plane.height,
        saturation: saturation(plane.saturation),
    })
}

pub(super) const fn plane_units(units: measure::PlaneUnits) -> Units {
    match units {
        measure::PlaneUnits::Dn => Units::Dn,
        measure::PlaneUnits::Normalized => Units::Normalized,
        measure::PlaneUnits::DataUnit => Units::DataUnit,
    }
}

pub(super) fn outcome(measurement: Measurement, method: &MeasurementMethod) -> MeasurementOutcome {
    match measurement {
        Measurement::Failed { reason, message } => {
            let code = if reason == measure::REASON_MULTICHANNEL_UNQUALIFIED {
                MeasurementFailureCode::MultichannelUnqualified
            } else {
                MeasurementFailureCode::MalformedData
            };
            tracing::warn!(%message, code = ?code, "frame measurement failed");
            MeasurementOutcome::Failed { code, parameters: MeasurementFailureParameters::default() }
        }
        Measurement::Measured(frame) => MeasurementOutcome::Measured {
            metrics: metrics(&frame, method),
            stars: frame.stars.iter().map(star_record).collect(),
            masks: mask_counts(frame.masks),
            truncated: frame.truncated,
        },
    }
}

/// The frame metrics and the whole-image SNR parts, each measured or
/// unavailable with its reason.
#[allow(clippy::cast_precision_loss)] // Star counts stay far below 2^53.
pub(super) fn metrics(frame: &FrameMeasurement, method: &MeasurementMethod) -> Vec<MetricValue> {
    let metric = |id, units, value: Option<f64>, reason: &str| match value {
        Some(value) => MetricValue::measured(id, units, value, method),
        None => MetricValue::unavailable(id, units, reason, method),
    };
    let star_metrics = [
        (MetricId::StarCount, Units::Count),
        (MetricId::FittedStarCount, Units::Count),
        (MetricId::FwhmMedian, Units::Px),
        (MetricId::EccentricityMedian, Units::Dimensionless),
        (MetricId::HfrMedian, Units::Px),
    ];
    let mut values: Vec<MetricValue> = match frame.star_metrics {
        StarMetrics::Measured {
            star_count,
            fitted_star_count,
            fwhm_median,
            eccentricity_median,
            hfr_median,
        } => {
            let reason = frame.no_fitted_reason().unwrap_or(reasons::NO_FITTED_STARS);
            let values = [
                Some(star_count as f64),
                Some(fitted_star_count as f64),
                fwhm_median,
                eccentricity_median,
                hfr_median,
            ];
            star_metrics
                .iter()
                .zip(values)
                .map(|((id, units), value)| metric(*id, *units, value, reason))
                .collect()
        }
        StarMetrics::Unavailable { reason } => star_metrics
            .iter()
            .map(|(id, units)| MetricValue::unavailable(*id, *units, reason, method))
            .collect(),
    };
    // The detector keeps its brightest candidates only, so a capped count is a floor, not a count.
    if frame.truncated {
        for value in values.iter_mut().filter(|value| value.metric == MetricId::StarCount) {
            value.reason = Some(reasons::STARS_CAPPED.to_owned());
        }
    }
    let units = plane_units(frame.units);
    let reason = frame.background_reason().unwrap_or(measure::REASON_NO_VALID_SAMPLES);
    values.push(metric(MetricId::BackgroundMedian, units, frame.background_median, reason));
    let noise_reason = frame.noise_reason().unwrap_or(reason);
    values.push(metric(MetricId::BackgroundNoise, units, frame.background_noise, noise_reason));
    push_snr(&mut values, frame, units, reason, method);
    values
}

/// The whole-image SNR and its parts (PIX-FR-20). The parts are stored even
/// when the number is invalid; an invalid frame stores `snr_mean_mrs` as
/// unavailable with the reason code (`snr_valid = false`).
fn push_snr(
    values: &mut Vec<MetricValue>,
    frame: &FrameMeasurement,
    units: Units,
    no_value_reason: &str,
    method: &MeasurementMethod,
) {
    let Some(snr) = frame.whole_image_snr else {
        for (id, unit) in [
            (MetricId::SnrMeanMrs, Units::Dimensionless),
            (MetricId::SnrSky, units),
            (MetricId::SnrNoise, units),
            (MetricId::SnrSignal, units),
        ] {
            values.push(MetricValue::unavailable(id, unit, no_value_reason, method));
        }
        return;
    };
    values.push(match snr.invalid {
        None => MetricValue::measured(
            MetricId::SnrMeanMrs,
            Units::Dimensionless,
            snr.snr_mean_mrs,
            method,
        ),
        Some(why) => MetricValue::unavailable(
            MetricId::SnrMeanMrs,
            Units::Dimensionless,
            snr_reason(why),
            method,
        ),
    });
    values.push(MetricValue::measured(MetricId::SnrSky, units, snr.sky, method));
    values.push(MetricValue::measured(MetricId::SnrNoise, units, snr.noise, method));
    values.push(MetricValue::measured(MetricId::SnrSignal, units, snr.signal, method));
}

const fn snr_reason(why: subframe_metrics::SnrInvalid) -> &'static str {
    match why {
        subframe_metrics::SnrInvalid::CorrelatedNoise => reasons::SNR_CORRELATED_NOISE,
        subframe_metrics::SnrInvalid::StrongGradient => reasons::SNR_STRONG_GRADIENT,
        subframe_metrics::SnrInvalid::NoSignal => reasons::SNR_NO_SIGNAL,
        subframe_metrics::SnrInvalid::TrailOrBrightArtefact => {
            reasons::SNR_TRAIL_OR_BRIGHT_ARTEFACT
        }
    }
}

pub(super) fn star_record(star: &measure::Star) -> StarRecord {
    let shape = star.shape;
    StarRecord {
        index: star.index,
        x: star.x,
        y: star.y,
        state: match star.state {
            measure::StarState::Fitted => StarState::Fitted,
            measure::StarState::Failed => StarState::Failed,
            measure::StarState::NotFitted => StarState::NotFitted,
        },
        reasons: star.reasons.iter().map(|reason| star_reason(*reason)).collect(),
        warnings: star.warnings.iter().map(|warning| star_warning(*warning)).collect(),
        peak: star.peak,
        flux: star.flux,
        local_background: star.local_background,
        box_radius: star.box_radius,
        model: shape.map(|_| StarModel::EllipticalGaussian),
        fwhm_major_px: shape.map(|shape| shape.fwhm_major),
        fwhm_minor_px: shape.map(|shape| shape.fwhm_minor),
        fwhm_px: shape.map(|shape| shape.fwhm),
        eccentricity: shape.map(|shape| shape.eccentricity),
        position_angle_deg: shape.map(|shape| shape.position_angle_deg),
        hfr_px: shape.map(|shape| shape.hfr),
    }
}

pub(super) const fn star_reason(reason: measure::StarReason) -> StarReason {
    match reason {
        measure::StarReason::Saturated => StarReason::Saturated,
        measure::StarReason::TooManyMaskedSamples => StarReason::TooManyMaskedSamples,
        measure::StarReason::NoConvergence => StarReason::NoConvergence,
        measure::StarReason::SigmaOutOfRange => StarReason::SigmaOutOfRange,
        measure::StarReason::CenterMoved => StarReason::CenterMoved,
        measure::StarReason::NearEdge => StarReason::NearEdge,
    }
}

pub(super) const fn star_warning(warning: measure::StarWarning) -> StarWarning {
    match warning {
        measure::StarWarning::Saturated => StarWarning::Saturated,
        measure::StarWarning::MaskedSamplesExcluded => StarWarning::MaskedSamplesExcluded,
        measure::StarWarning::NearEdge => StarWarning::NearEdge,
        measure::StarWarning::Blended => StarWarning::Blended,
        measure::StarWarning::SaturationUnknown => StarWarning::SaturationUnknown,
    }
}

/// The recorded star as the pixel crate models it. Cutouts read only the
/// position, box, amplitude, background and shape, which the record keeps
/// losslessly; state reasons and warnings are not needed.
pub(super) fn pixel_star(star: &StarRecord) -> measure::Star {
    let shape = match (
        star.fwhm_major_px,
        star.fwhm_minor_px,
        star.fwhm_px,
        star.eccentricity,
        star.position_angle_deg,
        star.hfr_px,
    ) {
        (
            Some(fwhm_major),
            Some(fwhm_minor),
            Some(fwhm),
            Some(eccentricity),
            Some(angle),
            Some(hfr),
        ) => Some(measure::StarShape {
            fwhm_major,
            fwhm_minor,
            fwhm,
            eccentricity,
            position_angle_deg: angle,
            hfr,
        }),
        _ => None,
    };
    measure::Star {
        index: star.index,
        x: star.x,
        y: star.y,
        state: match star.state {
            StarState::Fitted => measure::StarState::Fitted,
            StarState::Failed => measure::StarState::Failed,
            StarState::NotFitted => measure::StarState::NotFitted,
        },
        reasons: Vec::new(),
        warnings: Vec::new(),
        peak: star.peak,
        flux: star.flux,
        local_background: star.local_background,
        box_radius: star.box_radius,
        shape,
    }
}

pub(super) const fn pixel_stretch(stretch: Stretch) -> display::Stretch {
    match stretch {
        Stretch::Linear { black, white } => display::Stretch::Linear { black, white },
        Stretch::Mtf { shadows, midtones, highlights } => {
            display::Stretch::Mtf { shadows, midtones, highlights }
        }
        Stretch::Auto => display::Stretch::Auto,
    }
}

pub(super) const fn applied_stretch(applied: display::AppliedStretch) -> AppliedStretch {
    AppliedStretch {
        kind: match applied.kind {
            display::StretchKind::Linear => StretchKind::Linear,
            display::StretchKind::Mtf => StretchKind::Mtf,
            display::StretchKind::Auto => StretchKind::Auto,
        },
        black: applied.black,
        white: applied.white,
        shadows: applied.shadows,
        midtones: applied.midtones,
        highlights: applied.highlights,
    }
}

pub(super) const fn sample_category(category: px::Category) -> SampleCategory {
    match category {
        px::Category::Valid => SampleCategory::Valid,
        px::Category::Nan => SampleCategory::Nan,
        px::Category::PosInf => SampleCategory::PosInf,
        px::Category::NegInf => SampleCategory::NegInf,
        px::Category::Blank => SampleCategory::Blank,
        px::Category::Saturated => SampleCategory::Saturated,
    }
}

pub(super) const fn stored_number(stored: px::StoredValue) -> StoredNumber {
    match stored {
        px::StoredValue::Int(value) => StoredNumber::Integer(value),
        px::StoredValue::Float(value) => StoredNumber::Float(value),
    }
}

/// Most zones one `frame_tiles` call summarises.
pub(super) const MAX_TILE_ZONES: usize = 64;

pub(super) fn zone_summary(tile: &subframe_metrics::TileSummary, zone: FrameZone) -> ZoneSummary {
    let stars = tile
        .stars
        .iter()
        .map(|star| ZoneStar {
            index: star.index,
            x: star.x,
            y: star.y,
            state: match star.state {
                measure::StarState::Fitted => StarState::Fitted,
                measure::StarState::Failed => StarState::Failed,
                measure::StarState::NotFitted => StarState::NotFitted,
            },
            fwhm_px: star.shape.map(|shape| shape.fwhm),
            eccentricity: star.shape.map(|shape| shape.eccentricity),
            angle_deg: star.shape.map(|shape| shape.position_angle_deg),
        })
        .collect();
    ZoneSummary {
        zone,
        stars,
        fitted_count: tile.fitted_count,
        fwhm_px: tile.fwhm_median,
        eccentricity: tile.eccentricity_median,
        hfr_px: tile.hfr_median,
        background: tile.background_median,
        angle_deg: tile.angle_mean_deg,
    }
}
