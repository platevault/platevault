// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Planning records (spec 072): saved sites, the default site, night plans,
//! reminder subscriptions and delivery identities, as Tier 1 decisions on the
//! catalog's single serialized writer. Every write is one `BEGIN IMMEDIATE`
//! transaction that checks its expected revisions and every referenced record,
//! and changes only the planning tables. A default-site change or a site edit
//! moves the affected subscriptions to `needs_reconfirmation` in the same
//! transaction. Windows and upcoming reminders are never stored here.

use platevault_model::{
    validate_lead_minutes, ActivityChange, ActivityOperation, ActivitySubject, BlockReason,
    DefaultSiteSaved, DeliveryState, HomeCriteria, LibraryError, MoonAvoidance, MoonCriterion,
    ObservingSite, PlanCriteria, PlanCriteriaValues, PlanRecord, PlanningSettings, PlanningSites,
    ReminderDelivery, ReminderInput, ReminderLeadTime, ReminderSubscription, Revision, SiteInput,
    SiteRemoved, SiteSaved, SubscriptionState, WindowKey, DEFAULT_REMINDER_LEAD_MINUTES,
    MISSED_WHILE_CLOSED,
};
use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::Serialize;
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime, UtcOffset};
use uuid::Uuid;

use super::settings_activity::{insert_settings_edit, SettingsAttempt, SETTINGS_SUBJECT};
use super::{
    conflict, db_revision, from_json, load_target, next_revision, now, parse_uuid, plan_criteria,
    revision, to_json, Catalog, Result, MAX_PAGE,
};
use crate::plan_criteria::read_library;

/// The identity a Conflict on the planning settings names.
pub const PLANNING_SETTINGS_ID: Uuid = Uuid::from_u128(0x7a3c_51e0_0072_5000_8000_0000_0000_0001);

/// The identity a Conflict on Home's criteria names.
pub const HOME_CRITERIA_ID: Uuid = Uuid::from_u128(0x7a3c_51e0_0072_5000_8000_0000_0000_0002);

/// The identity a Conflict on the default reminder lead time names.
pub const REMINDER_LEAD_TIME_ID: Uuid = Uuid::from_u128(0x7a3c_51e0_0072_5000_8000_0000_0000_0003);

/// An activation's subscription write: the default site, its revision and the
/// settings revision the user confirmed, with explicit criteria and lead time.
#[derive(Clone, Debug, PartialEq)]
pub struct SubscriptionWrite {
    pub target_id: Uuid,
    pub site_id: Uuid,
    pub site_revision: Revision,
    pub settings_revision: Revision,
    pub criteria: PlanCriteria,
    pub lead_minutes: u32,
    /// The current subscription revision; `None` when none exists yet.
    pub expected: Option<Revision>,
    /// `Enabled`, or `Blocked` with its reason.
    pub state: SubscriptionState,
    pub block_reason: Option<BlockReason>,
}

/// A window identity to take before its reminder is submitted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeliveryClaim {
    pub key: WindowKey,
    pub window_end_utc: OffsetDateTime,
    pub night: Date,
    pub due_at: OffsetDateTime,
}

/// The stored site, criteria and plan inputs of Home's calendar, read in one
/// snapshot: the default site and Home's criteria, then, when both are set,
/// the Moon avoidance and the Targets in each night's plan over the range.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarInputs {
    /// The default site's row; none when no default is set.
    pub site: Option<ObservingSite>,
    pub criteria: HomeCriteria,
    /// Read only with a default site and criteria, which computing a night
    /// needs; none otherwise, so an unreadable setting cannot hide which of
    /// the two is missing.
    pub planning: Option<CalendarPlanning>,
}

/// What the calendar's nights are computed with beyond the site and criteria.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarPlanning {
    pub moon_avoidance: MoonAvoidance,
    /// The Targets in each night's plan, in schedule order; nights with an
    /// empty plan are left out.
    pub planned: BTreeMap<Date, Vec<Uuid>>,
}

/// What the notification adapter answered for a claimed identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeliveryOutcome {
    Submitted,
    Failed { reason: String },
}

const SITE_SQL: &str = "SELECT id, name, latitude_deg, longitude_deg, elevation_m, time_zone, \
                        obstruction_floor_deg, revision, created_at, updated_at FROM observing_sites";
const SUBSCRIPTION_SQL: &str = "SELECT s.target_id, s.site_id, o.name AS site_name, \
     s.site_revision, s.settings_revision, s.criteria, s.lead_minutes, s.state, s.block_reason, \
     s.revision, s.activated_at, s.updated_at \
     FROM reminder_subscriptions s JOIN observing_sites o ON o.id = s.site_id";
const DELIVERY_SQL: &str = "SELECT d.target_id, d.site_id, o.name AS site_name, \
     d.window_start_utc, d.window_end_utc, d.night, d.due_at, d.state, d.reason, d.created_at, \
     d.updated_at FROM reminder_deliveries d JOIN observing_sites o ON o.id = d.site_id";

/// Which subscriptions a planning write moves to `needs_reconfirmation`.
enum Reconfirm {
    OnSite(Uuid),
    OffSite(Uuid),
    All,
}

impl Catalog {
    /// Create a site at revision 1, or edit one at its expected revision. An
    /// edit moves the site's enabled and blocked subscriptions to
    /// `needs_reconfirmation`. The zone name is validated by the caller against
    /// the bundled time-zone database.
    ///
    /// # Errors
    /// `InvalidInput` for invalid fields or a trimmed name another site holds;
    /// `NotFound` for an unknown site; `Conflict` with the current revision for
    /// a stale or missing expected revision. Nothing is written on failure.
    /// A floor left out keeps the stored one; a new site without one gets 0.
    pub async fn save_site(
        &self,
        id: Option<Uuid>,
        expected: Option<Revision>,
        input: &SiteInput,
    ) -> Result<SiteSaved> {
        input.validate()?;
        let name = input.name.trim();
        let saved = audited_write!(
            self,
            &crate::settings_audit::SITES,
            crate::settings_audit::sites_snapshot,
            |conn| {
                let current: Option<i64> = match id {
                    Some(id) => {
                        let current = sqlx::query_scalar(
                            "SELECT revision FROM observing_sites WHERE id = ?1",
                        )
                        .bind(id.to_string())
                        .fetch_optional(&mut *conn)
                        .await?;
                        if current.is_none() {
                            return Err(LibraryError::NotFound(format!("site {id}")));
                        }
                        current
                    }
                    None => None,
                };
                let id = id.unwrap_or_else(Uuid::new_v4);
                let next = next_revision(id, current, expected, "site")?;
                let holder: Option<String> = sqlx::query_scalar(
                    "SELECT id FROM observing_sites WHERE name = ?1 AND id != ?2",
                )
                .bind(name)
                .bind(id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
                if let Some(holder) = holder {
                    return Err(LibraryError::invalid_field(
                        "name",
                        format!("name {name:?} already names site {holder}"),
                    ));
                }
                let at = now()?;
                sqlx::query(
                "INSERT INTO observing_sites (id, name, latitude_deg, longitude_deg, elevation_m, \
                 time_zone, obstruction_floor_deg, revision, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, COALESCE(?7, 0), ?8, ?9, ?9) \
                 ON CONFLICT (id) DO UPDATE SET name = excluded.name, \
                 latitude_deg = excluded.latitude_deg, longitude_deg = excluded.longitude_deg, \
                 elevation_m = excluded.elevation_m, time_zone = excluded.time_zone, \
                 obstruction_floor_deg = COALESCE(?7, observing_sites.obstruction_floor_deg), \
                 revision = excluded.revision, updated_at = excluded.updated_at",
            )
            .bind(id.to_string())
            .bind(name)
            .bind(input.latitude_deg)
            .bind(input.longitude_deg)
            .bind(input.elevation_m)
            .bind(&input.time_zone)
            .bind(input.obstruction_floor_deg)
            .bind(db_revision(next)?)
            .bind(&at)
            .execute(&mut *conn)
            .await?;
                let needs_reconfirmation = if next > 1 {
                    reconfirm(conn, Reconfirm::OnSite(id), &at).await?
                } else {
                    Vec::new()
                };
                SiteSaved { site: load_site(conn, id).await?, needs_reconfirmation }
            }
        );
        Ok(saved)
    }

    /// Every saved site by name, with the default site and settings revision.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_sites(&self) -> Result<PlanningSites> {
        let mut conn = self.reader().await?;
        read_sites(&mut conn, || async {}).await
    }

