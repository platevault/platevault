// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A subject's optional deadline (spec 065 PRJ-FR-23, PRJ-AC-33; D-W89,
//! D-W90): a "Finish by" night or a season window. Both ends are nights
//! (site-local evening dates) and count as included. Progress shows the
//! nights left, and Home's Open work and Tonight rank a subject higher as
//! its date nears.

use serde::{Deserialize, Serialize};
use time::Date;

use crate::LibraryError;

/// A subject's deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SubjectDeadline {
    /// Finish by this night.
    FinishBy {
        #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
        #[serde(with = "crate::iso_date")]
        night: Date,
    },
    /// The season the Target is visible in, from one night to another.
    Season {
        #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
        #[serde(with = "crate::iso_date")]
        from: Date,
        #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
        #[serde(with = "crate::iso_date")]
        to: Date,
    },
}

/// How a goal template sets a subject's deadline when applied: a fixed
/// "Finish by" night, or the season, pre-filled from the subject Target's
/// visibility then. A Target visible all year gets no season window.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum DeadlineRule {
    FinishBy {
        #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
        #[serde(with = "crate::iso_date")]
        night: Date,
    },
    Season,
}

/// Where tonight stands in a subject's deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum DeadlineState {
    /// A season that opens after tonight.
    Upcoming,
    Open,
    /// Its last night is before tonight.
    Passed,
}

/// A subject's deadline seen from tonight.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DeadlineProgress {
    pub deadline: SubjectDeadline,
    pub state: DeadlineState,
    /// Nights from tonight to its last night: 12 when the last night is 12
    /// nights away, 0 on the last night itself, which is still open. An
    /// upcoming season counts from its first night to its last; 0 once
    /// passed.
    pub nights_left: u32,
    /// Nights until an upcoming season opens; 0 otherwise.
    pub opens_in: u32,
}

impl SubjectDeadline {
    /// Its last night.
    #[must_use]
    pub const fn last(&self) -> Date {
        match self {
            Self::FinishBy { night } => *night,
            Self::Season { to, .. } => *to,
        }
    }

    /// # Errors
    /// `InvalidInput` for a season that ends before it starts.
    pub fn validate(&self) -> Result<(), LibraryError> {
        match self {
            Self::Season { from, to } if to < from => Err(LibraryError::invalid_field(
                "deadline",
                format!("season window ends on {to}, before it starts on {from}"),
            )),
            _ => Ok(()),
        }
    }

    /// The deadline seen from `tonight`.
    #[must_use]
    pub fn progress(&self, tonight: Date) -> DeadlineProgress {
        let nights = |from: Date, to: Date| {
            u32::try_from((to - from).whole_days().max(0)).unwrap_or(u32::MAX)
        };
        let last = self.last();
        let (state, nights_left, opens_in) = match self {
            _ if tonight > last => (DeadlineState::Passed, 0, 0),
            Self::Season { from, .. } if tonight < *from => {
                (DeadlineState::Upcoming, nights(*from, last), nights(tonight, *from))
            }
            _ => (DeadlineState::Open, nights(tonight, last), 0),
        };
        DeadlineProgress { deadline: *self, state, nights_left, opens_in }
    }
}

impl DeadlineProgress {
    /// The nights left while the deadline is open: what ranking reads, fewer
    /// first. `None`, for a passed or upcoming one, ranks as no deadline.
    #[must_use]
    pub fn urgency(&self) -> Option<u32> {
        (self.state == DeadlineState::Open).then_some(self.nights_left)
    }
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn a_finish_by_twelve_nights_away_has_twelve_nights_left_and_ranks() {
        let deadline = SubjectDeadline::FinishBy { night: date!(2026 - 10 - 13) };
        let progress = deadline.progress(date!(2026 - 10 - 01));
        assert_eq!((progress.state, progress.nights_left), (DeadlineState::Open, 12));
        assert_eq!(progress.urgency(), Some(12));
    }

    #[test]
    fn the_due_night_is_still_open_with_no_nights_left_and_ranks_first() {
        let night = date!(2026 - 10 - 13);
        let progress = SubjectDeadline::FinishBy { night }.progress(night);
        assert_eq!((progress.state, progress.nights_left), (DeadlineState::Open, 0));
        assert_eq!(progress.urgency(), Some(0));
    }

    #[test]
    fn a_passed_or_upcoming_deadline_does_not_rank() {
        let tonight = date!(2026 - 10 - 01);
        let passed = SubjectDeadline::FinishBy { night: date!(2026 - 09 - 30) }.progress(tonight);
        assert_eq!(
            (passed.state, passed.nights_left, passed.urgency()),
            (DeadlineState::Passed, 0, None)
        );
        let season =
            SubjectDeadline::Season { from: date!(2026 - 10 - 11), to: date!(2026 - 10 - 20) }
                .progress(tonight);
        assert_eq!(
            (season.state, season.nights_left, season.opens_in, season.urgency()),
            (DeadlineState::Upcoming, 9, 10, None)
        );
    }

    #[test]
    fn a_season_that_ends_before_it_starts_is_refused() {
        let backwards =
            SubjectDeadline::Season { from: date!(2026 - 10 - 02), to: date!(2026 - 10 - 01) };
        assert!(backwards.validate().is_err());
    }
}
