// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Seeded synthetic frames (test-only `fixtures` feature).
//!
//! The generator renders background, Gaussian noise, elliptical Gaussian
//! stars, hot pixels, cosmic-ray streaks, saturated plateaus, clipping, CFA
//! modulation and explicit overrides (NaN, infinities) from a seed, with the
//! same samples on every run. No release build enables the feature.
// Test support: field names carry the meaning, and a bad index in a test fixture should panic.
#![allow(missing_docs, clippy::indexing_slicing)]

pub use crate::FWHM_PER_SIGMA;

/// `SplitMix64`: small, seedable and identical on every platform.
#[derive(Clone, Debug)]
pub struct SeededRng(u64);

impl SeededRng {
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Standard normal by Box-Muller.
    pub fn gaussian(&mut self) -> f64 {
        let u1 = 1.0 - self.uniform();
        let u2 = self.uniform();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}

/// An elliptical Gaussian star sampled at pixel centers. `angle_deg` is the
/// major axis measured from +x toward +y in storage coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyntheticStar {
    pub x: f64,
    pub y: f64,
    /// Peak above background.
    pub amplitude: f64,
    pub sigma_major: f64,
    pub sigma_minor: f64,
    pub angle_deg: f64,
}

impl SyntheticStar {
    /// The star's contribution at pixel center (`px`, `py`).
    #[must_use]
    pub fn value_at(&self, px: f64, py: f64) -> f64 {
        let (sin, cos) = self.angle_deg.to_radians().sin_cos();
        let dx = px - self.x;
        let dy = py - self.y;
        let u = dx * cos + dy * sin;
        let v = -dx * sin + dy * cos;
        self.amplitude
            * (-0.5
                * (u * u / (self.sigma_major * self.sigma_major)
                    + v * v / (self.sigma_minor * self.sigma_minor)))
                .exp()
    }

    /// FWHM of the major and minor axes.
    #[must_use]
    pub fn fwhm(&self) -> (f64, f64) {
        (FWHM_PER_SIGMA * self.sigma_major, FWHM_PER_SIGMA * self.sigma_minor)
    }
}

/// A cosmic-ray streak: `length` samples from (`x`, `y`) set to `value`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Streak {
    pub x: u32,
    pub y: u32,
    pub horizontal: bool,
    pub length: u32,
    pub value: f64,
}

/// A rectangle set to one value, such as a saturated plateau.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plateau {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub value: f64,
}

/// Per-site gains of a 2×2 CFA cell, in storage order (0,0), (1,0), (0,1),
/// (1,1); RGGB puts red at (0,0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CfaModulation {
    pub gains: [f64; 4],
}

/// A linear background gradient: the change in value across the full width
/// and across the full height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    pub across_x: f64,
    pub across_y: f64,
}

/// A seeded synthetic frame in physical units.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntheticFrame {
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub background: f64,
    pub noise_sigma: f64,
    pub stars: Vec<SyntheticStar>,
    /// Absolute values set at (x, y).
    pub hot_pixels: Vec<(u32, u32, f64)>,
    pub streaks: Vec<Streak>,
    pub plateaus: Vec<Plateau>,
    /// Every value is clipped to this level, as a saturated sensor does.
    pub clip: Option<f64>,
    pub cfa: Option<CfaModulation>,
    /// Added to the background before the noise.
    pub gradient: Option<Gradient>,
    /// Values set last, after clipping: NaN and the infinities.
    pub overrides: Vec<(u32, u32, f64)>,
}

impl SyntheticFrame {
    #[must_use]
    pub const fn new(
        width: u32,
        height: u32,
        seed: u64,
        background: f64,
        noise_sigma: f64,
    ) -> Self {
        Self {
            width,
            height,
            seed,
            background,
            noise_sigma,
            stars: Vec::new(),
            hot_pixels: Vec::new(),
            streaks: Vec::new(),
            plateaus: Vec::new(),
            clip: None,
            cfa: None,
            gradient: None,
            overrides: Vec::new(),
        }
    }

    const fn index(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }

    /// Row-major physical values. The same frame renders bit-identical
    /// values every time.
    #[must_use]
    pub fn render(&self) -> Vec<f64> {
        let width = self.width as usize;
        let mut values = vec![self.background; width * self.height as usize];
        for star in &self.stars {
            let radius = (6.0 * star.sigma_major.max(star.sigma_minor)).ceil();
            let x0 = (star.x - radius).floor().max(0.0) as u32;
            let y0 = (star.y - radius).floor().max(0.0) as u32;
            let x1 = ((star.x + radius).ceil() as u32).min(self.width.saturating_sub(1));
            let y1 = ((star.y + radius).ceil() as u32).min(self.height.saturating_sub(1));
            for y in y0..=y1 {
                for x in x0..=x1 {
                    values[self.index(x, y)] += star.value_at(f64::from(x), f64::from(y));
                }
            }
        }
        if let Some(gradient) = self.gradient {
            let span = |size: u32| f64::from(size.saturating_sub(1).max(1));
            for (index, value) in values.iter_mut().enumerate() {
                let (x, y) = ((index % width) as f64, (index / width) as f64);
                *value += gradient.across_x * x / span(self.width)
                    + gradient.across_y * y / span(self.height);
            }
        }
        let mut rng = SeededRng::new(self.seed);
        for value in &mut values {
            *value += self.noise_sigma * rng.gaussian();
        }
        if let Some(cfa) = self.cfa {
            for (index, value) in values.iter_mut().enumerate() {
                let site = (index / width % 2) * 2 + index % width % 2;
                *value *= cfa.gains[site];
            }
        }
        for &(x, y, value) in &self.hot_pixels {
            values[self.index(x, y)] = value;
        }
        for streak in &self.streaks {
            for step in 0..streak.length {
                let (x, y) = if streak.horizontal {
                    (streak.x + step, streak.y)
                } else {
                    (streak.x, streak.y + step)
                };
                if x < self.width && y < self.height {
                    values[self.index(x, y)] = streak.value;
                }
            }
        }
        for plateau in &self.plateaus {
            for y in plateau.y..(plateau.y + plateau.height).min(self.height) {
                for x in plateau.x..(plateau.x + plateau.width).min(self.width) {
                    values[self.index(x, y)] = plateau.value;
                }
            }
        }
        if let Some(clip) = self.clip {
            for value in &mut values {
                *value = value.min(clip);
            }
        }
        for &(x, y, value) in &self.overrides {
            values[self.index(x, y)] = value;
        }
        values
    }
}