    /// The default site's row, read with the default from one snapshot; none
    /// when no default is set.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn default_site(&self) -> Result<Option<ObservingSite>> {
        let mut conn = self.reader().await?;
        let mut tx = conn.begin().await?;
        let site = load_default_site(&mut tx).await?;
        tx.commit().await?;
        Ok(site)
    }

    /// The default site's row and Home's criteria from one snapshot, so a
    /// site switch and a criteria save committed while it reads cannot pair
    /// one commit's site with another's criteria.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or recorded criteria
    /// that are not valid.
    pub async fn home_basis(&self) -> Result<(Option<ObservingSite>, HomeCriteria)> {
        let mut conn = self.reader().await?;
        let mut tx = conn.begin().await?;
        let site = load_default_site(&mut tx).await?;
        let criteria = load_home_criteria(&mut tx).await?;
        tx.commit().await?;
        Ok((site, criteria))
    }

    /// Home's calendar inputs from `first` to `last`, inclusive, from one
    /// snapshot, so a default site switch and a plan change committed while
    /// it reads cannot pair one commit's site with another's Targets.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read, or for recorded
    /// criteria, a night or a Target id that is corrupt.
    pub async fn calendar_inputs(&self, first: Date, last: Date) -> Result<CalendarInputs> {
        let mut conn = self.reader().await?;
        let mut tx = conn.begin().await?;
        let inputs = calendar_inputs_in(&mut tx, first, last, || async {}).await?;
        tx.commit().await?;
        Ok(inputs)
    }

    /// # Errors
    /// `NotFound` for an unknown site.
    pub async fn site(&self, id: Uuid) -> Result<ObservingSite> {
        #[cfg(feature = "test-counters")]
        failing_site_reads::take(id)?;
        let mut conn = self.reader().await?;
        load_site(&mut conn, id).await
    }

    /// Set or clear the default site at the expected settings revision (0 when
    /// never saved). Setting it moves enabled and blocked subscriptions on
    /// other sites, and clearing it moves all of them, to
    /// `needs_reconfirmation`.
    ///
    /// # Errors
    /// `Conflict` naming [`PLANNING_SETTINGS_ID`] for a stale revision;
    /// `NotFound` for an unknown site. Nothing is written on failure.
    pub async fn set_default_site(
        &self,
        site: Option<Uuid>,
        expected: Revision,
    ) -> Result<DefaultSiteSaved> {
        let saved = audited_write!(
            self,
            &crate::settings_audit::SITES,
            crate::settings_audit::sites_snapshot,
            |conn| {
                let settings = load_settings(conn).await?;
                if settings.revision != expected {
                    return Err(conflict(PLANNING_SETTINGS_ID, settings.revision));
                }
                if let Some(site) = site {
                    load_site(conn, site).await?;
                }
                let next = settings.revision + 1;
                let at = now()?;
                sqlx::query(
                    "INSERT INTO planning_settings (id, default_site_id, revision, updated_at) \
                 VALUES (1, ?1, ?2, ?3) ON CONFLICT (id) DO UPDATE SET \
                 default_site_id = excluded.default_site_id, revision = excluded.revision, \
                 updated_at = excluded.updated_at",
                )
                .bind(site.map(|site| site.to_string()))
                .bind(db_revision(next)?)
                .bind(&at)
                .execute(&mut *conn)
                .await?;
                let scope = site.map_or(Reconfirm::All, Reconfirm::OffSite);
                let needs_reconfirmation = reconfirm(conn, scope, &at).await?;
                DefaultSiteSaved {
                    settings: PlanningSettings { default_site_id: site, revision: next },
                    needs_reconfirmation,
                }
            }
        );
        Ok(saved)
    }

    /// Remove a site at its expected revision and the settings revision read
    /// with it (J15 S5c/S5d, spec 044 FR-013). Removing the default site makes
    /// the first remaining site by name the default (J15 journey: "removing
    /// the default site makes the first remaining site by name the default"),
    /// or leaves no default when none remains, and then moves subscriptions as
    /// [`Self::set_default_site`] does. Removing another site keeps the
    /// settings as they are.
    ///
    /// shortcut: a site a reminder subscription or delivery names is refused
    /// rather than cascading, because deliveries are kept history; revisit
    /// when the spec says what removal does to them.
    ///
    /// `expected_next_default` is the successor the caller confirmed when the
    /// default is removed; adding or renaming another site can change it
    /// without changing either revision, so a different successor refuses as
    /// a settings conflict. It is ignored when another site is removed.
    ///
    /// # Errors
    /// `NotFound` for an unknown site; `Conflict` for a stale site or settings
    /// revision or a successor other than `expected_next_default`;
    /// `InvalidInput` naming `site` when reminders name it. Nothing is written
    /// on failure.
    pub async fn remove_site(
        &self,
        id: Uuid,
        expected: Revision,
        expected_settings: Revision,
        expected_next_default: Option<Uuid>,
    ) -> Result<SiteRemoved> {
        let removed = audited_write!(
            self,
            &crate::settings_audit::SITES,
            crate::settings_audit::sites_snapshot,
            |conn| {
                let site = load_site(conn, id).await?;
                if site.revision != expected {
                    return Err(conflict(id, site.revision));
                }
                let settings = load_settings(conn).await?;
                if settings.revision != expected_settings {
                    return Err(conflict(PLANNING_SETTINGS_ID, settings.revision));
                }
                let referenced: i64 = sqlx::query_scalar(
                    "SELECT (SELECT count(*) FROM reminder_subscriptions WHERE site_id = ?1) + \
                 (SELECT count(*) FROM reminder_deliveries WHERE site_id = ?1)",
                )
                .bind(id.to_string())
                .fetch_one(&mut *conn)
                .await?;
                if referenced > 0 {
                    return Err(LibraryError::invalid_field(
                        "site",
                        format!("site {id} is named by {referenced} reminder records"),
                    ));
                }
                let at = now()?;
                let was_default = settings.default_site_id == Some(id);
                let (settings, needs_reconfirmation) = if was_default {
                    let next_default: Option<String> = sqlx::query_scalar(
                        "SELECT id FROM observing_sites WHERE id != ?1 ORDER BY name, id LIMIT 1",
                    )
                    .bind(id.to_string())
                    .fetch_optional(&mut *conn)
                    .await?;
                    let next_default = next_default.as_deref().map(parse_uuid).transpose()?;
                    if next_default != expected_next_default {
                        return Err(conflict(PLANNING_SETTINGS_ID, settings.revision));
                    }
                    let next = settings.revision + 1;
                    sqlx::query(
                        "UPDATE planning_settings SET default_site_id = ?1, revision = ?2, \
                     updated_at = ?3 WHERE id = 1",
                    )
                    .bind(next_default.map(|site| site.to_string()))
                    .bind(db_revision(next)?)
                    .bind(&at)
                    .execute(&mut *conn)
                    .await?;
                    let scope = next_default.map_or(Reconfirm::All, Reconfirm::OffSite);
                    let moved = reconfirm(conn, scope, &at).await?;
                    (PlanningSettings { default_site_id: next_default, revision: next }, moved)
                } else {
                    (settings, Vec::new())
                };
                sqlx::query("DELETE FROM observing_sites WHERE id = ?1")
                    .bind(id.to_string())
                    .execute(&mut *conn)
                    .await?;
                SiteRemoved { site_id: id, settings, needs_reconfirmation }
            }
        );
        Ok(removed)
    }

    /// Home's criteria: the library planning criteria at their revision
    /// (contract `plan-criteria-ipc.md` v3), as the flat [`PlanCriteria`]
    /// Home still computes under. Home's flat Moon criterion is not stored:
    /// the library's per-band Moon curves replace it, so it reads
    /// [`MoonCriterion::None`].
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a recorded library
    /// row that is missing or not valid.
    pub async fn home_criteria(&self) -> Result<HomeCriteria> {
        let mut conn = self.reader().await?;
        load_home_criteria(&mut conn).await
    }

    /// Home's criteria for the criteria dialog, which repairs them: as
    /// [`Self::home_criteria`], but a recorded library row that is not valid
    /// reads as none at the row's own revision, so a save at that revision
    /// replaces it and a competing save still conflicts.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a row whose
    /// revision is not valid.
    pub async fn editable_home_criteria(&self) -> Result<HomeCriteria> {
        let mut conn = self.reader().await?;
        Ok(match plan_criteria::library_row(&mut conn).await? {
            plan_criteria::LibraryRow::Missing => HomeCriteria { criteria: None, revision: 0 },
            plan_criteria::LibraryRow::Invalid { revision, .. } => {
                HomeCriteria { criteria: None, revision }
            }
            plan_criteria::LibraryRow::Valid(library) => HomeCriteria {
                criteria: Some(home_view(&library.criteria)),
                revision: library.revision,
            },
        })
    }

    /// Whether the recorded library criteria Home reads are present but not
    /// valid, so Home can offer the criteria dialog instead of failing as a
    /// whole.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a row whose
    /// revision is not valid.
    pub async fn home_criteria_corrupt(&self) -> Result<bool> {
        let mut conn = self.reader().await?;
        Ok(matches!(
            plan_criteria::library_row(&mut conn).await?,
            plan_criteria::LibraryRow::Invalid { .. }
        ))
    }

    /// Save Home's criteria into the library criteria over revision
    /// `expected`: the altitude, darkness and minimum duration replace the
    /// library's, and its Moon curves are kept: a recorded band whose curve
    /// is not valid takes the seed's, and every valid band keeps its own.
    /// The library stores no flat Moon rule, so Home's must be
    /// [`MoonCriterion::None`]; the reply reads back what was stored.
    ///
    /// # Errors
    /// `InvalidInput` naming an invalid criterion, or `moon` for a flat Moon
    /// rule other than none; `PersistenceFailure` for an unreadable catalog;
    /// `Conflict` naming
    /// [`HOME_CRITERIA_ID`] at the current revision when `expected` is stale.
    /// Nothing is written on failure.
    pub async fn save_home_criteria(
        &self,
        expected: Revision,
        criteria: &PlanCriteria,
    ) -> Result<HomeCriteria> {
        criteria.validate()?;
        if criteria.moon != MoonCriterion::None {
            return Err(LibraryError::invalid_field(
                "moon",
                "moon: Home cannot save a flat Moon rule; the library's per-band Moon curves \
                 replace it",
            ));
        }
        let saved = audited_write!(
            self,
            &crate::settings_audit::PLAN_CRITERIA,
            crate::settings_audit::plan_criteria_snapshot,
            |conn| {
                // The revision alone: a corrupt recorded row must not stop the
                // save that replaces it (the criteria dialog is its repair).
                let current = plan_criteria::library_revision(conn).await?;
                if current != expected {
                    return Err(conflict(HOME_CRITERIA_ID, current));
                }
                let moon = plan_criteria::repaired_library_moon(conn).await?;
                let values = PlanCriteriaValues {
                    min_altitude_deg: criteria.min_altitude_deg,
                    darkness: criteria.darkness,
                    moon,
                    min_duration_minutes: criteria.min_duration_minutes,
                };
                let stored = plan_criteria::write_library(conn, &values, current + 1).await?;
                HomeCriteria {
                    criteria: Some(home_view(&stored.criteria)),
                    revision: stored.revision,
                }
            }
        );
        Ok(saved)
    }

    /// The default reminder lead time at its revision; 12 hours at revision
    /// 0 when never saved.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn reminder_lead_time(&self) -> Result<ReminderLeadTime> {
        let mut conn = self.reader().await?;
        load_lead_time(&mut conn).await
    }

    /// Save the default reminder lead time over revision `expected` (0 when
    /// never saved).
    ///
    /// # Errors
    /// `InvalidInput` naming `leadMinutes` for a lead time of 30 minutes or
    /// less, or longer than 7 days; `Conflict` naming
    /// [`REMINDER_LEAD_TIME_ID`] at the current revision when `expected` is
    /// stale. Nothing is written on failure.
    pub async fn save_reminder_lead_time(
        &self,
        expected: Revision,
        lead_minutes: u32,
    ) -> Result<ReminderLeadTime> {
        validate_lead_minutes(lead_minutes)?;
        let saved = audited_write!(
            self,
            &crate::settings_audit::REMINDER_LEAD_TIME,
            crate::settings_audit::reminder_snapshot,
            |conn| write_lead_time(conn, expected, lead_minutes).await?.1
        );
        Ok(saved)
    }

    /// [`Self::save_reminder_lead_time`] that also records the edit for
    /// Activity in the same transaction, with the lead time stored before it
    /// read inside it. An edit that cannot be recorded is not saved; a save
    /// that leaves the lead time as it was records nothing. The caller
    /// announces the returned row after this commit.
    ///
    /// # Errors
    /// As [`Self::save_reminder_lead_time`]; `PersistenceFailure` also when
    /// the edit cannot be recorded, and then nothing is stored.
    pub async fn save_reminder_lead_time_recorded(
        &self,
        expected: Revision,
        lead_minutes: u32,
        attempt: &SettingsAttempt,
    ) -> Result<(ReminderLeadTime, Option<ActivityOperation>)> {
        validate_lead_minutes(lead_minutes)?;
        let subject = ActivitySubject {
            kind: SETTINGS_SUBJECT.into(),
            id: attempt.subject_id,
            label: attempt.label.clone(),
        };
        let saved = write_txn!(self, |conn| {
            let (before, saved) = write_lead_time(conn, expected, lead_minutes).await?;
            let row = if before == lead_minutes {
                None
            } else {
                let change = ActivityChange {
                    before: serde_json::json!({ "leadMinutes": before }).to_string(),
                    after: serde_json::json!({ "leadMinutes": lead_minutes }).to_string(),
                };
                Some(insert_settings_edit(conn, &attempt.action, subject, change).await?)
            };
            (saved, row)
        });
        Ok(saved)
    }

    /// A night's plan; empty at revision 0 when none was written.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn night_plan(&self, night: Date) -> Result<PlanRecord> {
        let mut conn = self.reader().await?;
        read_night_plan(&mut conn, night, || async {}).await
    }

    /// Add a saved Target to a night's plan, after its other Targets, or
    /// remove it, at the expected plan revision. Adding a Target already in
    /// the plan, or removing one not in it, keeps the order and still moves
    /// the revision. The Target record and its decision revision stay
    /// unchanged.
    ///
    /// # Errors
    /// `NotFound` for an unknown Target; `Conflict` naming [`night_plan_id`]
    /// with the current plan revision for a stale one.
    pub async fn set_night_planned(
        &self,
        target: Uuid,
        night: Date,
        planned: bool,
        expected: Revision,
    ) -> Result<PlanRecord> {
        let plan = write_txn!(self, |conn| {
            load_target(conn, target).await?;
            let current = bump_night_plan(conn, night, expected).await?;
            let key = night_text(night)?;
            if !planned {
                sqlx::query("DELETE FROM night_plan_targets WHERE night = ?1 AND target_id = ?2")
                    .bind(&key)
                    .bind(target.to_string())
                    .execute(&mut *conn)
                    .await?;
            } else if !current.targets.contains(&target) {
                sqlx::query(
                    "INSERT INTO night_plan_targets (night, target_id, position) VALUES (?1, ?2, \
                     (SELECT COALESCE(MAX(position) + 1, 0) FROM night_plan_targets WHERE night = ?1))",
                )
                .bind(&key)
                .bind(target.to_string())
                .execute(&mut *conn)
                .await?;
            }
            load_night_plan(conn, night).await?
        });
        Ok(plan)
    }

    /// Clear a night's plan at the expected plan revision. The plan keeps its
    /// moved revision, so no revision is reused.
    ///
    /// # Errors
    /// `Conflict` naming [`night_plan_id`] with the current plan revision for
    /// a stale one.
    pub async fn delete_night_plan(&self, night: Date, expected: Revision) -> Result<PlanRecord> {
        let plan = write_txn!(self, |conn| {
            bump_night_plan(conn, night, expected).await?;
            sqlx::query("DELETE FROM night_plan_targets WHERE night = ?1")
                .bind(night_text(night)?)
                .execute(&mut *conn)
                .await?;
            load_night_plan(conn, night).await?
        });
        Ok(plan)
    }

    /// The Targets in each night's plan from `first` to `last`, inclusive,
    /// in schedule order; nights with an empty plan are left out.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read or a stored night
    /// or Target id is corrupt.
    pub async fn planned_targets(
        &self,
        first: Date,
        last: Date,
    ) -> Result<BTreeMap<Date, Vec<Uuid>>> {
        let mut conn = self.reader().await?;
        load_planned_targets(&mut conn, first, last).await
    }

    /// Commit an activation as `enabled`, or `blocked` with its reason, only
    /// while the named site is the default site at the confirmed site and
    /// settings revisions.
    ///
    /// # Errors
    /// `InvalidInput` for invalid criteria or lead time, a state other than
    /// enabled or blocked-with-reason, or no default site (naming
    /// `defaultSite`); `NotFound` for an unknown Target or site; `Conflict`
    /// naming [`PLANNING_SETTINGS_ID`] when the site is not the default or the
    /// settings revision moved, naming the site when its revision moved, and
    /// naming the Target for a stale subscription revision. Nothing is written
    /// on failure.
    pub async fn put_reminder_subscription(
        &self,
        write: &SubscriptionWrite,
    ) -> Result<ReminderSubscription> {
        ReminderInput {
            target_id: write.target_id,
            criteria: write.criteria,
            lead_minutes: write.lead_minutes,
        }
        .validate()?;
        if !matches!(
            (write.state, write.block_reason),
            (SubscriptionState::Enabled, None) | (SubscriptionState::Blocked, Some(_))
        ) {
            return Err(LibraryError::InvalidInput(format!(
                "activation commits enabled, or blocked with a reason, not {:?} with {:?}",
                write.state, write.block_reason
            )));
        }
        let subscription = write_txn!(self, |conn| {
            load_target(conn, write.target_id).await?;
            let settings = load_settings(conn).await?;
            let Some(default) = settings.default_site_id else {
                return Err(LibraryError::InvalidInput(
                    "defaultSite: no default site is set; reminders use the default site".into(),
                ));
            };
            if default != write.site_id || settings.revision != write.settings_revision {
                return Err(conflict(PLANNING_SETTINGS_ID, settings.revision));
            }
            let site = load_site(conn, write.site_id).await?;
            if site.revision != write.site_revision {
                return Err(conflict(site.id, site.revision));
            }
            let current: Option<i64> = sqlx::query_scalar(
                "SELECT revision FROM reminder_subscriptions WHERE target_id = ?1",
            )
            .bind(write.target_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
            let next =
                next_revision(write.target_id, current, write.expected, "reminder subscription")?;
            let at = now()?;
            sqlx::query(
                "INSERT INTO reminder_subscriptions (target_id, site_id, site_revision, \
                 settings_revision, criteria, lead_minutes, state, block_reason, revision, \
                 activated_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10) \
                 ON CONFLICT (target_id) DO UPDATE SET site_id = excluded.site_id, \
                 site_revision = excluded.site_revision, \
                 settings_revision = excluded.settings_revision, criteria = excluded.criteria, \
                 lead_minutes = excluded.lead_minutes, state = excluded.state, \
                 block_reason = excluded.block_reason, revision = excluded.revision, \
                 activated_at = excluded.activated_at, updated_at = excluded.updated_at",
            )
            .bind(write.target_id.to_string())
            .bind(write.site_id.to_string())
            .bind(db_revision(write.site_revision)?)
            .bind(db_revision(write.settings_revision)?)
            .bind(to_json(&write.criteria)?)
            .bind(write.lead_minutes)
            .bind(label(write.state)?)
            .bind(write.block_reason.map(label).transpose()?)
            .bind(db_revision(next)?)
            .bind(&at)
            .execute(&mut *conn)
            .await?;
            load_subscription(conn, write.target_id).await?
        });
        Ok(subscription)
    }

    /// Disable a subscription, block it with a reason, or mark it for
    /// reconfirmation, at its expected revision. Only activation enables.
    ///
    /// # Errors
    /// `InvalidInput` for `Enabled`, a blocked state without a reason or a
    /// reason on another state; `NotFound` for no subscription; `Conflict`
    /// naming the Target for a stale revision.
    pub async fn set_subscription_state(
        &self,
        target: Uuid,
        expected: Revision,
        state: SubscriptionState,
        reason: Option<BlockReason>,
    ) -> Result<ReminderSubscription> {
        let valid = match state {
            SubscriptionState::Enabled => false,
            SubscriptionState::Blocked => reason.is_some(),
            SubscriptionState::Disabled | SubscriptionState::NeedsReconfirmation => {
                reason.is_none()
            }
        };
        if !valid {
            return Err(LibraryError::InvalidInput(format!(
                "a subscription cannot move to {state:?} with {reason:?}; only activation enables"
            )));
        }
        let subscription = write_txn!(self, |conn| {
            let current: Option<i64> = sqlx::query_scalar(
                "SELECT revision FROM reminder_subscriptions WHERE target_id = ?1",
            )
            .bind(target.to_string())
            .fetch_optional(&mut *conn)
            .await?;
            let next = next_revision(target, current, Some(expected), "reminder subscription")?;
            sqlx::query(
                "UPDATE reminder_subscriptions SET state = ?2, block_reason = ?3, revision = ?4, \
                 updated_at = ?5 WHERE target_id = ?1",
            )
            .bind(target.to_string())
            .bind(label(state)?)
            .bind(reason.map(label).transpose()?)
            .bind(db_revision(next)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            load_subscription(conn, target).await?
        });
        Ok(subscription)
    }

    /// The Target's subscription, if one was ever activated.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn reminder_subscription(
        &self,
        target: Uuid,
    ) -> Result<Option<ReminderSubscription>> {
        let mut conn = self.reader().await?;
        let row =
            sqlx::query(sqlx::AssertSqlSafe(format!("{SUBSCRIPTION_SQL} WHERE s.target_id = ?1")))
                .bind(target.to_string())
                .fetch_optional(&mut *conn)
                .await?;
        row.as_ref().map(subscription_row).transpose()
    }

    /// Subscriptions in activation order, optionally only those in `state`.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn reminder_subscriptions(
        &self,
        state: Option<SubscriptionState>,
    ) -> Result<Vec<ReminderSubscription>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{SUBSCRIPTION_SQL} WHERE ?1 IS NULL OR s.state = ?1 ORDER BY s.activated_at, s.target_id"
        )))
        .bind(state.map(label).transpose()?)
        .fetch_all(&mut *conn)
        .await?;
        rows.iter().map(subscription_row).collect()
    }

    /// Take a window identity as `sending` before its reminder is submitted.
    /// Returns false, writing nothing, when the identity was ever claimed or the
    /// Target's subscription is no longer enabled at that site.
    ///
    /// # Errors
    /// `PersistenceFailure` when the claim cannot be committed.
    pub async fn claim_reminder_delivery(&self, claim: &DeliveryClaim) -> Result<bool> {
        let claimed = write_txn!(self, |conn| {
            let at = now()?;
            sqlx::query(
                "INSERT INTO reminder_deliveries (target_id, site_id, window_start_utc, \
                 window_end_utc, night, due_at, state, reason, created_at, updated_at) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, 'sending', NULL, ?7, ?7 \
                 WHERE EXISTS (SELECT 1 FROM reminder_subscriptions WHERE target_id = ?1 \
                 AND site_id = ?2 AND state = 'enabled') \
                 ON CONFLICT (target_id, site_id, window_start_utc) DO NOTHING",
            )
            .bind(claim.key.target_id().to_string())
            .bind(claim.key.site_id().to_string())
            .bind(utc_text(claim.key.start_utc())?)
            .bind(utc_text(claim.window_end_utc)?)
            .bind(night_text(claim.night)?)
            .bind(utc_text(claim.due_at)?)
            .bind(&at)
            .execute(&mut *conn)
            .await?
            .rows_affected()
                == 1
        });
        Ok(claimed)
    }

    /// Record a window that ended while `PlateVault` was closed as missed,
    /// without a submission. Returns false, writing nothing, when the identity
    /// was ever claimed or the Target's subscription is no longer enabled at
    /// that site.
    ///
    /// shortcut: stored as `failed` with the [`MISSED_WHILE_CLOSED`] reason,
    /// because the `state` CHECK admits no `missed`; read back as
    /// [`DeliveryState::Missed`]. Add the state with the next schema bump.
    ///
    /// # Errors
    /// `PersistenceFailure` when the record cannot be committed.
    pub async fn record_missed_reminder(&self, claim: &DeliveryClaim) -> Result<bool> {
        #[cfg(feature = "test-counters")]
        failing_site_reads::take_missed(claim.key)?;
        let recorded = write_txn!(self, |conn| {
            let at = now()?;
            sqlx::query(
                "INSERT INTO reminder_deliveries (target_id, site_id, window_start_utc, \
                 window_end_utc, night, due_at, state, reason, created_at, updated_at) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, 'failed', ?8, ?7, ?7 \
                 WHERE EXISTS (SELECT 1 FROM reminder_subscriptions WHERE target_id = ?1 \
                 AND site_id = ?2 AND state = 'enabled') \
                 ON CONFLICT (target_id, site_id, window_start_utc) DO NOTHING",
            )
            .bind(claim.key.target_id().to_string())
            .bind(claim.key.site_id().to_string())
            .bind(utc_text(claim.key.start_utc())?)
            .bind(utc_text(claim.window_end_utc)?)
            .bind(night_text(claim.night)?)
            .bind(utc_text(claim.due_at)?)
            .bind(&at)
            .bind(MISSED_WHILE_CLOSED)
            .execute(&mut *conn)
            .await?
            .rows_affected()
                == 1
        });
        Ok(recorded)
    }

    /// Record what the adapter answered for a `sending` identity.
    ///
    /// # Errors
    /// `NotFound` for an unclaimed identity; `InvalidInput` when it is not
    /// `sending`, because a claimed identity is never resubmitted.
    pub async fn finish_reminder_delivery(
        &self,
        key: &WindowKey,
        outcome: &DeliveryOutcome,
    ) -> Result<ReminderDelivery> {
        let (state, reason) = match outcome {
            DeliveryOutcome::Submitted => (DeliveryState::Submitted, None),
            DeliveryOutcome::Failed { reason } => (DeliveryState::Failed, Some(reason.as_str())),
        };
        let delivery = write_txn!(self, |conn| {
            let current: Option<String> = sqlx::query_scalar(
                "SELECT state FROM reminder_deliveries \
                 WHERE target_id = ?1 AND site_id = ?2 AND window_start_utc = ?3",
            )
            .bind(key.target_id().to_string())
            .bind(key.site_id().to_string())
            .bind(utc_text(key.start_utc())?)
            .fetch_optional(&mut *conn)
            .await?;
            let Some(current) = current else {
                return Err(LibraryError::NotFound(format!("reminder delivery {key}")));
            };
            if current != "sending" {
                return Err(LibraryError::InvalidInput(format!(
                    "reminder delivery {key} is {current}; a claimed identity is never resubmitted"
                )));
            }
            sqlx::query(
                "UPDATE reminder_deliveries SET state = ?4, reason = ?5, updated_at = ?6 \
                 WHERE target_id = ?1 AND site_id = ?2 AND window_start_utc = ?3",
            )
            .bind(key.target_id().to_string())
            .bind(key.site_id().to_string())
            .bind(utc_text(key.start_utc())?)
            .bind(label(state)?)
            .bind(reason)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            let row = sqlx::query(sqlx::AssertSqlSafe(format!(
                "{DELIVERY_SQL} WHERE d.target_id = ?1 AND d.site_id = ?2 AND d.window_start_utc = ?3"
            )))
            .bind(key.target_id().to_string())
            .bind(key.site_id().to_string())
            .bind(utc_text(key.start_utc())?)
            .fetch_one(&mut *conn)
            .await?;
            delivery_row(&row)?
        });
        Ok(delivery)
    }

    /// The latest window end any identity of `target_id` at `site_id` records,
    /// whatever its state; `None` when none is recorded. Start-up looks back
    /// no further than it, since the run that recorded it covered every
    /// earlier window (PLAN-FR-06).
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn last_reminder_window_end(
        &self,
        target_id: Uuid,
        site_id: Uuid,
    ) -> Result<Option<OffsetDateTime>> {
        let mut conn = self.reader().await?;
        // Parsed, not compared as text: RFC 3339 text varies in its fraction.
        let ends: Vec<String> = sqlx::query_scalar(
            "SELECT window_end_utc FROM reminder_deliveries WHERE target_id = ?1 AND site_id = ?2",
        )
        .bind(target_id.to_string())
        .bind(site_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        let mut last = None;
        for end in ends {
            last = last.max(Some(parse_utc(&end)?));
        }
        Ok(last)
    }

    /// Delivery records, newest first; a zero `limit` reads one full page.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn reminder_deliveries(
        &self,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ReminderDelivery>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{DELIVERY_SQL} ORDER BY d.id DESC LIMIT ?1 OFFSET ?2"
        )))
        .bind(i64::from(if limit == 0 { MAX_PAGE } else { limit.min(MAX_PAGE) }))
        .bind(i64::from(offset))
        .fetch_all(&mut *conn)
        .await?;
        rows.iter().map(delivery_row).collect()
    }
}

