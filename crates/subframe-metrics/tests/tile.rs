// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Per-zone summary on stars placed in known zones (ADR 0011 PR 5).

use subframe_metrics::{
    tile_summary, FrameMeasurement, MaskCounts, PlaneUnits, Star, StarMetrics, StarShape,
    StarState, Zone, MIN_ZONE_STARS, REASON_NO_FITTED_STARS,
};

fn star(index: u32, x: f64, y: f64, state: StarState, fwhm: f64, angle: f64) -> Star {
    let shape = (state == StarState::Fitted).then_some(StarShape {
        fwhm_major: fwhm,
        fwhm_minor: fwhm,
        fwhm,
        eccentricity: fwhm / 10.0,
        position_angle_deg: angle,
        hfr: fwhm / 2.0,
    });
    Star {
        index,
        x,
        y,
        state,
        reasons: Vec::new(),
        warnings: Vec::new(),
        peak: 100.0,
        flux: 1000.0,
        local_background: fwhm * 100.0,
        box_radius: 5,
        shape,
    }
}

fn measurement(stars: Vec<Star>) -> FrameMeasurement {
    FrameMeasurement {
        plane: 0,
        units: PlaneUnits::DataUnit,
        background_median: Some(1.0),
        background_noise: Some(1.0),
        phase_noise: None,
        whole_image_snr: None,
        masks: MaskCounts::default(),
        star_metrics: StarMetrics::Unavailable { reason: REASON_NO_FITTED_STARS },
        stars,
        truncated: false,
    }
}

#[test]
fn counts_and_medians_per_tile_are_exact() {
    use StarState::{Failed, Fitted, NotFitted};
    // 2x2 grid over 100x100. Top-left holds fitted 2, 4, 3 and a failed star;
    // top-right holds only two fitted stars; bottom-left an unfitted one.
    let m = measurement(vec![
        star(0, 10.0, 10.0, Fitted, 2.0, 10.0),
        star(1, 20.0, 20.0, Fitted, 4.0, 30.0),
        star(2, 30.0, 30.0, Fitted, 3.0, 20.0),
        star(3, 40.0, 40.0, Failed, 9.0, 0.0),
        star(4, 60.0, 10.0, Fitted, 5.0, 0.0),
        star(5, 70.0, 20.0, Fitted, 6.0, 0.0),
        star(6, 10.0, 60.0, NotFitted, 0.0, 0.0),
    ]);
    let tiles = tile_summary(&m, &Zone::grid(100, 100, 2, 2));
    assert_eq!(tiles.len(), 4);

    let top_left = &tiles[0];
    assert_eq!(top_left.stars.len(), 4);
    assert_eq!(top_left.fitted_count, 3);
    assert_eq!(top_left.fwhm_median, Some(3.0));
    assert_eq!(top_left.eccentricity_median, Some(0.3));
    assert_eq!(top_left.hfr_median, Some(1.5));
    assert_eq!(top_left.background_median, Some(300.0));
    let angle = top_left.angle_mean_deg.unwrap();
    assert!((angle - 20.0).abs() < 1e-9, "angle {angle}");

    // Fewer than MIN_ZONE_STARS fitted: stars listed, every value null.
    assert_eq!(MIN_ZONE_STARS, 3);
    let top_right = &tiles[1];
    assert_eq!((top_right.stars.len(), top_right.fitted_count), (2, 2));
    assert_eq!(
        (
            top_right.fwhm_median,
            top_right.eccentricity_median,
            top_right.hfr_median,
            top_right.background_median,
            top_right.angle_mean_deg
        ),
        (None, None, None, None, None)
    );

    // An unfitted star is not listed.
    assert_eq!((tiles[2].stars.len(), tiles[3].stars.len()), (0, 0));
}

#[test]
fn zone_edges_are_half_open() {
    let m = measurement(vec![star(0, 50.0, 10.0, StarState::Failed, 0.0, 0.0)]);
    let tiles = tile_summary(&m, &Zone::grid(100, 100, 2, 1));
    assert_eq!((tiles[0].stars.len(), tiles[1].stars.len()), (0, 1));
}

#[test]
fn angle_mean_wraps_at_180_degrees() {
    let stars = (0..3_u32)
        .zip([179.0, 1.0, 0.0])
        .map(|(i, angle)| star(i, 5.0, 5.0, StarState::Fitted, 2.0, angle))
        .collect();
    let angle =
        tile_summary(&measurement(stars), &Zone::grid(10, 10, 1, 1))[0].angle_mean_deg.unwrap();
    assert!(angle < 1e-9 || (180.0 - angle) < 1e-9, "angle {angle}");
}

#[test]
fn degenerate_grids_are_empty() {
    assert_eq!(Zone::grid(0, 10, 3, 3).len(), 0);
    assert_eq!(Zone::grid(10, 10, 0, 3).len(), 0);
    assert_eq!(tile_summary(&measurement(Vec::new()), &[]).len(), 0);
}
