// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Camera type and Bayer channel response in the Moon and sky model (spec 047
//! FR-033, bead `astro_plan-x39a3.10`). A mono camera is one channel with
//! response 1. An OSC camera has R, G and B channels, each a response curve
//! and a pixel share, and the multiplier is the optimal channel combination
//! `M = [Σ n S² / s] / [Σ n S² / (s + m)]`, where `S` is the flat filter-only
//! signal and `s`, `m` the dark-sky and moonlight fluxes, each integrated over
//! the merged passbands and weighted by the channel response.
//!
//! The moonlight and dark-sky spectral densities are inputs: the physics that
//! produces them is spec 047 FR-022 (beads `astro_plan-g61re`,
//! `astro_plan-yjfqg`). No Target line table is read (FR-034 is post-v1).

use serde::Serialize;

use crate::passband::Passband;

/// The passband integration step in nm (spec 047 data-model,
/// `integration_step_nm`, fixed). Each merged passband is split into equal
/// steps no wider than this and sampled at their midpoints.
pub const INTEGRATION_STEP_NM: f64 = 5.0;

/// One Bayer channel: a Gaussian response with peak 1 and its pixel share.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type))]
pub struct BayerChannel {
    /// "R", "G", "B".
    pub id: &'static str,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub centre_nm: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub sigma_nm: f64,
    /// Pixels of this channel per RGGB cell (the two greens are one channel).
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub pixel_share: f64,
    /// False: Gaussian proxies of the design note, no measured sensor curve.
    pub verified: bool,
}

impl BayerChannel {
    /// The response at `lambda_nm`, 1 at the centre.
    #[must_use]
    pub fn response(&self, lambda_nm: f64) -> f64 {
        let z = (lambda_nm - self.centre_nm) / self.sigma_nm;
        (-0.5 * z * z).exp()
    }
}

/// The v1 Bayer response (spec 047 data-model, `bayer_response`): R 610 nm
/// σ 50, G 535 nm σ 40, B 465 nm σ 35, pixel shares 1 : 2 : 1. Source: the
/// filter passbands design note, section 3.1; unverified.
pub const BAYER_RESPONSE: [BayerChannel; 3] = [
    BayerChannel { id: "R", centre_nm: 610.0, sigma_nm: 50.0, pixel_share: 1.0, verified: false },
    BayerChannel { id: "G", centre_nm: 535.0, sigma_nm: 40.0, pixel_share: 2.0, verified: false },
    BayerChannel { id: "B", centre_nm: 465.0, sigma_nm: 35.0, pixel_share: 1.0, verified: false },
];

/// The camera input of the model. The camera type comes from the rig's camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraResponse {
    Mono,
    Osc { channels: [BayerChannel; 3] },
}

impl CameraResponse {
    /// An OSC camera with the v1 response, [`BAYER_RESPONSE`].
    pub const OSC: Self = Self::Osc { channels: BAYER_RESPONSE };
}

/// The passbands as sorted, disjoint intervals: overlaps merge (FR-010c);
/// touching edges stay apart, as in the overlap warning.
fn merged_intervals(passbands: &[Passband]) -> Vec<(f64, f64)> {
    let mut intervals: Vec<(f64, f64)> =
        passbands.iter().map(|p| (p.min_nm(), p.max_nm())).collect();
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(intervals.len());
    for (lo, hi) in intervals {
        match merged.last_mut() {
            Some(last) if lo < last.1 => last.1 = last.1.max(hi),
            _ => merged.push((lo, hi)),
        }
    }
    merged
}

/// `∫ f` over the intervals, midpoint rule at [`INTEGRATION_STEP_NM`].
fn integrate(intervals: &[(f64, f64)], f: impl Fn(f64) -> f64) -> f64 {
    let mut total = 0.0;
    for &(lo, hi) in intervals {
        // Validated passbands are 0.5 to 400 nm wide (FR-010c), so the step
        // count is a small positive integer.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let steps = ((hi - lo) / INTEGRATION_STEP_NM).ceil().max(1.0) as u32;
        let h = (hi - lo) / f64::from(steps);
        total += (0..steps).map(|i| f(lo + (f64::from(i) + 0.5) * h)).sum::<f64>() * h;
    }
    total
}

