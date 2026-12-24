// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Whether the recorded library criteria are present but not valid, so
    /// Home can name `CriteriaUnreadable` instead of failing as a whole; a
    /// save of the library criteria at the row's revision replaces the row.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a row whose
    /// revision is not valid.
    pub async fn library_criteria_corrupt(&self) -> Result<bool> {
        let mut conn = self.reader().await?;
        Ok(matches!(
            plan_criteria::library_row(&mut conn).await?,
            plan_criteria::LibraryRow::Invalid { .. }
        ))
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

    /// The saved plan; empty at revision 0 when none was written.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn plan(&self) -> Result<PlanRecord> {
        let mut conn = self.reader().await?;
        read_plan(&mut conn, || async {}).await
    }

    /// Add a saved Target to the plan, after its other Targets, or remove it,
    /// at the expected plan revision. Adding a Target already in the plan, or
    /// removing one not in it, keeps the order and still moves the revision.
    /// The Target record and its decision revision stay unchanged.
    ///
    /// # Errors
    /// `NotFound` for an unknown Target; `Conflict` naming [`plan_id`] with
    /// the current plan revision for a stale one.
    pub async fn set_planned(
        &self,
        target: Uuid,
        planned: bool,
        expected: Revision,
    ) -> Result<PlanRecord> {
        let plan = write_txn!(self, |conn| {
            load_target(conn, target).await?;
            let current = bump_plan(conn, expected).await?;
            if !planned {
                sqlx::query("DELETE FROM target_plan_members WHERE target_id = ?1")
                    .bind(target.to_string())
                    .execute(&mut *conn)
                    .await?;
            } else if !current.targets.contains(&target) {
                sqlx::query(
                    "INSERT INTO target_plan_members (target_id, position) VALUES (?1, \
                     (SELECT COALESCE(MAX(position) + 1, 0) FROM target_plan_members))",
                )
                .bind(target.to_string())
                .execute(&mut *conn)
                .await?;
            }
            load_plan(conn).await?
        });
        Ok(plan)
    }

    /// Clear the plan at the expected plan revision. The plan keeps its moved
    /// revision, so no revision is reused.
    ///
    /// # Errors
    /// `Conflict` naming [`plan_id`] with the current plan revision for a
    /// stale one.
    pub async fn delete_plan(&self, expected: Revision) -> Result<PlanRecord> {
        let plan = write_txn!(self, |conn| {
            bump_plan(conn, expected).await?;
            sqlx::query("DELETE FROM target_plan_members").execute(&mut *conn).await?;
            load_plan(conn).await?
        });
        Ok(plan)
    }

    /// The planned Targets for each night from `first` to `last`, inclusive:
    /// the plan is the same on every night (PLAN-TGT-FR-18), in schedule
    /// order; nothing is returned while the plan is empty.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read or a stored
    /// Target id is corrupt.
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
        validate_lead_minutes(write.lead_minutes)?;
        write.criteria.validate().map_err(|error| error.within_field("criteria"))?;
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
            // The reviewed criteria must still be current at the write: a save
            // during the permission prompt advances a revision.
            if let Some(reviewed) = write.reviewed {
                let current = plan_criteria::library_revision(conn).await?;
                if current != reviewed.library_revision {
                    return Err(conflict(plan_criteria::LIBRARY_CRITERIA_ID, current));
                }
                if let Some((project, expected)) = reviewed.project {
                    let current = plan_criteria::override_revision(conn, project).await?;
                    if current != expected {
                        return Err(conflict(project, current));
                    }
                }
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
            .bind(
                write
                    .criteria
                    .to_stored()
                    .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?,
            )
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