/// At catalog open, an identity left `sending` by an interrupted run becomes
/// `uncertain` and is never sent again.
pub async fn recover_sending(conn: &mut SqliteConnection) -> Result<()> {
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "UPDATE reminder_deliveries SET state = 'uncertain', updated_at = ?1 WHERE state = 'sending'",
    )
    .bind(now()?)
    .execute(&mut *txn)
    .await?;
    txn.commit().await?;
    Ok(())
}

async fn reconfirm(conn: &mut SqliteConnection, scope: Reconfirm, at: &str) -> Result<Vec<Uuid>> {
    const MOVE: &str = "UPDATE reminder_subscriptions SET state = 'needs_reconfirmation', \
                        block_reason = NULL, revision = revision + 1, updated_at = ?1 \
                        WHERE state IN ('enabled', 'blocked')";
    let (sql, site) = match scope {
        Reconfirm::OnSite(site) => {
            (format!("{MOVE} AND site_id = ?2 RETURNING target_id"), Some(site))
        }
        Reconfirm::OffSite(site) => {
            (format!("{MOVE} AND site_id != ?2 RETURNING target_id"), Some(site))
        }
        Reconfirm::All => (format!("{MOVE} RETURNING target_id"), None),
    };
    let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql)).bind(at);
    if let Some(site) = site {
        query = query.bind(site.to_string());
    }
    let mut moved = query
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|id| parse_uuid(id))
        .collect::<Result<Vec<_>>>()?;
    moved.sort_unstable();
    Ok(moved)
}

