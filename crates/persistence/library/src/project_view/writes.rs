// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Writes ───────────────────────────────────────────────────────────────────

pub(super) fn generation_value(generation: Revision) -> Result<i64> {
    i64::try_from(generation)
        .map_err(|_| LibraryError::InvalidInput(format!("generation {generation} is too large")))
}

pub(super) async fn reserve(
    conn: &mut SqliteConnection,
    reservation: &ApplyReservation<'_>,
) -> Result<ApplyReserved> {
    let project_id = reservation.project_id;
    let inputs = read_inputs(conn, project_id).await?;
    if inputs.desired_revision != reservation.desired_revision
        || inputs.basis_digest != reservation.basis_digest
    {
        return Err(LibraryError::Conflict {
            id: project_id,
            current: inputs.desired_revision,
            successors: Vec::new(),
        });
    }
    let operation =
        project_operations::reserve_operation(conn, project_id, ProjectOperationKind::Apply)
            .await?;
    let project = project_id.to_string();
    let at = now()?;
    if reservation.previous_gone {
        sqlx::query(
            "UPDATE view_previous_items SET review = 'moved' WHERE project_id = ?1 \
             AND review = 'kept'",
        )
        .bind(&project)
        .execute(&mut *conn)
        .await?;
        retire_previous(conn, project_id).await?;
    }
    let last: Option<i64> =
        sqlx::query_scalar("SELECT max(generation) FROM view_manifests WHERE project_id = ?1")
            .bind(&project)
            .fetch_one(&mut *conn)
            .await?;
    let generation = revision(last.unwrap_or(0))? + 1;
    sqlx::query(
        "INSERT INTO view_manifests (project_id, generation, state, operation_id, \
         desired_revision, mode, basis, created_at) VALUES (?1, ?2, 'building', ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(&project)
    .bind(generation_value(generation)?)
    .bind(operation.id.to_string())
    .bind(generation_value(inputs.desired_revision)?)
    .bind(to_text(&inputs.basis.mode)?)
    .bind(to_json(&inputs.basis)?)
    .bind(&at)
    .execute(&mut *conn)
    .await?;
    for name in reservation.names {
        if inputs.names.contains_key(&name.input) {
            return Err(LibraryError::Conflict {
                id: project_id,
                current: inputs.desired_revision,
                successors: Vec::new(),
            });
        }
        let (input, id) = name_key(name.input);
        sqlx::query(
            "INSERT INTO project_entry_names (project_id, input, input_id, basename, reserved_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(&project)
        .bind(input)
        .bind(id.to_string())
        .bind(&name.basename)
        .bind(&at)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query(
        "INSERT INTO apply_operations (operation_id, project_id, generation, phase, expected, \
         updated_at) VALUES (?1, ?2, ?3, 'reserved', ?4, ?5)",
    )
    .bind(operation.id.to_string())
    .bind(&project)
    .bind(generation_value(generation)?)
    .bind(to_json(reservation.expected)?)
    .bind(&at)
    .execute(&mut *conn)
    .await?;
    Ok(ApplyReserved { operation_id: operation.id, generation, reserved_at: operation.reserved_at })
}

pub(super) async fn advance(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    phase: ApplyPhase,
    expected: Option<&ExpectedTree>,
) -> Result<()> {
    let expected = expected.map(to_json).transpose()?;
    // Moving the phase on ends any wait for a tool, which only `BuildVerified` holds.
    let updated = sqlx::query(
        "UPDATE apply_operations SET phase = ?2, expected = coalesce(?3, expected), \
         waiting_held = NULL, waiting_since = NULL, updated_at = ?4 WHERE operation_id = ?1",
    )
    .bind(operation_id.to_string())
    .bind(to_text(&phase)?)
    .bind(expected)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    if updated.rows_affected() == 1 {
        Ok(())
    } else {
        Err(LibraryError::NotFound(format!("Apply {operation_id}")))
    }
}

/// Settle the journal of `report`'s Apply with its outcome, its stop and the
/// report itself, in one write: ending it ends any wait for a tool too.
pub(super) async fn settle_journal(
    conn: &mut SqliteConnection,
    report: &ApplyReport,
) -> Result<()> {
    let outcome = report.outcome.ok_or_else(|| {
        LibraryError::PersistenceFailure(format!(
            "Apply {} settles only with an outcome",
            report.operation_id
        ))
    })?;
    sqlx::query(
        "UPDATE apply_operations SET settled_from = phase, phase = 'settled', outcome = ?2, \
         stop = ?3, report = ?4, waiting_held = NULL, waiting_since = NULL, updated_at = ?5 \
         WHERE operation_id = ?1 AND phase <> 'settled'",
    )
    .bind(report.operation_id.to_string())
    .bind(to_text(&outcome)?)
    .bind(report.stop.map(|stop| to_json(&stop)).transpose()?)
    .bind(to_json(report)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub(super) async fn set_manifest_state(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    generation: Revision,
    state: &str,
    installed_at: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "UPDATE view_manifests SET state = ?3, installed_at = coalesce(installed_at, ?4) \
         WHERE project_id = ?1 AND generation = ?2",
    )
    .bind(project_id.to_string())
    .bind(generation_value(generation)?)
    .bind(state)
    .bind(installed_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub(super) async fn retire_previous(conn: &mut SqliteConnection, project_id: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE view_manifests SET state = 'retired' WHERE project_id = ?1 AND state = 'previous'",
    )
    .bind(project_id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub(super) async fn insert_entries(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    generation: Revision,
    entries: &[ManifestEntry],
) -> Result<()> {
    for entry in entries {
        let (input, capture_key, asset_id, master_id) = match entry.source {
            EntrySource::Light { capture_key, asset_id } => {
                ("light".to_owned(), Some(capture_key), Some(asset_id), None)
            }
            EntrySource::CalibrationFrame { kind, asset_id, .. } => {
                (to_text(&kind)?, None, Some(asset_id), None)
            }
            EntrySource::Master { kind, master_id, .. } => {
                (to_text(&kind)?, None, None, Some(master_id))
            }
        };
        let placement = match entry.placement {
            EntryPlacement::Symlink => "symlink",
            EntryPlacement::Copy => "copy",
            EntryPlacement::Clone => "clone",
        };
        sqlx::query(
            "INSERT INTO view_manifest_entries (project_id, generation, seq, path_key, input, \
             placement, capture_key, asset_id, master_id, group_id, source_sha256, entry) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )
        .bind(project_id.to_string())
        .bind(generation_value(generation)?)
        .bind(i64::from(entry.seq))
        .bind(path_key(&entry.path))
        .bind(input)
        .bind(placement)
        .bind(capture_key.map(|id| id.to_string()))
        .bind(asset_id.map(|id| id.to_string()))
        .bind(master_id.map(|id| id.to_string()))
        .bind(entry.group_id.map(|id| id.to_string()))
        .bind(&entry.source_sha256)
        .bind(to_json(entry)?)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub(super) async fn insert_foreign(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    item: &ForeignItem,
) -> Result<()> {
    item.validate()?;
    sqlx::query(
        "INSERT INTO apply_foreign_items (operation_id, seq, path_key, evidence, ticked, state, \
         reason) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(operation_id.to_string())
    .bind(i64::from(item.seq))
    .bind(path_key(&item.path))
    .bind(to_json(&item.evidence)?)
    .bind(i64::from(item.ticked))
    .bind(to_text(&item.state)?)
    .bind(item.reason.map(|reason| to_text(&reason)).transpose()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
