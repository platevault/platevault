// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Planning records (spec 072): saved sites, the default site, night plans,
//! reminder subscriptions and delivery identities, as Tier 1 decisions on the
//! catalog's single serialized writer. Every write is one `BEGIN IMMEDIATE`
//! transaction that checks its expected revisions and every referenced record,
//! and changes only the planning tables. A default-site change or a site edit
//! moves the affected subscriptions to `needs_reconfirmation` in the same
//! transaction. Windows and upcoming reminders are never stored here.

use platevault_model::registry::sky_darkness::ASSUMED_BORTLE_CLASS;
use platevault_model::{
    bortle_class_value, effective_sqm, validate_lead_minutes, ActivityChange, ActivityOperation,
    ActivitySubject, BlockReason, DefaultSiteSaved, DeliveryState, LibraryError,
    LibraryPlanCriteria, MoonAvoidance, ObservingSite, PlanRecord, PlanningSettings, PlanningSites,
    ReminderCriteria, ReminderDelivery, ReminderLeadTime, ReminderSubscription, Revision,
    SiteInput, SiteRemoved, SiteSaved, SubscriptionState, WindowKey, DEFAULT_REMINDER_LEAD_MINUTES,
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
    conflict, db_revision, load_target, next_revision, now, parse_uuid, plan_criteria, revision,
    Catalog, Result, MAX_PAGE,
};
use crate::plan_criteria::read_library;

mod loaders;
pub use loaders::*;
mod reminders;

/// The identity a Conflict on the planning settings names.
pub const PLANNING_SETTINGS_ID: Uuid = Uuid::from_u128(0x7a3c_51e0_0072_5000_8000_0000_0000_0001);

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
    pub criteria: ReminderCriteria,
    pub lead_minutes: u32,
    /// The current subscription revision; `None` when none exists yet.
    pub expected: Option<Revision>,
    /// `Enabled`, or `Blocked` with its reason.
    pub state: SubscriptionState,
    pub block_reason: Option<BlockReason>,
    /// The criteria revisions the user reviewed, checked inside the write's
    /// transaction; `None` skips the check (a write with no reviewed
    /// criteria).
    pub reviewed: Option<ReviewedCriteria>,
}

/// The criteria revisions an activation was reviewed under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReviewedCriteria {
    pub library_revision: Revision,
    /// The Project and its override revision when the criteria were the
    /// Project's effective ones.
    pub project: Option<(Uuid, Revision)>,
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
/// the Moon avoidance and the plan's Targets for each night over the range.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarInputs {
    /// The default site's row; none when no default is set.
    pub site: Option<ObservingSite>,
    pub criteria: LibraryPlanCriteria,
    /// Read only with a default site and criteria, which computing a night
    /// needs; none otherwise, so an unreadable setting cannot hide which of
    /// the two is missing.
    pub planning: Option<CalendarPlanning>,
}

/// What the calendar's nights are computed with beyond the site and criteria.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarPlanning {
    pub moon_avoidance: MoonAvoidance,
    /// The plan's Targets in schedule order, repeated for each night of the
    /// range; no night is listed while the plan is empty.
    pub planned: BTreeMap<Date, Vec<Uuid>>,
}

/// What the notification adapter answered for a claimed identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeliveryOutcome {
    Submitted,
    Failed { reason: String },
}

const SITE_SQL: &str = "SELECT id, name, latitude_deg, longitude_deg, elevation_m, time_zone, \
                        obstruction_floor_deg, bortle_class, sqm_override, revision, created_at, \
                        updated_at FROM observing_sites";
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
                 time_zone, obstruction_floor_deg, bortle_class, sqm_override, revision, created_at, \
                 updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, COALESCE(?7, 0), ?10, ?12, ?8, ?9, ?9) \
                 ON CONFLICT (id) DO UPDATE SET name = excluded.name, \
                 latitude_deg = excluded.latitude_deg, longitude_deg = excluded.longitude_deg, \
                 elevation_m = excluded.elevation_m, time_zone = excluded.time_zone, \
                 obstruction_floor_deg = COALESCE(?7, observing_sites.obstruction_floor_deg), \
                 bortle_class = CASE WHEN ?11 THEN ?10 ELSE observing_sites.bortle_class END, \
                 sqm_override = CASE WHEN ?13 THEN ?12 ELSE observing_sites.sqm_override END, \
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
            .bind(input.bortle_class.flatten().and_then(bortle_class_value))
            .bind(input.bortle_class.is_some())
            .bind(input.sqm_override.flatten())
            .bind(input.sqm_override.is_some())
            .execute(&mut *conn)
            .await?;
                // The first saved site becomes the default in this write, so no
                // subscription can name another site yet and nothing reconfirms.
                if current.is_none() {
                    let settings = load_settings(conn).await?;
                    if settings.default_site_id.is_none() {
                        sqlx::query(
                            "INSERT INTO planning_settings (id, default_site_id, revision, \
                             updated_at) VALUES (1, ?1, ?2, ?3) ON CONFLICT (id) DO UPDATE SET \
                             default_site_id = excluded.default_site_id, \
                             revision = excluded.revision, updated_at = excluded.updated_at",
                        )
                        .bind(id.to_string())
                        .bind(db_revision(settings.revision + 1)?)
                        .bind(&at)
                        .execute(&mut *conn)
                        .await?;
                    }
                }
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
}
#[cfg(test)]
mod tests;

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
