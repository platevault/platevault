// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Record what became of answer `answer_seq` on `session_id`. Each
    /// outcome is recorded once; an applied answer is never applied there
    /// again.
    ///
    /// # Errors
    /// `PersistenceFailure` when the write fails.
    pub async fn record_answer_outcome(
        &self,
        answer_seq: u64,
        session_id: Uuid,
        outcome: ImportAnswerOutcome,
        detail: Option<&str>,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            outcome_row(conn, answer_seq, session_id, outcome, detail).await?;
        });
        Ok(())
    }

    /// What became of each answer of import `id` on each session: (answer
    /// seq, session) to its outcomes, each with its detail.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn answer_outcomes(
        &self,
        id: Uuid,
    ) -> Result<BTreeMap<(u64, Uuid), BTreeMap<ImportAnswerOutcome, Option<String>>>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT p.answer_seq, p.session_id, p.outcome, p.detail \
             FROM import_answer_outcomes p \
             JOIN import_answers a ON a.seq = p.answer_seq WHERE a.op_id = ?1",
        )
        .bind(id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        let mut outcomes: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
        for row in &rows {
            let seq: i64 = row.try_get("answer_seq")?;
            let seq = u64::try_from(seq)
                .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt answer {seq}")))?;
            let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
            let text: String = row.try_get("outcome")?;
            let outcome = ImportAnswerOutcome::parse(&text).ok_or_else(|| {
                LibraryError::PersistenceFailure(format!("corrupt answer outcome {text}"))
            })?;
            outcomes
                .entry((seq, session))
                .or_default()
                .insert(outcome, row.try_get::<Option<String>, _>("detail")?);
        }
        Ok(outcomes)
    }

    /// Record that answers reached sessions: each (answer seq, session,
    /// kind) once. From then on the answer counts toward that kind's target.
    ///
    /// # Errors
    /// `PersistenceFailure` when the write fails.
    pub async fn bind_answer_sessions(&self, reached: &[(u64, Uuid, InputKind)]) -> Result<()> {
        if reached.is_empty() {
            return Ok(());
        }
        write_txn!(self, |conn| {
            let at = now()?;
            for (seq, session_id, kind) in reached {
                sqlx::query(
                    "INSERT OR IGNORE INTO import_answer_sessions \
                     (answer_seq, session_id, kind, recorded_at) VALUES (?1, ?2, ?3, ?4)",
                )
                .bind(seq_value(*seq)?)
                .bind(session_id.to_string())
                .bind(kind.as_str())
                .bind(&at)
                .execute(&mut *conn)
                .await?;
            }
        });
        Ok(())
    }

    /// The (session, kind) pairs answer `seq` reached.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn answer_sessions(&self, seq: u64) -> Result<Vec<(Uuid, InputKind)>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT session_id, kind FROM import_answer_sessions WHERE answer_seq = ?1 \
             ORDER BY session_id, kind",
        )
        .bind(seq_value(seq)?)
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok((
                    parse_uuid(&row.try_get::<String, _>("session_id")?)?,
                    from_text(&row.try_get::<String, _>("kind")?)?,
                ))
            })
            .collect()
    }

    /// Every entry on `session_id`'s `kind`, by seq: the user's decisions
    /// and the answers of started imports that reached it, each answer with
    /// its import and what became of it there.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn calibration_entries(
        &self,
        session_id: Uuid,
        kind: InputKind,
    ) -> Result<Vec<CalibrationEntry>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT seq, NULL AS op_id, NULL AS items, NULL AS answer FROM calibration_decisions \
                 WHERE session_id = ?1 AND kind = ?2 \
             UNION ALL \
             SELECT a.seq, a.op_id, a.items, a.answer FROM import_answer_sessions b \
                 JOIN import_answers a ON a.seq = b.answer_seq \
                 JOIN import_operations o ON o.id = a.op_id \
                 WHERE b.session_id = ?1 AND b.kind = ?2 AND o.state <> 'previewed' \
             ORDER BY 1",
        )
        .bind(session_id.to_string())
        .bind(kind.as_str())
        .fetch_all(&mut *conn)
        .await?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in &rows {
            let seq: i64 = row.try_get("seq")?;
            let seq = u64::try_from(seq)
                .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt entry {seq}")))?;
            let answer = match row.try_get::<Option<String>, _>("op_id")? {
                None => None,
                Some(op) => Some((
                    parse_uuid(&op)?,
                    ImportAnswerRecord {
                        seq,
                        items: from_json(&row.try_get::<String, _>("items")?)?,
                        answer: from_json(&row.try_get::<String, _>("answer")?)?,
                    },
                )),
            };
            let mut outcomes = std::collections::BTreeSet::new();
            if answer.is_some() {
                let found: Vec<String> = sqlx::query_scalar(
                    "SELECT outcome FROM import_answer_outcomes \
                     WHERE answer_seq = ?1 AND session_id = ?2",
                )
                .bind(seq_value(seq)?)
                .bind(session_id.to_string())
                .fetch_all(&mut *conn)
                .await?;
                for text in found {
                    outcomes.insert(ImportAnswerOutcome::parse(&text).ok_or_else(|| {
                        LibraryError::PersistenceFailure(format!("corrupt answer outcome {text}"))
                    })?);
                }
            }
            entries.push(CalibrationEntry { seq, answer, outcomes });
        }
        Ok(entries)
    }

    /// The imports whose answers can still need a write: those still open
    /// (previewed, running or interrupted), those holding an answer with
    /// no outcome yet, and those with an answer bound only to sessions a
    /// regroup has since superseded, so it binds to their successors.
    ///
    /// shortcut: an answer whose frames are all gone stays in this set and is
    /// read again at each settle point; prune it if that ever costs.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn imports_with_open_answers(&self) -> Result<Vec<Uuid>> {
        let mut conn = self.reader().await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT a.op_id FROM import_answers a \
             JOIN import_operations o ON o.id = a.op_id \
             WHERE o.state IN ('previewed', 'running', 'interrupted') \
                OR NOT EXISTS (SELECT 1 FROM import_answer_outcomes p \
                               WHERE p.answer_seq = a.seq) \
                OR (EXISTS (SELECT 1 FROM import_answer_sessions b \
                            JOIN sessions s ON s.id = b.session_id \
                            WHERE b.answer_seq = a.seq AND s.superseded_by IS NOT NULL) \
                    AND NOT EXISTS (SELECT 1 FROM import_answer_sessions b \
                            JOIN sessions s ON s.id = b.session_id \
                            WHERE b.answer_seq = a.seq AND s.superseded_by IS NULL)) \
             ORDER BY a.op_id",
        )
        .fetch_all(&mut *conn)
        .await?;
        ids.iter().map(|id| parse_uuid(id)).collect()
    }

    /// The calibration input `id` names as it reads now: an adopted master
    /// at its revision, or a current session's raw set at its grouping
    /// revision; `None` for neither.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn current_input(&self, id: Uuid) -> Result<Option<InputRef>> {
        let mut conn = self.reader().await?;
        let master: Option<i64> =
            sqlx::query_scalar("SELECT revision FROM adopted_masters WHERE id = ?1")
                .bind(id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
        if let Some(revision) = master {
            return Ok(Some(InputRef::Master { master_id: id, revision: revision_of(revision)? }));
        }
        let session: Option<i64> = sqlx::query_scalar(
            "SELECT grouping_revision FROM sessions WHERE id = ?1 AND superseded_by IS NULL",
        )
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
        session
            .map(|revision| {
                Ok(InputRef::RawSet { session_id: id, grouping_revision: revision_of(revision)? })
            })
            .transpose()
    }

    /// Whether an import other than `op` holds `session_id` now
    /// (`session_holds`): a frozen write of `op` waits for it to settle.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn session_held_by_other(&self, session_id: Uuid, op: Uuid) -> Result<bool> {
        let mut conn = self.reader().await?;
        held_by_other_than(&mut conn, session_id, op).await
    }

    /// The current sessions holding any of these frames, as a Target
    /// confirmation expects them: the sessions an import's lights formed.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn sessions_holding(
        &self,
        asset_ids: &std::collections::BTreeSet<Uuid>,
    ) -> Result<Vec<ExpectedSession>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT DISTINCT s.id, s.grouping_revision, s.decision_revision FROM assets a \
             JOIN sessions s ON s.id = a.session_id WHERE s.superseded_by IS NULL \
             AND a.id IN (SELECT value FROM json_each(?1)) ORDER BY s.id",
        )
        .bind(super::super::json_ids(asset_ids)?)
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(ExpectedSession {
                    session_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                    grouping_revision: revision(row.try_get("grouping_revision")?)?,
                    decision_revision: revision(row.try_get("decision_revision")?)?,
                })
            })
            .collect()
    }
}
