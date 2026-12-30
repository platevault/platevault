// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Targets, equipment and session associations.

use platevault_model::ActivitySubject;
use sqlx::Connection;

use super::settings_activity::insert_created_by;

use super::{
    check_expected_sessions, confirm_one, import, kind_text, load_association, load_equipment,
    load_session_row, load_target, member_basis, next_counter, next_revision, now, parse_uuid,
    record_suggestion, regroup_sessions, revision, rigs, settings_audit, targets_in_cone, to_json,
    upsert_association, upsert_equipment, upsert_target, user_owned, validate_equipment,
    validate_target, Association, AssociationKind, AssociationState, BTreeMap, BTreeSet, Catalog,
    Cause, Confirmer, Equipment, EvidenceItem, ExpectedSession, Grouping, LibraryError, Provenance,
    Result, Revision, SessionLineage, SessionWrite, SqliteConnection, SuggestedAssociation,
    TargetCandidate, TargetCone, TargetRecord, Uuid, ASSESSMENT_CONFLICT_RULE, MAX_PAGE,
};

impl Catalog {
    /// Save a user/provider target explicitly; `None` creates, `Some` updates by CAS.
    ///
    /// Alias keys are stored exactly as normalized by the shared target normalizer.
    ///
    /// # Errors
    /// `Conflict` when the id exists on create or the revision is stale; `NotFound`
    /// for an update of an unknown target; `InvalidInput` for invalid fields.
    pub async fn save_target(
        &self,
        candidate: &TargetCandidate,
        expected_revision: Option<Revision>,
    ) -> Result<TargetRecord> {
        validate_target(candidate)?;
        let record = write_txn!(self, |conn| {
            let current: Option<i64> =
                sqlx::query_scalar("SELECT decision_revision FROM targets WHERE id = ?1")
                    .bind(candidate.id.to_string())
                    .fetch_optional(&mut *conn)
                    .await?;
            let revision = next_revision(candidate.id, current, expected_revision, "target")?;
            upsert_target(conn, candidate, revision).await?;
            next_counter(conn, "target_generation").await?;
            load_target(conn, candidate.id).await?
        });
        Ok(record)
    }

    /// Durably record a bundled seed catalog fact without any user adoption.
    ///
    /// Only `Provenance::Seed` candidates are accepted and the stored record keeps
    /// that provenance. An identical stored fact is returned unchanged; a changed
    /// seed fact is refreshed with the next revision; a user, provider or other
    /// record with the same id is returned unchanged and never overwritten.
    ///
    /// # Errors
    /// `InvalidInput` for a non-seed candidate or invalid fields.
    pub async fn record_seed_target(&self, candidate: &TargetCandidate) -> Result<TargetRecord> {
        if !matches!(candidate.provenance, Provenance::Seed { .. }) {
            return Err(LibraryError::InvalidInput(
                "seed facts need seed provenance; user and provider targets use save_target".into(),
            ));
        }
        validate_target(candidate)?;
        let mut stored = candidate.clone();
        stored.designation = stored.designation.trim().to_owned();
        let record = write_txn!(self, |conn| {
            let existing = match load_target(conn, candidate.id).await {
                Ok(record) => Some(record),
                Err(LibraryError::NotFound(_)) => None,
                Err(error) => return Err(error),
            };
            match existing {
                Some(record)
                    if record.candidate == stored
                        || !matches!(record.candidate.provenance, Provenance::Seed { .. }) =>
                {
                    record
                }
                existing => {
                    let revision = existing.map_or(1, |record| record.decision_revision + 1);
                    upsert_target(conn, &stored, revision).await?;
                    next_counter(conn, "target_generation").await?;
                    load_target(conn, candidate.id).await?
                }
            }
        });
        Ok(record)
    }

