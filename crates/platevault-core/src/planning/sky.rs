//! The sky of one Target over one night: dark and Moon spans.

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) struct Sky {
    pub(super) position: Equatorial,
    pub(super) location: Location,
    pub(super) criteria: PlanCriteria,
    /// The site's obstruction floor: it bounds visibility and Moon-up, and no
    /// usable minute is below it, whatever the criteria's minimum (FR-044).
    pub(super) floor_deg: f64,
}

impl Sky {
    /// The altitude a usable minute must reach: the criteria's minimum or
    /// the site's obstruction floor, whichever is higher.
    pub(super) fn usable_altitude_deg(&self) -> f64 {
        self.criteria.min_altitude_deg.max(self.floor_deg)
    }

    pub(super) fn night(&self, zone: &TimeZone, night: Date) -> Result<NightSpans, LibraryError> {
        let context =
            NightContext::of(zone.clone(), self.location, self.criteria, self.floor_deg, night)?;
        Ok(self.spans(&context))
    }

    /// The night's intervals for this Target over the Target-independent ones
    /// of `context`, which shares this Sky's site and criteria.
    pub(super) fn spans(&self, context: &NightContext) -> NightSpans {
        let bounds = context.bounds;
        let above_at = |degrees: f64| {
            let threshold = Angle::from_degrees(degrees);
            merge(context.probes.iter().map(|near| {
                crossing_span(
                    altitude_crossings(self.position, threshold, *near, &self.location),
                    bounds,
                )
            }))
        };
        let visible = above_at(self.floor_deg);
        let above = above_at(self.usable_altitude_deg());
        let moon_allowed = match self.criteria.moon {
            MoonCriterion::None => vec![bounds],
            MoonCriterion::BelowHorizon => context.moon_down.clone(),
            MoonCriterion::MinSeparation { min_separation_deg } => {
                let apart = self.separated(bounds, min_separation_deg);
                union(&context.moon_down, &apart)
            }
        };
        let windows = intersect(&intersect(&context.dark, &above), &moon_allowed);
        NightSpans {
            night: context.night,
            start: bounds.start,
            end: bounds.end,
            dark: context.dark.clone(),
            above,
            visible,
            moon_allowed,
            windows,
        }
    }

    /// Where the topocentric separation is at least `limit` degrees.
    pub(super) fn separated(&self, bounds: Span, limit: f64) -> Vec<Span> {
        let apart = |at: OffsetDateTime| {
            lunar_separation(self.position, at, &self.location).degrees() >= limit
        };
        let mut spans = Vec::new();
        let mut open = apart(bounds.start).then_some(bounds.start);
        let mut previous = bounds.start;
        while previous < bounds.end {
            let next = (previous + SEPARATION_STEP).min(bounds.end);
            let inside = apart(next);
            if inside != open.is_some() {
                let edge = bisect(previous, next, &apart, !inside);
                match open.take() {
                    Some(from) => spans.push(Span { start: from, end: edge }),
                    None => open = Some(edge),
                }
            }
            previous = next;
        }
        if let Some(from) = open {
            spans.push(Span { start: from, end: bounds.end });
        }
        spans.retain(|span| span.end > span.start);
        spans
    }

    /// Whether one instant meets every criterion under the same primitives.
    pub(super) fn meets(&self, at: OffsetDateTime) -> bool {
        let altitude = alt_az(self.position, at, &self.location).altitude.degrees();
        if altitude < self.usable_altitude_deg() {
            return false;
        }
        let sun = alt_az(sun_position(at), at, &self.location).altitude.degrees();
        if sun >= self.criteria.darkness.sun_altitude_deg() {
            return false;
        }
        let moon_up = || {
            alt_az(moon_position_topocentric(at, &self.location), at, &self.location)
                .altitude
                .degrees()
                >= self.floor_deg
        };
        match self.criteria.moon {
            MoonCriterion::None => true,
            MoonCriterion::BelowHorizon => !moon_up(),
            MoonCriterion::MinSeparation { min_separation_deg } => {
                !moon_up()
                    || lunar_separation(self.position, at, &self.location).degrees()
                        >= min_separation_deg
            }
        }
    }

    /// The highest altitude within `start..=end`: the boundaries, and the
    /// transit nearest the middle when it falls inside. Any transit inside a
    /// window shorter than a sidereal day is the one nearest its middle.
    pub(super) fn peak_altitude(&self, start: OffsetDateTime, end: OffsetDateTime) -> f64 {
        let altitude = |at| self.altitude(at);
        let culmination = transit(self.position, start + (end - start) / 2, &self.location);
        let edges = altitude(start).max(altitude(end));
        if start < culmination && culmination < end {
            edges.max(altitude(culmination))
        } else {
            edges
        }
    }

    /// The Target's geometric altitude at `at`.
    pub(super) fn altitude(&self, at: OffsetDateTime) -> f64 {
        alt_az(self.position, at, &self.location).altitude.degrees()
    }
}

