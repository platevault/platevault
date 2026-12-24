// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Scan operations read back from the catalog: the stored row, then its issues.

use platevault_model::{LibraryError, ScanIssue, ScanIssueKind, ScanOperation};
use sqlx::{Row, SqliteConnection};
use uuid::Uuid;

use super::{
    from_json, from_text, parse_uuid, path_from_key, revision, root_scope, within, OperationRow,
    Result,
};

pub async fn load_operation_row(conn: &mut SqliteConnection, id: Uuid) -> Result<OperationRow> {
    let row = sqlx::query("SELECT * FROM scan_operations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("scan operation {id}")))?;
    Ok(OperationRow {
        id,
        location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
        scope: path_from_key(&row.try_get::<Vec<u8>, _>("scope_key")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        root_identity: from_json(&row.try_get::<String, _>("root_identity")?)?,
        location_revision: revision(row.try_get("location_revision")?)?,
        progress: from_json(&row.try_get::<String, _>("progress")?)?,
        complete: from_json(&row.try_get::<String, _>("complete_scopes")?)?,
        incomplete: from_json(&row.try_get::<String, _>("incomplete_scopes")?)?,
        identity_verified: row.try_get::<i64, _>("identity_verified")? == 1,
        verification_armed: row.try_get::<i64, _>("verification_armed")? == 1,
        revision: revision(row.try_get("revision")?)?,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("finished_at")?,
    })
}

pub async fn load_operation(conn: &mut SqliteConnection, id: Uuid) -> Result<ScanOperation> {
    let row = load_operation_row(conn, id).await?;
    load_operation_issues(conn, row).await
}

// The issue half of `load_operation`, for a row already read.
pub async fn load_operation_issues(
    conn: &mut SqliteConnection,
    row: OperationRow,
) -> Result<ScanOperation> {
    let id = row.id;
    let rows = sqlx::query(
        "SELECT path_key, reason, availability, kind FROM scan_issues WHERE operation_id = ?1 ORDER BY id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut interrupted_scope = None;
    for issue in &rows {
        let kind: ScanIssueKind = from_text(&issue.try_get::<String, _>("kind")?)?;
        if kind == ScanIssueKind::Interrupted {
            interrupted_scope = Some(path_from_key(&issue.try_get::<Vec<u8>, _>("path_key")?)?);
            break;
        }
    }
    // One Retry of the stopped scope must cover every incomplete scope; when one
    // lies outside it (the location went offline mid-scan), retry the root.
    if let Some(scope) = &interrupted_scope {
        if row.incomplete.iter().any(|incomplete| !within(incomplete, scope)) {
            interrupted_scope = Some(root_scope(scope));
        }
    }
    let issues = rows
        .iter()
        .map(|issue| {
            Ok(ScanIssue {
                relative_path: path_from_key(&issue.try_get::<Vec<u8>, _>("path_key")?)?,
                reason: issue.try_get("reason")?,
                availability: from_text(&issue.try_get::<String, _>("availability")?)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ScanOperation {
        id: row.id,
        location_id: row.location_id,
        state: row.state,
        revision: row.revision,
        progress: row.progress,
        issues,
        complete_scopes: row.complete,
        incomplete_scopes: row.incomplete,
        interrupted_scope,
        started_at: row.started_at,
        finished_at: row.finished_at,
    })
}
