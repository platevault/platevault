// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Hostile and degenerate planes never panic and yield `None` or empty results.

use subframe_metrics::hfr::half_flux_radius;
use subframe_metrics::psf::{fit, FitError, FitSample, Gaussian};
use subframe_metrics::stats::{clipped_background, len, mask_counts, median, valid_values};
use subframe_metrics::{Category, Layout, MaskCounts, Params, Samples};

struct Grid {
    width: u32,
    height: u32,
    samples: Vec<(f64, Category)>,
}

impl Grid {
    fn filled(width: u32, height: u32, sample: (f64, Category)) -> Self {
        let count = width as usize * height as usize;
        Self { width, height, samples: vec![sample; count] }
    }
}

impl Samples for Grid {
    fn width(&self) -> u32 {
        self.width
    }
    fn height(&self) -> u32 {
        self.height
    }
    fn layout(&self) -> Layout {
        Layout::Mono
    }
    fn saturation_known(&self) -> bool {
        false
    }
    fn value_at(&self, index: usize) -> (f64, Category) {
        self.samples.get(index).copied().unwrap_or((f64::NAN, Category::Nan))
    }
}

fn degenerate_planes() -> Vec<(&'static str, Grid)> {
    vec![
        ("empty", Grid::filled(0, 0, (1.0, Category::Valid))),
        ("zero width", Grid::filled(0, 7, (1.0, Category::Valid))),
        ("zero height", Grid::filled(7, 0, (1.0, Category::Valid))),
        ("1x1", Grid::filled(1, 1, (5.0, Category::Valid))),
        ("all NaN", Grid::filled(4, 4, (f64::NAN, Category::Nan))),
        ("all masked", Grid::filled(4, 4, (1.0, Category::Saturated))),
    ]
}

#[test]
fn statistics_never_panic_on_degenerate_planes() {
    let params = Params::default();
    for (name, grid) in degenerate_planes() {
        let values = valid_values(&grid);
        assert!(values.len() <= len(&grid), "{name}");
        let _ = mask_counts(&grid);
        let background = clipped_background(values, &params);
        match name {
            "1x1" => assert_eq!(background.map(|b| b.median), Some(5.0), "{name}"),
            _ => assert!(background.is_none(), "{name}"),
        }
    }
}

#[test]
fn mask_counts_cover_every_masked_sample() {
    let grid = Grid::filled(4, 4, (f64::NAN, Category::Nan));
    assert_eq!(mask_counts(&grid), MaskCounts { nan: 16, ..MaskCounts::default() });
    let grid = Grid::filled(4, 4, (1.0, Category::Saturated));
    assert_eq!(mask_counts(&grid), MaskCounts { saturated: 16, ..MaskCounts::default() });
}

#[test]
fn empty_and_non_finite_inputs_give_no_result() {
    assert_eq!(median(&[]), None);
    assert_eq!(half_flux_radius(&[], 0.0, 0.0, 0.0, 5.0), None);
    let nan = [FitSample { x: 0.0, y: 0.0, value: f64::NAN }];
    assert_eq!(half_flux_radius(&nan, 0.0, 0.0, 0.0, 5.0), None);
    let initial =
        Gaussian { amplitude: 1.0, x: 0.0, y: 0.0, a: 1.0, b: 0.0, c: 1.0, background: 0.0 };
    assert_eq!(fit(&[], initial, &Params::default()), Err(FitError::Degenerate));
    let few = [FitSample { x: 0.0, y: 0.0, value: 1.0 }];
    assert_eq!(fit(&few, initial, &Params::default()), Err(FitError::Degenerate));
}
