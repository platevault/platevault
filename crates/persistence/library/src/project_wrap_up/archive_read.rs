// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) async fn holders(
    conn: &mut SqliteConnection,
    project: Option<Uuid>,
    sessions: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, Vec<String>>> {
    let mut held: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
    if sessions.is_empty() {
        return Ok(held);
    }
    for row in sqlx::query(HOLDERS)
        .bind(project.map(|id| id.to_string()))
        .bind(json_ids(sessions)?)
        .fetch_all(&mut *conn)
        .await?
    {
        let names = held.entry(parse_uuid(&row.try_get::<String, _>("session_id")?)?).or_default();
        let name: String = row.try_get("name")?;
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(held)
}

pub(super) async fn require_unheld(
    conn: &mut SqliteConnection,
    project: Option<Uuid>,
    sessions: &BTreeSet<Uuid>,
) -> Result<()> {
    if let Some((session, names)) = holders(conn, project, sessions).await?.into_iter().next() {
        return Err(invalid(format!(
            "session {session} stays at its path: {} holds it",
            names.join(", ")
        )));
    }
    Ok(())
}

/// Journal one archive's moves: a verified-transfer storage operation and a
/// move row per file.
pub(super) async fn journal_archive(
    conn: &mut SqliteConnection,
    project: Option<(Uuid, Uuid)>,
    archive: &[ArchiveDraft],
    originals: ArchiveOriginals,
) -> Result<Uuid> {
    let drafts: Vec<StorageItemDraft> = archive.iter().map(|draft| draft.draft.clone()).collect();
    // Keep journals a Copy: each original stays where it is (D-W174).
    let kind = match originals {
        ArchiveOriginals::Trash => StorageOperationKind::Move,
        ArchiveOriginals::Keep => StorageOperationKind::Copy,
    };
    let storage = storage::insert_operation(conn, kind, &drafts).await?;
    for (seq, draft) in archive.iter().enumerate() {
        sqlx::query(
            "INSERT INTO archive_moves (storage_operation_id, seq, project_id, \
             project_operation_id, session_id, asset_id, from_location_id, from_path, \
             from_fingerprint, to_location_id, to_path, size_bytes, links) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )
        .bind(storage.to_string())
        .bind(i64::try_from(seq).map_err(|_| invalid("too many files to archive"))?)
        .bind(project.map(|(project, _)| project.to_string()))
        .bind(project.map(|(_, operation)| operation.to_string()))
        .bind(draft.session_id.to_string())
        .bind(draft.asset.id.to_string())
        .bind(draft.asset.location_id.to_string())
        .bind(path_key(&draft.asset.relative_path))
        .bind(to_json(&draft.asset.fingerprint)?)
        .bind(draft.to_location_id.to_string())
        .bind(path_key(&draft.to_path))
        .bind(db_size(draft.asset.fingerprint.size_bytes)?)
        .bind(to_json(&draft.links)?)
        .execute(&mut *conn)
        .await?;
    }
    Ok(storage)
}

// An archive run read in its own read transaction, so a commit between its
// moves and its operation cannot pair them. `between` runs after the moves
// are read; production passes a no-op.
pub(super) async fn read_archive_snapshot<F, Fut>(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
    between: F,
) -> Result<ArchiveRun>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let run = read_archive_with(&mut snapshot, storage_operation_id, between).await?;
    snapshot.rollback().await?;
    Ok(run)
}

// Reads on the caller's transaction.
pub(super) async fn read_archive(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
) -> Result<ArchiveRun> {
    read_archive_with(conn, storage_operation_id, || async {}).await
}

/// Each archive file's journal item: phase, revision, outcome, and whether
/// the journal recorded its destination verified.
pub(super) async fn archive_journal(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
) -> Result<HashMap<u32, JournalFacts>> {
    let mut journal: HashMap<u32, JournalFacts> = HashMap::new();
    for row in sqlx::query(
        "SELECT i.seq, i.phase, i.revision, i.outcome, \
         EXISTS (SELECT 1 FROM storage_verified_copies v \
                 WHERE v.op_id = i.op_id AND v.seq = i.seq) AS verified \
         FROM storage_items i WHERE i.op_id = ?1",
    )
    .bind(storage_operation_id.to_string())
    .fetch_all(&mut *conn)
    .await?
    {
        let seq = u32::try_from(row.try_get::<i64, _>("seq")?).map_err(|_| corrupt("seq"))?;
        let phase: ItemPhase = from_text(&row.try_get::<String, _>("phase")?)?;
        let outcome =
            row.try_get::<Option<String>, _>("outcome")?.as_deref().map(from_text).transpose()?;
        journal.insert(
            seq,
            (phase, revision(row.try_get("revision")?)?, outcome, row.try_get("verified")?),
        );
    }
    Ok(journal)
}

pub(super) type JournalFacts = (ItemPhase, Revision, Option<ItemOutcome>, bool);

pub(super) async fn read_archive_with<F, Fut>(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
    between: F,
) -> Result<ArchiveRun>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let rows =
        sqlx::query("SELECT * FROM archive_moves WHERE storage_operation_id = ?1 ORDER BY seq")
            .bind(storage_operation_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    between().await;
    let first = rows
        .first()
        .ok_or_else(|| LibraryError::NotFound(format!("archive {storage_operation_id}")))?;
    let project_id =
        first.try_get::<Option<String>, _>("project_id")?.as_deref().map(parse_uuid).transpose()?;
    let operation_id = first
        .try_get::<Option<String>, _>("project_operation_id")?
        .as_deref()
        .map(parse_uuid)
        .transpose()?;
    let project_operation = match operation_id {
        Some(id) => Some(read_operation(conn, id).await?),
        None => None,
    };
    let journal = archive_journal(conn, storage_operation_id).await?;
    let moves = rows
        .iter()
        .map(|row| {
            let seq = u32::try_from(row.try_get::<i64, _>("seq")?).map_err(|_| corrupt("seq"))?;
            let (phase, item_revision, item_outcome, destination_verified) =
                journal.get(&seq).copied().ok_or_else(|| corrupt("archive move journal item"))?;
            Ok(ArchiveMoveRecord {
                seq,
                session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
                asset_id: parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                from_location_id: parse_uuid(&row.try_get::<String, _>("from_location_id")?)?,
                from_path: path_from_key(&row.try_get::<Vec<u8>, _>("from_path")?)?,
                from_fingerprint: from_json(&row.try_get::<String, _>("from_fingerprint")?)?,
                to_location_id: parse_uuid(&row.try_get::<String, _>("to_location_id")?)?,
                to_path: path_from_key(&row.try_get::<Vec<u8>, _>("to_path")?)?,
                size_bytes: u64::try_from(row.try_get::<i64, _>("size_bytes")?)
                    .map_err(|_| corrupt("size"))?,
                links: from_json(&row.try_get::<String, _>("links")?)?,
                repointed: row.try_get::<Option<String>, _>("repointed_at")?.is_some(),
                outcome: row
                    .try_get::<Option<String>, _>("outcome")?
                    .as_deref()
                    .map(from_text)
                    .transpose()?,
                reason: row
                    .try_get::<Option<String>, _>("reason")?
                    .as_deref()
                    .map(from_json)
                    .transpose()?,
                phase,
                item_revision,
                item_outcome,
                // A Copy settles `Copied` straight from its verification, so
                // its destination verified without the Move's phase marker.
                destination_verified: destination_verified
                    || item_outcome == Some(ItemOutcome::Copied),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let by_entry: HashMap<(Uuid, Revision, u32), KeptViewLink> = moves
        .iter()
        .flat_map(|step| step.links.iter())
        .map(|link| ((link.project_id, link.generation, link.seq), link.clone()))
        .collect();
    let mut repointed_links = Vec::new();
    for row in sqlx::query(
        "SELECT project_id, generation, seq FROM view_entry_repoints \
         WHERE storage_operation_id = ?1 ORDER BY repointed_at, project_id, generation, seq",
    )
    .bind(storage_operation_id.to_string())
    .fetch_all(&mut *conn)
    .await?
    {
        let key = (
            parse_uuid(&row.try_get::<String, _>("project_id")?)?,
            revision(row.try_get("generation")?)?,
            u32::try_from(row.try_get::<i64, _>("seq")?).map_err(|_| corrupt("seq"))?,
        );
        if let Some(link) = by_entry.get(&key) {
            repointed_links.push(link.clone());
        }
    }
    let (keeps_originals, refused_links) = archive_refusals(conn, storage_operation_id).await?;
    Ok(ArchiveRun {
        storage_operation_id,
        project_id,
        project_operation,
        moves,
        repointed_links,
        keeps_originals,
        refused_links,
    })
}

/// Whether the archive's journal keeps originals (a Copy), and the kept-View
/// link each refused move was refused at.
pub(super) async fn archive_refusals(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
) -> Result<(bool, BTreeSet<(u32, Uuid, Revision, u32)>)> {
    let keeps_originals =
        sqlx::query_scalar::<_, String>("SELECT kind FROM storage_operations WHERE id = ?1")
            .bind(storage_operation_id.to_string())
            .fetch_optional(&mut *conn)
            .await?
            .as_deref()
            == Some("copy");
    let mut refused_links = BTreeSet::new();
    for row in sqlx::query(
        "SELECT seq, project_id, generation, entry_seq FROM archive_move_refused_links \
         WHERE storage_operation_id = ?1",
    )
    .bind(storage_operation_id.to_string())
    .fetch_all(&mut *conn)
    .await?
    {
        refused_links.insert((
            u32::try_from(row.try_get::<i64, _>("seq")?).map_err(|_| corrupt("seq"))?,
            parse_uuid(&row.try_get::<String, _>("project_id")?)?,
            revision(row.try_get("generation")?)?,
            u32::try_from(row.try_get::<i64, _>("entry_seq")?).map_err(|_| corrupt("seq"))?,
        ));
    }
    Ok((keeps_originals, refused_links))
}

pub(super) async fn read_move(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
    seq: u32,
) -> Result<ArchiveMoveRecord> {
    read_archive(conn, storage_operation_id)
        .await?
        .moves
        .into_iter()
        .find(|step| step.seq == seq)
        .ok_or_else(|| LibraryError::NotFound(format!("archive move {seq}")))
}

/// The Closed snapshot, in Close's transaction while the Project is still
/// open: the basis of the last View ever installed, or the desired basis
/// labelled never applied, and the goals as they stand.
pub(super) async fn take_snapshot(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    method: &MeasurementMethod,
) -> Result<ClosedSnapshot> {
    let last: Option<(i64, String)> = sqlx::query_as(
        "SELECT generation, basis FROM view_manifests WHERE project_id = ?1 \
         AND installed_at IS NOT NULL ORDER BY generation DESC LIMIT 1",
    )
    .bind(project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    let (applied_generation, basis) = match last {
        Some((generation, basis)) => (Some(revision(generation)?), from_json(&basis)?),
        None => (None, project_view::read_inputs(conn, project_id).await?.basis),
    };
    let goals = projects::progress_basis(conn, project_id, method).await?.goals;
    let snapshot =
        ClosedSnapshot { project_id, taken_at: now()?, applied_generation, basis, goals };
    snapshot.validate()?;
    sqlx::query(
        "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(project_id.to_string())
    .bind(applied_generation.map(super::super::db_revision).transpose()?)
    .bind(to_json(&snapshot)?)
    .bind(&snapshot.taken_at)
    .execute(&mut *conn)
    .await?;
    Ok(snapshot)
}