pub async fn load_site(conn: &mut SqliteConnection, id: Uuid) -> Result<ObservingSite> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{SITE_SQL} WHERE id = ?1")))
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("site {id}")))?;
    site_row(&row)
}

/// The default site's row; none when no default is set. Call it inside a
/// read transaction so the default and its row come from one snapshot.
pub async fn load_default_site(conn: &mut SqliteConnection) -> Result<Option<ObservingSite>> {
    match load_settings(conn).await?.default_site_id {
        Some(id) => load_site(conn, id).await.map(Some),
        None => Ok(None),
    }
}

/// The Targets in each night's plan from `first` to `last`, in one ordered
/// SELECT; nights with an empty plan are left out.
async fn load_planned_targets(
    conn: &mut SqliteConnection,
    first: Date,
    last: Date,
) -> Result<BTreeMap<Date, Vec<Uuid>>> {
    let rows = sqlx::query(
        "SELECT night, target_id FROM night_plan_targets WHERE night BETWEEN ?1 AND ?2 \
         ORDER BY night, position",
    )
    .bind(night_text(first)?)
    .bind(night_text(last)?)
    .fetch_all(&mut *conn)
    .await?;
    let mut planned: BTreeMap<Date, Vec<Uuid>> = BTreeMap::new();
    for row in rows {
        let night = parse_night(&row.try_get::<String, _>("night")?)?;
        planned
            .entry(night)
            .or_default()
            .push(parse_uuid(&row.try_get::<String, _>("target_id")?)?);
    }
    Ok(planned)
}

