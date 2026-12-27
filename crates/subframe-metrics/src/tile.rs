// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Per-zone summary of a [`FrameMeasurement`]: star count and the medians of
//! the fitted stars inside a rectangle of the frame.
//!
//! A zone is a half-open pixel rectangle. The summary reads the measured
//! stars only, so it needs no samples and adds no numeric change to any
//! frame metric. Per-zone noise is not here: the stars carry no noise value,
//! and a noise estimate needs the samples, not the measurement.

use crate::measure::{FrameMeasurement, Star, StarState};
use crate::stats::median;

/// Fewest fitted stars a zone needs before its medians are reported.
pub const MIN_ZONE_STARS: usize = 3;

/// A half-open rectangle `[x0, x0 + width) x [y0, y0 + height)` in storage pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    /// Left edge.
    pub x0: f64,
    /// Top edge.
    pub y0: f64,
    /// Width, pixels.
    pub width: f64,
    /// Height, pixels.
    pub height: f64,
}

impl Zone {
    /// Whether the point lies inside the zone.
    #[must_use]
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x0 && y >= self.y0 && x < self.x0 + self.width && y < self.y0 + self.height
    }

    /// `columns` x `rows` equal zones that tile a `width` x `height` frame,
    /// row by row from the top left. Empty when a count or side is zero.
    #[must_use]
    pub fn grid(width: u32, height: u32, columns: u32, rows: u32) -> Vec<Self> {
        if width == 0 || height == 0 || columns == 0 || rows == 0 {
            return Vec::new();
        }
        let (w, h) = (f64::from(width) / f64::from(columns), f64::from(height) / f64::from(rows));
        (0..rows)
            .flat_map(|row| {
                (0..columns).map(move |column| Self {
                    x0: f64::from(column) * w,
                    y0: f64::from(row) * h,
                    width: w,
                    height: h,
                })
            })
            .collect()
    }
}

/// The summary of one zone.
#[derive(Clone, Debug, PartialEq)]
pub struct TileSummary {
    /// The zone summarised.
    pub zone: Zone,
    /// Stars inside the zone that were fitted or failed; unfitted ones are left out.
    pub stars: Vec<Star>,
    /// Fitted stars inside the zone.
    pub fitted_count: u64,
    /// Median FWHM of the fitted stars; `None` below [`MIN_ZONE_STARS`].
    pub fwhm_median: Option<f64>,
    /// Median eccentricity; `None` below [`MIN_ZONE_STARS`].
    pub eccentricity_median: Option<f64>,
    /// Median half-flux radius; `None` below [`MIN_ZONE_STARS`].
    pub hfr_median: Option<f64>,
    /// Median local background of the fitted stars; `None` below [`MIN_ZONE_STARS`].
    pub background_median: Option<f64>,
    /// Mean major-axis angle in `[0, 180)`, averaged as an axis (so 179 and 1
    /// degrees give 0, not 90); `None` below [`MIN_ZONE_STARS`], or when the
    /// axes cancel exactly.
    pub angle_mean_deg: Option<f64>,
}

/// Summarises each of `zones`, in order.
#[must_use]
pub fn tile_summary(measurement: &FrameMeasurement, zones: &[Zone]) -> Vec<TileSummary> {
    zones.iter().map(|zone| summarise(measurement, *zone)).collect()
}

fn summarise(measurement: &FrameMeasurement, zone: Zone) -> TileSummary {
    let stars: Vec<Star> = measurement
        .stars
        .iter()
        .filter(|star| star.state != StarState::NotFitted && zone.contains(star.x, star.y))
        .cloned()
        .collect();
    let fitted: Vec<&Star> = stars.iter().filter(|star| star.state == StarState::Fitted).collect();
    let enough = fitted.len() >= MIN_ZONE_STARS;
    let of = |pick: fn(&crate::measure::StarShape) -> f64| -> Option<f64> {
        let values: Vec<f64> =
            fitted.iter().filter_map(|star| star.shape.as_ref()).map(pick).collect();
        median(&values).filter(|_| enough)
    };
    let backgrounds: Vec<f64> = fitted.iter().map(|star| star.local_background).collect();
    TileSummary {
        zone,
        fitted_count: fitted.len() as u64,
        fwhm_median: of(|shape| shape.fwhm),
        eccentricity_median: of(|shape| shape.eccentricity),
        hfr_median: of(|shape| shape.hfr),
        background_median: median(&backgrounds).filter(|_| enough),
        angle_mean_deg: if enough { mean_axis_deg(&fitted) } else { None },
        stars,
    }
}

/// Mean of axis angles, which repeat every 180 degrees: the circular mean of the doubled angles, halved.
fn mean_axis_deg(fitted: &[&Star]) -> Option<f64> {
    let (mut sin, mut cos, mut n) = (0.0_f64, 0.0_f64, 0_u32);
    for shape in fitted.iter().filter_map(|star| star.shape.as_ref()) {
        let doubled = (2.0 * shape.position_angle_deg).to_radians();
        sin += doubled.sin();
        cos += doubled.cos();
        n += 1;
    }
    if n == 0 || sin.hypot(cos) < 1e-9 * f64::from(n) {
        return None;
    }
    Some((sin.atan2(cos).to_degrees() / 2.0).rem_euclid(180.0))
}
