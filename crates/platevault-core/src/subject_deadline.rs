// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Subject deadlines on the [`Library`] facade (spec 065 PRJ-FR-23,
//! PRJ-AC-33; D-W89, D-W90): the season window a "Season" template rule and
//! the subject editor pre-fill, read from the Target's visibility at the
//! default site under the Plan area's criteria without a Moon limit, and the
//! night a deadline is seen from. A Target visible on every night of the
//! scan has no season window. Read-only.

use time::{Date, OffsetDateTime};
use uuid::Uuid;

use crate::library::{blocking, Library};
use crate::planning::{self, NightContext};
use crate::{
    DeadlineRule, LibraryError, MoonCriterion, ObservingSite, PlanCriteria, Project,
    SubjectDeadline, TargetRecord,
};

/// Nights a season window is searched over from tonight: a year and a day,
/// so a Target visible on all of them is visible all year.
pub const SEASON_SCAN_NIGHTS: u32 = 366;

impl Library {
    /// The season window of `target_id` from tonight at the default site: the
    /// run of nights from tonight on in which it has a window under the Plan
    /// area's criteria without a Moon limit. Visible tonight, it is the rest
    /// of the current season; otherwise the next one. `None` when the Target
    /// is never visible or visible on every night of [`SEASON_SCAN_NIGHTS`].
    ///
    /// # Errors
    /// `InvalidInput` without a default site, for a Target without a usable
    /// position or a night outside the supported calendar; `NotFound` for an
    /// unknown Target.
    pub async fn season_window(
        &self,
        target_id: Uuid,
    ) -> Result<Option<SubjectDeadline>, LibraryError> {
        let catalog = self.catalog();
        let site = catalog.default_site().await?.ok_or_else(|| {
            LibraryError::InvalidInput("add an observing site to pre-fill a season window".into())
        })?;
        let target = catalog.target(target_id).await?;
        if let Some(reason) = planning::position_unavailable(&target) {
            return Err(LibraryError::InvalidInput(format!(
                "Target {} has no usable position for a season window: {reason:?}",
                target.candidate.designation
            )));
        }
        let criteria =
            catalog.library_plan_criteria().await?.criteria.with_moon(MoonCriterion::None);
        let tonight = deadline_night(Some(&site))?;
        blocking(move || season_from(&target, &site, &criteria, tonight, SEASON_SCAN_NIGHTS)).await
    }

    /// As [`persistence_library::Catalog::apply_goal_template`], with the
    /// season window a "Season" rule sets read first, at the template
    /// revision the catalog then checks: a rule changed in between is a
    /// `Conflict` scoped to the template, never a cleared deadline.
    ///
    /// # Errors
    /// As both.
    pub async fn apply_goal_template(
        &self,
        id: Uuid,
        expected: crate::Revision,
        template_id: Uuid,
        target_id: Uuid,
        group_id: Option<Uuid>,
    ) -> Result<Project, LibraryError> {
        let template =
            self.catalog().goal_templates().await?.into_iter().find(|t| t.id == template_id);
        // An unknown template reads revision 0; the catalog refuses it as
        // NotFound before it compares revisions.
        let template_revision = template.as_ref().map_or(0, |template| template.revision);
        let season = match template.and_then(|template| template.deadline) {
            Some(DeadlineRule::Season) => self.season_window(target_id).await?,
            _ => None,
        };
        self.catalog()
            .apply_goal_template(
                id,
                expected,
                template_id,
                template_revision,
                target_id,
                group_id,
                season,
            )
            .await
    }
}

/// The night a deadline is seen from: the night that holds now at `site`,
/// or without one, by UTC.
pub(crate) fn deadline_night(site: Option<&ObservingSite>) -> Result<Date, LibraryError> {
    let now = OffsetDateTime::now_utc();
    match site {
        Some(site) => planning::night_of(now, site),
        None if now.hour() < 12 => Ok(now.date().previous_day().unwrap_or_else(|| now.date())),
        None => Ok(now.date()),
    }
}

/// The season window of `target` from `first` over `nights` nights. Blocking.
fn season_from(
    target: &TargetRecord,
    site: &ObservingSite,
    criteria: &PlanCriteria,
    first: Date,
    nights: u32,
) -> Result<Option<SubjectDeadline>, LibraryError> {
    let mut season: Option<(Date, Date)> = None;
    let mut night = first;
    for index in 0..nights {
        if index > 0 {
            night = night.next_day().ok_or_else(|| {
                LibraryError::InvalidInput(format!(
                    "night after {night} is outside the supported calendar"
                ))
            })?;
        }
        let context = NightContext::new(site, night, criteria)?;
        let visible = planning::night_windows(&context, target, site)?
            .is_ok_and(|windows| !windows.is_empty());
        match (visible, season) {
            (true, None) => season = Some((night, night)),
            (true, Some((from, _))) => season = Some((from, night)),
            (false, Some((from, to))) => return Ok(Some(SubjectDeadline::Season { from, to })),
            (false, None) => {}
        }
    }
    // Visible from the first night to the last: visible all year.
    Ok(season
        .filter(|(from, _)| *from != first)
        .map(|(from, to)| SubjectDeadline::Season { from, to }))
}