/// Home's calendar inputs in the caller's transaction: the default site, its
/// row and Home's criteria, then, only with both, the Moon avoidance and the
/// plans' Targets. `between` runs after the default is read; production
/// passes a no-op.
///
/// # Errors
/// As [`Catalog::calendar_inputs`].
pub async fn calendar_inputs_in<F, Fut>(
    conn: &mut SqliteConnection,
    first: Date,
    last: Date,
    between: F,
) -> Result<CalendarInputs>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let settings = load_settings(conn).await?;
    between().await;
    let site = match settings.default_site_id {
        Some(id) => Some(load_site(conn, id).await?),
        None => None,
    };
    let criteria = load_home_criteria(conn).await?;
    let planning = if site.is_some() && criteria.criteria.is_some() {
        // The saved library Moon curves, not the workflow settings' copy.
        let moon_avoidance = read_library(conn).await?.criteria.moon;
        let planned = load_planned_targets(conn, first, last).await?;
        Some(CalendarPlanning { moon_avoidance, planned })
    } else {
        None
    };
    Ok(CalendarInputs { site, criteria, planning })
}

pub(crate) async fn load_settings(conn: &mut SqliteConnection) -> Result<PlanningSettings> {
    let row = sqlx::query("SELECT default_site_id, revision FROM planning_settings WHERE id = 1")
        .fetch_optional(&mut *conn)
        .await?;
    let Some(row) = row else {
        return Ok(PlanningSettings { default_site_id: None, revision: 0 });
    };
    let default: Option<String> = row.try_get("default_site_id")?;
    Ok(PlanningSettings {
        default_site_id: default.as_deref().map(parse_uuid).transpose()?,
        revision: revision(row.try_get("revision")?)?,
    })
}

