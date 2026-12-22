// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// Who writes a library session's decisions (its calibration kinds and its
/// Target or equipment confirmation).
#[derive(Clone, Copy, Debug)]
pub enum SessionWrite<'a> {
    /// The user, from the library: refused while an import job holds the
    /// session.
    User,
    /// Import `op`'s worker applying its frozen decision: only to the
    /// session with exactly these members, the ones the review showed. The
    /// write's transaction owns `op`'s held sessions ([`own`]). `rejoin`
    /// says whether a session holding more than `members` may be reached
    /// ([`Rejoin`]).
    Frozen { op: Uuid, members: &'a BTreeSet<Uuid>, rejoin: Rejoin },
    /// [`Self::Frozen`] confirming or pinning input `input`: the write
    /// reaches only that input, and a raw set must hold exactly the
    /// calibration `files` the review showed, checked in the same
    /// transaction. `files` is `None` for a master, which has no members.
    FrozenPin {
        op: Uuid,
        members: &'a BTreeSet<Uuid>,
        rejoin: Rejoin,
        input: Uuid,
        files: Option<&'a BTreeSet<Uuid>>,
    },
}

/// Whether a frozen write may reach a library session holding more than
/// its `members`: the import's own lights, which may have rejoined it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejoin {
    /// Only the session with exactly `members` (a repin's receiver, a
    /// Target filing).
    Exact,
    /// Also a session whose live members include all of `members`, every
    /// other one a frame another import indexed, while the writing import
    /// holds it: the hold, taken when its lights landed, keeps every other
    /// writer out. A scan-indexed extra refuses (fails closed).
    WhileHeld,
    /// [`Self::WhileHeld`], or the user's Retry of an answer of a settled
    /// import, which holds nothing: the same members rule, without the hold.
    /// Another job holding the session still refuses it.
    SettledRetry,
}

/// Whether the session a frozen write reaches is the one its review showed:
/// exactly `members`, or as `rejoin` allows.
pub(super) async fn members_hold(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    op: Uuid,
    members: &BTreeSet<Uuid>,
    rejoin: Rejoin,
) -> Result<bool> {
    let live = live_members(conn, session_id).await?;
    if live == *members {
        return Ok(true);
    }
    if rejoin == Rejoin::Exact || members.is_empty() || !live.is_superset(members) {
        return Ok(false);
    }
    // Every extra member is a frame an import indexed (another import's, or
    // this import's own frames another answer is about): a light a scan
    // indexed (after Start, say) is one no review showed, so it refuses.
    for extra in live.difference(members) {
        let imported: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM import_items \
             WHERE json_extract(detail, '$.indexedAsset') = ?1 LIMIT 1",
        )
        .bind(extra.to_string())
        .fetch_optional(&mut *conn)
        .await?;
        if imported.is_none() {
            return Ok(false);
        }
    }
    if rejoin == Rejoin::SettledRetry {
        return Ok(true);
    }
    let held: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM session_holds WHERE session_id = ?1 AND op_id = ?2")
            .bind(session_id.to_string())
            .bind(op.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    Ok(held.is_some())
}

impl SessionWrite<'_> {
    /// The input a frozen write may confirm or pin, if it names one.
    #[must_use]
    pub const fn input(&self) -> Option<Uuid> {
        match self {
            Self::FrozenPin { input, .. } => Some(*input),
            Self::User | Self::Frozen { .. } => None,
        }
    }
}