/// The sky-limited exposure multiplier for `camera` behind `passbands`, given
/// the moonlight and dark-sky photon densities per nm (FR-022, FR-033). Mono
/// gives `1 + m / s`. A channel with no filter-only signal or no dark sky
/// contributes nothing.
///
/// Returns `None` when no channel contributes: the rig has no usable channel
/// and the readout says so instead of a number.
#[must_use]
pub fn camera_multiplier(
    passbands: &[Passband],
    camera: &CameraResponse,
    moon_density: impl Fn(f64) -> f64,
    sky_density: impl Fn(f64) -> f64,
) -> Option<f64> {
    let intervals = merged_intervals(passbands);
    let channel = |response: &dyn Fn(f64) -> f64, share: f64| {
        let signal = integrate(&intervals, response);
        let sky = integrate(&intervals, |l| response(l) * sky_density(l));
        let moon = integrate(&intervals, |l| response(l) * moon_density(l));
        if signal > 0.0 && sky > 0.0 {
            let weight = share * signal * signal;
            Some((weight / sky, weight / (sky + moon)))
        } else {
            None
        }
    };
    let terms: Vec<(f64, f64)> = match camera {
        CameraResponse::Mono => channel(&|_| 1.0, 1.0).into_iter().collect(),
        CameraResponse::Osc { channels } => {
            channels.iter().filter_map(|c| channel(&|l| c.response(l), c.pixel_share)).collect()
        }
    };
    if terms.is_empty() {
        return None;
    }
    let (dark, lit) = terms.iter().fold((0.0, 0.0), |(d, l), (td, tl)| (d + td, l + tl));
    Some(dark / lit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passband::{PassbandEdges, L, STANDARD_FILTERS};

    // Synthetic inputs: a blue moonlight spectrum and a slightly red sky.
    fn moon(l: f64) -> f64 {
        10.0 * (551.0 / l).powi(4)
    }
    fn sky(l: f64) -> f64 {
        1.0 + 0.002 * (l - 500.0)
    }

    fn filter(id: &str) -> &'static [Passband] {
        STANDARD_FILTERS.iter().find(|f| f.id == id).unwrap().passbands
    }

    fn assert_near(got: f64, want: f64, what: &str) {
        assert!((got / want - 1.0).abs() < 0.005, "{what}: {got} is not {want} within 0.5 %");
    }

    /// Golden rows from an independent Simpson integration at 0.01 nm of the
    /// FR-033 formula (scratch `golden.py` of bead x39a3.10, listed in the PR).
    #[test]
    fn golden_rows_mono_and_osc() {
        let rows: [(&str, &[Passband], f64, f64); 3] = [
            ("L", &[L], 12.833_176, 11.214_327),
            ("L_EXTREME", filter("L_EXTREME"), 9.485_957, 11.273_792),
            ("L_ENHANCE", filter("L_ENHANCE"), 13.751_812, 14.947_730),
        ];
        for (name, passbands, mono, osc) in rows {
            let m = camera_multiplier(passbands, &CameraResponse::Mono, moon, sky).unwrap();
            assert_near(m, mono, &format!("{name} mono"));
            let o = camera_multiplier(passbands, &CameraResponse::OSC, moon, sky).unwrap();
            assert_near(o, osc, &format!("{name} OSC"));
        }
    }

    #[test]
    fn mono_is_one_plus_moon_over_sky() {
        // Flat densities: m / s is their ratio whatever the passbands.
        let m = camera_multiplier(filter("TRIAD"), &CameraResponse::Mono, |_| 3.0, |_| 2.0);
        assert!((m.unwrap() - 2.5).abs() < 1e-12);
    }

    #[test]
    fn a_grey_moon_gives_the_same_multiplier_on_both_cameras() {
        // Moonlight proportional to the sky: every channel has the same m / s.
        let osc = camera_multiplier(&[L], &CameraResponse::OSC, |l| 4.0 * sky(l), sky).unwrap();
        assert!((osc - 5.0).abs() < 1e-12, "{osc}");
    }

    #[test]
    fn overlapping_passbands_are_counted_once() {
        // L-eNhance's Hβ and OIII 24 nm bands overlap; doubling the shared
        // part would change the ratio of a sloped spectrum.
        let enhance = filter("L_ENHANCE");
        let union = [
            Passband { centre_nm: 656.3, fwhm_nm: 10.0 },
            PassbandEdges { min_nm: 474.1, max_nm: 512.7 }.to_passband(1).unwrap(),
        ];
        for camera in [CameraResponse::Mono, CameraResponse::OSC] {
            let a = camera_multiplier(enhance, &camera, moon, sky).unwrap();
            let b = camera_multiplier(&union, &camera, moon, sky).unwrap();
            assert!((a - b).abs() < 1e-9, "{camera:?}: {a} vs {b}");
        }
    }

    #[test]
    fn no_usable_channel_gives_none() {
        let far = BayerChannel {
            id: "X",
            centre_nm: 2000.0,
            sigma_nm: 1.0,
            pixel_share: 1.0,
            verified: false,
        };
        let blind = CameraResponse::Osc { channels: [far; 3] };
        assert_eq!(camera_multiplier(&[L], &blind, moon, sky), None);
        assert_eq!(camera_multiplier(&[L], &CameraResponse::Mono, moon, |_| 0.0), None);
    }

    #[test]
    fn bayer_response_is_the_data_model_row() {
        let rows: Vec<_> =
            BAYER_RESPONSE.iter().map(|c| (c.id, c.centre_nm, c.sigma_nm, c.pixel_share)).collect();
        assert_eq!(
            rows,
            [("R", 610.0, 50.0, 1.0), ("G", 535.0, 40.0, 2.0), ("B", 465.0, 35.0, 1.0)]
        );
        for c in &BAYER_RESPONSE {
            assert!(!c.verified);
            assert!((c.response(c.centre_nm) - 1.0).abs() < 1e-12);
            // One sigma off the centre: exp(-1/2).
            assert!((c.response(c.centre_nm + c.sigma_nm) - (-0.5f64).exp()).abs() < 1e-12);
        }
    }
}