/// Upgrade a version 31 catalog to version 32, in the schema transaction:
/// retire the per-Target `target_plans` mark. It names no night, so it is not
/// carried into any night's plan (D-W151); `planning.sql` then creates
/// `night_plans` and `night_plan_targets` empty.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be written.
pub async fn upgrade_from_31(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("DROP TABLE IF EXISTS target_plans").execute(&mut *conn).await?;
    Ok(())
}

/// Home's criteria as [`Catalog::home_criteria`] reads them, on `conn`, so a
/// caller can read them in its own snapshot.
pub async fn load_home_criteria(conn: &mut SqliteConnection) -> Result<HomeCriteria> {
    let library = plan_criteria::read_library(conn).await?;
    Ok(HomeCriteria { criteria: Some(home_view(&library.criteria)), revision: library.revision })
}

/// The library criteria as Home's flat [`PlanCriteria`]: no flat Moon rule.
fn home_view(values: &PlanCriteriaValues) -> PlanCriteria {
    PlanCriteria {
        min_altitude_deg: values.min_altitude_deg,
        darkness: values.darkness,
        moon: MoonCriterion::None,
        min_duration_minutes: values.min_duration_minutes,
    }
}

// Store `lead_minutes` over revision `expected`, returning the lead time it
// replaced and the new record.
async fn write_lead_time(
    conn: &mut SqliteConnection,
    expected: Revision,
    lead_minutes: u32,
) -> Result<(u32, ReminderLeadTime)> {
    let stored = load_lead_time(conn).await?;
    if stored.revision != expected {
        return Err(conflict(REMINDER_LEAD_TIME_ID, stored.revision));
    }
    let next = stored.revision + 1;
    sqlx::query(
        "INSERT INTO reminder_lead_time (id, lead_minutes, revision, updated_at) \
         VALUES (1, ?1, ?2, ?3) ON CONFLICT (id) DO UPDATE SET \
         lead_minutes = excluded.lead_minutes, revision = excluded.revision, \
         updated_at = excluded.updated_at",
    )
    .bind(i64::from(lead_minutes))
    .bind(db_revision(next)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok((stored.lead_minutes, ReminderLeadTime { lead_minutes, revision: next }))
}

pub(crate) async fn load_lead_time(conn: &mut SqliteConnection) -> Result<ReminderLeadTime> {
    let row = sqlx::query("SELECT lead_minutes, revision FROM reminder_lead_time WHERE id = 1")
        .fetch_optional(&mut *conn)
        .await?;
    let Some(row) = row else {
        return Ok(ReminderLeadTime { lead_minutes: DEFAULT_REMINDER_LEAD_MINUTES, revision: 0 });
    };
    let lead: i64 = row.try_get("lead_minutes")?;
    let lead_minutes = u32::try_from(lead).map_err(|_| {
        LibraryError::PersistenceFailure(format!("corrupt default lead time {lead}"))
    })?;
    Ok(ReminderLeadTime { lead_minutes, revision: revision(row.try_get("revision")?)? })
}

/// The identity a Conflict on a night's plan names: fixed per night.
#[must_use]
pub fn night_plan_id(night: Date) -> Uuid {
    let day = u128::from(night.to_julian_day().unsigned_abs());
    Uuid::from_u128(0x7a3c_51e0_0072_5001_8000_0000_0000_0000 | day)
}

/// Check the plan's revision and move it by one, creating the plan's row on
/// its first write; returns the plan as it was before.
async fn bump_night_plan(
    conn: &mut SqliteConnection,
    night: Date,
    expected: Revision,
) -> Result<PlanRecord> {
    let current = load_night_plan(conn, night).await?;
    if current.revision != expected {
        return Err(conflict(night_plan_id(night), current.revision));
    }
    sqlx::query(
        "INSERT INTO night_plans (night, revision, updated_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT (night) DO UPDATE SET revision = excluded.revision, \
         updated_at = excluded.updated_at",
    )
    .bind(night_text(night)?)
    .bind(db_revision(current.revision + 1)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(current)
}

async fn load_night_plan(conn: &mut SqliteConnection, night: Date) -> Result<PlanRecord> {
    let header = load_plan_header(conn, night).await?;
    load_plan_targets(conn, header).await
}

// The sites and the default site in one read transaction, so a default set
// to a site created between the two reads cannot name a site the list lacks.
// `between` runs after the sites are read; production passes a no-op.
async fn read_sites<F, Fut>(conn: &mut SqliteConnection, between: F) -> Result<PlanningSites>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("{SITE_SQL} ORDER BY name, id")))
        .fetch_all(&mut *tx)
        .await?;
    let sites = rows.iter().map(site_row).collect::<Result<Vec<_>>>()?;
    between().await;
    let settings = load_settings(&mut tx).await?;
    tx.commit().await?;
    Ok(PlanningSites {
        sites,
        default_site_id: settings.default_site_id,
        settings_revision: settings.revision,
    })
}

// A night's plan revision and Targets in one read transaction, so a write
// that commits between the two reads cannot show a plan that never existed.
// `between` runs after the revision is read; production passes a no-op.
async fn read_night_plan<F, Fut>(
    conn: &mut SqliteConnection,
    night: Date,
    between: F,
) -> Result<PlanRecord>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let header = load_plan_header(&mut tx, night).await?;
    between().await;
    let plan = load_plan_targets(&mut tx, header).await?;
    tx.commit().await?;
    Ok(plan)
}

/// A night's plan without its Targets: revision 0 when none was written.
async fn load_plan_header(conn: &mut SqliteConnection, night: Date) -> Result<PlanRecord> {
    let row = sqlx::query("SELECT revision, updated_at FROM night_plans WHERE night = ?1")
        .bind(night_text(night)?)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(row) = row else {
        return Ok(PlanRecord { night, targets: Vec::new(), revision: 0, updated_at: None });
    };
    Ok(PlanRecord {
        night,
        targets: Vec::new(),
        revision: revision(row.try_get("revision")?)?,
        updated_at: Some(row.try_get("updated_at")?),
    })
}

/// Fill a written plan's Targets, in schedule order; an unwritten plan has none.
async fn load_plan_targets(conn: &mut SqliteConnection, plan: PlanRecord) -> Result<PlanRecord> {
    if plan.revision == 0 {
        return Ok(plan);
    }
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT target_id FROM night_plan_targets WHERE night = ?1 ORDER BY position",
    )
    .bind(night_text(plan.night)?)
    .fetch_all(&mut *conn)
    .await?;
    let targets = ids.iter().map(|id| parse_uuid(id)).collect::<Result<_>>()?;
    Ok(PlanRecord { targets, ..plan })
}

async fn load_subscription(
    conn: &mut SqliteConnection,
    target: Uuid,
) -> Result<ReminderSubscription> {
    let row =
        sqlx::query(sqlx::AssertSqlSafe(format!("{SUBSCRIPTION_SQL} WHERE s.target_id = ?1")))
            .bind(target.to_string())
            .fetch_one(&mut *conn)
            .await?;
    subscription_row(&row)
}