    /// Monotonic generation of saved target records, advanced in the same
    /// transaction as every committed target write and unchanged by refusals or
    /// no-op seed facts. Callers may cache [`Self::list_targets`] pages against it.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn target_generation(&self) -> Result<u64> {
        let mut conn = self.reader().await?;
        let value: i64 =
            sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'target_generation'")
                .fetch_one(&mut *conn)
                .await?;
        revision(value)
    }

    /// # Errors
    /// `NotFound` for an unknown target.
    pub async fn target(&self, id: Uuid) -> Result<TargetRecord> {
        let mut conn = self.reader().await?;
        let mut tx = conn.begin().await?;
        let record = load_target(&mut tx, id).await?;
        tx.commit().await?;
        Ok(record)
    }

    /// Saved targets matching every supplied filter: exact normalized alias keys
    /// and/or a sky cone (shared spherical separation). No filter lists all.
    ///
    /// # Errors
    /// `InvalidInput` for an invalid cone.
    pub async fn find_targets(
        &self,
        alias_keys: &[String],
        area: Option<TargetCone>,
        limit: u32,
    ) -> Result<Vec<TargetRecord>> {
        if let Some(area) = &area {
            area.validate()?;
        }
        let limit = usize::try_from(limit.min(MAX_PAGE)).unwrap_or(usize::MAX);
        // One snapshot: the ids and each target's row and aliases agree.
        let mut reader = self.reader().await?;
        let mut conn = reader.begin().await?;
        let mut ids: Option<BTreeSet<Uuid>> = None;
        if !alias_keys.is_empty() {
            let rows: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT target_id FROM target_aliases \
                 WHERE normalized IN (SELECT value FROM json_each(?1))",
            )
            .bind(to_json(&alias_keys)?)
            .fetch_all(&mut *conn)
            .await?;
            ids = Some(rows.iter().map(|id| parse_uuid(id)).collect::<Result<_>>()?);
        }
        if let Some(area) = area {
            let inside = targets_in_cone(&mut conn, &area).await?;
            ids = Some(match ids {
                Some(ids) => ids.intersection(&inside).copied().collect(),
                None => inside,
            });
        }
        let ids = if let Some(ids) = ids {
            ids
        } else {
            let rows: Vec<String> =
                sqlx::query_scalar("SELECT id FROM targets").fetch_all(&mut *conn).await?;
            rows.iter().map(|id| parse_uuid(id)).collect::<Result<_>>()?
        };
        let mut records = Vec::with_capacity(ids.len());
        for id in ids {
            records.push(load_target(&mut conn, id).await?);
        }
        records.sort_by(|a, b| {
            (&a.candidate.designation, a.candidate.id)
                .cmp(&(&b.candidate.designation, b.candidate.id))
        });
        records.truncate(limit);
        conn.commit().await?;
        Ok(records)
    }

    /// Confirm a Target for sessions explicitly; capture identity is unchanged.
    ///
    /// # Errors
    /// `Conflict` (with successors for superseded sessions) for stale input.
    pub async fn associate_target(
        &self,
        expected: &[ExpectedSession],
        target_id: Uuid,
    ) -> Result<Vec<Association>> {
        self.confirm_association(expected, AssociationKind::Target, target_id, SessionWrite::User)
            .await
    }

    /// Confirm a Target because `rule` found every condition met, with its
    /// `evidence`. The row is `Inferred`, logged as the system's
    /// `target_auto_confirm`; rescans keep it and a person's later choice replaces it.
    ///
    /// # Errors
    /// As for [`Self::associate_target`].
    pub async fn associate_target_by_rule(
        &self,
        expected: &[ExpectedSession],
        target_id: Uuid,
        rule: &str,
        evidence: &[EvidenceItem],
    ) -> Result<Vec<Association>> {
        let (confirmed, row) = write_txn!(self, |conn| {
            confirm_association_by(
                conn,
                expected,
                AssociationKind::Target,
                target_id,
                SessionWrite::User,
                &Confirmer::Rule { rule, evidence },
            )
            .await?
        });
        self.announce_edit(Some(&row));
        Ok(confirmed)
    }

    /// [`Self::associate_target`] by `write`: an import job's frozen Target
    /// reaches only sessions with exactly its members.
    ///
    /// # Errors
    /// As for [`Self::associate_target`]; `Conflict` from the session guard.
    pub async fn associate_target_as(
        &self,
        write: SessionWrite<'_>,
        expected: &[ExpectedSession],
        target_id: Uuid,
    ) -> Result<Vec<Association>> {
        self.confirm_association(expected, AssociationKind::Target, target_id, write).await
    }

    /// [`Self::save_equipment_as`] with no submission.
    ///
    /// # Errors
    /// As for [`Self::save_equipment_as`].
    pub async fn save_equipment(
        &self,
        equipment: &Equipment,
        expected_revision: Option<Revision>,
    ) -> Result<Equipment> {
        self.save_equipment_as(equipment, expected_revision, None).await
    }

    /// Save explicit camera/optical-train equipment; `None` creates, `Some` updates.
    ///
    /// # Errors
    /// `Conflict`/`NotFound`/`InvalidInput` as for [`Self::save_target`].
    pub async fn save_equipment_as(
        &self,
        equipment: &Equipment,
        expected_revision: Option<Revision>,
        submission: Option<&crate::Submission>,
    ) -> Result<Equipment> {
        validate_equipment(equipment)?;
        let saved = audited_submitted_write!(
            self,
            submission,
            &settings_audit::EQUIPMENT,
            settings_audit::equipment_snapshot,
            |conn| {
                let current: Option<i64> =
                    sqlx::query_scalar("SELECT decision_revision FROM equipment WHERE id = ?1")
                        .bind(equipment.id.to_string())
                        .fetch_optional(&mut *conn)
                        .await?;
                if current.is_none() {
                    rigs::refuse_deleted(conn, equipment.id).await?;
                }
                let revision =
                    next_revision(equipment.id, current, expected_revision, "equipment")?;
                upsert_equipment(conn, equipment, revision).await?;
                load_equipment(conn, equipment.id).await?
            }
        );
        Ok(saved)
    }

    /// # Errors
    /// `NotFound` for unknown equipment.
    pub async fn equipment(&self, id: Uuid) -> Result<Equipment> {
        let mut conn = self.reader().await?;
        load_equipment(&mut conn, id).await
    }

    /// Confirm equipment for sessions; grouping is not changed by confirmation.
    ///
    /// # Errors
    /// `Conflict` (with successors for superseded sessions) for stale input.
    pub async fn confirm_equipment(
        &self,
        expected: &[ExpectedSession],
        equipment_id: Uuid,
    ) -> Result<Vec<Association>> {
        self.confirm_association(
            expected,
            AssociationKind::Equipment,
            equipment_id,
            SessionWrite::User,
        )
        .await
    }

    /// Regroup a current session's frames with `grouping`, every member
    /// standing, after its rig was confirmed: the grouping may let members
    /// leave it (PRJ-FR-31). Successors inherit its associations and its
    /// Project memberships follow its lineage. `None` when nothing moved or
    /// the session is no longer current.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `InvalidInput` for a grouping that
    /// loses or duplicates a frame.
    pub async fn regroup_on_rig<G: Grouping>(
        &self,
        session_id: Uuid,
        grouping: G,
    ) -> Result<Option<SessionLineage>> {
        Ok(write_txn!(self, |conn| regroup_on_rig_in(conn, session_id, grouping).await?))
    }

    /// Record automatic association evidence. Confirmed associations and the
    /// regroup conflicts between confirmations that wait for the user's review are
    /// preserved: automatic suggestions replace only automatic rows.
    ///
    /// Each suggestion must name the exact current members and observation
    /// fingerprints it was assessed against; evidence computed from older
    /// observations of the same grouping revision is refused, never re-based.
    ///
    /// # Errors
    /// `InvalidInput` for a Confirmed suggestion or unknown subject; `Conflict` for a
    /// stale grouping revision, changed membership or observation, or a superseded
    /// session. All or nothing.
    pub async fn record_suggestions(
        &self,
        suggestions: &[SuggestedAssociation],
    ) -> Result<Vec<Association>> {
        if suggestions.iter().any(|item| item.state == AssociationState::Confirmed) {
            return Err(LibraryError::InvalidInput(
                "suggestions cannot confirm; use the explicit confirmation commands".into(),
            ));
        }
        let recorded = write_txn!(self, |conn| {
            let updated_at = now()?;
            let mut recorded = Vec::with_capacity(suggestions.len());
            for item in suggestions {
                recorded.push(record_suggestion(conn, item, &updated_at).await?);
            }
            recorded
        });
        Ok(recorded)
    }

    /// Record that a session's target assessment kept conflicting with concurrent
    /// changes, so no current assessment could be recorded: an automatic target
    /// row becomes fail-closed `NeedsReview` naming the conflict, on the current
    /// members. Confirmations and pending review conflicts stay untouched, and a
    /// superseded session is left to its successors. Returns the stored row.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `PersistenceFailure` otherwise.
    pub async fn mark_assessment_conflict(&self, session_id: Uuid) -> Result<Option<Association>> {
        let marked = write_txn!(self, |conn| {
            let row = load_session_row(conn, session_id).await?;
            let existing = load_association(conn, session_id, AssociationKind::Target).await?;
            if row.superseded_by.is_some() || existing.as_ref().is_some_and(user_owned) {
                existing
            } else {
                let association = Association {
                    session_id,
                    kind: AssociationKind::Target,
                    subject_id: None,
                    state: AssociationState::NeedsReview,
                    evidence: vec![EvidenceItem::Unknown {
                        field: "target assessment conflicted with concurrent changes; rescan"
                            .into(),
                    }],
                    provenance: Provenance::Inferred { rule: ASSESSMENT_CONFLICT_RULE.into() },
                    observation_basis: member_basis(conn, session_id).await?,
                    decision_revision: row.session.decision_revision,
                    recorded: None,
                };
                upsert_association(conn, &association, &now()?).await?;
                Some(association)
            }
        });
        Ok(marked)
    }

    async fn confirm_association(
        &self,
        expected: &[ExpectedSession],
        kind: AssociationKind,
        subject: Uuid,
        write: SessionWrite<'_>,
    ) -> Result<Vec<Association>> {
        let (confirmed, row) = write_txn!(self, |conn| {
            confirm_association_in(conn, expected, kind, subject, write).await?
        });
        self.announce_edit(Some(&row));
        Ok(confirmed)
    }
}