/// The night's local noons, in UTC.
pub(super) fn night_bounds(zone: &TimeZone, night: Date) -> Result<Span, LibraryError> {
    let start = local_noon(zone, night)?;
    let next = night.next_day().ok_or_else(|| out_of_range(start))?;
    Ok(Span { start, end: local_noon(zone, next)? })
}

/// The instants every crossing primitive is queried at: the night's start,
/// middle and end.
pub(super) fn probes(bounds: Span) -> [OffsetDateTime; 3] {
    [bounds.start, bounds.start + (bounds.end - bounds.start) / 2, bounds.end]
}

/// Where the Sun is below the `level` limit within the night.
pub(super) fn dark_spans(
    level: Darkness,
    probes: &[OffsetDateTime],
    bounds: Span,
    location: &Location,
) -> Vec<Span> {
    let kind = match level {
        Darkness::Civil => Twilight::Civil,
        Darkness::Nautical => Twilight::Nautical,
        Darkness::Astronomical => Twilight::Astronomical,
    };
    merge(probes.iter().map(|near| match twilight(kind, *near, location) {
        TwilightOutcome::Night { dusk, dawn } => clip(Span { start: dusk, end: dawn }, bounds),
        TwilightOutcome::AlwaysDark => Some(bounds),
        TwilightOutcome::NeverDark => None,
    }))
}

/// Where the topocentric Moon's center is at or above `horizon_deg`, the
/// geometric horizon or a site's obstruction floor, within the night.
pub(super) fn moon_up_spans(
    probes: &[OffsetDateTime],
    bounds: Span,
    location: &Location,
    horizon_deg: f64,
) -> Vec<Span> {
    let horizon = Angle::from_degrees(horizon_deg);
    merge(probes.iter().map(|near| crossing_span(moon_crossings(horizon, *near, location), bounds)))
}

/// The instant within `(low, high]` where `predicate` changes, to one second;
/// `before` is its value at `low`. Returns the first instant past the edge
/// when the span opens, and the last instant before it when the span closes.
pub(super) fn bisect(
    mut low: OffsetDateTime,
    mut high: OffsetDateTime,
    predicate: &impl Fn(OffsetDateTime) -> bool,
    before: bool,
) -> OffsetDateTime {
    while high - low > BISECTION_RESOLUTION {
        let middle = low + (high - low) / 2;
        if predicate(middle) == before {
            low = middle;
        } else {
            high = middle;
        }
    }
    if before {
        low
    } else {
        high
    }
}

pub(super) fn plan_night(
    sky: &Sky,
    zone: &TimeZone,
    target: &TargetRecord,
    site: &ObservingSite,
    spans: &NightSpans,
) -> Result<NightPlan, LibraryError> {
    let mut windows = Vec::new();
    for span in &spans.windows {
        let Some((start, end)) = round_inward(sky, *span) else { continue };
        let minutes = u32::try_from((end - start).whole_minutes()).unwrap_or(u32::MAX);
        if minutes < sky.criteria.min_duration_minutes {
            continue;
        }
        windows.push(ObservingWindow {
            key: WindowKey::new(target.candidate.id, site.id, start)?,
            start_utc: start,
            end_utc: end,
            start_local: local(zone, start)?,
            end_local: local(zone, end)?,
            time_zone: site.time_zone.clone(),
            duration_minutes: minutes,
            night: spans.night,
            site_name: site.name.clone(),
            peak_altitude_deg: sky.peak_altitude(start, end),
        });
    }
    let no_window_reason = windows.is_empty().then(|| {
        if spans.dark.is_empty() {
            NoWindowReason::NeverDark
        } else if spans.visible.is_empty() {
            NoWindowReason::TargetNeverAbove
        } else if intersect(&spans.dark, &spans.visible).is_empty() {
            NoWindowReason::NoOverlap
        } else if intersect(&spans.dark, &spans.above).is_empty() {
            // Visible above the floor in darkness, never at the minimum (FR-044).
            NoWindowReason::BelowMinimumAltitude
        } else if spans.windows.is_empty() {
            NoWindowReason::MoonExcluded
        } else {
            NoWindowReason::ShorterThanMinimum
        }
    });
    let visible = !intersect(&spans.dark, &spans.visible).is_empty();
    Ok(NightPlan { night: spans.night, windows, no_window_reason, visible })
}

/// Round a span inward to whole minutes, then step each boundary inward until
/// it meets the criteria under the same primitives, so every listed minute does.
pub(super) fn round_inward(sky: &Sky, span: Span) -> Option<(OffsetDateTime, OffsetDateTime)> {
    let mut start = floor_minute(span.start);
    if start < span.start {
        start += Duration::MINUTE;
    }
    let mut end = floor_minute(span.end);
    while start <= end && !sky.meets(start) {
        start += Duration::MINUTE;
    }
    while end >= start && !sky.meets(end) {
        end -= Duration::MINUTE;
    }
    (start < end).then_some((start, end))
}

pub(super) fn floor_minute(at: OffsetDateTime) -> OffsetDateTime {
    at - Duration::seconds(i64::from(at.second()))
        - Duration::nanoseconds(i64::from(at.nanosecond()))
}