fn site_row(row: &SqliteRow) -> Result<ObservingSite> {
    Ok(ObservingSite {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        latitude_deg: row.try_get("latitude_deg")?,
        longitude_deg: row.try_get("longitude_deg")?,
        elevation_m: row.try_get("elevation_m")?,
        time_zone: row.try_get("time_zone")?,
        obstruction_floor_deg: row.try_get("obstruction_floor_deg")?,
        revision: revision(row.try_get("revision")?)?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn subscription_row(row: &SqliteRow) -> Result<ReminderSubscription> {
    let state: SubscriptionState = parse_label(&row.try_get::<String, _>("state")?)?;
    let block_reason: Option<BlockReason> = row
        .try_get::<Option<String>, _>("block_reason")?
        .as_deref()
        .map(parse_label)
        .transpose()?;
    let lead: i64 = row.try_get("lead_minutes")?;
    Ok(ReminderSubscription {
        target_id: parse_uuid(&row.try_get::<String, _>("target_id")?)?,
        site_id: parse_uuid(&row.try_get::<String, _>("site_id")?)?,
        site_name: row.try_get("site_name")?,
        site_revision: revision(row.try_get("site_revision")?)?,
        settings_revision: revision(row.try_get("settings_revision")?)?,
        criteria: from_json(&row.try_get::<String, _>("criteria")?)?,
        lead_minutes: u32::try_from(lead)
            .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt lead time {lead}")))?,
        state,
        block_reason,
        actions: match (state, block_reason) {
            (SubscriptionState::Blocked, Some(reason)) => reason.actions(),
            _ => Vec::new(),
        },
        revision: revision(row.try_get("revision")?)?,
        activated_at: row.try_get("activated_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn delivery_row(row: &SqliteRow) -> Result<ReminderDelivery> {
    let target_id = parse_uuid(&row.try_get::<String, _>("target_id")?)?;
    let site_id = parse_uuid(&row.try_get::<String, _>("site_id")?)?;
    let window_start_utc = parse_utc(&row.try_get::<String, _>("window_start_utc")?)?;
    let reason: Option<String> = row.try_get("reason")?;
    let (state, reason) = match parse_label(&row.try_get::<String, _>("state")?)? {
        DeliveryState::Failed if reason.as_deref() == Some(MISSED_WHILE_CLOSED) => {
            (DeliveryState::Missed, None)
        }
        state => (state, reason),
    };
    Ok(ReminderDelivery {
        window_key: WindowKey::new(target_id, site_id, window_start_utc)
            .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?,
        target_id,
        site_id,
        site_name: row.try_get("site_name")?,
        window_start_utc,
        window_end_utc: parse_utc(&row.try_get::<String, _>("window_end_utc")?)?,
        night: parse_night(&row.try_get::<String, _>("night")?)?,
        due_at: parse_utc(&row.try_get::<String, _>("due_at")?)?,
        state,
        reason,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// The snake-case wire label of a shared-model enum.
fn label<T: Serialize>(value: T) -> Result<String> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(text)) => Ok(text),
        _ => Err(LibraryError::PersistenceFailure("enum without a text label".into())),
    }
}

fn parse_label<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(text.into())).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt label {text:?}: {error}"))
    })
}

fn utc_text(at: OffsetDateTime) -> Result<String> {
    at.to_offset(UtcOffset::UTC)
        .format(&Rfc3339)
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))
}

fn parse_utc(text: &str) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(text, &Rfc3339).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt instant {text:?}: {error}"))
    })
}

const NIGHT_FORMAT: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

fn night_text(night: Date) -> Result<String> {
    night.format(NIGHT_FORMAT).map_err(|error| LibraryError::PersistenceFailure(error.to_string()))
}

fn parse_night(text: &str) -> Result<Date> {
    Date::parse(text, NIGHT_FORMAT).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt night {text:?}: {error}"))
    })
}

#[cfg(test)]
mod tests {
    use platevault_model::{Darkness, MoonCriterion, Provenance, SkyCoordinates, TargetCandidate};
    use time::macros::{date, datetime};

    use super::*;

    fn site_input(name: String) -> SiteInput {
        SiteInput {
            name,
            latitude_deg: 52.09,
            longitude_deg: 5.12,
            elevation_m: Some(5.0),
            time_zone: "Europe/Amsterdam".into(),
            obstruction_floor_deg: None,
        }
    }

    fn candidate() -> TargetCandidate {
        TargetCandidate {
            id: Uuid::new_v4(),
            designation: "NGC 7000".into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: "nebula".into(),
            coordinates: Some(SkyCoordinates {
                ra_deg: 314.75,
                dec_deg: 44.33,
                frame: "icrs".into(),
            }),
            provenance: Provenance::User,
            provider_id: None,
            angular_size: None,
            catalogues: Vec::new(),
        }
    }

    #[tokio::test]
    async fn a_full_disk_fails_planning_writes_with_nothing_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite");
        let catalog = Catalog::open(&path).await.unwrap();
        let target = catalog.save_target(&candidate(), None).await.unwrap();
        let site =
            catalog.save_site(None, None, &site_input("Backyard".into())).await.unwrap().site;
        catalog.set_default_site(Some(site.id), 0).await.unwrap();
        let write = SubscriptionWrite {
            target_id: target.candidate.id,
            site_id: site.id,
            site_revision: 1,
            settings_revision: 1,
            criteria: PlanCriteria {
                min_altitude_deg: 30.0,
                darkness: Darkness::Astronomical,
                moon: MoonCriterion::None,
                min_duration_minutes: 60,
            },
            lead_minutes: 60,
            expected: None,
            state: SubscriptionState::Enabled,
            block_reason: None,
        };
        catalog.put_reminder_subscription(&write).await.unwrap();
        catalog.limit_writer_pages_for_test().await.unwrap();

        let large = site_input(format!("Backyard {}", "x".repeat(64 * 1024)));
        let error = catalog.save_site(None, None, &large).await.unwrap_err();
        assert_eq!(error.code().as_str(), "persistence_failure", "{error}");
        // The failed write leaves the writer to be replaced by a fresh connection
        // without the per-connection page limit; the disk is still full.
        catalog.limit_writer_pages_for_test().await.unwrap();

        // Claims fill the free space of existing pages first; the first claim
        // that needs a new page fails and stores nothing.
        let mut claimed = Vec::new();
        let failed = loop {
            let start = datetime!(2026-10-20 20:00 UTC)
                + time::Duration::days(claimed.len().try_into().unwrap());
            let claim = DeliveryClaim {
                key: WindowKey::new(target.candidate.id, site.id, start).unwrap(),
                window_end_utc: start + time::Duration::hours(2),
                night: date!(2026 - 10 - 20),
                due_at: start - time::Duration::hours(1),
            };
            match catalog.claim_reminder_delivery(&claim).await {
                Ok(true) => claimed.push(claim.key),
                Ok(false) => panic!("a fresh identity was refused"),
                Err(error) => {
                    assert_eq!(error.code().as_str(), "persistence_failure", "{error}");
                    break claim.key;
                }
            }
            assert!(claimed.len() < 100_000, "the page limit never applied");
        };
        catalog.close().await.unwrap();