/// [`Catalog::confirm_association`] on the caller's transaction: the
/// confirmed associations and the Activity row written with them.
pub async fn confirm_association_in(
    conn: &mut SqliteConnection,
    expected: &[ExpectedSession],
    kind: AssociationKind,
    subject: Uuid,
    write: SessionWrite<'_>,
) -> Result<(Vec<Association>, platevault_model::ActivityOperation)> {
    confirm_association_by(conn, expected, kind, subject, write, &Confirmer::User).await
}

/// [`confirm_association_in`] by `by`: a rule's confirmation is stored as
/// `Inferred` and logged as the system's `target_auto_confirm`, never as a
/// user decision.
pub async fn confirm_association_by(
    conn: &mut SqliteConnection,
    expected: &[ExpectedSession],
    kind: AssociationKind,
    subject: Uuid,
    write: SessionWrite<'_>,
    by: &Confirmer<'_>,
) -> Result<(Vec<Association>, platevault_model::ActivityOperation)> {
    let (action, label) = match kind {
        AssociationKind::Target => (
            if matches!(by, Confirmer::User) { "target_confirm" } else { "target_auto_confirm" },
            load_target(conn, subject).await?.candidate.designation,
        ),
        AssociationKind::Equipment => ("rig_confirm", load_equipment(conn, subject).await?.name),
    };
    let sessions = check_expected_sessions(conn, expected).await?;
    for session in expected {
        import::guard_session_write(conn, session.session_id, write).await?;
    }
    let updated_at = now()?;
    let mut confirmed = Vec::with_capacity(sessions.len());
    for session in &sessions {
        confirmed.push(confirm_one(conn, session, kind, subject, &updated_at, by).await?);
    }
    // One row per decision (FR-130), written with it.
    let actor = if matches!(by, Confirmer::User) {
        platevault_model::ActivityActor::User
    } else {
        platevault_model::ActivityActor::System
    };
    let row = insert_created_by(
        conn,
        action,
        ActivitySubject { kind: kind_text(kind).into(), id: Some(subject), label },
        actor,
    )
    .await?;
    Ok((confirmed, row))
}

/// [`Catalog::regroup_on_rig`] on the caller's transaction.
pub async fn regroup_on_rig_in<G: Grouping>(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    mut grouping: G,
) -> Result<Option<SessionLineage>> {
    if load_session_row(conn, session_id).await?.superseded_by.is_some() {
        return Ok(None);
    }
    // shortcut: recorded as a correction with its own id; give the
    // rig regroup its own lineage cause when the schema next changes.
    let cause = Cause::Correction(Uuid::new_v4());
    Ok(regroup_sessions(
        conn,
        &BTreeSet::from([session_id]),
        &BTreeSet::new(),
        &BTreeMap::new(),
        &mut grouping,
        cause,
    )
    .await?
    .map(|regrouped| regrouped.lineage))
}
