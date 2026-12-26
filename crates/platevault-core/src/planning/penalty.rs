//! The Moon exposure penalty of one filter at one instant and over one night
//! (spec 047 FR-022, `moon-penalty-design.md` C1 and C7). The physics is
//! skymath's `passband_moon_to_sky`; this module adds the site policy: the
//! Moon below the obstruction floor costs nothing, and the registry limits
//! decide the hard stop.

#[allow(clippy::wildcard_imports)]
use super::*;

use platevault_model::passband::Passband;
use platevault_model::registry::moon_penalty::{MoonPenalty, MoonPenaltyThresholds};
use platevault_model::SqmSource;
use skymath::sky_brightness::{passband_moon_to_sky, MoonGeometry, SkyParams};

/// The Moon and the Target at one instant, as the penalty reads them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoonSample {
    /// Topocentric Moon to Target separation, degrees.
    pub separation_deg: f64,
    /// Lunar phase angle, degrees (0 at full Moon).
    pub phase_angle_deg: f64,
    pub moon_altitude_deg: f64,
    pub target_altitude_deg: f64,
}

/// The penalty of `sample` for a filter of `passbands` at a site reading
/// `sqm`; `source` marks an assumed darkness. The multiplier is the filter
/// composite `1 + Moon / sky`, independent of target and camera. A Moon below
/// `floor_deg` gives 1 and never a hard stop. Altitudes below the horizon
/// read as the horizon: the model has no airmass beyond it.
///
/// # Errors
/// `InvalidInput` for no passband, a non-positive passband centre or width, or
/// a non-finite SQM or angle.
pub fn moon_penalty(
    passbands: &[Passband],
    sqm: f64,
    source: SqmSource,
    sample: &MoonSample,
    floor_deg: f64,
    thresholds: &MoonPenaltyThresholds,
) -> Result<MoonPenalty, LibraryError> {
    let assumed = source == SqmSource::Assumed;
    let invalid =
        |error: skymath::Error| LibraryError::InvalidInput(format!("Moon penalty: {error}"));
    let bands: Vec<(f64, f64)> = passbands.iter().map(|p| (p.centre_nm, p.fwhm_nm)).collect();
    let geometry = MoonGeometry {
        separation_deg: sample.separation_deg,
        phase_angle_deg: sample.phase_angle_deg,
        moon_zenith_deg: (90.0 - sample.moon_altitude_deg).clamp(0.0, 90.0),
        target_zenith_deg: (90.0 - sample.target_altitude_deg).clamp(0.0, 90.0),
    };
    // Validate on every call, so a bad filter is an error even with the Moon down.
    let ratio =
        passband_moon_to_sky(&bands, &geometry, sqm, &SkyParams::default()).map_err(invalid)?;
    if sample.moon_altitude_deg < floor_deg {
        return Ok(MoonPenalty { multiplier: 1.0, hard_stop: false, assumed });
    }
    let multiplier = 1.0 + ratio;
    let hard_stop = multiplier > thresholds.not_possible
        || sample.separation_deg < thresholds.not_possible_separation_deg;
    Ok(MoonPenalty { multiplier, hard_stop, assumed })
}

/// One penalty per [`ALTITUDE_SAMPLES`] instant of the context's night, at
/// the Target's topocentric separation from the Moon, the site's effective
/// SQM and the topocentric Moon the module already computes. `Ok(Err(reason))`
/// for a Target without a usable position.
///
/// # Errors
/// As [`moon_penalty`].
pub fn moon_penalty_series(
    context: &NightContext,
    target: &TargetRecord,
    site: &ObservingSite,
    passbands: &[Passband],
    thresholds: &MoonPenaltyThresholds,
) -> Result<Result<Vec<MoonPenalty>, WindowUnavailableReason>, LibraryError> {
    let position = match position(target) {
        Ok(position) => position,
        Err(reason) => return Ok(Err(reason)),
    };
    let location = &context.location;
    context
        .sample_instants()
        .map(|at| {
            let moon = moon_position_topocentric(at, location);
            let sample = MoonSample {
                separation_deg: lunar_separation(position, at, location).degrees(),
                phase_angle_deg: moon_phase_angle(at).degrees(),
                moon_altitude_deg: alt_az(moon, at, location).altitude.degrees(),
                target_altitude_deg: alt_az(position, at, location).altitude.degrees(),
            };
            moon_penalty(
                passbands,
                site.effective_sqm,
                site.sqm_source,
                &sample,
                context.floor_deg,
                thresholds,
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Ok)
}
