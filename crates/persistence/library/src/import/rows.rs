// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) async fn load_source(conn: &mut SqliteConnection, id: Uuid) -> Result<SavedSource> {
    let row = sqlx::query(
        "SELECT id, name, path, last_imported_at, created_at FROM import_sources WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("import source {id}")))?;
    source_from_row(&row)
}

pub(super) fn source_from_row(row: &SqliteRow) -> Result<SavedSource> {
    Ok(SavedSource {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        path: path_from_key(&row.try_get::<Vec<u8>, _>("path")?)?,
        last_imported_at: row.try_get("last_imported_at")?,
        created_at: row.try_get("created_at")?,
    })
}

pub(super) async fn operation_head(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<(ImportState, Revision)> {
    let row = sqlx::query("SELECT state, revision FROM import_operations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("import {id}")))?;
    Ok((from_text(&row.try_get::<String, _>("state")?)?, revision(row.try_get("revision")?)?))
}

/// The answers given in review of import `id`, oldest first.
pub(super) async fn read_answers(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<Vec<ImportAnswerRecord>> {
    let rows =
        sqlx::query("SELECT seq, items, answer FROM import_answers WHERE op_id = ?1 ORDER BY seq")
            .bind(id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    rows.iter()
        .map(|row| {
            let seq: i64 = row.try_get("seq")?;
            Ok(ImportAnswerRecord {
                seq: u64::try_from(seq).map_err(|_| {
                    LibraryError::PersistenceFailure(format!("corrupt answer {seq}"))
                })?,
                items: from_json(&row.try_get::<String, _>("items")?)?,
                answer: from_json(&row.try_get::<String, _>("answer")?)?,
            })
        })
        .collect()
}

/// The answers of import `id` refused on a session and not applied there
/// since. Only a refusal of the answer that is still the target of the
/// session's kind can be retried; any other is history.
pub(super) async fn read_refusals(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<Vec<ImportAnswerRefusal>> {
    let rows = sqlx::query(
        "SELECT p.answer_seq, p.session_id, p.detail, a.answer, \
             NOT EXISTS (SELECT 1 FROM import_answer_outcomes q WHERE q.answer_seq = p.answer_seq \
                 AND q.session_id = p.session_id AND q.outcome = 'superseded') \
             AND EXISTS (SELECT 1 FROM import_answer_sessions b \
                 WHERE b.answer_seq = p.answer_seq AND b.session_id = p.session_id \
                 AND p.answer_seq = (SELECT max(seq) FROM ( \
                     SELECT d.seq FROM calibration_decisions d \
                         WHERE d.session_id = b.session_id AND d.kind = b.kind \
                     UNION ALL SELECT c.answer_seq FROM import_answer_sessions c \
                         JOIN import_answers ca ON ca.seq = c.answer_seq \
                         JOIN import_operations co ON co.id = ca.op_id \
                         WHERE c.session_id = b.session_id AND c.kind = b.kind \
                             AND co.state <> 'previewed'))) AS retry \
         FROM import_answer_outcomes p \
         JOIN import_answers a ON a.seq = p.answer_seq \
         WHERE a.op_id = ?1 AND p.outcome = 'refused' AND NOT EXISTS ( \
             SELECT 1 FROM import_answer_outcomes q WHERE q.answer_seq = p.answer_seq \
                 AND q.session_id = p.session_id AND q.outcome = 'applied') \
         ORDER BY p.answer_seq, p.session_id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let seq: i64 = row.try_get("answer_seq")?;
            let detail = row.try_get::<Option<String>, _>("detail")?.unwrap_or_default();
            // A detail no typed reason reads from is shown as it is.
            let refusal = serde_json::from_str::<StoredRefusal>(&detail).unwrap_or(StoredRefusal {
                code: LibraryErrorCode::PersistenceFailure,
                reason: detail,
            });
            let kind = match from_json(&row.try_get::<String, _>("answer")?)? {
                ImportAnswer::Calibration { kind, .. } => Some(kind),
                ImportAnswer::Repin { .. } => None,
            };
            Ok(ImportAnswerRefusal {
                answer_seq: u64::try_from(seq).map_err(|_| {
                    LibraryError::PersistenceFailure(format!("corrupt answer {seq}"))
                })?,
                session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
                kind,
                code: refusal.code,
                reason: refusal.reason,
                retry: row.try_get::<bool, _>("retry")?,
            })
        })
        .collect()
}

/// A refused outcome's detail: the refusal's typed reason and its text.
#[derive(Deserialize)]
pub(super) struct StoredRefusal {
    pub(super) code: LibraryErrorCode,
    pub(super) reason: String,
}

/// One entry on a session's calibration kind (#2407 r13): a user's
/// decision (`answer` is `None`) or an answer of a started import that
/// reached it, with its import and what became of it on this session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalibrationEntry {
    pub seq: u64,
    pub answer: Option<(Uuid, ImportAnswerRecord)>,
    pub outcomes: std::collections::BTreeSet<ImportAnswerOutcome>,
}

/// Who a calibration write on a session's kind carries out: the user, whose
/// decision takes the next seq of the one sequence space, or import answer
/// `seq`, recorded applied there in the same transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecidedBy {
    User,
    Answer(u64),
}

pub(super) fn seq_value(seq: u64) -> Result<i64> {
    i64::try_from(seq).map_err(|_| LibraryError::InvalidInput(format!("answer {seq}")))
}

pub(super) fn revision_of(value: i64) -> Result<Revision> {
    Revision::try_from(value)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt revision {value}")))
}

pub(super) async fn outcome_row(
    conn: &mut SqliteConnection,
    answer_seq: u64,
    session_id: Uuid,
    outcome: ImportAnswerOutcome,
    detail: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO import_answer_outcomes \
         (answer_seq, session_id, outcome, detail, recorded_at) VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(seq_value(answer_seq)?)
    .bind(session_id.to_string())
    .bind(outcome.as_str())
    .bind(detail)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Record a calibration write on `session_id`'s `kind` as `decided`, in
/// the write's own transaction. A user's decision takes the next value of
/// `import_answers`' AUTOINCREMENT sequence, which the next answer then
/// passes: one counter for both.
pub async fn record_decided(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    kind: InputKind,
    decided: DecidedBy,
    at: &str,
) -> Result<()> {
    match decided {
        DecidedBy::Answer(seq) => {
            outcome_row(conn, seq, session_id, ImportAnswerOutcome::Applied, None).await
        }
        DecidedBy::User => {
            let seq: i64 = sqlx::query_scalar(
                "SELECT max(coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'import_answers'), 0), \
                     coalesce((SELECT max(seq) FROM import_answers), 0), \
                     coalesce((SELECT max(seq) FROM calibration_decisions), 0)) + 1",
            )
            .fetch_one(&mut *conn)
            .await?;
            sqlx::query(
                "INSERT INTO calibration_decisions (seq, session_id, kind, decided_at) \
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(seq)
            .bind(session_id.to_string())
            .bind(kind.as_str())
            .bind(at)
            .execute(&mut *conn)
            .await?;
            let moved =
                sqlx::query("UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'import_answers'")
                    .bind(seq)
                    .execute(&mut *conn)
                    .await?;
            if moved.rows_affected() == 0 {
                sqlx::query(
                    "INSERT INTO sqlite_sequence (name, seq) VALUES ('import_answers', ?1)",
                )
                .bind(seq)
                .execute(&mut *conn)
                .await?;
            }
            Ok(())
        }
    }
}

/// Append to the answer log the calibration and repin answers a revision of
/// the preview's items makes (LIB-FR-24): each question whose answer on some
/// items differs from the one the log gives them, as one answer about those
/// items. The log stays the one record of answers, so a decision #2404's
/// bindings take back is an answer with none. Run in the revision's
/// transaction, before the items are written.
pub(super) async fn append_answer_changes(
    conn: &mut SqliteConnection,
    id: Uuid,
    items: &[ImportItemRecord],
) -> Result<()> {
    let stored = load_import(conn, id).await?;
    let mut changes: Vec<(ImportAnswer, Vec<u32>)> = Vec::new();
    let mut change = |answer: ImportAnswer, seq: u32| match changes
        .iter_mut()
        .find(|(known, _)| *known == answer)
    {
        Some((_, seqs)) => seqs.push(seq),
        None => changes.push((answer, vec![seq])),
    };
    for record in items {
        let item = &record.item;
        let old = stored.items.iter().find(|old| old.item.seq == item.seq).map(|old| &old.item);
        let old_choices = old.map_or(&[][..], |old| old.calibration_choice.as_slice());
        let mut kinds: Vec<InputKind> = Vec::new();
        for choice in old_choices.iter().chain(&item.calibration_choice) {
            if !kinds.contains(&choice.kind) {
                kinds.push(choice.kind);
            }
        }
        for kind in kinds {
            let was = old_choices.iter().find(|choice| choice.kind == kind);
            let now = item.calibration_choice.iter().find(|choice| choice.kind == kind);
            if was != now {
                change(ImportAnswer::Calibration { kind, given: now.cloned() }, item.seq);
            }
        }
        let old_ticks = old.map_or(&[][..], |old| old.repin_opt_ins.as_slice());
        let mut sessions: Vec<Uuid> =
            old_ticks.iter().chain(&item.repin_opt_ins).map(|opt| opt.session_id).collect();
        sessions.sort_unstable();
        sessions.dedup();
        for session_id in sessions {
            let was = old_ticks.iter().find(|opt| opt.session_id == session_id);
            let now = item.repin_opt_ins.iter().find(|opt| opt.session_id == session_id);
            if was != now {
                change(ImportAnswer::Repin { session_id, given: now.cloned() }, item.seq);
            }
        }
    }
    let at = now()?;
    for (answer, seqs) in changes {
        sqlx::query(
            "INSERT INTO import_answers (op_id, items, answer, recorded_at) \
             VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(id.to_string())
        .bind(to_json(&seqs)?)
        .bind(to_json(&answer)?)
        .bind(&at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Set `item`'s answers as the latest answer about it to each question says.
pub(super) fn answered(item: &mut ImportItem, answers: &[ImportAnswerRecord]) {
    let mut latest: Vec<&ImportAnswer> = Vec::new();
    for record in answers.iter().filter(|record| record.items.contains(&item.seq)) {
        latest.retain(|known| !known.same_question(&record.answer));
        latest.push(&record.answer);
    }
    item.calibration_choice.clear();
    item.repin_opt_ins.clear();
    for answer in latest {
        match answer {
            ImportAnswer::Calibration { given: Some(given), .. } => {
                item.calibration_choice.push(given.clone());
            }
            ImportAnswer::Repin { given: Some(given), .. } => {
                item.repin_opt_ins.push(given.clone());
            }
            ImportAnswer::Calibration { given: None, .. }
            | ImportAnswer::Repin { given: None, .. } => {}
        }
    }
}

/// Refuse a write of import `id` unless `read_epoch` is its source path's
/// current availability epoch (STO-IMP-FR-06): a loss or return observed
/// since moved the epoch. With `available`, the source must also have been
/// there when last seen.
pub(super) async fn require_epoch(
    conn: &mut SqliteConnection,
    id: Uuid,
    current: Revision,
    read_epoch: u64,
    available: bool,
) -> Result<()> {
    let path: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT source_path FROM import_operations WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let row = match path {
        Some(path) => {
            sqlx::query(
                "SELECT f.epoch, f.present AS available FROM import_source_paths p \
                 JOIN import_source_folders f ON f.id = p.folder WHERE p.path = ?1",
            )
            .bind(source_key(&path_from_key(&path)?))
            .fetch_optional(&mut *conn)
            .await?
        }
        None => None,
    };
    let admitted = row.is_some_and(|row| {
        let epoch = row.try_get::<i64, _>("epoch").ok().and_then(|epoch| u64::try_from(epoch).ok());
        epoch == Some(read_epoch)
            && (!available || row.try_get::<bool, _>("available").unwrap_or(false))
    });
    if admitted {
        Ok(())
    } else {
        Err(conflict(id, current))
    }
}

/// The folder of import sources last seen at identity `seen`: its id, epoch
/// and whether it was there at the last look (STO-IMP-FR-06).
pub(super) async fn seen_folder(
    conn: &mut SqliteConnection,
    seen: &FileIdentity,
) -> Result<Option<(i64, i64, bool)>> {
    let rows = sqlx::query(
        "SELECT id, identity, epoch, present FROM import_source_folders \
         WHERE identity IS NOT NULL ORDER BY id",
    )
    .fetch_all(&mut *conn)
    .await?;
    for row in rows {
        let identity: FileIdentity = from_json(&row.try_get::<String, _>("identity")?)?;
        if identity.is_recorded(seen) || seen.is_recorded(&identity) {
            return Ok(Some((row.try_get("id")?, row.try_get("epoch")?, row.try_get("present")?)));
        }
    }
    Ok(None)
}

/// Move the epoch of `folder`, now seen there (`present`) or not: evidence
/// read through any spelling of it before no longer stands. Returns the new
/// epoch.
pub(super) async fn move_folder(
    conn: &mut SqliteConnection,
    folder: i64,
    present: bool,
) -> Result<i64> {
    let epoch = next_epoch(conn).await?;
    sqlx::query("UPDATE import_source_folders SET epoch = ?2, present = ?3 WHERE id = ?1")
        .bind(folder)
        .bind(epoch)
        .bind(present)
        .execute(&mut *conn)
        .await?;
    Ok(epoch)
}

/// An epoch no import source folder has had: one past the highest, since
/// epochs only grow.
pub(super) async fn next_epoch(conn: &mut SqliteConnection) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT coalesce(max(epoch), -1) + 1 FROM import_source_folders")
        .fetch_one(&mut *conn)
        .await?)
}

pub(super) fn as_epoch(epoch: i64) -> u64 {
    u64::try_from(epoch).unwrap_or(0)
}

/// The epoch key of an import source path (STO-IMP-FR-06): its components,
/// so `card`, `card/`, `card//` and `share/./card` are one source while
/// `card` and `cardx` stay two. Built once from the path's components, never
/// by comparing text: empty and `.` components drop, `..` stays (a link may
/// stand before it). A Windows path also folds ASCII case.
///
/// shortcut: non-ASCII case and links are not folded here; the folder
/// identity in [`seen_folder`] joins those once both spellings were seen.
pub(super) fn source_key(path: &NativePath) -> Vec<u8> {
    let (tag, units): (u8, Vec<u16>) = match path {
        NativePath::UnixBytes(bytes) => (0, bytes.iter().map(|&byte| u16::from(byte)).collect()),
        NativePath::WindowsUtf16(units) => (1, units.clone()),
    };
    let separator = |unit: u16| unit == u16::from(b'/') || (tag == 1 && unit == u16::from(b'\\'));
    let push = |key: &mut Vec<u8>, unit: u16| {
        if tag == 0 {
            key.push(u8::try_from(unit).unwrap_or(u8::MAX));
        } else {
            let folded =
                if (u16::from(b'A')..=u16::from(b'Z')).contains(&unit) { unit + 32 } else { unit };
            key.extend_from_slice(&folded.to_le_bytes());
        }
    };
    let mut key = vec![tag];
    if units.first().copied().is_some_and(separator) {
        push(&mut key, u16::from(b'/'));
    }
    let components = units
        .split(|&unit| separator(unit))
        .filter(|component| !component.is_empty() && *component != [u16::from(b'.')]);
    for (index, component) in components.enumerate() {
        if index > 0 {
            push(&mut key, u16::from(b'/'));
        }
        for &unit in component {
            push(&mut key, unit);
        }
    }
    key
}

/// Refuse Start, in its own transaction, while a Ready file still needs a
/// camera answer against the cameras now (LIB-FR-26): several cameras of its
/// model and none chosen, or a chosen camera since deleted or no longer of
/// its model. The check is [`camera_choice_state`], the same one Recheck
/// and the import view ask from, so nothing moves on an answer review would
/// ask again. Answering or excluding the file clears the way.
///
/// Otherwise record on each Ready file the camera that check settled on (its
/// answer, or the one camera of its model), in the same transaction: Copy,
/// Move, adoption and the camera deletion guard read that, never a question
/// an earlier Recheck saved.
pub(super) async fn settle_cameras(conn: &mut SqliteConnection, id: Uuid) -> Result<()> {
    let cameras = crate::rigs::cameras::load_cameras(conn).await?;
    let record = load_import(conn, id).await?;
    let unanswered: Vec<String> = record
        .items
        .iter()
        .filter(|record| record.item.phase == ImportItemPhase::Ready && !record.item.excluded)
        .filter(|record| {
            matches!(camera_choice_state(record, &cameras), CameraChoiceState::NeedsAnswer { .. })
        })
        .map(|record| record.item.relative_path.display())
        .collect();
    if unanswered.is_empty() {
        for record in &record.items {
            if record.item.phase != ImportItemPhase::Ready || record.item.excluded {
                continue;
            }
            let camera = camera_question(record, &cameras, true);
            if camera != record.item.camera {
                let mut settled = record.clone();
                settled.item.camera = camera;
                update_item(conn, id, &settled).await?;
            }
        }
        return Ok(());
    }
    Err(LibraryError::InvalidField {
        field: platevault_model::FieldPath::new("cameraChoice"),
        message: format!(
            "choose the camera for {}; with no matching camera, add one and recheck, or \
             exclude the file",
            unanswered.join(", ")
        ),
    })
}

pub(super) fn detail_of(record: &ImportItemRecord) -> StoredDetail {
    let item = &record.item;
    StoredDetail {
        relative_path: item.relative_path.clone(),
        size_bytes: item.size_bytes,
        image_type: item.image_type.clone(),
        excluded: item.excluded,
        framing_label: item.framing_label.clone(),
        target_choice: item.target_choice,
        target_id: item.target_id,
        camera_choice: item.camera_choice,
        camera: item.camera.clone(),
        role: item.role,
        fallbacks: item.fallbacks.clone(),
        omitted: item.omitted.clone(),
        rig: item.rig.clone(),
        unknown_filter: item.unknown_filter.clone(),
        duplicate: item.duplicate.clone(),
        block: item.block.clone(),
        landed: item.landed,
        indexed: item.indexed,
        observation: record.observation.clone(),
        evidence: record.evidence.clone(),
        metadata: record.metadata.clone(),
        written: record.written.clone(),
        indexed_asset: record.indexed_asset,
        read_epoch: record.read_epoch,
        change_ns: record.change_ns,
        added_root: record.added_root.clone(),
        decisions: record.decisions.clone(),
        shown: record.shown.clone(),
        frozen: record.frozen.clone(),
        unapplied: record.unapplied.clone(),
        decided: record.decided,
    }
}

pub(super) fn frame_type_text(frame_type: Option<NamingFrameType>) -> Option<&'static str> {
    frame_type.map(NamingFrameType::as_str)
}

// The stored `reason` and `detail` of item `seq`, when its row holds `source`.
pub(super) async fn stored_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    item: &ImportItemRecord,
) -> Result<Option<(bool, Option<String>, String)>> {
    let row: Option<(Vec<u8>, Option<String>, String)> = sqlx::query_as(
        "SELECT source_path, reason, detail FROM import_items WHERE op_id = ?1 AND seq = ?2",
    )
    .bind(id.to_string())
    .bind(i64::from(item.item.seq))
    .fetch_optional(&mut *conn)
    .await?;
    let source = path_key(&item.item.source_path);
    Ok(row.map(|(path, reason, detail)| (path == source, reason, detail)))
}

// Write a preview item: in place over the stored row of the same file, so
// every column this build doesn't name keeps its value (063 FR-029); a
// row of another file is replaced.
pub(super) async fn write_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    record: &ImportItemRecord,
) -> Result<()> {
    match stored_item(conn, id, record).await? {
        Some((true, reason, detail)) => {
            set_item(conn, id, record, reason.as_deref(), &detail, true).await
        }
        Some((false, ..)) => {
            sqlx::query("DELETE FROM import_items WHERE op_id = ?1 AND seq = ?2")
                .bind(id.to_string())
                .bind(i64::from(record.item.seq))
                .execute(&mut *conn)
                .await?;
            insert_item(conn, id, record).await
        }
        None => insert_item(conn, id, record).await,
    }
}

// Update the named columns of a stored item row, `reason` and `detail`
// patched over the stored text; `all` also sets the preview's columns.
pub(super) async fn set_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    record: &ImportItemRecord,
    reason: Option<&str>,
    detail: &str,
    all: bool,
) -> Result<()> {
    let item = &record.item;
    let reason = patched_opt(reason, item.reason.as_ref())?;
    let detail = patched(detail, &detail_of(record))?;
    let sql = if all {
        "UPDATE import_items SET phase = ?3, reason = ?4, detail = ?5, storage_op_id = ?6, \
         storage_seq = ?7, sha256 = ?9, classification = ?10, user_type = ?11, \
         destination_location_id = ?12, destination_path = ?13 \
         WHERE op_id = ?1 AND seq = ?2 AND source_path = ?8"
    } else {
        "UPDATE import_items SET phase = ?3, reason = ?4, detail = ?5, storage_op_id = ?6, \
         storage_seq = ?7 WHERE op_id = ?1 AND seq = ?2 AND source_path = ?8"
    };
    let mut query = sqlx::query(sql)
        .bind(id.to_string())
        .bind(i64::from(item.seq))
        .bind(to_text(&item.phase)?)
        .bind(reason)
        .bind(detail)
        .bind(record.storage.map(|storage| storage.operation_id.to_string()))
        .bind(record.storage.map(|storage| i64::from(storage.seq)))
        .bind(path_key(&item.source_path));
    if all {
        query = query
            .bind(item.sha256.as_deref())
            .bind(frame_type_text(item.classification))
            .bind(frame_type_text(item.user_type))
            .bind(item.destination_location_id.map(|location| location.to_string()))
            .bind(item.destination_path.as_ref().map(path_key));
    }
    let updated = query.execute(&mut *conn).await?.rows_affected();
    if updated == 0 {
        return Err(LibraryError::NotFound(format!("import {id} item {}", item.seq)));
    }
    Ok(())
}

pub(super) async fn insert_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    record: &ImportItemRecord,
) -> Result<()> {
    let item = &record.item;
    let reason = item.reason.as_ref().map(to_json).transpose()?;
    let detail = to_json(&detail_of(record))?;
    sqlx::query(
        "INSERT INTO import_items (op_id, seq, source_path, sha256, classification, user_type, \
         destination_location_id, destination_path, phase, reason, detail, storage_op_id, \
         storage_seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )
    .bind(id.to_string())
    .bind(i64::from(item.seq))
    .bind(path_key(&item.source_path))
    .bind(item.sha256.as_deref())
    .bind(frame_type_text(item.classification))
    .bind(frame_type_text(item.user_type))
    .bind(item.destination_location_id.map(|location| location.to_string()))
    .bind(item.destination_path.as_ref().map(path_key))
    .bind(to_text(&item.phase)?)
    .bind(reason)
    .bind(detail)
    .bind(record.storage.map(|storage| storage.operation_id.to_string()))
    .bind(record.storage.map(|storage| i64::from(storage.seq)))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Refuse unless `id` is a preview at `expected`.
pub(super) async fn require_preview(
    conn: &mut SqliteConnection,
    id: Uuid,
    expected: Revision,
) -> Result<()> {
    let (state, current) = operation_head(conn, id).await?;
    if current != expected {
        return Err(conflict(id, current));
    }
    if state != ImportState::Previewed {
        return Err(LibraryError::InvalidInput(
            "an import that has started is no longer a preview".into(),
        ));
    }
    Ok(())
}

pub(super) async fn update_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    record: &ImportItemRecord,
) -> Result<()> {
    // Progress patches the stored columns as a preview edit does (063 FR-029).
    let Some((true, reason, detail)) = stored_item(conn, id, record).await? else {
        return Err(LibraryError::NotFound(format!("import {id} item {}", record.item.seq)));
    };
    set_item(conn, id, record, reason.as_deref(), &detail, false).await
}

// One import read in its own read transaction, so a commit between its row
// and its items cannot pair them. `between` runs after the row is read;
// production passes a no-op.
pub(super) async fn load_import_snapshot<F, Fut>(
    conn: &mut SqliteConnection,
    id: Uuid,
    between: F,
) -> Result<ImportRecord>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let record = read_import(&mut snapshot, id, between).await?;
    snapshot.rollback().await?;
    Ok(record)
}

// Reads on the caller's transaction.
pub(super) async fn load_import(conn: &mut SqliteConnection, id: Uuid) -> Result<ImportRecord> {
    read_import(conn, id, || async {}).await
}

// `between` runs after the operation row is read; production passes a no-op.
pub(super) async fn read_import<F, Fut>(
    conn: &mut SqliteConnection,
    id: Uuid,
    between: F,
) -> Result<ImportRecord>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let row = sqlx::query(
        "SELECT source_id, source_path, source_identity, mode, state, choices, split_override, \
         started_margins, revision, created_at, updated_at, settled_at FROM import_operations \
         WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("import {id}")))?;
    between().await;
    let rows = sqlx::query(
        "SELECT seq, source_path, sha256, classification, user_type, destination_location_id, \
         destination_path, phase, reason, detail, storage_op_id, storage_seq \
         FROM import_items WHERE op_id = ?1 ORDER BY seq",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let answers = read_answers(conn, id).await?;
    let refusals = read_refusals(conn, id).await?;
    let mut items: Vec<ImportItemRecord> = rows.iter().map(item_from_row).collect::<Result<_>>()?;
    for item in &mut items {
        answered(&mut item.item, &answers);
        item.item.answer_refusals = answers
            .iter()
            .filter(|answer| answer.items.contains(&item.item.seq))
            .flat_map(|answer| refusals.iter().filter(move |r| r.answer_seq == answer.seq))
            .cloned()
            .collect();
    }
    Ok(ImportRecord {
        id,
        source_id: row
            .try_get::<Option<String>, _>("source_id")?
            .as_deref()
            .map(parse_uuid)
            .transpose()?,
        source_path: path_from_key(&row.try_get::<Vec<u8>, _>("source_path")?)?,
        source_identity: from_json(&row.try_get::<String, _>("source_identity")?)?,
        mode: row.try_get::<Option<String>, _>("mode")?.as_deref().map(from_text).transpose()?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        choices: from_json(&row.try_get::<String, _>("choices")?)?,
        split_override: row
            .try_get::<Option<String>, _>("split_override")?
            .as_deref()
            .map(from_json)
            .transpose()?,
        started_margins: row
            .try_get::<Option<String>, _>("started_margins")?
            .as_deref()
            .map(from_json)
            .transpose()?,
        revision: revision(row.try_get("revision")?)?,
        items,
        answers,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        settled_at: row.try_get("settled_at")?,
    })
}

pub(super) fn frame_type_of(text: Option<String>) -> Result<Option<NamingFrameType>> {
    text.map(|text| {
        NamingFrameType::from_stored(&text).ok_or_else(|| {
            LibraryError::PersistenceFailure(format!("corrupt import frame type {text}"))
        })
    })
    .transpose()
}

pub(super) fn item_from_row(row: &SqliteRow) -> Result<ImportItemRecord> {
    let seq: i64 = row.try_get("seq")?;
    let seq = u32::try_from(seq)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt import item {seq}")))?;
    let detail: StoredDetail = from_json(&row.try_get::<String, _>("detail")?)?;
    let storage = match row.try_get::<Option<String>, _>("storage_op_id")? {
        Some(operation) => {
            let storage_seq: i64 = row.try_get("storage_seq")?;
            Some(StorageRef {
                operation_id: parse_uuid(&operation)?,
                seq: u32::try_from(storage_seq).map_err(|_| {
                    LibraryError::PersistenceFailure(format!("corrupt storage item {storage_seq}"))
                })?,
            })
        }
        None => None,
    };
    let phase: ImportItemPhase = from_text(&row.try_get::<String, _>("phase")?)?;
    let reason: Option<ItemReason> =
        row.try_get::<Option<String>, _>("reason")?.as_deref().map(from_json).transpose()?;
    Ok(ImportItemRecord {
        item: ImportItem {
            seq,
            source_path: path_from_key(&row.try_get::<Vec<u8>, _>("source_path")?)?,
            relative_path: detail.relative_path,
            size_bytes: detail.size_bytes,
            sha256: row.try_get("sha256")?,
            image_type: detail.image_type,
            classification: frame_type_of(row.try_get("classification")?)?,
            user_type: frame_type_of(row.try_get("user_type")?)?,
            excluded: detail.excluded,
            framing_label: detail.framing_label,
            target_choice: detail.target_choice,
            calibration_choice: Vec::new(),
            repin_opt_ins: Vec::new(),
            answer_refusals: Vec::new(),
            target_id: detail.target_id,
            camera_choice: detail.camera_choice,
            camera: detail.camera,
            role: detail.role,
            destination_location_id: row
                .try_get::<Option<String>, _>("destination_location_id")?
                .as_deref()
                .map(parse_uuid)
                .transpose()?,
            destination_path: row
                .try_get::<Option<Vec<u8>>, _>("destination_path")?
                .as_deref()
                .map(path_from_key)
                .transpose()?,
            fallbacks: detail.fallbacks,
            omitted: detail.omitted,
            rig: detail.rig,
            unknown_filter: detail.unknown_filter,
            phase,
            duplicate: detail.duplicate,
            block: detail.block,
            reason,
            landed: detail.landed,
            indexed: detail.indexed,
        },
        observation: detail.observation,
        evidence: detail.evidence,
        metadata: detail.metadata,
        storage,
        written: detail.written,
        indexed_asset: detail.indexed_asset,
        read_epoch: detail.read_epoch,
        change_ns: detail.change_ns,
        added_root: detail.added_root,
        decisions: detail.decisions,
        shown: detail.shown,
        frozen: detail.frozen,
        unapplied: detail.unapplied,
        decided: detail.decided,
    })
}
