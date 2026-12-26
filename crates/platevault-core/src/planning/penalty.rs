//! The Moon exposure penalty of one filter at one instant and over one night
//! (spec 047 FR-022, `moon-penalty-design.md` C1 and C7). The physics is
//! skymath's `passband_moon_to_sky`; this module adds the site policy: the
//! Moon below the obstruction floor costs nothing, and the registry limits
//! decide the hard stop.

#[allow(clippy::wildcard_imports)]
use super::*;

use platevault_model::passband::Passband;
use platevault_model::registry::moon_penalty::{
    MoonPenalty, MoonPenaltySample, MoonPenaltySeries, MoonPenaltyThresholds, MoonSummary,
};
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
    Ok(sampled(context, target, site, passbands, thresholds)?
        .map(|samples| samples.into_iter().map(|(penalty, _)| penalty).collect()))
}

/// [`moon_penalty_series`] as the wire carries it: each penalty with the Moon
/// separation and the Target's altitude at its instant, and the night's span.
///
/// # Errors
/// As [`moon_penalty`].
pub fn moon_penalty_wire_series(
    context: &NightContext,
    target: &TargetRecord,
    site: &ObservingSite,
    passbands: &[Passband],
    thresholds: &MoonPenaltyThresholds,
) -> Result<Result<MoonPenaltySeries, WindowUnavailableReason>, LibraryError> {
    Ok(sampled(context, target, site, passbands, thresholds)?.map(|samples| MoonPenaltySeries {
        night_start_utc: context.bounds.start,
        night_end_utc: context.bounds.end,
        samples: samples
            .into_iter()
            .map(|(penalty, (separation_deg, altitude_deg))| MoonPenaltySample {
                multiplier: penalty.multiplier,
                hard_stop: penalty.hard_stop,
                assumed: penalty.assumed,
                separation_deg: Some(separation_deg),
                altitude_deg: Some(altitude_deg),
            })
            .collect(),
    }))
}

/// Each instant's penalty with its (separation, Target altitude), degrees.
type Sampled = Vec<(MoonPenalty, (f64, f64))>;

fn sampled(
    context: &NightContext,
    target: &TargetRecord,
    site: &ObservingSite,
    passbands: &[Passband],
    thresholds: &MoonPenaltyThresholds,
) -> Result<Result<Sampled, WindowUnavailableReason>, LibraryError> {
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
            .map(|penalty| (penalty, (sample.separation_deg, sample.target_altitude_deg)))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Ok)
}

/// The stretch of a Moon-free window the Moon leaves usable, with its numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct UsableWindow {
    pub window: ObservingWindow,
    pub summary: MoonSummary,
}

/// The longest stretch of `windows` (a Target's Moon-free windows) made of
/// usable samples, or `None` when no stretch reaches `min_minutes`. A sample
/// is usable when it is not a hard stop and its `M` is at or below the
/// failing limit (bead l61p3 ruling 2026-12-23). Each sample stands for the
/// half step on either side of its instant, so a night of usable samples
/// gives back the Moon-free window whole. The window keeps the source
/// window's peak altitude, which a shortened stretch may not reach.
///
/// `series` holds one penalty per entry of `instants`, evenly spaced.
pub fn usable_window(
    instants: &[OffsetDateTime],
    series: &[MoonPenalty],
    windows: &[ObservingWindow],
    thresholds: &MoonPenaltyThresholds,
    min_minutes: u32,
) -> Option<UsableWindow> {
    let [first, second, ..] = instants else { return None };
    let half: Duration = (*second - *first) / 2;
    let usable =
        |penalty: &MoonPenalty| !penalty.hard_stop && penalty.multiplier <= thresholds.failing;
    let mut best: Option<(Run, ObservingWindow, u32)> = None;
    for window in windows {
        let mut runs: Vec<Run> = Vec::new();
        let mut open = false;
        let mut lost = 0.0;
        for (at, penalty) in instants.iter().zip(series) {
            let start = (*at - half).max(window.start_utc);
            let end = (*at + half).min(window.end_utc);
            let seconds = (end - start).as_seconds_f64();
            if seconds <= 0.0 {
                open = false;
                continue;
            }
            if !usable(penalty) {
                lost += seconds;
                open = false;
                continue;
            }
            if !open {
                runs.push(Run { start, end, cells: Vec::new() });
                open = true;
            }
            if let Some(run) = runs.last_mut() {
                run.end = end;
                run.cells.push((seconds, penalty.multiplier));
            }
        }
        let lost_minutes = whole_minutes_of(lost);
        for run in runs {
            let minutes = whole_minutes_of((run.end - run.start).as_seconds_f64());
            let longer = best
                .as_ref()
                .is_none_or(|(held, _, _)| run.end - run.start > held.end - held.start);
            if minutes >= min_minutes.max(1) && longer {
                best = Some((run, window.clone(), lost_minutes));
            }
        }
    }
    let (run, source, not_possible_minutes) = best?;
    let summary = run.summary(not_possible_minutes);
    let window = ObservingWindow {
        start_utc: run.start,
        end_utc: run.end,
        start_local: run.start.to_offset(source.start_local.offset()),
        end_local: run.end.to_offset(source.end_local.offset()),
        duration_minutes: whole_minutes_of((run.end - run.start).as_seconds_f64()),
        ..source
    };
    Some(UsableWindow { window, summary })
}

