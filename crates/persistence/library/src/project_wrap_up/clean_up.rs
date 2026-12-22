// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Clean up ─────────────────────────────────────────────────────────────────

impl Catalog {
    /// Reserve the Project for its Clean up (PREP-FR-19), before any file
    /// effect.
    ///
    /// # Errors
    /// As [`Catalog::record_wrap_up_step`]; `InvalidInput` naming a running
    /// operation.
    pub async fn begin_clean_up(
        &self,
        project_id: Uuid,
        expected: Revision,
    ) -> Result<ProjectOperation> {
        Ok(write_txn!(self, |conn| {
            require_step(conn, project_id, WrapUpStep::CleanUp, expected).await?;
            project_operations::reserve_operation(conn, project_id, ProjectOperationKind::CleanUp)
                .await?
        }))
    }

    /// Record that the running Clean up removed View entry `seq` of the
    /// installed `generation`: deleted (a link) or trashed (a copy).
    ///
    /// # Errors
    /// `PersistenceFailure` when the schema refuses it: not the Project's
    /// running Clean up, or an entry already removed.
    pub async fn record_view_entry_removal(
        &self,
        operation: &ProjectOperation,
        generation: Revision,
        seq: u32,
        trashed: bool,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            sqlx::query(
                "INSERT INTO view_entry_removals (project_id, generation, seq, operation_id, \
                 outcome, removed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(operation.project_id.to_string())
            .bind(super::super::db_revision(generation)?)
            .bind(i64::from(seq))
            .bind(operation.id.to_string())
            .bind(if trashed { "trashed" } else { "deleted" })
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
        });
        Ok(())
    }

    /// The seqs of manifest `generation` that Clean up removed.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn view_entry_removals(
        &self,
        project_id: Uuid,
        generation: Revision,
    ) -> Result<BTreeSet<u32>> {
        let mut conn = self.reader().await?;
        removed_seqs(&mut conn, project_id, generation).await
    }

    /// The open Projects other than `project_id` that still reference each
    /// of `sources` (asset or master ids), ordered by Project name
    /// (STO-FR-02): they hold its session, a settled calibration pin of a
    /// session they hold uses it, their installed View places it, or their
    /// previous View still holds the entry that placed it. A previous
    /// entry counts only while its file remains in `previous_folder`, the
    /// Project-relative `View (previous)/`, pending review or kept; one
    /// that Apply retired or Clean up removed no longer counts.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn clean_up_references(
        &self,
        project_id: Uuid,
        sources: &BTreeSet<Uuid>,
        previous_folder: &Path,
    ) -> Result<BTreeMap<Uuid, Vec<CleanUpReference>>> {
        let mut found: BTreeMap<Uuid, BTreeSet<(String, Uuid)>> = BTreeMap::new();
        if sources.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut conn = self.reader().await?;
        // One read transaction: the reference, previous-entry and held reads agree.
        let mut conn = conn.begin().await?;
        let project = project_id.to_string();
        let ids = json_ids(sources)?;
        let mut add = |source: Uuid, other: Uuid, name: String| {
            found.entry(source).or_default().insert((name, other));
        };
        for row in sqlx::query(REFERENCES).bind(&project).bind(&ids).fetch_all(&mut *conn).await? {
            add(
                parse_uuid(&row.try_get::<String, _>("source_id")?)?,
                parse_uuid(&row.try_get::<String, _>("project_id")?)?,
                row.try_get("name")?,
            );
        }
        let remaining = remaining_previous(&mut conn, &project).await?;
        for row in
            sqlx::query(PREVIOUS_REFERENCES).bind(&project).bind(&ids).fetch_all(&mut *conn).await?
        {
            let other = parse_uuid(&row.try_get::<String, _>("project_id")?)?;
            let entry = path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?;
            let held =
                path_key(&NativePath::from_path(&previous_folder.join(entry.relative_path()?)));
            if remaining.contains(&(other, held)) {
                add(
                    parse_uuid(&row.try_get::<String, _>("source_id")?)?,
                    other,
                    row.try_get("name")?,
                );
            }
        }
        let held: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT s.session_id, p.id, p.name FROM project_sessions s \
             JOIN projects p ON p.id = s.project_id WHERE p.lifecycle = 'open' AND p.id <> ?1",
        )
        .bind(&project)
        .fetch_all(&mut *conn)
        .await?;
        for (session, other, name) in held {
            let other = parse_uuid(&other)?;
            for source in pinned_inputs(&mut conn, parse_uuid(&session)?).await? {
                if sources.contains(&source) {
                    add(source, other, name.clone());
                }
            }
        }
        Ok(found
            .into_iter()
            .map(|(source, projects)| {
                let references = projects
                    .into_iter()
                    .map(|(name, project_id)| CleanUpReference { project_id, name })
                    .collect();
                (source, references)
            })
            .collect())
    }

    /// Finish the running Clean up: retire the installed manifest when its
    /// `View/` is gone, record the step Finished and settle the operation,
    /// in one transaction.
    ///
    /// # Errors
    /// `NotFound` unless `operation` is the Project's active one.
    pub async fn finish_clean_up(
        &self,
        operation: &ProjectOperation,
        view_gone: bool,
    ) -> Result<WrapUpRecord> {
        Ok(write_txn!(self, |conn| {
            if view_gone {
                sqlx::query(
                    "UPDATE view_manifests SET state = 'retired' WHERE project_id = ?1 \
                     AND state = 'installed'",
                )
                .bind(operation.project_id.to_string())
                .execute(&mut *conn)
                .await?;
            }
            finish_step(conn, operation, WrapUpStep::CleanUp).await?
        }))
    }
}

