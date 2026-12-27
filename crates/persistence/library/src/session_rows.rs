// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Session rows: insert, lineage, members, loading and availability.

#[allow(clippy::wildcard_imports)]
use super::*;

pub async fn insert_session(
    conn: &mut SqliteConnection,
    id: Uuid,
    candidate: &SessionCandidate,
    grouping_revision: Revision,
    created_at: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO sessions (id, capture_key, grouping_revision, decision_revision, \
         provisional, date_basis, framing, created_at) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7)",
    )
    .bind(id.to_string())
    .bind(candidate.key.0.as_str())
    .bind(db_revision(grouping_revision)?)
    .bind(to_json(&candidate.provisional)?)
    .bind(candidate.date_basis.as_deref())
    .bind(candidate.framing.as_ref().map(to_json).transpose()?)
    .bind(created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn attach_members(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    members: &BTreeSet<Uuid>,
) -> Result<()> {
    for asset in members {
        sqlx::query("INSERT OR IGNORE INTO session_members (session_id, asset_id) VALUES (?1, ?2)")
            .bind(session_id.to_string())
            .bind(asset.to_string())
            .execute(&mut *conn)
            .await?;
        sqlx::query("UPDATE assets SET session_id = ?1 WHERE id = ?2")
            .bind(session_id.to_string())
            .bind(asset.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub async fn insert_lineage(
    conn: &mut SqliteConnection,
    lineage: &SessionLineage,
    cause: Cause,
    created_at: &str,
) -> Result<()> {
    let lineage_id: i64 = sqlx::query_scalar(
        "INSERT INTO session_lineage (correction_id, cause, grouping_revision, predecessors, \
         successors, moved_assets, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING id",
    )
    .bind(lineage.correction_id.to_string())
    .bind(cause.label())
    .bind(db_revision(lineage.grouping_revision)?)
    .bind(to_json(&lineage.predecessors)?)
    .bind(to_json(&lineage.successors)?)
    .bind(to_json(&lineage.moved_assets)?)
    .bind(created_at)
    .fetch_one(&mut *conn)
    .await?;
    let roles = [("predecessor", &lineage.predecessors), ("successor", &lineage.successors)];
    for (role, ids) in roles {
        for id in ids {
            sqlx::query(
                "INSERT INTO lineage_sessions (lineage_id, session_id, role) VALUES (?1, ?2, ?3)",
            )
            .bind(lineage_id)
            .bind(id.to_string())
            .bind(role)
            .execute(&mut *conn)
            .await?;
        }
    }
    for id in &lineage.predecessors {
        sqlx::query("UPDATE sessions SET superseded_by = ?1 WHERE id = ?2")
            .bind(lineage_id)
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub async fn current_session_of(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
) -> Result<HashMap<Uuid, Uuid>> {
    let rows = sqlx::query(
        "SELECT id, session_id FROM assets WHERE session_id IS NOT NULL \
         AND id IN (SELECT value FROM json_each(?1))",
    )
    .bind(json_ids(ids)?)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                parse_uuid(&row.try_get::<String, _>("id")?)?,
                parse_uuid(&row.try_get::<String, _>("session_id")?)?,
            ))
        })
        .collect()
}

/// Current sessions with this capture key that can still absorb new assets. A
/// session whose assets all belong to Retired locations never does: re-registered
/// copies of a retired folder form new sessions from their own evidence and
/// inherit none of its associations (LIB-FR-15, D11).
pub async fn current_sessions_with_key(
    conn: &mut SqliteConnection,
    key: &CaptureKey,
) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT s.id FROM sessions s WHERE s.capture_key = ?1 AND s.superseded_by IS NULL \
         AND EXISTS (SELECT 1 FROM assets a JOIN locations l ON l.id = a.location_id \
         WHERE a.session_id = s.id AND l.lifecycle = 'active')",
    )
    .bind(key.0.as_str())
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

pub async fn current_members(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<BTreeSet<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM assets WHERE session_id = ?1")
        .bind(session_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// A session's live current members: Trashed ones are in no session read,
/// assessment basis or total (LIB-FR-18).
pub async fn current_member_assets(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<Asset>> {
    let rows = sqlx::query(asset_sql!(live "WHERE a.session_id = ?1 ORDER BY a.id"))
        .bind(session_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(asset_from_row).collect()
}

/// The session's live copies are all available, as its summary reads it.
///
/// # Errors
/// `SourceUnavailable` naming the session and its availability otherwise.
pub async fn require_available_session(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<()> {
    match session_availability(&current_member_assets(conn, session_id).await?) {
        Availability::Available => Ok(()),
        state => Err(LibraryError::SourceUnavailable(format!("session {session_id} is {state:?}"))),
    }
}

pub async fn load_session_row(conn: &mut SqliteConnection, id: Uuid) -> Result<SessionRow> {
    let row = sqlx::query(
        "SELECT id, capture_key, grouping_revision, decision_revision, provisional, date_basis, \
         framing, name, notes, superseded_by FROM sessions WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("session {id}")))?;
    let members: Vec<String> = sqlx::query_scalar(
        "SELECT asset_id FROM session_members WHERE session_id = ?1 ORDER BY asset_id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut asset_ids = members.iter().map(|id| parse_uuid(id)).collect::<Result<Vec<_>>>()?;
    asset_ids.sort_unstable();
    session_row(id, &row, asset_ids)
}

/// [`load_session_row`] for each of `ids`, in order, in two queries.
///
/// # Errors
/// `NotFound` for an unknown session.
pub async fn load_session_rows(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
) -> Result<Vec<SessionRow>> {
    let wanted = to_json(&ids.iter().map(ToString::to_string).collect::<Vec<_>>())?;
    let rows = sqlx::query(
        "SELECT id, capture_key, grouping_revision, decision_revision, provisional, date_basis, \
         framing, name, notes, superseded_by FROM sessions \
         WHERE id IN (SELECT value FROM json_each(?1))",
    )
    .bind(&wanted)
    .fetch_all(&mut *conn)
    .await?;
    let mut by_id = HashMap::with_capacity(rows.len());
    for row in &rows {
        by_id.insert(parse_uuid(&row.try_get::<String, _>("id")?)?, row);
    }
    let members = sqlx::query(
        "SELECT session_id, asset_id FROM session_members \
         WHERE session_id IN (SELECT value FROM json_each(?1))",
    )
    .bind(&wanted)
    .fetch_all(&mut *conn)
    .await?;
    let mut assets_of: HashMap<Uuid, Vec<Uuid>> = HashMap::with_capacity(rows.len());
    for member in &members {
        assets_of
            .entry(parse_uuid(&member.try_get::<String, _>("session_id")?)?)
            .or_default()
            .push(parse_uuid(&member.try_get::<String, _>("asset_id")?)?);
    }
    ids.iter()
        .map(|id| {
            let row =
                by_id.get(id).ok_or_else(|| LibraryError::NotFound(format!("session {id}")))?;
            let mut asset_ids = assets_of.get(id).cloned().unwrap_or_default();
            asset_ids.sort_unstable();
            session_row(*id, row, asset_ids)
        })
        .collect()
}

fn session_row(id: Uuid, row: &SqliteRow, asset_ids: Vec<Uuid>) -> Result<SessionRow> {
    Ok(SessionRow {
        session: Session {
            id,
            key: CaptureKey(row.try_get("capture_key")?),
            grouping_revision: revision(row.try_get("grouping_revision")?)?,
            decision_revision: revision(row.try_get("decision_revision")?)?,
            asset_ids,
            provisional: from_json(&row.try_get::<String, _>("provisional")?)?,
            date_basis: row.try_get("date_basis")?,
            framing: row
                .try_get::<Option<String>, _>("framing")?
                .as_deref()
                .map(from_json)
                .transpose()?,
            name: row.try_get("name")?,
            notes: row.try_get("notes")?,
        },
        superseded_by: row.try_get("superseded_by")?,
    })
}

pub async fn load_sessions(conn: &mut SqliteConnection, ids: &[Uuid]) -> Result<Vec<Session>> {
    let mut sessions = Vec::with_capacity(ids.len());
    for id in ids {
        sessions.push(load_session_row(conn, *id).await?.session);
    }
    Ok(sessions)
}

pub async fn lineage_successors(conn: &mut SqliteConnection, lineage_id: i64) -> Result<Vec<Uuid>> {
    let successors: String =
        sqlx::query_scalar("SELECT successors FROM session_lineage WHERE id = ?1")
            .bind(lineage_id)
            .fetch_one(&mut *conn)
            .await?;
    from_json(&successors)
}

pub async fn session_lineage(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<SessionLineage>> {
    let rows = sqlx::query(
        "SELECT DISTINCT l.id, l.correction_id, l.grouping_revision, l.predecessors, \
         l.successors, l.moved_assets FROM session_lineage l \
         JOIN lineage_sessions ls ON ls.lineage_id = l.id WHERE ls.session_id = ?1 ORDER BY l.id",
    )
    .bind(session_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(SessionLineage {
                correction_id: parse_uuid(&row.try_get::<String, _>("correction_id")?)?,
                predecessors: from_json(&row.try_get::<String, _>("predecessors")?)?,
                successors: from_json(&row.try_get::<String, _>("successors")?)?,
                moved_assets: from_json(&row.try_get::<String, _>("moved_assets")?)?,
                grouping_revision: revision(row.try_get("grouping_revision")?)?,
            })
        })
        .collect()
}

pub async fn successors_of(conn: &mut SqliteConnection, row: &SessionRow) -> Result<Vec<Uuid>> {
    match row.superseded_by {
        Some(lineage) => lineage_successors(conn, lineage).await,
        None => Ok(Vec::new()),
    }
}

/// The row's recorded members within `members`, with the row's asset ids
/// narrowed to them, so no Trashed id leaks into a live read or the reverse.
pub async fn scoped_members<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    row: &mut SessionRow,
    members: Members,
) -> Result<Vec<T>> {
    let ids: BTreeSet<Uuid> = row.session.asset_ids.iter().copied().collect();
    let assets: Vec<T> =
        load_copies(conn, &ids).await?.into_iter().filter(|asset| members.holds(asset)).collect();
    let kept: BTreeSet<Uuid> = assets.iter().map(CaptureCopy::id).collect();
    row.session.asset_ids.retain(|id| kept.contains(id));
    Ok(assets)
}

/// Summaries of these sessions over their `members`, with one D16 view for the
/// whole request. A summary reads only [`CopyBrief`]s; each session's copies
/// are one span of the request's copies.
pub async fn summarize_rows(
    conn: &mut SqliteConnection,
    mut rows: Vec<SessionRow>,
    members: Members,
) -> Result<Vec<SessionSummary>> {
    let mut spans = Vec::with_capacity(rows.len());
    let mut all: Vec<CopyBrief> = Vec::new();
    // One read of every row's copies, then each row's share, as `scoped_members`
    // narrows them: its recorded members within `members`.
    let wanted: BTreeSet<Uuid> =
        rows.iter().flat_map(|row| row.session.asset_ids.iter().copied()).collect();
    let copies: HashMap<Uuid, CopyBrief> = load_copies::<CopyBrief>(conn, &wanted)
        .await?
        .into_iter()
        .map(|copy| (copy.id, copy))
        .collect();
    for row in &mut rows {
        let start = all.len();
        row.session.asset_ids.retain(|id| copies.get(id).is_some_and(|copy| members.holds(copy)));
        all.extend(row.session.asset_ids.iter().filter_map(|id| copies.get(id)).cloned());
        spans.push(start..all.len());
    }
    let sessions: Vec<Uuid> = rows.iter().map(|row| row.session.id).collect();
    let view = CaptureView::read(conn, &sessions, &all).await?;
    let mut duplicates = match members {
        Members::Live => storage_overview::session_duplicates(conn, &sessions).await?,
        Members::Trashed => HashMap::new(),
    };
    let mut summaries = Vec::with_capacity(rows.len());
    let mut rigs = sessions_browse::session_rigs(conn, &sessions).await?;
    // Quality and measurements read the copies' decisions and fingerprints, so
    // only captures that can differ from Unreviewed are read in full.
    let needed = view.copy_ids_needing_quality(conn).await?;
    let full: HashMap<Uuid, Asset> = load_copies::<Asset>(conn, &needed)
        .await?
        .into_iter()
        .map(|asset| (asset.id, asset))
        .collect();
    for (row, span) in rows.into_iter().zip(spans) {
        let successors = successors_of(conn, &row).await?;
        let mut summary = view.summary(row, &all[span.clone()], successors, members);
        summary.rig = rigs.remove(&summary.session.id);
        summary.duplicates = duplicates.remove(&summary.session.id);
        view.fill_quality(conn, &mut summary, &all[span], members, &full).await?;
        summaries.push(summary);
    }
    Ok(summaries)
}

/// The worst availability among a session's copies that are neither retired nor
/// Trashed. When none is: Retired if any copy is, otherwise Trashed (a summary
/// of the "Trashed" filter).
pub fn session_availability<T: CaptureCopy>(assets: &[T]) -> Availability {
    let live: Vec<Availability> = assets
        .iter()
        .map(CaptureCopy::availability)
        .filter(|state| !matches!(state, Availability::Retired | Availability::Trashed))
        .collect();
    if live.is_empty() && !assets.is_empty() {
        return if assets.iter().any(|asset| asset.availability() == Availability::Retired) {
            Availability::Retired
        } else {
            Availability::Trashed
        };
    }
    [
        Availability::Offline,
        Availability::IdentityConflict,
        Availability::Unreadable,
        Availability::Missing,
    ]
    .into_iter()
    .find(|state| live.contains(state))
    .unwrap_or(Availability::Available)
}
