// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Home's calendar (spec 072 PLAN-FR-12, PLAN-AC-14; D-W88, D-W89) on the
//! [`Library`] facade: a run of nights at the default site under Home's
//! stored criteria, each with the Moon's illumination, phase, rise and set,
//! its darkness window and dark time, the unfinished goals it suits, best
//! first, and the goals only the Moon rules out, graded as Tonight grades
//! them ([`crate::goal_grades`]). Home asks for five weeks from the start of
//! the request's week. Each night also lists the Targets in its own plan
//! (D-W151, PLAN-TGT-FR-18), in schedule order. Read-only.

use serde::{Deserialize, Serialize};
use time::Date;
use uuid::Uuid;

use crate::goal_grades::{
    grade_night, open_project_goals, unfinished_goals, GoalGrade, HomePlanningUnavailable,
    NightGrade,
};
use crate::library::{blocking, Library};
use crate::planning::{self, NightContext};
use crate::targets_list::library_band_curves;
use crate::{
    DarknessWindow, EffectivePlanCriteria, GoalProgress, LibraryError, MoonAvoidance,
    MoonCriterion, NightMoon, NightMoonLimit, ObservingSite, PlanCriteria, Project, SiteBasis,
    MAX_NIGHTS,
};

time::serde::format_description!(iso_date, Date, "[year]-[month]-[day]");

/// What Home asks the calendar for: the first night by its site-local
/// evening date and the number of nights, five weeks from the start of the
/// request's week on Home.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalendarQuery {
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub first_night: Date,
    pub nights: u32,
}

/// One night of Home's calendar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalendarNight {
    /// The site-local evening date.
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub night: Date,
    pub moon: NightMoon,
    /// Absent on a night never dark at the criteria's level.
    pub darkness: Option<DarknessWindow>,
    /// Seconds of darkness at the criteria's level.
    pub dark_seconds: u32,
    /// The unfinished goals the night suits (good or marginal), best first.
    pub suited_goals: Vec<GoalGrade>,
    /// The goals graded poor that the Moon-free criteria would leave a
    /// window: only the Moon rules them out.
    pub moon_ruled_out_goals: Vec<GoalGrade>,
    /// The Targets in the night's plan, in schedule order (D-W151).
    pub planned_targets: Vec<Uuid>,
    /// The Moon limit of each of the seven bands this night, in band order.
    pub moon_limits: Vec<NightMoonLimit>,
}

/// Home's calendar at the default site under the library criteria. Without
/// a default site nothing is computed: `nights` is empty and
/// `unavailableReason` says so.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanningCalendar {
    pub site: Option<SiteBasis>,
    pub time_zone: Option<String>,
    /// The library criteria, every source `library`.
    #[cfg_attr(feature = "wire", specta(type = platevault_model::plan_criteria_ts::Effective))]
    pub criteria: EffectivePlanCriteria,
    pub nights: Vec<CalendarNight>,
    pub method: String,
    pub unavailable_reason: Option<HomePlanningUnavailable>,
}

impl Library {
    /// Home's calendar: `query.nights` nights from `query.first_night` at
    /// the default site under Home's stored criteria. Read-only.
    ///
    /// # Errors
    /// `InvalidInput` for `nights` outside 1 to [`MAX_NIGHTS`] or a night
    /// outside the supported calendar; `PersistenceFailure` when the catalog
    /// cannot be read.
    pub async fn planning_calendar(
        &self,
        query: &CalendarQuery,
    ) -> Result<PlanningCalendar, LibraryError> {
        self.planning_calendar_between(query, || async {}).await
    }

