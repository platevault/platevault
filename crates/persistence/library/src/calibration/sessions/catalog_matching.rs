// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Match every session whose calibration matching is pending: each kind
    /// still waiting gets its best match, pinned automatically when it has no
    /// caution and otherwise suggested; pins and No choices are never
    /// replaced. Frames a match binds that were never hashed are
    /// hashed first, outside the writer, and their digests recorded with the
    /// match. A session whose match still needs an unreadable file stays
    /// pending. Returns the sessions matched.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable or corrupt catalog.
    pub async fn match_pending_calibration<R, P>(&self, rules: &R, probe: P) -> Result<Vec<Uuid>>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        self.match_pending_calibration_as(None, rules, probe).await
    }

    /// [`Self::match_pending_calibration`] in import `owner`'s worker
    /// transaction: the sessions it holds are matched too. A session another
    /// import holds is left pending until that import settles.
    ///
    /// # Errors
    /// As for [`Self::match_pending_calibration`].
    pub async fn match_pending_calibration_as<R, P>(
        &self,
        owner: Option<Uuid>,
        rules: &R,
        probe: P,
    ) -> Result<Vec<Uuid>>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        let probe = std::sync::Arc::new(self.verify_adopted_masters(probe).await?);
        // A match is written only while the master checks it was planned
        // from are current; one planned before a newer rehash is discarded
        // and planned again, so it never clears that rehash's requeue.
        for _ in 0..MATCH_ATTEMPTS {
            let (checked, revision) = self.master_checks_at();
            let work = {
                let mut conn = self.reader().await?;
                let mut snapshot = conn.begin().await?;
                let work = unhashed_work(&mut snapshot, rules, &checked).await?;
                snapshot.rollback().await?;
                work
            };
            let digests = hash_frames(work, std::sync::Arc::clone(&probe)).await?;
            let matched = write_txn!(self, |conn| {
                if let Some(op) = owner {
                    crate::import::own(conn, op).await?;
                }
                if self.master_revision() == revision {
                    Some(reconcile(conn, rules, &digests, &checked).await?)
                } else {
                    None
                }
            });
            if let Some(matched) = matched {
                return Ok(matched);
            }
        }
        // shortcut: checks that keep changing leave the sessions pending for
        // the next match; raise MATCH_ATTEMPTS if rehashes ever race this often.
        Ok(Vec::new())
    }

    /// Rehash each adopted master's library copy, outside the writer, from
    /// its adoption on (CAL-FR-08, CAL-AC-10). An indexed copy is hashed
    /// against the observation the catalog records and the digest it holds
    /// now is recorded; a copy no scan indexed yet is hashed as it is now. A
    /// copy replaced in place with its size and mtime kept reads its new
    /// digest, so the master lists drifted, and a copy gone from its live
    /// location lists Missing; matching neither pins nor suggests either, a
    /// suggestion of either is withdrawn and its session matched again, and
    /// Confirm and Reassign refuse them. When the bytes return to the
    /// adoption digest the master matches again with no new adoption, and
    /// the sessions still waiting are matched again. A copy that can't be
    /// read keeps what it had. Returns `probe` for the reads that follow.
    ///
    /// shortcut: every copy is hashed on each call, which stays cheap while
    /// a library holds few masters; upgrade to a last-verified window if
    /// masters grow into the hundreds.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable or corrupt catalog.
    pub async fn verify_adopted_masters<P: SourceProbe>(&self, probe: P) -> Result<P> {
        let work = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let work = master_copy_work(&mut snapshot).await?;
            snapshot.rollback().await?;
            work
        };
        if work.is_empty() {
            return Ok(probe);
        }
        let (checked, probe) = blocking(move || {
            let checked: Vec<_> =
                work.into_iter().map(|copy| (check_copy(&copy, &probe), copy)).collect();
            Ok((checked, probe))
        })
        .await?;
        let before = self
            .master_checks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .checks
            .clone();
        let mut checks = MasterChecks::new();
        let mut requeue = false;
        for (found, copy) in checked {
            let previous = before.as_ref().and_then(|before| before.get(&copy.master_id)).copied();
            // On the first rehash since the catalog opened, what a copy held
            // before is unknown, so it counts as not verified.
            let was_verified = before.is_some() && previous == Some(CopyCheck::Verified);
            let (check, restored) =
                self.record_copy_read(found, &copy, previous, was_verified).await?;
            requeue |= restored;
            if let Some(check) = check {
                checks.insert(copy.master_id, check);
            }
        }
        {
            let mut state =
                self.master_checks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.checks.as_ref() != Some(&checks) {
                state.revision += 1;
            }
            state.checks = Some(checks.clone());
        }
        // The waiting sessions are requeued only after the new checks and
        // their revision are current, so a match planned from older checks
        // either writes before this requeue or is discarded (CAL-AC-10).
        if requeue {
            write_txn!(self, |conn| calibration_arrived(conn).await?);
        }
        self.withdraw_unusable_suggestions(&checks).await?;
        Ok(probe)
    }

    /// Record what one rehash found at a master's copy and return its check,
    /// and whether the sessions still waiting must be matched again. A copy
    /// that can't be read keeps a `previous` Missing or Drifted, never a
    /// verification. A copy that reads Verified and was not `was_verified`
    /// requeues the waiting sessions (CAL-AC-10).
    pub(super) async fn record_copy_read(
        &self,
        found: CopyRead,
        copy: &MasterCopy,
        previous: Option<CopyCheck>,
        was_verified: bool,
    ) -> Result<(Option<CopyCheck>, bool)> {
        Ok(match found {
            CopyRead::Unread => (previous.filter(|check| *check != CopyCheck::Verified), false),
            CopyRead::Missing => {
                if let Some(indexed) = &copy.indexed {
                    write_txn!(self, |conn| record_master_missing(conn, indexed).await?);
                }
                (Some(CopyCheck::Missing), false)
            }
            CopyRead::Hashed(sha256, as_recorded) => {
                let verified = sha256 == copy.adopted;
                if let Some(indexed) = copy.indexed.as_ref().filter(|_| as_recorded) {
                    write_txn!(self, |conn| {
                        record_master_digest(conn, indexed, sha256, &copy.adopted).await?;
                    });
                }
                let check = if verified { CopyCheck::Verified } else { CopyCheck::Drifted };
                (Some(check), verified && !was_verified)
            }
        })
    }

    /// Withdraw the suggestions of masters `checks` finds unusable.
    pub(super) async fn withdraw_unusable_suggestions(&self, checks: &MasterChecks) -> Result<()> {
        let stale = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let stale = stale_master_suggestions(&mut snapshot, checks).await?;
            snapshot.rollback().await?;
            stale
        };
        if !stale.is_empty() {
            write_txn!(self, |conn| withdraw_suggestions(conn, &stale, checks).await?);
        }
        Ok(())
    }

    /// Refuse, inside the writer, a master pin planned from checks a newer
    /// rehash replaced, as matching does: the master's current check must
    /// read it verified ([`require_usable_master`]), and the checks must
    /// still be at `revision` or the refusal is a `Conflict`. A raw set passes.
    pub(super) async fn require_current_master(
        &self,
        conn: &mut SqliteConnection,
        input: &InputRef,
        revision: u64,
    ) -> Result<()> {
        if !matches!(input, InputRef::Master { .. }) {
            return Ok(());
        }
        let (checked, current) = self.master_checks_at();
        require_usable_master(conn, input, &checked).await?;
        if current != revision {
            return Err(LibraryError::Conflict {
                id: input.id(),
                current: input.revision(),
                successors: Vec::new(),
            });
        }
        Ok(())
    }

    /// Hash each file the sessions in `sessions` pin whose observation
    /// drifted from its pin without a digest, outside the writer, only when
    /// [`pin_matches`] needs its bytes. Each file is hashed from one handle
    /// whose fstat must be the observation the catalog records
    /// ([`crate::hash_recorded`]), and its digest is recorded on that
    /// observation as soon as it is read (D19), one write per file, so an
    /// interrupted pass keeps the files it finished and a later read hashes
    /// none of them again. A file that can't be read, or whose identity
    /// changed while hashed, keeps no digest and is tried again on the next
    /// read. `probe` revalidates each live root around its read.
    pub(super) async fn hash_drifted_pins<P: SourceProbe>(
        &self,
        sessions: &[Uuid],
        probe: P,
    ) -> Result<()> {
        let work = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let mut work = Vec::new();
            let mut seen = BTreeSet::new();
            for &session_id in sessions {
                for item in drifted_unhashed_work(&mut snapshot, session_id).await? {
                    if seen.insert(item.0.asset_id) {
                        work.push(item);
                    }
                }
            }
            snapshot.rollback().await?;
            work
        };
        let probe = std::sync::Arc::new(probe);
        for (frame, revision) in work {
            let FrameWork { asset_id, root, relative, fingerprint } = frame;
            let hashed = fingerprint.clone();
            let probe = std::sync::Arc::clone(&probe);
            let Ok(sha256) =
                blocking(move || hash_recorded(&root, &relative, &hashed, &*probe)).await
            else {
                continue;
            };
            write_txn!(self, |conn| {
                record_drift_digest(conn, asset_id, revision, &fingerprint, sha256).await?;
            });
        }
        Ok(())
    }

    /// Hash the drifted pins of the default Sessions scope's sessions that
    /// Needs calibration would list, and only theirs, so a pin whose recorded
    /// bytes returned as a new file leaves the queue and its count without
    /// its details being read (LIB-AC-33).
    pub(crate) async fn hash_queued_drift<P: SourceProbe>(&self, probe: P) -> Result<()> {
        self.hash_listed_drift(false, None, probe).await
    }

    /// [`Self::hash_queued_drift`] over the Sessions scope `include_superseded`
    /// and `location_id` choose, so the Needs calibration rows of that scope
    /// read the same digests as the queue and its count (LIB-AC-33).
    pub(crate) async fn hash_listed_drift<P: SourceProbe>(
        &self,
        include_superseded: bool,
        location_id: Option<Uuid>,
        probe: P,
    ) -> Result<()> {
        let queued: Vec<Uuid> = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let listed =
                listed_sessions(&mut snapshot, include_superseded, location_id, Members::Live)
                    .await?;
            let queue = calibration_queue(&mut snapshot, &listed).await?;
            snapshot.rollback().await?;
            queue.into_iter().map(|row| row.session_id).collect()
        };
        self.hash_drifted_pins(&queued, probe).await
    }
}