        let reopened = Catalog::open(&path).await.unwrap();
        let sites = reopened.list_sites().await.unwrap();
        assert_eq!(sites.sites, [site]);
        let deliveries = reopened.reminder_deliveries(0, 0).await.unwrap();
        let mut keys: Vec<WindowKey> = deliveries.iter().map(|row| row.window_key).collect();
        keys.reverse();
        assert_eq!(keys, claimed);
        assert!(deliveries.iter().all(|row| row.window_key != failed));
        assert!(deliveries.iter().all(|row| row.state == DeliveryState::Uncertain));
    }

    /// A reader racing a clear on the writer's connection sees the plan
    /// before the clear, revision 1 with its Target, or after it, revision 2
    /// and empty; never revision 1 and empty, a plan that never existed.
    #[tokio::test]
    async fn a_night_plan_reads_its_revision_and_targets_from_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let night = date!(2026 - 10 - 24);
        let target = catalog.save_target(&candidate(), None).await.unwrap().candidate.id;
        let planned = catalog.set_night_planned(target, night, true, 0).await.unwrap();
        assert_eq!((planned.revision, planned.targets.clone()), (1, vec![target]));

        let mut conn = catalog.reader().await.unwrap();
        let read = read_night_plan(&mut conn, night, || async {
            let cleared = catalog.delete_night_plan(night, 1).await.unwrap();
            assert_eq!((cleared.revision, cleared.targets), (2, Vec::new()));
        })
        .await
        .unwrap();
        drop(conn);
        assert!(
            matches!((read.revision, read.targets.as_slice()), (1, [t]) if *t == target)
                || (read.revision == 2 && read.targets.is_empty()),
            "read a plan that never existed: {read:?}"
        );
        // An empty written plan stays distinct from an absent one.
        let cleared = catalog.night_plan(night).await.unwrap();
        assert_eq!((cleared.revision, cleared.targets.len()), (2, 0));
        assert!(cleared.updated_at.is_some());
        let absent = catalog.night_plan(date!(2026 - 10 - 25)).await.unwrap();
        assert_eq!((absent.revision, absent.updated_at), (0, None));
        catalog.close().await.unwrap();
    }

    /// Home's calendar reads its site and its plans from one snapshot: a
    /// default switched from A to B, then T added to a night, both committed
    /// between the reads, must not show (A, [T]), a pair no commit had.
    #[tokio::test]
    async fn the_calendar_reads_its_default_site_and_plans_from_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let night = date!(2026 - 10 - 24);
        let a = catalog.save_site(None, None, &site_input("A".into())).await.unwrap().site;
        let b = catalog.save_site(None, None, &site_input("B".into())).await.unwrap().site;
        catalog.set_default_site(Some(a.id), 0).await.unwrap();
        let target = catalog.save_target(&candidate(), None).await.unwrap().candidate.id;

        let mut conn = catalog.reader().await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        let read = calendar_inputs_in(&mut tx, night, night, || async {
            catalog.set_default_site(Some(b.id), 1).await.unwrap();
            catalog.set_night_planned(target, night, true, 0).await.unwrap();
        })
        .await
        .unwrap();
        tx.commit().await.unwrap();
        drop(conn);
        let site = read.site.as_ref().map(|site| site.id);
        let planning = read.planning.expect("a site and criteria read the plans");
        let targets = planning.planned.get(&night).cloned().unwrap_or_default();
        assert_ne!((site, targets.clone()), (Some(a.id), vec![target]), "no commit had this pair");
        assert_eq!((site, targets), (Some(a.id), Vec::new()), "the snapshot before both writes");

        let after = catalog.calendar_inputs(night, night).await.unwrap();
        assert_eq!(after.site.map(|site| site.id), Some(b.id));
        assert_eq!(after.planning.unwrap().planned.get(&night), Some(&vec![target]));
        assert_eq!(catalog.default_site().await.unwrap().map(|site| site.id), Some(b.id));
        catalog.close().await.unwrap();
    }

    /// Without a default site the calendar reads no plans. With one, its Moon
    /// curves are the saved library row's (D-W175, astro_plan-9vpwc): an
    /// unreadable workflow settings row is never read. The library criteria
    /// are seeded at creation, so a default site is all the plan reads wait
    /// for.
    #[tokio::test]
    async fn the_calendar_skips_the_plan_reads_without_a_site() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite");
        let catalog = Catalog::open(&path).await.unwrap();
        let night = date!(2026 - 10 - 24);
        let options = sqlx::sqlite::SqliteConnectOptions::new().filename(&path);
        let mut raw = SqliteConnection::connect_with(&options).await.unwrap();
        sqlx::query(
            "INSERT INTO workflow_settings (id, settings, revision, updated_at) \
             VALUES (1, 'not json', 1, '2026-10-24T00:00:00Z')",
        )
        .execute(&mut raw)
        .await
        .unwrap();
        raw.close().await.unwrap();
        let mut conn = catalog.reader().await.unwrap();
        let read = calendar_inputs_in(&mut conn, night, night, || async {}).await.unwrap();
        assert!(read.site.is_none() && read.planning.is_none());
        let site = catalog.save_site(None, None, &site_input("A".into())).await.unwrap().site;
        catalog.set_default_site(Some(site.id), 0).await.unwrap();
        let read = calendar_inputs_in(&mut conn, night, night, || async {}).await.unwrap();
        let library = crate::plan_criteria::read_library(&mut conn).await.unwrap();
        assert_eq!(read.planning.unwrap().moon_avoidance, library.criteria.moon);
        drop(conn);
        catalog.close().await.unwrap();
    }

    /// The site list and the default site come from one snapshot: a default
    /// set to a site created between the two reads must not name a site the
    /// list lacks.
    #[tokio::test]
    async fn the_site_list_and_default_site_come_from_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        catalog.save_site(None, None, &site_input("Backyard".into())).await.unwrap();

        let mut conn = catalog.reader().await.unwrap();
        let listed = read_sites(&mut conn, || async {
            let site =
                catalog.save_site(None, None, &site_input("Field".into())).await.unwrap().site;
            catalog.set_default_site(Some(site.id), 0).await.unwrap();
        })
        .await
        .unwrap();
        drop(conn);
        assert!(
            listed.default_site_id.is_none_or(|id| listed.sites.iter().any(|site| site.id == id)),
            "the default names a site the list lacks: {listed:?}"
        );
        assert_eq!(
            (listed.sites.len(), listed.default_site_id, listed.settings_revision),
            (1, None, 0)
        );
        catalog.close().await.unwrap();
    }
}

/// Test hook: fail the next reads of one site, or the next missed records of
/// one window, as a catalog that cannot be read or written does.
#[cfg(feature = "test-counters")]
mod failing_site_reads {
    use std::collections::HashMap;
    use std::sync::{Mutex, PoisonError};

    use platevault_model::LibraryError;
    use uuid::Uuid;

    use platevault_model::WindowKey;

    static FAILING: Mutex<Option<HashMap<Uuid, u32>>> = Mutex::new(None);
    static FAILING_MISSED: Mutex<Option<HashMap<WindowKey, u32>>> = Mutex::new(None);

    pub(super) fn arm_missed(key: WindowKey, writes: u32) {
        FAILING_MISSED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_default()
            .insert(key, writes);
    }

    pub(super) fn take_missed(key: WindowKey) -> Result<(), LibraryError> {
        let mut failing = FAILING_MISSED.lock().unwrap_or_else(PoisonError::into_inner);
        match failing.as_mut().and_then(|failing| failing.get_mut(&key)) {
            Some(left) if *left > 0 => {
                *left -= 1;
                Err(LibraryError::PersistenceFailure(format!("{key:?} cannot be recorded (test)")))
            }
            _ => Ok(()),
        }
    }

    pub(super) fn arm(site: Uuid, reads: u32) {
        FAILING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_default()
            .insert(site, reads);
    }

    pub(super) fn take(site: Uuid) -> Result<(), LibraryError> {
        let failed = {
            let mut failing = FAILING.lock().unwrap_or_else(PoisonError::into_inner);
            match failing.as_mut().and_then(|failing| failing.get_mut(&site)) {
                Some(left) if *left > 0 => {
                    *left -= 1;
                    true
                }
                _ => false,
            }
        };
        if !failed {
            return Ok(());
        }
        Err(LibraryError::PersistenceFailure(format!("site {site} cannot be read (test)")))
    }
}

#[cfg(feature = "test-counters")]
impl Catalog {
    /// Fail the next `reads` reads of site `id` with `PersistenceFailure`.
    pub fn fail_site_reads_for_test(id: Uuid, reads: u32) {
        failing_site_reads::arm(id, reads);
    }

    /// Fail the next `writes` missed records of window `key` with
    /// `PersistenceFailure`.
    pub fn fail_missed_records_for_test(key: WindowKey, writes: u32) {
        failing_site_reads::arm_missed(key, writes);
    }

    /// Stamp `target_id`'s subscription as activated at `at`, as an earlier
    /// activation would have.
    ///
    /// # Errors
    /// `PersistenceFailure` when the write cannot be committed.
    pub async fn set_subscription_activated_for_test(
        &self,
        target_id: Uuid,
        at: OffsetDateTime,
    ) -> Result<()> {
        let at = utc_text(at)?;
        write_txn!(self, |conn| {
            sqlx::query("UPDATE reminder_subscriptions SET activated_at = ?2 WHERE target_id = ?1")
                .bind(target_id.to_string())
                .bind(&at)
                .execute(&mut *conn)
                .await?;
        });
        Ok(())
    }
}
