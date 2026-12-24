// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The measurement reads a `Samples` grid and `Params`, not `Plane` and the
//! constants (ADR 0011).

use std::sync::atomic::AtomicBool;

use platevault_pixels::measure::{measure_samples, StarMetrics};
use platevault_pixels::{Canceled, Category, Layout, Params, Samples};

/// An f32 grid with a mask, with no decoder type behind it.
struct Grid {
    width: u32,
    height: u32,
    layout: Layout,
    values: Vec<f32>,
}

impl Samples for Grid {
    fn width(&self) -> u32 {
        self.width
    }
    fn height(&self) -> u32 {
        self.height
    }
    fn layout(&self) -> Layout {
        self.layout
    }
    fn saturation_known(&self) -> bool {
        true
    }
    fn value_at(&self, index: usize) -> (f64, Category) {
        let value = self.values.get(index).copied().unwrap_or(f32::NAN);
        let category = if value.is_nan() { Category::Nan } else { Category::Valid };
        (f64::from(value), category)
    }
}

fn grid(width: u32, height: u32, layout: Layout, value: impl Fn(u32, u32) -> f32) -> Grid {
    let values =
        (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).map(|(x, y)| value(x, y));
    Grid { width, height, layout, values: values.collect() }
}

/// A ramp of 0..=15 repeated: deterministic, with spread.
fn ramp(x: u32, y: u32) -> f32 {
    f32::from(u8::try_from((x * 7 + y * 3) % 16).unwrap_or(0))
}

#[test]
fn a_custom_grid_is_measured_with_masks_counted() {
    let mut g = grid(32, 32, Layout::Mono, ramp);
    g.values[0] = f32::NAN;
    let m = measure_samples(&g, &Params::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(m.masks.nan, 1);
    assert!(m.background_median.is_some());
}

#[test]
fn the_background_follows_params_not_constants() {
    // A tight clip sigma trims the ramp; the default 3 sigma keeps all of it.
    let g = grid(64, 64, Layout::Mono, ramp);
    let cancel = AtomicBool::new(false);
    let default = measure_samples(&g, &Params::default(), &cancel).unwrap();
    let tight = Params { clip_sigma: 0.2, ..Params::default() };
    let clipped = measure_samples(&g, &tight, &cancel).unwrap();
    assert_ne!(default.background_noise, clipped.background_noise);
}

#[test]
fn a_mosaic_layout_gives_background_only() {
    let g = grid(32, 32, Layout::Mosaic2x2, ramp);
    let m = measure_samples(&g, &Params::default(), &AtomicBool::new(false)).unwrap();
    assert!(m.background_median.is_some());
    assert!(matches!(
        m.star_metrics,
        StarMetrics::Unavailable { reason: "cfa_star_metrics_unqualified" }
    ));
}

#[test]
fn degenerate_grids_do_not_panic_and_cancel_returns_canceled() {
    let cancel = AtomicBool::new(false);
    let p = Params::default();
    for (w, h) in [(0, 0), (0, 5), (5, 0), (1, 1)] {
        let g = grid(w, h, Layout::Mono, ramp);
        measure_samples(&g, &p, &cancel).unwrap();
    }
    let nan = grid(16, 16, Layout::Mono, |_, _| f32::NAN);
    let m = measure_samples(&nan, &p, &cancel).unwrap();
    assert!(m.background_median.is_none());
    let canceled = AtomicBool::new(true);
    let g = grid(8, 8, Layout::Mono, ramp);
    assert_eq!(measure_samples(&g, &p, &canceled).unwrap_err(), Canceled);
}

#[test]
fn default_params_equal_the_published_parameter_list() {
    assert_eq!(Params::default().entries().as_slice(), platevault_pixels::measure::PARAMETERS);
}