/// A stretch of usable samples: its bounds and, per sample, the seconds it
/// holds inside the window and its multiplier.
struct Run {
    start: OffsetDateTime,
    end: OffsetDateTime,
    cells: Vec<(f64, f64)>,
}

impl Run {
    fn summary(&self, not_possible_minutes: u32) -> MoonSummary {
        let seconds: f64 = self.cells.iter().map(|(dt, _)| dt).sum();
        let yielded: f64 = self.cells.iter().map(|(dt, m)| dt / m).sum();
        let mut multipliers: Vec<f64> = self.cells.iter().map(|(_, m)| *m).collect();
        multipliers.sort_by(f64::total_cmp);
        let middle = multipliers.len() / 2;
        let median = if multipliers.len() % 2 == 1 {
            multipliers[middle]
        } else {
            f64::midpoint(multipliers[middle - 1], multipliers[middle])
        };
        MoonSummary {
            worst_multiplier: multipliers[multipliers.len() - 1],
            best_multiplier: multipliers[0],
            median_multiplier: median,
            moon_yield: yielded / seconds,
            not_possible_minutes,
        }
    }
}

fn whole_minutes_of(seconds: f64) -> u32 {
    // Non-negative and far below `u32::MAX`, so the cast is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let minutes = (seconds / 60.0).floor() as u32;
    minutes
}

#[cfg(test)]
mod tests {
    use super::*;
    use platevault_model::registry::moon_penalty::MOON_PENALTY_THRESHOLDS;
    use time::macros::datetime;
    use uuid::Uuid;

    fn penalty(multiplier: f64) -> MoonPenalty {
        MoonPenalty { multiplier, hard_stop: false, assumed: false }
    }

    fn window(start: OffsetDateTime, end: OffsetDateTime) -> ObservingWindow {
        ObservingWindow {
            key: WindowKey::new(Uuid::nil(), Uuid::nil(), start).unwrap(),
            start_utc: start,
            end_utc: end,
            start_local: start,
            end_local: end,
            time_zone: "UTC".into(),
            duration_minutes: u32::try_from((end - start).whole_minutes()).unwrap(),
            night: start.date(),
            site_name: "Site".into(),
            peak_altitude_deg: 50.0,
        }
    }

    /// Five samples 30 minutes apart over a two-hour window. The Moon fails
    /// mid-window at the fourth sample (M 4 is above the limit of 3), so the
    /// usable window is the stretch before it and the numbers are its own.
    #[test]
    fn a_class_change_mid_window_cuts_the_window_and_the_numbers() {
        let start = datetime!(2026-12-20 10:00 UTC);
        let instants: Vec<_> = (0..5).map(|i| start + Duration::minutes(30 * i)).collect();
        let series: Vec<_> = [1.0, 2.0, 3.0, 4.0, 1.0].into_iter().map(penalty).collect();
        let free = [window(start, start + Duration::hours(2))];
        let found = usable_window(&instants, &series, &free, &MOON_PENALTY_THRESHOLDS, 10)
            .expect("a usable stretch");
        assert_eq!(found.window.start_utc, start);
        assert_eq!(found.window.end_utc, datetime!(2026-12-20 11:15 UTC));
        assert_eq!(found.window.duration_minutes, 75);
        let moon = found.summary;
        assert_eq!(
            (moon.worst_multiplier, moon.best_multiplier, moon.median_multiplier),
            (3.0, 1.0, 2.0)
        );
        assert!((moon.moon_yield - 2400.0 / 4500.0).abs() < 1e-12, "{}", moon.moon_yield);
        assert_eq!(moon.not_possible_minutes, 30);
    }

    #[test]
    fn a_night_of_usable_samples_returns_the_free_window_whole() {
        let start = datetime!(2026-12-20 10:00 UTC);
        let instants: Vec<_> = (0..5).map(|i| start + Duration::minutes(30 * i)).collect();
        let series = vec![penalty(1.0); 5];
        let free = [window(start, start + Duration::hours(2))];
        let found = usable_window(&instants, &series, &free, &MOON_PENALTY_THRESHOLDS, 10).unwrap();
        assert_eq!(found.window.duration_minutes, 120);
        assert!((found.summary.moon_yield - 1.0).abs() < 1e-12);
    }

    #[test]
    fn a_hard_stop_is_not_usable_whatever_its_multiplier() {
        let start = datetime!(2026-12-20 10:00 UTC);
        let instants: Vec<_> = (0..5).map(|i| start + Duration::minutes(30 * i)).collect();
        let stopped = MoonPenalty { multiplier: 1.1, hard_stop: true, assumed: false };
        let series = vec![stopped; 5];
        let free = [window(start, start + Duration::hours(2))];
        assert!(usable_window(&instants, &series, &free, &MOON_PENALTY_THRESHOLDS, 10).is_none());
    }
}
