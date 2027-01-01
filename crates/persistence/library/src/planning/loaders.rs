// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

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

pub(super) async fn reconfirm(
    conn: &mut SqliteConnection,
    scope: Reconfirm,
    at: &str,
) -> Result<Vec<Uuid>> {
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
    site_row(&row, assumed_bortle_class(conn).await?)
}

/// The default site's row; none when no default is set. Call it inside a
/// read transaction so the default and its row come from one snapshot.
pub async fn load_default_site(conn: &mut SqliteConnection) -> Result<Option<ObservingSite>> {
    match load_settings(conn).await?.default_site_id {
        Some(id) => load_site(conn, id).await.map(Some),
        None => Ok(None),
    }
}

/// The plan's Targets repeated for each night from `first` to `last`; no
/// night is listed while the plan is empty.
pub async fn load_planned_targets(
    conn: &mut SqliteConnection,
    first: Date,
    last: Date,
) -> Result<BTreeMap<Date, Vec<Uuid>>> {
    let targets = load_plan(conn).await?.targets;
    let mut planned = BTreeMap::new();
    if targets.is_empty() {
        return Ok(planned);
    }
    let mut night = first;
    while night <= last {
        planned.insert(night, targets.clone());
        let Some(next) = night.next_day() else { break };
        night = next;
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
    let criteria = read_library(conn).await?;
    let planning = if site.is_some() {
        let moon_avoidance = criteria.criteria.moon;
        let planned = load_planned_targets(conn, first, last).await?;
        Some(CalendarPlanning { moon_avoidance, planned })
    } else {
        None
    };
    Ok(CalendarInputs { site, criteria, planning })
}

pub async fn load_settings(conn: &mut SqliteConnection) -> Result<PlanningSettings> {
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

// Store `lead_minutes` over revision `expected`, returning the lead time it
// replaced and the new record.
pub(super) async fn write_lead_time(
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

pub async fn load_lead_time(conn: &mut SqliteConnection) -> Result<ReminderLeadTime> {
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

/// The identity a Conflict on the plan names.
#[must_use]
pub const fn plan_id() -> Uuid {
    Uuid::from_u128(0x7a3c_51e0_0072_5001_8000_0000_0000_0001)
}

/// Check the plan's revision and move it by one, creating the plan's row on
/// its first write; returns the plan as it was before.
pub(super) async fn bump_plan(
    conn: &mut SqliteConnection,
    expected: Revision,
) -> Result<PlanRecord> {
    let current = load_plan(conn).await?;
    if current.revision != expected {
        return Err(conflict(plan_id(), current.revision));
    }
    sqlx::query(
        "INSERT INTO target_plan (id, revision, updated_at) VALUES (1, ?1, ?2) \
         ON CONFLICT (id) DO UPDATE SET revision = excluded.revision, \
         updated_at = excluded.updated_at",
    )
    .bind(db_revision(current.revision + 1)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(current)
}

pub(super) async fn load_plan(conn: &mut SqliteConnection) -> Result<PlanRecord> {
    let header = load_plan_header(conn).await?;
    load_plan_targets(conn, header).await
}

// The sites and the default site in one read transaction, so a default set
// to a site created between the two reads cannot name a site the list lacks.
// `between` runs after the sites are read; production passes a no-op.
pub(super) async fn read_sites<F, Fut>(
    conn: &mut SqliteConnection,
    between: F,
) -> Result<PlanningSites>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("{SITE_SQL} ORDER BY name, id")))
        .fetch_all(&mut *tx)
        .await?;
    let assumed = assumed_bortle_class(&mut tx).await?;
    let sites = rows.iter().map(|row| site_row(row, assumed)).collect::<Result<Vec<_>>>()?;
    between().await;
    let settings = load_settings(&mut tx).await?;
    tx.commit().await?;
    Ok(PlanningSites {
        sites,
        default_site_id: settings.default_site_id,
        settings_revision: settings.revision,
    })
}

// The plan's revision and Targets in one read transaction, so a write
// that commits between the two reads cannot show a plan that never existed.
// `between` runs after the revision is read; production passes a no-op.
pub(super) async fn read_plan<F, Fut>(conn: &mut SqliteConnection, between: F) -> Result<PlanRecord>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let header = load_plan_header(&mut tx).await?;
    between().await;
    let plan = load_plan_targets(&mut tx, header).await?;
    tx.commit().await?;
    Ok(plan)
}
/// The plan without its Targets: revision 0 when none was written.
pub(super) async fn load_plan_header(conn: &mut SqliteConnection) -> Result<PlanRecord> {
    let row = sqlx::query("SELECT revision, updated_at FROM target_plan WHERE id = 1")
        .fetch_optional(&mut *conn)
        .await?;
    let Some(row) = row else {
        return Ok(PlanRecord { targets: Vec::new(), revision: 0, updated_at: None });
    };
    Ok(PlanRecord {
        targets: Vec::new(),
        revision: revision(row.try_get("revision")?)?,
        updated_at: Some(row.try_get("updated_at")?),
    })
}
/// Fill a written plan's Targets, in schedule order; an unwritten plan has none.
pub(super) async fn load_plan_targets(
    conn: &mut SqliteConnection,
    plan: PlanRecord,
) -> Result<PlanRecord> {
    if plan.revision == 0 {
        return Ok(plan);
    }
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT target_id FROM target_plan_members ORDER BY position")
            .fetch_all(&mut *conn)
            .await?;
    let targets = ids.iter().map(|id| parse_uuid(id)).collect::<Result<_>>()?;
    Ok(PlanRecord { targets, ..plan })
}

pub(super) async fn load_subscription(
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

/// The library's `assumedBortleClass` (spec 063 FR-044b): the class a site with
/// neither a class nor an SQM override reads under.
async fn assumed_bortle_class(conn: &mut SqliteConnection) -> Result<u8> {
    Ok(crate::moon_settings::read_library_moon(conn).await?.settings.assumed_bortle_class)
}

pub(super) fn site_row(row: &SqliteRow, assumed_bortle_class: u8) -> Result<ObservingSite> {
    let bortle_class = row.try_get::<Option<u8>, _>("bortle_class")?;
    let sqm_override = row.try_get::<Option<f64>, _>("sqm_override")?;
    let (effective_sqm, sqm_source) =
        effective_sqm(bortle_class, sqm_override, assumed_bortle_class);
    Ok(ObservingSite {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        latitude_deg: row.try_get("latitude_deg")?,
        longitude_deg: row.try_get("longitude_deg")?,
        elevation_m: row.try_get("elevation_m")?,
        time_zone: row.try_get("time_zone")?,
        obstruction_floor_deg: row.try_get("obstruction_floor_deg")?,
        bortle_class,
        sqm_override,
        effective_sqm,
        sqm_source,
        revision: revision(row.try_get("revision")?)?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub(super) fn subscription_row(row: &SqliteRow) -> Result<ReminderSubscription> {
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
        criteria: ReminderCriteria::from_stored(&row.try_get::<String, _>("criteria")?).map_err(
            |error| LibraryError::PersistenceFailure(format!("corrupt reminder criteria: {error}")),
        )?,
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

pub(super) fn delivery_row(row: &SqliteRow) -> Result<ReminderDelivery> {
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
pub(super) fn label<T: Serialize>(value: T) -> Result<String> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(text)) => Ok(text),
        _ => Err(LibraryError::PersistenceFailure("enum without a text label".into())),
    }
}

pub(super) fn parse_label<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(text.into())).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt label {text:?}: {error}"))
    })
}

pub(super) fn utc_text(at: OffsetDateTime) -> Result<String> {
    at.to_offset(UtcOffset::UTC)
        .format(&Rfc3339)
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))
}

pub(super) fn parse_utc(text: &str) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(text, &Rfc3339).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt instant {text:?}: {error}"))
    })
}

pub(super) const NIGHT_FORMAT: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

pub(super) fn night_text(night: Date) -> Result<String> {
    night.format(NIGHT_FORMAT).map_err(|error| LibraryError::PersistenceFailure(error.to_string()))
}

pub(super) fn parse_night(text: &str) -> Result<Date> {
    Date::parse(text, NIGHT_FORMAT).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt night {text:?}: {error}"))
    })
}
