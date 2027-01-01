// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Fit a Lorentzian Moon curve to the physical model (spec 047 FR-030, export).
//!
//! For one band at one site, the contour is the largest Moon separation at
//! which the multiplier `M` still exceeds the red stop, taken at each age
//! from full Moon. `distance / (1 + (age / width)^2)` is fitted to it by
//! least squares: for a given width the best distance is closed-form, so the
//! width is scanned. A contour that is already `MOON_FIT_SATURATION_DEG` wide
//! at full Moon is not fitted: the registry's saturated curve is returned.
//! shortcut: the contour is read with both bodies at 45 degrees, as the golden
//! rows are; a per-night geometry fit is a later refinement.

use platevault_model::passband::{band_passband, Passband};
use platevault_model::registry::moon_avoidance::{
    DEGREES_PER_DAY_FROM_FULL, HALF_SYNODIC_DAYS, MOON_AVOIDANCE_RANGES,
};
use platevault_model::registry::moon_penalty::{
    MoonPenaltyThresholds, MOON_FIT_AGE_STEP_DAYS, MOON_FIT_ALTITUDE_DEG,
    MOON_FIT_SATURATED_DISTANCE_DEG, MOON_FIT_SATURATED_WIDTH_DAYS, MOON_FIT_SATURATION_DEG,
};
use platevault_model::{
    Band, BandCurveFit, LibraryError, MoonFitExport, MoonFitResponseSource, ObservingSite,
};

use crate::planning::{moon_penalty, MoonSample};

/// Degrees between separations tried when reading the contour.
const SEPARATION_STEP_DEG: f64 = 1.0;
/// Days between widths tried when fitting.
const WIDTH_STEP_DAYS: f64 = 0.05;

/// Fit every band's curve for `site` at the red stop `failing`.
///
/// # Errors
/// `InvalidInput` for a non-finite SQM or red stop.
pub fn fit_moon_curves(site: &ObservingSite, failing: f64) -> Result<MoonFitExport, LibraryError> {
    let bands = Band::ALL
        .into_iter()
        .map(|band| fit_band(band, site, failing))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MoonFitExport {
        site_id: site.id,
        sqm: site.effective_sqm,
        sqm_source: site.sqm_source,
        failing,
        response_source: MoonFitResponseSource::Builtin,
        bands,
    })
}

fn fit_band(band: Band, site: &ObservingSite, failing: f64) -> Result<BandCurveFit, LibraryError> {
    let passband = band_passband(band);
    let ages = ages();
    let contour = ages
        .iter()
        .map(|age| contour_deg(&passband, site, failing, *age))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(fit_contour(band, &ages, &contour))
}

/// Ages from full Moon to the half cycle, in days.
fn ages() -> Vec<f64> {
    let mut ages = Vec::new();
    let mut age = 0.0;
    while age <= HALF_SYNODIC_DAYS {
        ages.push(age);
        age += MOON_FIT_AGE_STEP_DAYS;
    }
    ages
}

/// The largest separation, in whole steps from 180 down, at which the Moon
/// still pushes `M` above `failing`; 0 when it never does.
fn contour_deg(
    passband: &Passband,
    site: &ObservingSite,
    failing: f64,
    age_days: f64,
) -> Result<f64, LibraryError> {
    let thresholds = MoonPenaltyThresholds {
        good: 1.0,
        failing,
        not_possible: f64::MAX,
        not_possible_separation_deg: 0.0,
    };
    let mut separation = 180.0;
    while separation > 0.0 {
        let sample = MoonSample {
            separation_deg: separation,
            phase_angle_deg: age_days * DEGREES_PER_DAY_FROM_FULL,
            moon_altitude_deg: MOON_FIT_ALTITUDE_DEG,
            target_altitude_deg: MOON_FIT_ALTITUDE_DEG,
        };
        let penalty = moon_penalty(
            std::slice::from_ref(passband),
            site.effective_sqm,
            site.sqm_source,
            &sample,
            0.0,
            &thresholds,
        )?;
        if penalty.multiplier > failing {
            return Ok(separation);
        }
        separation -= SEPARATION_STEP_DEG;
    }
    Ok(0.0)
}

