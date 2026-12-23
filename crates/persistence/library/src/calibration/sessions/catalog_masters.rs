// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Better matches (CAL-FR-25, LIB-FR-29): for each current session and
    /// kind that is pinned, the inputs the ranking places strictly above the
    /// pin. Read-only; it never repins, and the session keeps its place.
    ///
    /// Frames with no recorded digest are hashed for the read, not recorded.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable or corrupt catalog.
    pub async fn better_matches<R, P>(
        &self,
        rules: &R,
        probe: P,
    ) -> Result<Vec<platevault_model::BetterMatch>>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        let mut found = self.better_matches_with(rules, &Digests::new()).await?;
        // An offered raw set's frames carry the digest a pin records. Hash
        // the ones with none (nothing is recorded) and read again; an offer
        // whose file can't be read can't be pinned and is not a hint.
        let work = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let mut work = Vec::new();
            let mut seen = BTreeSet::new();
            for offer in found.iter().flat_map(|better| &better.better) {
                for frame in frames_to_hash(&mut snapshot, &offer.target).await? {
                    if seen.insert(frame.asset_id) {
                        work.push(frame);
                    }
                }
            }
            snapshot.rollback().await?;
            work
        };
        if !work.is_empty() {
            let digests = hash_frames(work, std::sync::Arc::new(probe)).await?;
            found = self.better_matches_with(rules, &digests).await?;
        }
        for better in &mut found {
            better.better.retain(|offer| offer.target.validate().is_ok());
        }
        found.retain(|better| !better.better.is_empty());
        Ok(found)
    }

    /// Every input matching offers one kind of a light session, best first,
    /// each with its evaluation and cautions (CAL-FR-05): what Reassign
    /// offers, the top one included. Read-only; no pin changes.
    ///
    /// Frames with no recorded digest are hashed for the read, not recorded;
    /// an offer whose files can't be read can't be pinned and is left out.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `InvalidInput` for one that is not
    /// a light session; `PersistenceFailure` for an unreadable catalog.
    pub async fn calibration_candidates<R, P>(
        &self,
        session_id: Uuid,
        kind: InputKind,
        rules: &R,
        probe: P,
    ) -> Result<Vec<MatchOffer>>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        let mut offers = self.candidates_with(session_id, kind, rules, &Digests::new()).await?;
        let work = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let mut work = Vec::new();
            let mut seen = BTreeSet::new();
            for offer in &offers {
                for frame in frames_to_hash(&mut snapshot, &offer.target).await? {
                    if seen.insert(frame.asset_id) {
                        work.push(frame);
                    }
                }
            }
            snapshot.rollback().await?;
            work
        };
        if !work.is_empty() {
            let digests = hash_frames(work, std::sync::Arc::new(probe)).await?;
            offers = self.candidates_with(session_id, kind, rules, &digests).await?;
        }
        offers.retain(|offer| offer.target.validate().is_ok());
        Ok(offers)
    }

    pub(super) async fn candidates_with<R: CalibrationRules + ?Sized>(
        &self,
        session_id: Uuid,
        kind: InputKind,
        rules: &R,
        digests: &Digests,
    ) -> Result<Vec<MatchOffer>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        load_session_row(&mut snapshot, session_id).await?;
        let facts = Facts::read(&mut snapshot, rules, digests, &self.master_checks()).await?;
        let light =
            session_light(&mut snapshot, session_id, &facts.cameras).await?.ok_or_else(|| {
                LibraryError::InvalidInput(format!("session {session_id} is not a light session"))
            })?;
        snapshot.rollback().await?;
        Ok(rules.match_session(kind, &light, &facts.inputs, &facts.settings).offers)
    }

    pub(super) async fn better_matches_with<R: CalibrationRules + ?Sized>(
        &self,
        rules: &R,
        digests: &Digests,
    ) -> Result<Vec<platevault_model::BetterMatch>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let facts = Facts::read(&mut snapshot, rules, digests, &self.master_checks()).await?;
        let sessions: Vec<String> = sqlx::query_scalar(
            "SELECT session_id FROM session_calibration_kinds WHERE state = 'pinned' \
             AND session_id IN (SELECT id FROM sessions WHERE superseded_by IS NULL) \
             GROUP BY session_id ORDER BY session_id",
        )
        .fetch_all(&mut *snapshot)
        .await?;
        let mut found = Vec::new();
        for session_id in sessions {
            let session_id = parse_uuid(&session_id)?;
            let Some(light) = session_light(&mut snapshot, session_id, &facts.cameras).await?
            else {
                continue;
            };
            let calibration = read_calibration(&mut snapshot, session_id).await?;
            for kind in KINDS {
                let PinState::Pinned { target, .. } = calibration.kind(kind) else { continue };
                let Some(pinned) = pinned_side(&mut snapshot, &facts, target).await? else {
                    continue;
                };
                let candidates = facts
                    .inputs
                    .iter()
                    .filter(|input| {
                        input.input.form() != target.input.form()
                            || input.input.id() != target.input.id()
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                let better = rules.better_than(kind, &light, &pinned, &candidates, &facts.settings);
                if !better.is_empty() {
                    found.push(platevault_model::BetterMatch {
                        session_id,
                        kind,
                        pinned: target.input,
                        better,
                    });
                }
            }
        }
        snapshot.rollback().await?;
        Ok(found)
    }

    /// Hide an adopted master with all its versions (CAL-FR-16): refused
    /// while a Project uses any of them; otherwise every session pinned to
    /// one, or offered one as a suggestion, needs calibration again and is
    /// matched again, without it. The files and their adoption stay. Returns
    /// those sessions.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; `InvalidInput` for a hidden master
    /// or one a Project uses.
    pub async fn hide_master(&self, master_id: Uuid) -> Result<Vec<Uuid>> {
        let released = write_txn!(self, |conn| {
            let master = load_master(conn, master_id).await?;
            if master.hidden {
                return Err(refused(
                    MasterRefusalReason::AlreadyHidden,
                    master_id,
                    format!("master {master_id} is already hidden"),
                ));
            }
            let record = record_of(conn, master_id).await?;
            refuse_locked_project(conn, master_id, record).await?;
            let input = InputRef::Master { master_id, revision: master.revision };
            refuse_project_use(conn, master_id, &input).await?;
            let versions = record_versions(conn, record).await?;
            let at = now()?;
            let mut released = BTreeSet::new();
            for version in versions {
                let input = InputRef::Master { master_id: version.id, revision: version.revision };
                released.extend(release_input(conn, &input).await?);
                sqlx::query("UPDATE adopted_masters SET hidden_at = ?2 WHERE id = ?1")
                    .bind(version.id.to_string())
                    .bind(&at)
                    .execute(&mut *conn)
                    .await?;
            }
            released.into_iter().collect::<Vec<_>>()
        });
        Ok(released)
    }

    /// Restore a hidden master with all its versions (CAL-FR-16): sessions
    /// still waiting for a calibration are matched again. Pins and No choices
    /// are never touched, so a restored master replaces no pin.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; `InvalidInput` for one not hidden.
    pub async fn restore_master(&self, master_id: Uuid) -> Result<()> {
        write_txn!(self, |conn| {
            let master = load_master(conn, master_id).await?;
            if !master.hidden {
                return Err(LibraryError::InvalidInput(format!(
                    "master {master_id} is not hidden"
                )));
            }
            let record = record_of(conn, master_id).await?;
            refuse_locked_project(conn, master_id, record).await?;
            sqlx::query(
                "UPDATE adopted_masters SET hidden_at = NULL WHERE id = ?1 OR id IN \
                 (SELECT version_id FROM adopted_master_versions WHERE master_id = ?1)",
            )
            .bind(record.to_string())
            .execute(&mut *conn)
            .await?;
            calibration_arrived(conn).await?;
        });
        Ok(())
    }

    /// Name the camera of a master whose records chose different cameras
    /// (CAL-FR-05, astro_plan-m3ikd): `camera` is appended as a decision of the
    /// master's digest, so `camera_for` is `Chosen(camera)` again, and the
    /// sessions waiting for calibration are matched again. No record is edited.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; `MasterRefused` with
    /// `NoCameraConflict` for a master whose records do not conflict, and with
    /// `CameraOutsideConflict` for a camera they did not choose.
    pub async fn resolve_master_camera(&self, master_id: Uuid, camera: Uuid) -> Result<()> {
        write_txn!(self, |conn| {
            super::super::adoption::camera::resolve(conn, master_id, camera).await?;
            calibration_arrived(conn).await?;
        });
        Ok(())
    }

    /// [`Self::resolve_master_camera`], then match the sessions waiting, which
    /// may now take the master. The decision has committed whatever the
    /// matching does.
    ///
    /// # Errors
    /// As [`Self::resolve_master_camera`].
    pub async fn resolve_master_camera_and_match<R, P>(
        &self,
        master_id: Uuid,
        camera: Uuid,
        rules: &R,
        probe: P,
    ) -> Result<((), Result<Vec<Uuid>>)>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        self.resolve_master_camera(master_id, camera).await?;
        Ok(((), self.match_pending_calibration(rules, probe).await))
    }

    /// [`Self::hide_master`], then match the sessions it released against the
    /// remaining inputs. The Hide has committed whatever the matching does: a
    /// matching failure comes back beside it and leaves the sessions pending.
    ///
    /// # Errors
    /// As [`Self::hide_master`].
    pub async fn hide_master_and_match<R, P>(
        &self,
        master_id: Uuid,
        rules: &R,
        probe: P,
    ) -> Result<(Vec<Uuid>, Result<Vec<Uuid>>)>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        let released = self.hide_master(master_id).await?;
        Ok((released, self.match_pending_calibration(rules, probe).await))
    }

    /// [`Self::restore_master`], then match the sessions still waiting, which
    /// may now take the master. As for Hide, a matching failure comes back
    /// beside the committed Restore.
    ///
    /// # Errors
    /// As [`Self::restore_master`].
    pub async fn restore_master_and_match<R, P>(
        &self,
        master_id: Uuid,
        rules: &R,
        probe: P,
    ) -> Result<((), Result<Vec<Uuid>>)>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        self.restore_master(master_id).await?;
        Ok(((), self.match_pending_calibration(rules, probe).await))
    }

    /// Hide on a Processing master offer (CAL-FR-06): the decline for that
    /// file and digest, so the offer does not return; the master stays listed
    /// as a candidate in Calibration. Hiding it again changes nothing.
    ///
    /// # Errors
    /// `NotFound` for an unknown offer; `InvalidInput` for a stale digest, an
    /// adopted offer, or a Project whose Output is read-only.
    pub async fn dismiss_processing_master(
        &self,
        offer_id: Uuid,
        expected_sha256: &str,
    ) -> Result<ProcessingMasterOffer> {
        write_txn!(self, |conn| {
            let mut offer = load_offer(conn, offer_id).await?;
            require_open(conn, offer.project_id).await?;
            if offer.sha256 != expected_sha256 {
                return Err(LibraryError::InvalidInput(format!(
                    "offer {offer_id} changed; refresh the Output step"
                )));
            }
            match offer.state {
                platevault_model::MasterOfferState::Dismissed => Ok(offer),
                platevault_model::MasterOfferState::Adopted => Err(LibraryError::InvalidInput(
                    format!("offer {offer_id} was adopted into the calibration library"),
                )),
                platevault_model::MasterOfferState::Offered => {
                    offer.state = platevault_model::MasterOfferState::Dismissed;
                    offer.decided_at = Some(now()?);
                    write_offer(conn, &offer).await?;
                    Ok(offer)
                }
            }
        })
    }

    /// The offer a Project's Output step identifies by id.
    ///
    /// # Errors
    /// `NotFound` for an unknown offer.
    pub async fn processing_master_offer(&self, offer_id: Uuid) -> Result<ProcessingMasterOffer> {
        let mut conn = self.reader().await?;
        load_offer(&mut conn, offer_id).await
    }

    /// Restore a hidden Processing master offer in Output (RES-FR-11),
    /// provided the hidden row still has the digest the user saw. No source
    /// file is touched. Only a dismissed offer can be restored.
    ///
    /// # Errors
    /// `NotFound` for an unknown offer; `InvalidInput` if it changed, was
    /// adopted, is no longer dismissed, now names another path than
    /// `expected_path` (the one the caller hashed), or its Project's Output is
    /// read-only.
    pub async fn restore_processing_master(
        &self,
        offer_id: Uuid,
        expected_sha256: &str,
        expected_path: &platevault_model::NativePath,
    ) -> Result<ProcessingMasterOffer> {
        write_txn!(self, |conn| {
            let mut offer = load_offer(conn, offer_id).await?;
            require_open(conn, offer.project_id).await?;
            if offer.sha256 != expected_sha256 || offer.path != *expected_path {
                return Err(LibraryError::InvalidInput(format!(
                    "offer {offer_id} changed; refresh the Output step"
                )));
            }
            match offer.state {
                platevault_model::MasterOfferState::Dismissed => {
                    offer.state = platevault_model::MasterOfferState::Offered;
                    offer.decided_at = None;
                    write_offer(conn, &offer).await?;
                    Ok(offer)
                }
                platevault_model::MasterOfferState::Offered => {
                    Err(LibraryError::InvalidInput(format!("offer {offer_id} is not hidden")))
                }
                platevault_model::MasterOfferState::Adopted => Err(LibraryError::InvalidInput(
                    format!("offer {offer_id} was adopted into the calibration library"),
                )),
            }
        })
    }

    /// Every generated master a Project's `Processing/` offered that is not
    /// adopted, offered or hidden, oldest first: the candidates Calibration
    /// lists (CAL-FR-06). Read-only.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn processing_master_candidates(&self) -> Result<Vec<ProcessingMasterOffer>> {
        let mut conn = self.reader().await?;
        let offers: Vec<String> = sqlx::query_scalar(
            "SELECT offer FROM processing_master_offers WHERE state <> 'adopted' \
             ORDER BY offered_at, id",
        )
        .fetch_all(&mut *conn)
        .await?;
        offers.iter().map(|offer| from_json(offer)).collect()
    }
}