    /// [`Self::planning_calendar`]; `between` runs after the site, criteria
    /// and plans are read and before the goals are. Production passes a
    /// no-op.
    async fn planning_calendar_between<F, Fut>(
        &self,
        query: &CalendarQuery,
        between: F,
    ) -> Result<PlanningCalendar, LibraryError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let CalendarQuery { first_night, nights } = *query;
        if !(1..=MAX_NIGHTS).contains(&nights) {
            return Err(LibraryError::invalid_field(
                "nights",
                format!("nights {nights} is not a whole number of nights from 1 to {MAX_NIGHTS}"),
            ));
        }
        let unavailable = |reason, criteria| PlanningCalendar {
            site: None,
            time_zone: None,
            criteria,
            nights: Vec::new(),
            method: planning::METHOD.into(),
            unavailable_reason: Some(reason),
        };
        let last_night = (1..nights).try_fold(first_night, |night, _| next_night(night))?;
        // Every stored input from one snapshot, released before the sky is
        // computed: a site switch, a plan change or a Project edit committed
        // meanwhile cannot pair one commit's rows with another's.
        let mut snapshot = self.catalog().read_snapshot().await?;
        let inputs = snapshot.calendar_inputs(first_night, last_night).await?;
        let criteria = EffectivePlanCriteria::library(&inputs.criteria);
        let (site, criteria, planning) = match (inputs.site, inputs.planning) {
            (Some(site), Some(planning)) => (site, criteria, planning),
            (None, _) => {
                snapshot.release().await?;
                return Ok(unavailable(HomePlanningUnavailable::NoSite, criteria));
            }
            // Plans are read exactly when the site is set.
            (Some(_), None) => {
                snapshot.release().await?;
                return Err(LibraryError::PersistenceFailure(
                    "the calendar's plans were not read".into(),
                ));
            }
        };
        between().await;
        let projects = open_project_goals(&mut snapshot).await?;
        let projects: Vec<(&Project, &[GoalProgress])> =
            projects.iter().map(|(project, goals)| (project, goals.as_slice())).collect();
        let goals = unfinished_goals(&mut snapshot, &projects).await?;
        let moon = snapshot.library_moon_settings().await?.settings;
        snapshot.release().await?;
        let avoidance = planning.moon_avoidance;
        let mut planned = planning.planned;
        let basis = (site.basis(), site.time_zone.clone());
        let flat = criteria.values.with_moon(MoonCriterion::None);
        let nights = blocking(move || {
            let mut listed = Vec::new();
            let mut night = first_night;
            for index in 0..nights {
                if index > 0 {
                    night = next_night(night)?;
                }
                let context = NightContext::new(&site, night, &flat)?;
                let graded = grade_night(&goals, &site, &context, &avoidance, &moon)?;
                let targets = planned.remove(&night).unwrap_or_default();
                listed.push(calendar_night(
                    &site, &context, night, flat, graded, targets, &avoidance,
                )?);
            }
            Ok(listed)
        })
        .await?;
        Ok(PlanningCalendar {
            site: Some(basis.0),
            time_zone: Some(basis.1),
            criteria,
            nights,
            method: planning::METHOD.into(),
            unavailable_reason: None,
        })
    }
}

fn next_night(night: Date) -> Result<Date, LibraryError> {
    night.next_day().ok_or_else(|| {
        LibraryError::InvalidInput(format!("night after {night} is outside the supported calendar"))
    })
}

fn calendar_night(
    site: &ObservingSite,
    context: &NightContext,
    night: Date,
    criteria: PlanCriteria,
    graded: Vec<NightGrade>,
    planned_targets: Vec<Uuid>,
    avoidance: &MoonAvoidance,
) -> Result<CalendarNight, LibraryError> {
    let sky = planning::night_sky(site, night, criteria.darkness)?;
    let dark_seconds = context.dark_seconds();
    let mut suited_goals = Vec::new();
    let mut moon_ruled_out_goals = Vec::new();
    for graded in graded {
        if graded.grade.suits() {
            suited_goals.push(graded.grade);
        } else if graded.moon_ruled_out {
            moon_ruled_out_goals.push(graded.grade);
        }
    }
    Ok(CalendarNight {
        night,
        moon: sky.moon,
        darkness: sky.darkness,
        dark_seconds,
        suited_goals,
        moon_ruled_out_goals,
        planned_targets,
        moon_limits: planning::night_moon_limits(context, &library_band_curves(avoidance)),
    })
}

#[cfg(test)]
mod tests {
    use time::macros::date;
    use uuid::Uuid;

