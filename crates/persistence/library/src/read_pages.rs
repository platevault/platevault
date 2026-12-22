// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Paged and single-record catalog reads, issue loaders and operation ids.

#[allow(clippy::wildcard_imports)]
use super::*;

// One scan, its state and issues read in one read transaction, so a commit
// between the two reads cannot mix them. `between` runs after the row is read;
// production passes a no-op.
pub async fn read_operation<F, Fut>(
    conn: &mut SqliteConnection,
    id: Uuid,
    between: F,
) -> Result<ScanOperation>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let row = load_operation_row(&mut tx, id).await?;
    between().await;
    let operation = load_operation_issues(&mut tx, row).await?;
    tx.commit().await?;
    Ok(operation)
}

// One page of scans, newest first, in one read transaction started before the
// id query (see `read_operation`).
pub async fn read_operations<F, Fut>(
    conn: &mut SqliteConnection,
    location_id: Option<Uuid>,
    offset: u32,
    limit: u32,
    mut between: F,
) -> Result<Vec<ScanOperation>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let mut operations = Vec::new();
    for id in operation_ids(&mut tx, location_id, offset, limit).await? {
        let row = load_operation_row(&mut tx, id).await?;
        between().await;
        operations.push(load_operation_issues(&mut tx, row).await?);
    }
    tx.commit().await?;
    Ok(operations)
}

// One page of Sessions read in one read transaction, so a commit between the
// page query and the session rows (an association, a regroup) cannot mix them.
// `between` runs after the page query; production passes a no-op.
pub async fn read_session_page<F, Fut>(
    conn: &mut SqliteConnection,
    query: &SessionQuery,
    between: F,
) -> Result<Vec<SessionSummary>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let ids = session_page(&mut tx, query, || async {}).await?;
    between().await;
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.push(load_session_row(&mut tx, id).await?);
    }
    let summaries = summarize_rows(&mut tx, rows, Members::of(query.filter)).await?;
    tx.commit().await?;
    Ok(summaries)
}

// One page of Sessions ids from one snapshot, so a filter (a confirmed Target,
// a Project, calibration) is judged on the same commit as the listing. `between`
// runs after the listing; production passes a no-op.
pub async fn read_session_ids<F, Fut>(
    conn: &mut SqliteConnection,
    query: &SessionQuery,
    between: F,
) -> Result<Vec<Uuid>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let ids = session_page(&mut tx, query, between).await?;
    tx.commit().await?;
    Ok(ids)
}

// One session's row, members and associations from one snapshot (see
// `read_session_page`). `between` runs after the session row is read.
pub async fn read_session_detail<F, Fut>(
    conn: &mut SqliteConnection,
    id: Uuid,
    between: F,
) -> Result<SessionDetail>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let mut row = load_session_row(&mut tx, id).await?;
    between().await;
    let assets: Vec<Asset> = scoped_members(&mut tx, &mut row, Members::Live).await?;
    let view = CaptureView::read(&mut tx, &[id], &assets).await?;
    let members = view.members(&assets);
    let associations = load_associations(&mut tx, id).await?;
    let lineage = session_lineage(&mut tx, id).await?;
    let successors = successors_of(&mut tx, &row).await?;
    let rig = sessions_browse::session_rig(&mut tx, id).await?;
    let duplicates = storage_overview::session_duplicates(&mut tx, &[id]).await?.remove(&id);
    let mut summary = view.summary(row, &assets, successors, Members::Live);
    summary.rig = rig;
    summary.duplicates = duplicates;
    let full = view.full_copies();
    view.fill_quality(&mut tx, &mut summary, &assets, Members::Live, &full).await?;
    tx.commit().await?;
    Ok(SessionDetail { summary, assets, members, associations, lineage })
}

// One page of saved targets, their rows and aliases from one snapshot (see
// `read_session_page`). `between` runs after the id query.
pub async fn read_target_page<F, Fut>(
    conn: &mut SqliteConnection,
    offset: u32,
    limit: u32,
    between: F,
) -> Result<Vec<TargetRecord>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM targets ORDER BY designation, id LIMIT ?1 OFFSET ?2")
            .bind(i64::from(if limit == 0 { MAX_PAGE } else { limit.min(MAX_PAGE) }))
            .bind(i64::from(offset))
            .fetch_all(&mut *tx)
            .await?;
    between().await;
    let mut records = Vec::with_capacity(ids.len());
    for id in ids {
        records.push(load_target(&mut tx, parse_uuid(&id)?).await?);
    }
    tx.commit().await?;
    Ok(records)
}

// The Activity rows of the given scans, read inside the caller's snapshot.
pub async fn scan_activity_rows<F, Fut>(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
    between: &mut F,
) -> Result<Vec<platevault_model::ActivityOperation>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut rows = Vec::with_capacity(ids.len());
    for &id in ids {
        let row = load_operation_row(&mut *conn, id).await?;
        between().await;
        let scan = load_operation_issues(&mut *conn, row).await?;
        let kinds = load_issue_kinds(&mut *conn, id).await?;
        rows.push(platevault_model::ActivityOperation::from_scan(&scan, &kinds));
    }
    Ok(rows)
}

// One page of scan operation ids, newest first.
pub async fn operation_ids(
    conn: &mut SqliteConnection,
    location_id: Option<Uuid>,
    offset: u32,
    limit: u32,
) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM scan_operations WHERE (?1 IS NULL OR location_id = ?1) \
         ORDER BY sequence DESC LIMIT ?2 OFFSET ?3",
    )
    .bind(location_id.map(|id| id.to_string()))
    .bind(i64::from(limit.min(MAX_PAGE)))
    .bind(i64::from(offset))
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

// The kind of each issue, in the order `load_operation` returns the issues.
pub async fn load_issue_kinds(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
) -> Result<Vec<ScanIssueKind>> {
    let kinds: Vec<String> =
        sqlx::query_scalar("SELECT kind FROM scan_issues WHERE operation_id = ?1 ORDER BY id")
            .bind(operation_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    kinds.iter().map(|kind| from_text(kind)).collect()
}

pub async fn load_issue_paths(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
) -> Result<Vec<NativePath>> {
    let keys: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT path_key FROM scan_issues WHERE operation_id = ?1")
            .bind(operation_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    keys.iter().map(|key| path_from_key(key)).collect()
}