/// Who still references each source of `?2` other than Project `?1`: an
/// open Project holding its session, or whose installed View places it,
/// less what Clean up removed.
pub(super) const REFERENCES: &str =
    "SELECT a.id AS source_id, p.id AS project_id, p.name FROM assets a \
     JOIN project_sessions s ON s.session_id = a.session_id \
     JOIN projects p ON p.id = s.project_id \
     WHERE p.lifecycle = 'open' AND p.id <> ?1 AND a.id IN (SELECT value FROM json_each(?2)) \
     UNION SELECT coalesce(e.asset_id, e.master_id), p.id, p.name FROM view_manifest_entries e \
     JOIN view_manifests m ON m.project_id = e.project_id AND m.generation = e.generation \
     JOIN projects p ON p.id = e.project_id \
     WHERE m.state = 'installed' AND p.lifecycle = 'open' AND p.id <> ?1 \
     AND coalesce(e.asset_id, e.master_id) IN (SELECT value FROM json_each(?2)) \
     AND NOT EXISTS (SELECT 1 FROM view_entry_removals r WHERE r.project_id = e.project_id \
         AND r.generation = e.generation AND r.seq = e.seq)";

/// The previous-View entries of other open Projects (`?1` excluded) that
/// placed a source of `?2`, with their View-relative paths; the caller keeps
/// only those whose file remains.
pub(super) const PREVIOUS_REFERENCES: &str =
    "SELECT coalesce(e.asset_id, e.master_id) AS source_id, \
     p.id AS project_id, p.name, e.path_key FROM view_manifest_entries e \
     JOIN view_manifests m ON m.project_id = e.project_id AND m.generation = e.generation \
     JOIN projects p ON p.id = e.project_id \
     WHERE m.state = 'previous' AND p.lifecycle = 'open' AND p.id <> ?1 \
     AND coalesce(e.asset_id, e.master_id) IN (SELECT value FROM json_each(?2)) \
     AND NOT EXISTS (SELECT 1 FROM view_entry_removals r WHERE r.project_id = e.project_id \
         AND r.generation = e.generation AND r.seq = e.seq)";

/// What every open Project other than `project` still holds in its
/// `View (previous)/`: leftovers pending review or kept, by path key.
pub(super) async fn remaining_previous(
    conn: &mut SqliteConnection,
    project: &str,
) -> Result<BTreeSet<(Uuid, Vec<u8>)>> {
    let rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT i.project_id, i.path_key FROM view_previous_items i \
         JOIN projects p ON p.id = i.project_id WHERE p.lifecycle = 'open' AND p.id <> ?1 \
         AND i.review IN ('pending', 'kept')",
    )
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter().map(|(project, key)| Ok((parse_uuid(&project)?, key))).collect()
}

/// The target of every `Pinned` kind of `session`. Each kind stands on its
/// own: an unresolved, suggested or declined kind never drops the
/// protection a still-pinned sibling gives its copy.
pub(super) async fn pinned_targets(
    conn: &mut SqliteConnection,
    session: Uuid,
) -> Result<Vec<PinTarget>> {
    let calibration = admission::read_calibration(conn, session).await?;
    Ok([calibration.dark, calibration.flat, calibration.bias]
        .into_iter()
        .filter_map(|pin| match pin {
            PinState::Pinned { target, .. } => Some(target),
            _ => None,
        })
        .collect())
}

/// The raw calibration frames and masters the pinned kinds of `session` use.
pub(super) async fn pinned_inputs(
    conn: &mut SqliteConnection,
    session: Uuid,
) -> Result<BTreeSet<Uuid>> {
    let mut inputs = BTreeSet::new();
    for target in pinned_targets(conn, session).await? {
        if let InputRef::Master { master_id, .. } = target.input {
            inputs.insert(master_id);
        }
        inputs.extend(target.files.iter().filter_map(|file| file.asset_id));
    }
    Ok(inputs)
}

pub(super) async fn removed_seqs(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    generation: Revision,
) -> Result<BTreeSet<u32>> {
    let seqs: Vec<i64> = sqlx::query_scalar(
        "SELECT seq FROM view_entry_removals WHERE project_id = ?1 AND generation = ?2",
    )
    .bind(project_id.to_string())
    .bind(super::super::db_revision(generation)?)
    .fetch_all(&mut *conn)
    .await?;
    seqs.into_iter().map(|seq| u32::try_from(seq).map_err(|_| corrupt("removal seq"))).collect()
}