    use super::CalendarQuery;
    use crate::library::Library;
    use crate::targets::{user_target, ObjectType, UserTargetInput, ICRS_FRAME};
    use crate::{
        AssociationState, ColorKind, Equipment, GoalInput, GoalSpec, PlanCriteriaValues,
        ProjectInput, Provenance, SiteInput, SkyCoordinates, SubjectInput,
    };

    async fn saved(library: &Library, designation: &str) -> Uuid {
        let candidate = user_target(&UserTargetInput {
            designation: designation.into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: ObjectType::EmissionNebula,
            coordinates: Some(SkyCoordinates {
                ra_deg: 314.7,
                dec_deg: 44.5,
                frame: ICRS_FRAME.into(),
            }),
        })
        .unwrap();
        library.catalog().save_target(&candidate, None).await.unwrap();
        candidate.id
    }

    /// The calendar reads its goals in the snapshot of its site and plans: a
    /// Target added to the night's plan and the goal's Project renamed from
    /// Old to New, both committed between the reads, must not show an empty
    /// plan with the goal under New, a pair no commit had.
    #[tokio::test]
    async fn the_calendar_reads_its_goals_with_its_plans_from_one_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
        let catalog = library.catalog();
        let site = SiteInput {
            bortle_class: None,
            sqm_override: None,
            name: "Backyard".into(),
            latitude_deg: 52.09,
            longitude_deg: 5.12,
            elevation_m: None,
            time_zone: "Europe/Amsterdam".into(),
            obstruction_floor_deg: None,
        };
        let site = catalog.save_site(None, None, &site).await.unwrap().site;
        catalog.set_default_site(Some(site.id), 0).await.unwrap();
        let mut criteria = PlanCriteriaValues::SEED;
        criteria.min_duration_minutes = 30;
        catalog
            .save_library_plan_criteria(
                catalog.library_plan_criteria().await.unwrap().revision,
                &criteria,
            )
            .await
            .unwrap();
        let subject = saved(&library, "Subject").await;
        let planned = saved(&library, "Planned").await;
        let rig = Equipment {
            id: Uuid::new_v4(),
            name: "Esprit 100 + OSC".into(),
            camera: None,
            telescope: None,
            focal_length_mm: None,
            pixel_size_um: None,
            sensor_width_px: None,
            sensor_height_px: None,
            color_kind: Some(ColorKind::Osc),
            decision_revision: 0,
            state: AssociationState::Confirmed,
            provenance: Provenance::User,
        };
        let rig = catalog.save_equipment(&rig, None).await.unwrap().id;
        let input = ProjectInput {
            name: "Old".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: subject, name: None }],
            rig_ids: vec![rig],
            goals: vec![GoalInput {
                target_id: subject,
                group_id: None,
                goal: GoalSpec::Integration {
                    channel: None,
                    goal_seconds: 36_000,
                    quality_bars: Vec::new(),
                },
            }],
        };
        let project = catalog.create_project(&input).await.unwrap();
        // The new Moon of 2026-11-09: the goal suits the night.
        let night = date!(2026 - 11 - 09);
        let query = CalendarQuery { first_night: night, nights: 1 };

        let read = library
            .planning_calendar_between(&query, || async {
                catalog.set_planned(planned, true, 0).await.unwrap();
                catalog.update_project(project.id, project.revision, "New", None).await.unwrap();
            })
            .await
            .unwrap();
        let shown = |calendar: &super::PlanningCalendar| {
            let night = &calendar.nights[0];
            let names: Vec<String> = night
                .suited_goals
                .iter()
                .chain(&night.moon_ruled_out_goals)
                .map(|grade| grade.project_name.clone())
                .collect();
            (night.planned_targets.clone(), names)
        };
        let (targets, names) = shown(&read);
        let split = (Vec::new(), vec!["New".to_owned()]);
        assert_ne!((targets.clone(), names.clone()), split, "no commit had this pair");
        assert_eq!((targets, names), (Vec::new(), vec!["Old".to_owned()]), "before both writes");

        let after = library.planning_calendar(&query).await.unwrap();
        assert_eq!(shown(&after), (vec![planned], vec!["New".to_owned()]), "after both writes");
    }
}