/// The guard a write of a library session's decisions passes, in the write's
/// transaction. One rule for every writer: the write is refused (`Conflict`,
/// changing nothing) while any job other than the writer holds the session
/// (`session_holds`, one row per holding job), and a frozen write also when
/// the session or its input no longer is what the review showed. The
/// storage triggers on every decision table refuse the same writes on their
/// own; this names the session in the `Conflict`.
pub async fn guard_session_write(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    write: SessionWrite<'_>,
) -> Result<()> {
    let current: i64 = sqlx::query_scalar("SELECT grouping_revision FROM sessions WHERE id = ?1")
        .bind(session_id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .unwrap_or(0);
    let refused = || LibraryError::Conflict {
        id: session_id,
        current: u64::try_from(current).unwrap_or_default(),
        successors: Vec::new(),
    };
    match write {
        SessionWrite::Frozen { op, members, rejoin } => {
            if !members_hold(conn, session_id, op, members, rejoin).await? {
                return Err(refused());
            }
            own(conn, op).await?;
        }
        SessionWrite::FrozenPin { op, members, rejoin, input, files } => {
            if !members_hold(conn, session_id, op, members, rejoin).await? {
                return Err(refused());
            }
            if let Some(files) = files {
                if live_members(conn, input).await? != *files {
                    return Err(refused());
                }
            }
            own(conn, op).await?;
        }
        SessionWrite::User => {}
    }
    if held_by_another(conn, session_id).await? {
        return Err(refused());
    }
    Ok(())
}

/// Whether a job other than `op` holds `session_id`.
pub(super) async fn held_by_other_than(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    op: Uuid,
) -> Result<bool> {
    let held: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM session_holds WHERE session_id = ?1 AND op_id <> ?2")
            .bind(session_id.to_string())
            .bind(op.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    Ok(held.is_some())
}

/// Whether a job other than the current transaction's worker holds
/// `session_id` (any job, outside a worker): the hold triggers refuse its
/// decision writes.
pub async fn held_by_another(conn: &mut SqliteConnection, session_id: Uuid) -> Result<bool> {
    let held: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM session_holds WHERE session_id = ?1 \
         AND op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1)",
    )
    .bind(session_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(held.is_some())
}

/// Make the current transaction import `op`'s worker: the hold triggers let
/// it write the sessions `op` holds. Only that worker calls it; `write_txn!`
/// clears it before every commit ([`disown`]).
pub async fn own(conn: &mut SqliteConnection, op: Uuid) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO session_hold_owner (id, op_id) VALUES (1, ?1)")
        .bind(op.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// End the current transaction's ownership ([`own`]): the end of every
/// `write_txn!`, before its commit.
pub async fn disown(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("DELETE FROM session_hold_owner").execute(&mut *conn).await?;
    Ok(())
}

/// [`disown`], then commit and answer `value`: the end of every `write_txn!`.
pub async fn disown_and_commit<T>(mut txn: crate::WriteTxn<'_>, value: T) -> Result<T> {
    disown(txn.conn()).await?;
    txn.commit_with(value).await
}

/// Opening the catalog turns every Running import Interrupted: no worker of
/// this process runs it yet, so its owner is gone. Its holds stay, and
/// Retry resumes it. A stray worker ownership is cleared. Returns the
/// imports it turned, so the library can index what they landed.
pub async fn recover_imports(conn: &mut SqliteConnection) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "UPDATE import_operations SET state = 'interrupted', updated_at = ?1 \
         WHERE state = 'running' RETURNING id",
    )
    .bind(now()?)
    .fetch_all(&mut *conn)
    .await?;
    disown(conn).await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// Hold, in the transaction that makes them visible, the library sessions a
/// started import's landed lights are in: one row per holding job, so two
/// jobs whose lights land in one session both hold it until each settles.
/// Run where a regroup publishes membership (a scan's batch and its finish,
/// a correction).
pub async fn publish_holds(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO session_holds (session_id, op_id) \
         SELECT DISTINCT a.session_id, i.op_id FROM import_operations o \
         JOIN import_items i ON i.op_id = o.id \
         JOIN assets a ON a.location_id = i.destination_location_id \
             AND a.path_key = i.destination_path \
         WHERE o.state IN ('running', 'interrupted') \
             AND json_extract(i.detail, '$.landed') = 1 AND a.session_id IS NOT NULL",
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The frames a session holds now.
pub(super) async fn live_members(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<BTreeSet<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM live_assets WHERE session_id = ?1")
        .bind(session_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// Freeze, in Start's transaction, each library session a repin opt-in
/// reaches: `frozen` holds what the checked token showed, and each must
/// still be the session now (its members and calibration generation) or
/// Start is `Conflict`. An opt-in with no frozen session is `Conflict` too.
pub(super) async fn freeze_receivers(
    conn: &mut SqliteConnection,
    id: Uuid,
    frozen: &[FrozenSession],
) -> Result<()> {
    for session in frozen {
        let generation: Option<i64> =
            sqlx::query_scalar("SELECT generation FROM session_calibration WHERE session_id = ?1")
                .bind(session.session_id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
        let same_generation =
            generation.and_then(|g| u64::try_from(g).ok()) == Some(session.generation);
        if !same_generation || live_members(conn, session.session_id).await? != session.members {
            let (_, current) = operation_head(conn, id).await?;
            return Err(conflict(id, current));
        }
        // A receiver another job holds is that job's until it settles: Start
        // cannot freeze a decision it may never apply.
        if held_by_other_than(conn, session.session_id, id).await? {
            let (_, current) = operation_head(conn, id).await?;
            return Err(conflict(id, current));
        }
        sqlx::query("INSERT OR IGNORE INTO session_holds (session_id, op_id) VALUES (?1, ?2)")
            .bind(session.session_id.to_string())
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    let record = load_import(conn, id).await?;
    for mut item in record.items {
        if item.item.excluded {
            continue;
        }
        let mut reached = Vec::new();
        for opt in &item.item.repin_opt_ins {
            let Some(session) = frozen.iter().find(|s| s.session_id == opt.session_id) else {
                return Err(conflict(id, record.revision));
            };
            reached.push(session.clone());
        }
        // Each library raw set an Accept reviewed, as it is now: execution
        // confirms it only while it holds these files. A raw set whose
        // grouping moved since the review showed it makes Start a Conflict.
        for choice in &item.item.calibration_choice {
            let accepted = match (&choice.choice, &choice.reviewed) {
                (ImportCalibrationChoice::Accept, Some(reviewed)) => {
                    reviewed.input_id.map(|set| (set, reviewed.revision))
                }
                _ => None,
            };
            let Some((set, shown)) = accepted else { continue };
            let grouping: Option<i64> =
                sqlx::query_scalar("SELECT grouping_revision FROM sessions WHERE id = ?1")
                    .bind(set.to_string())
                    .fetch_optional(&mut *conn)
                    .await?;
            let Some(grouping) = grouping else { continue };
            let grouping = revision(grouping)?;
            if shown != Some(grouping) {
                return Err(conflict(id, record.revision));
            }
            if reached.iter().all(|frozen| frozen.session_id != set) {
                reached.push(FrozenSession {
                    session_id: set,
                    generation: grouping,
                    members: live_members(conn, set).await?,
                });
            }
        }
        if reached.is_empty() {
            continue;
        }
        item.frozen = reached;
        update_item(conn, id, &item).await?;
    }
    Ok(())
}

pub(super) fn check_sequence(items: &[ImportItemRecord]) -> Result<()> {
    for (index, record) in items.iter().enumerate() {
        if usize::try_from(record.item.seq).ok() != Some(index) {
            return Err(LibraryError::InvalidInput(format!(
                "import item {} is out of sequence",
                record.item.seq
            )));
        }
    }
    Ok(())
}
