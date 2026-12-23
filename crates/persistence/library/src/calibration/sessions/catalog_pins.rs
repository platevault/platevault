// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// One session's calibration with each pin's health and why it waits in
    /// Needs calibration. A pinned file that drifted without a digest is
    /// hashed first and its digest recorded, so recorded bytes that returned
    /// as a new file read intact (LIB-AC-33); nothing else is written.
    /// `probe` revalidates the live root around each read.
    ///
    /// # Errors
    /// `NotFound` for an unknown session.
    pub async fn session_calibration<P: SourceProbe>(
        &self,
        session_id: Uuid,
        probe: P,
    ) -> Result<SessionCalibrationStatus> {
        self.hash_drifted_pins(&[session_id], probe).await?;
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        load_session_row(&mut snapshot, session_id).await?;
        let calibration = crate::admission::shown_calibration(&mut snapshot, session_id).await?;
        let health = read_health(&mut snapshot, &calibration).await?;
        snapshot.rollback().await?;
        let needs = calibration.needs(|kind| health.kind(kind));
        Ok(SessionCalibrationStatus { calibration, health, needs })
    }

    /// The Library's Needs calibration queue (LIB-FR-17), in Sessions order:
    /// every listed session with a kind neither pinned nor No, just-imported
    /// and unreviewed ones included, and every one with a pinned file that
    /// changed or went missing. The drifted pins of the sessions it lists are
    /// hashed first and their digests recorded ([`Self::hash_queued_drift`]);
    /// nothing else is written. `probe` revalidates the live root around each
    /// read.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable or corrupt catalog.
    pub async fn needs_calibration<P: SourceProbe>(&self, probe: P) -> Result<Vec<SessionNeeds>> {
        self.hash_queued_drift(probe).await?;
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let listed = listed_sessions(&mut snapshot, false, None, Members::Live).await?;
        let queue = calibration_queue(&mut snapshot, &listed).await?;
        snapshot.rollback().await?;
        Ok(queue)
    }

    /// The light sessions Project `project_id` holds and every dark they may
    /// use, for its exposure-mismatch warning (PRJ-FR-11). Every held session
    /// counts, whether or not its Target is still a subject and its rig still
    /// listed; those without come after the rest. Nothing is hashed:
    /// a dark frame without a recorded digest reads an empty one. Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn project_dark_basis<R: CalibrationRules + ?Sized>(
        &self,
        project_id: Uuid,
        rules: &R,
    ) -> Result<ProjectDarkBasis> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        crate::projects::require_project(&mut snapshot, project_id).await?;
        let (settings, _) = read_workflow_settings(&mut snapshot).await?;
        let cameras = load_cameras(&mut snapshot).await?;
        let rows = sqlx::query(
            "SELECT ps.session_id, ps.target_id, s.id AS subject_id, g.rig_id \
             FROM project_sessions ps \
             JOIN project_groups g ON g.project_id = ps.project_id AND g.id = ps.group_id \
             LEFT JOIN project_subjects s \
               ON s.project_id = ps.project_id AND s.target_id = ps.target_id \
             LEFT JOIN project_rigs r ON r.project_id = ps.project_id AND r.equipment_id = g.rig_id \
             WHERE ps.project_id = ?1 \
             ORDER BY s.position IS NULL, s.position, r.position IS NULL, r.position, \
               ps.added_at, ps.session_id",
        )
        .bind(project_id.to_string())
        .fetch_all(&mut *snapshot)
        .await?;
        let mut lights = Vec::with_capacity(rows.len());
        for row in &rows {
            let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
            let Some(light) = session_light(&mut snapshot, session_id, &cameras).await? else {
                continue;
            };
            let subject_id: Option<String> = row.try_get("subject_id")?;
            lights.push(HeldLight {
                target_id: parse_uuid(&row.try_get::<String, _>("target_id")?)?,
                subject_id: subject_id.as_deref().map(parse_uuid).transpose()?,
                rig_id: parse_uuid(&row.try_get::<String, _>("rig_id")?)?,
                light,
            });
        }
        let checked = self.master_checks();
        let mut darks =
            session_inputs(&mut snapshot, rules, &cameras, &Digests::new(), &checked).await?;
        darks.retain(|input| input.kind == InputKind::Dark);
        snapshot.rollback().await?;
        Ok(ProjectDarkBasis { settings, lights, darks })
    }

    /// Confirm a kind's suggestion: it is pinned as the user confirmed it,
    /// with any unknown criterion recorded in its evaluation (CAL-FR-05).
    /// The adopted masters' copies are rehashed first: a suggested master
    /// whose copy is missing or drifted is refused, never pinned (CAL-FR-08),
    /// and so is one whose bytes' records chose different cameras.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `Conflict` (with successors for a
    /// superseded session) when the generation is not `expected`, and with
    /// none when a rehash changed the master checks after they were read;
    /// `InvalidInput` when the kind has no suggestion or its master's copy
    /// is missing or drifted; `MasterRefused` (`CameraConflict`) for a
    /// master whose bytes' records chose different cameras.
    pub async fn confirm_calibration<P: SourceProbe>(
        &self,
        session_id: Uuid,
        kind: InputKind,
        expected: Revision,
        probe: P,
    ) -> Result<SessionCalibration> {
        self.confirm_calibration_as(
            SessionWrite::User,
            session_id,
            kind,
            expected,
            probe,
            DecidedBy::User,
        )
        .await
    }

    /// [`Self::confirm_calibration`] by `write`, as `decided` carries it out,
    /// recorded in the same transaction (#2407 r13). An import job's frozen
    /// decision reaches only the session as it froze it.
    ///
    /// # Errors
    /// As for [`Self::confirm_calibration`]; `Conflict` from the session
    /// guard ([`SessionWrite`]).
    pub async fn confirm_calibration_as<P: SourceProbe>(
        &self,
        write: SessionWrite<'_>,
        session_id: Uuid,
        kind: InputKind,
        expected: Revision,
        probe: P,
        decided: DecidedBy,
    ) -> Result<SessionCalibration> {
        self.verify_adopted_masters(probe).await?;
        let revision = self.master_revision();
        #[cfg(feature = "test-counters")]
        pause::before_confirm_write(session_id).await;
        let confirmed = write_txn!(self, |conn| {
            let calibration = require_generation(conn, session_id, expected, write).await?;
            let PinState::Suggested { target, .. } = calibration.kind(kind) else {
                return Err(LibraryError::InvalidInput(format!(
                    "session {session_id} has no {} suggestion to confirm",
                    kind.as_str()
                )));
            };
            // A frozen Accept confirms only the input its review showed.
            if write.input().is_some_and(|input| input != target.input.id()) {
                return Err(LibraryError::Conflict {
                    id: session_id,
                    current: calibration.generation,
                    successors: Vec::new(),
                });
            }
            self.require_current_master(conn, &target.input, revision).await?;
            let state = PinState::Pinned { target: target.clone(), origin: PinOrigin::Confirmed };
            let at = now()?;
            write_kind_as(conn, session_id, kind, &state, &at, "user").await?;
            record_decided(conn, session_id, kind, decided, &at).await?;
            read_calibration(conn, session_id).await?
        });
        Ok(confirmed)
    }

    /// No darks, No flats or No bias on each session, against the generation
    /// the user saw; the choice needs no reason (CAL-FR-05, CAL-AC-19). One
    /// transaction: every session takes the No or none does.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `Conflict` (with successors for a
    /// superseded session) for a generation other than the expected one. The
    /// refusal's identity is the session it refused.
    pub async fn decline_calibration(
        &self,
        sessions: &[(Uuid, Revision)],
        kind: InputKind,
    ) -> Result<Vec<SessionCalibration>> {
        self.decline_calibration_as(SessionWrite::User, sessions, kind, DecidedBy::User).await
    }

    /// [`Self::decline_calibration`] by `write`, as `decided` carries it out,
    /// recorded in the same transaction (#2407 r13).
    ///
    /// # Errors
    /// As for [`Self::decline_calibration`]; `Conflict` from the session
    /// guard ([`SessionWrite`]).
    pub async fn decline_calibration_as(
        &self,
        write: SessionWrite<'_>,
        sessions: &[(Uuid, Revision)],
        kind: InputKind,
        decided: DecidedBy,
    ) -> Result<Vec<SessionCalibration>> {
        let declined = write_txn!(self, |conn| {
            let at = now()?;
            let mut declined = Vec::with_capacity(sessions.len());
            for &(session_id, expected) in sessions {
                let calibration = decline_kind(conn, session_id, expected, kind, &at, write)
                    .await
                    .map_err(|error| error.concerning(session_id))?;
                record_decided(conn, session_id, kind, decided, &at).await?;
                declined.push(calibration);
            }
            declined
        });
        Ok(declined)
    }

    /// Take back an earlier decision on `session_id`'s `kind` for import
    /// answer `seq`: the kind reads unresolved and the session is matched
    /// again. With `applies`, the answer (a Later) is recorded applied in the
    /// same transaction (#2407 r13).
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `Conflict` for a generation other
    /// than `expected`.
    pub async fn reset_calibration_for_answer(
        &self,
        write: SessionWrite<'_>,
        session_id: Uuid,
        kind: InputKind,
        expected: Revision,
        seq: u64,
        applies: bool,
    ) -> Result<SessionCalibration> {
        let reset = write_txn!(self, |conn| {
            let calibration = require_generation(conn, session_id, expected, write).await?;
            let at = now()?;
            if *calibration.kind(kind) != PinState::Unresolved {
                write_kind(conn, session_id, kind, &PinState::Unresolved, &at).await?;
                sqlx::query(
                    "UPDATE session_calibration SET matching_pending = 1, updated_at = ?2 \
                     WHERE session_id = ?1",
                )
                .bind(session_id.to_string())
                .bind(&at)
                .execute(&mut *conn)
                .await?;
            }
            if applies {
                record_decided(conn, session_id, kind, DecidedBy::Answer(seq), &at).await?;
            }
            read_calibration(conn, session_id).await?
        });
        Ok(reset)
    }

    /// Reassign a kind to `input`, a raw set or master the user picked, or
    /// switch a session to its raw flats: always allowed, also over a pin or
    /// a No (LIB-FR-25). The input must pass the kind's hard checks against
    /// the session; frames it binds that were never hashed are hashed first.
    /// Open Projects that hold the session see it as a calibration change;
    /// nothing is written into them.
    ///
    /// # Errors
    /// `NotFound` for an unknown session or input; `Conflict` (with
    /// successors for a superseded session) for a generation other than
    /// `expected`, and with none when a rehash changed the master checks
    /// while the pin was planned; `InvalidInput` for an input of another kind, one a hard
    /// check refuses, or a master whose library copy is missing or drifted
    /// (rehashed first); `SourceUnavailable` when a frame to hash can't be
    /// read.
    /// With `reviewed`, the cautions the user reviewed for this input: when
    /// the input's cautions now differ, the write is refused as `Conflict`
    /// and the old pin stays.
    #[allow(clippy::too_many_arguments)]
    pub async fn reassign_calibration<R, P>(
        &self,
        session_id: Uuid,
        kind: InputKind,
        input: InputRef,
        expected: Revision,
        reviewed: Option<&[MatchCaution]>,
        rules: &R,
        probe: P,
    ) -> Result<SessionCalibration>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        self.reassign_calibration_as(
            SessionWrite::User,
            session_id,
            kind,
            input,
            expected,
            reviewed,
            rules,
            probe,
            DecidedBy::User,
        )
        .await
    }

    /// [`Self::reassign_calibration`] by `write`, as `decided` carries it
    /// out, recorded in the same transaction (#2407 r13).
    ///
    /// # Errors
    /// As for [`Self::reassign_calibration`]; `Conflict` from the session
    /// guard ([`SessionWrite`]).
    #[allow(clippy::too_many_arguments)]
    pub async fn reassign_calibration_as<R, P>(
        &self,
        write: SessionWrite<'_>,
        session_id: Uuid,
        kind: InputKind,
        input: InputRef,
        expected: Revision,
        reviewed: Option<&[MatchCaution]>,
        rules: &R,
        probe: P,
        decided: DecidedBy,
    ) -> Result<SessionCalibration>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        let probe = match input {
            InputRef::Master { .. } => self.verify_adopted_masters(probe).await?,
            InputRef::RawSet { .. } => probe,
        };
        let (checked, revision) = self.master_checks_at();
        let work = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let target = reassigned(
                &mut snapshot,
                rules,
                session_id,
                kind,
                input,
                &Digests::new(),
                &checked,
            )
            .await?
            .target;
            let work = frames_to_hash(&mut snapshot, &target).await?;
            snapshot.rollback().await?;
            work
        };
        let wanted = work.len();
        let digests = hash_frames(work, std::sync::Arc::new(probe)).await?;
        if digests.len() < wanted {
            return Err(LibraryError::SourceUnavailable(format!(
                "a frame of {} could not be read to record its digest",
                input_label(&input)
            )));
        }
        let reassigned = write_txn!(self, |conn| {
            require_generation(conn, session_id, expected, write).await?;
            if write.input().is_some_and(|reviewed| reviewed != input.id()) {
                return Err(LibraryError::Conflict {
                    id: input.id(),
                    current: input.revision(),
                    successors: Vec::new(),
                });
            }
            self.require_current_master(conn, &input, revision).await?;
            let offer =
                reassigned(conn, rules, session_id, kind, input, &digests, &checked).await?;
            if reviewed.is_some_and(|reviewed| !same_cautions(reviewed, &offer.cautions)) {
                return Err(LibraryError::Conflict {
                    id: input.id(),
                    current: input.revision(),
                    successors: Vec::new(),
                });
            }
            let target = offer.target;
            if !hashed(&target) {
                return Err(LibraryError::Conflict {
                    id: input.id(),
                    current: input.revision(),
                    successors: Vec::new(),
                });
            }
            let at = now()?;
            record_digests(conn, &target, &at).await?;
            let state = PinState::Pinned { target, origin: PinOrigin::Reassigned };
            write_kind_as(conn, session_id, kind, &state, &at, "user").await?;
            record_decided(conn, session_id, kind, decided, &at).await?;
            read_calibration(conn, session_id).await?
        });
        Ok(reassigned)
    }

    /// Remove a kind's pin outright (J11 S6): the kind returns to no input
    /// assigned and the session needs calibration again. No file is touched.
    /// Refused for a session in a Project, which keeps only settled sessions
    /// (PRJ-FR-09): reassign it there instead.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `Conflict` (with successors for a
    /// superseded session) for a generation other than `expected`;
    /// `InvalidInput` when the kind is not pinned, or the session is in a
    /// Project (the Projects are named).
    pub async fn unassign_calibration(
        &self,
        session_id: Uuid,
        kind: InputKind,
        expected: Revision,
    ) -> Result<SessionCalibration> {
        let unassigned = write_txn!(self, |conn| {
            let calibration =
                require_generation(conn, session_id, expected, SessionWrite::User).await?;
            if !matches!(calibration.kind(kind), PinState::Pinned { .. }) {
                return Err(LibraryError::InvalidInput(format!(
                    "session {session_id} has no {} pin to remove",
                    kind.as_str()
                )));
            }
            let projects: Vec<String> = sqlx::query_scalar(
                "SELECT p.name FROM projects p JOIN project_sessions ps ON ps.project_id = p.id \
                 WHERE ps.session_id = ?1 ORDER BY p.name, p.id",
            )
            .bind(session_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
            if !projects.is_empty() {
                return Err(LibraryError::InvalidInput(format!(
                    "session {session_id} is in the Project(s) {}; reassign its {} instead",
                    projects.join(", "),
                    kind.as_str()
                )));
            }
            // The user's decision, in the one sequence space (#2407 r13).
            let at = now()?;
            write_kind_as(conn, session_id, kind, &PinState::Unresolved, &at, "user").await?;
            record_decided(conn, session_id, kind, DecidedBy::User, &at).await?;
            read_calibration(conn, session_id).await?
        });
        Ok(unassigned)
    }

    /// The calibration changes the sessions of an open Project have since
    /// its installed View was applied (VSEL-FR-12, LIB-FR-25): computed on
    /// read from the installed basis and the sessions' current calibration,
    /// labelled as Library changes. A Project never applied, or not open,
    /// has none: a Closed Project is never touched.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project.
    pub async fn calibration_changes(&self, project_id: Uuid) -> Result<Vec<PendingChange>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let changes = project_calibration_changes(&mut snapshot, project_id).await?;
        snapshot.rollback().await?;
        Ok(changes)
    }

    /// Who uses a master or raw set (CAL-FR-16/17, provisional): the Projects
    /// of any lifecycle that hold a session pinned to it or recorded it in
    /// their Closed snapshot, and the sessions pinned to it. For a master,
    /// every version of its library master counts: the set Hide refuses on
    /// and releases. Read-only.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn calibration_input_use(&self, input: &InputRef) -> Result<CalibrationInputUse> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let used = record_input_use(&mut snapshot, input).await?;
        snapshot.rollback().await?;
        Ok(used)
    }

    /// The step Hide and Move to Trash take first (CAL-FR-16/17,
    /// provisional): refused while any Project uses the input; otherwise
    /// every session pinned to it, or offered it as a suggestion, needs
    /// calibration again and is matched again. Returns those sessions.
    ///
    /// # Errors
    /// `InvalidInput` naming the Projects that use it.
    pub async fn release_calibration_input(&self, input: &InputRef) -> Result<Vec<Uuid>> {
        let released = write_txn!(self, |conn| release_input(conn, input).await?);
        Ok(released)
    }
}