/// The least-squares Lorentzian through `contour` at `ages`, or the
/// saturated curve when the contour at full Moon is too wide.
fn fit_contour(band: Band, ages: &[f64], contour: &[f64]) -> BandCurveFit {
    if contour.first().is_some_and(|full| *full >= MOON_FIT_SATURATION_DEG) {
        return BandCurveFit {
            band,
            distance_deg: MOON_FIT_SATURATED_DISTANCE_DEG,
            width_days: MOON_FIT_SATURATED_WIDTH_DAYS,
            fit_error_deg: None,
            saturated: true,
        };
    }
    let widths = MOON_AVOIDANCE_RANGES.width_days;
    let mut best: Option<(f64, f64, f64)> = None;
    let mut width = widths.min;
    while width <= widths.max {
        let shape: Vec<f64> = ages.iter().map(|age| 1.0 / (1.0 + (age / width).powi(2))).collect();
        let along: f64 = shape.iter().zip(contour).map(|(g, y)| g * y).sum();
        let norm: f64 = shape.iter().map(|g| g * g).sum();
        let distance = (along / norm).clamp(0.0, MOON_AVOIDANCE_RANGES.distance_deg.max);
        let squared: f64 = shape.iter().zip(contour).map(|(g, y)| (distance * g - y).powi(2)).sum();
        if best.is_none_or(|(_, _, held)| squared < held) {
            best = Some((distance, width, squared));
        }
        width += WIDTH_STEP_DAYS;
    }
    let (distance_deg, width_days, squared) = best.unwrap_or((0.0, widths.min, 0.0));
    BandCurveFit {
        band,
        distance_deg,
        width_days,
        fit_error_deg: Some(
            (squared / f64::from(u32::try_from(ages.len()).unwrap_or(u32::MAX))).sqrt(),
        ),
        saturated: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lorentzian(distance: f64, width: f64, ages: &[f64]) -> Vec<f64> {
        ages.iter().map(|age| distance / (1.0 + (age / width).powi(2))).collect()
    }

    #[test]
    fn a_lorentzian_contour_is_recovered_with_no_error() {
        let ages = ages();
        let fit = fit_contour(Band::Ha, &ages, &lorentzian(60.0, 7.0, &ages));
        assert!(!fit.saturated);
        assert!((fit.distance_deg - 60.0).abs() < 0.5, "{fit:?}");
        assert!((fit.width_days - 7.0).abs() < 0.2, "{fit:?}");
        assert!(fit.fit_error_deg.unwrap() < 0.5);
    }

    #[test]
    fn a_contour_wide_at_full_moon_exports_the_saturated_curve() {
        let ages = ages();
        let fit = fit_contour(Band::Oiii, &ages, &lorentzian(150.0, 6.0, &ages));
        assert!(fit.saturated);
        assert_eq!(
            (fit.distance_deg, fit.width_days, fit.fit_error_deg),
            (MOON_FIT_SATURATED_DISTANCE_DEG, MOON_FIT_SATURATED_WIDTH_DAYS, None)
        );
    }

    fn site(sqm: f64) -> ObservingSite {
        ObservingSite {
            id: uuid::Uuid::nil(),
            name: "test".into(),
            latitude_deg: 52.0,
            longitude_deg: 5.0,
            elevation_m: None,
            time_zone: "Europe/Amsterdam".into(),
            obstruction_floor_deg: 0.0,
            bortle_class: None,
            sqm_override: Some(sqm),
            effective_sqm: sqm,
            sqm_source: platevault_model::SqmSource::Override,
            revision: 1,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn ha_at_sqm_21_saturates_and_at_sqm_18_fits_within_4_degrees() {
        let dark = fit_moon_curves(&site(21.0), 3.0).unwrap();
        let ha = dark.bands.iter().find(|b| b.band == Band::Ha).unwrap();
        assert_eq!((ha.distance_deg, ha.width_days, ha.saturated), (180.0, 14.0, true));
        // FR-035: the export names the response it read (Q8 interim: built-in).
        assert_eq!(dark.response_source, MoonFitResponseSource::Builtin);
        let bright = fit_moon_curves(&site(18.0), 3.0).unwrap();
        let ha = bright.bands.iter().find(|b| b.band == Band::Ha).unwrap();
        assert!(!ha.saturated && ha.fit_error_deg.unwrap() < 4.0, "{ha:?}");
    }
}
