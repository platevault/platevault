// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Session calibration pins (spec 064 LIB-FR-17, LIB-FR-23 to LIB-FR-26; 068
//! CAL-FR-02, CAL-FR-05, CAL-FR-08, CAL-FR-16/17, CAL-FR-19 to CAL-FR-22;
//! D-W101 to D-W106, D-W113).
//!
//! Ingestion records every new light session's calibration with matching
//! pending, inside the ingestion transaction, and the camera's "Don't use
//! darks" and "Don't use bias" settle those kinds as No. Matching runs after
//! the commit and again on restart: [`Catalog::match_pending_calibration`]
//! fills only kinds still waiting (unresolved or suggested), never a pin or a
//! No, and clears the pending flag in the transaction that writes the result,
//! so a crash leaves the session pending and a rerun changes nothing. A rig
//! confirmation and calibration arriving later mark sessions pending again.
//! Import never waits for any of it.
//!
//! The user confirms a suggestion, chooses No or reassigns a kind against the
//! calibration generation they saw. A pin's health is computed on read from
//! the catalog's latest observation of its files: the pin stays when a file
//! changed or went missing. Hide and Move to Trash of a master or raw set
//! read who uses it through the pin indexes and the Closed snapshots.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use platevault_model::{
    pin_matches, Asset, Availability, CalibrationHealth, CalibrationInputProject,
    CalibrationInputUse, CalibrationNeed, CalibrationRules, Camera, CameraBasis, CameraLink,
    CameraResolution, CaptureEvidence, CaptureKey, DeclineOrigin, InputForm, InputKind, InputRef,
    LibraryError, LibraryErrorCode, LightRig, MasterOrigin, MasterRefusal, MasterRefusalReason,
    MatchCamera, MatchCaution, MatchOffer, ObservationFingerprint, PendingChange, PinHealth,
    PinOrigin, PinState, PinTarget, PinnedFile, ProcessingMasterOffer, ProjectBasis,
    ProjectLifecycle, Revision, SessionCalibration, SessionCalibrationStatus, SessionInput,
    SessionLight, SessionNeeds, WorkflowSettings,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use time::Date;
use uuid::Uuid;

use crate::import::{record_decided, DecidedBy};

use super::inventory::{self, CopyCheck, Listed, MasterChecks};
use super::versions::{record_of, record_versions, refused};
use super::{light_capture, load_master, night_of};
use crate::admission::read_calibration;
use crate::import::SessionWrite;
use crate::project_output::require_open;
use crate::rigs::cameras::{
    link_session_camera_by_model, load_cameras, load_derived_camera, load_session_camera,
    DerivedCamera,
};
use crate::rigs::versions::{load_rig_versions, load_session_rig_version};
use crate::workflow_settings::read_workflow_settings;
use crate::{
    blocking, current_digest, current_member_assets, fingerprint_matches, from_json, from_text,
    hash_recorded, listed_sessions, load_assets, load_location, load_session_row, now, parse_uuid,
    successors_of, to_json, to_text, Catalog, Members, Result, SourceProbe, SourceRoot,
};

const KINDS: [InputKind; 3] = [InputKind::Bias, InputKind::Dark, InputKind::Flat];

mod preview;
pub use preview::{CalibrationPreview, DraftInput, DraftKind, DraftLight, Receiver, Receiving};

/// How many times matching plans again when a newer master rehash discards
/// its plan.
const MATCH_ATTEMPTS: usize = 8;

const DATE: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

/// Digests hashed for matching, by asset, with the observation they hashed.
type Digests = HashMap<Uuid, (String, ObservationFingerprint)>;

/// One light session a Project holds, with the Target it joined on, that
/// Target's subject while it is still one, and its group's rig. A held
/// session keeps its Target and group when its subject or rig is removed or
/// re-pointed (PRJ-FR-02).
#[derive(Clone, Debug)]
pub struct HeldLight {
    pub target_id: Uuid,
    pub subject_id: Option<Uuid>,
    pub rig_id: Uuid,
    pub light: SessionLight,
}

/// What a Project's exposure-mismatch warning reads (PRJ-FR-11), in one
/// snapshot: each light session it holds, by subject, rig and add order, and
/// every dark one may use.
#[derive(Clone, Debug)]
pub struct ProjectDarkBasis {
    pub settings: WorkflowSettings,
    pub lights: Vec<HeldLight>,
    pub darks: Vec<SessionInput>,
}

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
    async fn record_copy_read(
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
    async fn withdraw_unusable_suggestions(&self, checks: &MasterChecks) -> Result<()> {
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
    async fn require_current_master(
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
    async fn hash_drifted_pins<P: SourceProbe>(&self, sessions: &[Uuid], probe: P) -> Result<()> {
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

    async fn candidates_with<R: CalibrationRules + ?Sized>(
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

    async fn better_matches_with<R: CalibrationRules + ?Sized>(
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
            super::adoption::camera::resolve(conn, master_id, camera).await?;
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

/// Hide and Restore refuse a master a Project generated once that Project
/// is no longer open (RES-FR-07, CAL-FR-16): the link is the master's
/// provenance, `MasterOrigin::Processing`, so no extra record exists. Every
/// version of the record is checked; a master with another origin, or one
/// whose Project is gone, stays hideable.
pub(super) async fn refuse_locked_project(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    record: Uuid,
) -> Result<()> {
    for version in record_versions(conn, record).await? {
        let MasterOrigin::Processing { project_id, .. } = &version.provenance.origin else {
            continue;
        };
        let project: Option<(String, String)> =
            sqlx::query_as("SELECT name, lifecycle FROM projects WHERE id = ?1")
                .bind(project_id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
        let Some((name, lifecycle)) = project else { continue };
        let lifecycle: ProjectLifecycle = from_text(&lifecycle)?;
        if !lifecycle.is_open() {
            return Err(MasterRefusal::project_locked(master_id, lifecycle, &name));
        }
    }
    Ok(())
}

// ── Ingestion hooks ──────────────────────────────────────────────────────────

/// Record a session ingestion created, inside the ingestion transaction. A
/// light session gets its calibration record with matching pending and its
/// camera's defaults; a calibration session is linked to its camera by
/// model, and the sessions still waiting are matched again (LIB-FR-25).
/// Frames of unknown type record nothing until their type is known.
pub async fn session_ingested(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    members: &BTreeSet<Uuid>,
    assets: &[Asset],
) -> Result<()> {
    let mut members = assets.iter().filter(|asset| members.contains(&asset.id));
    let first = members
        .clone()
        .find(|asset| asset.availability != Availability::Retired)
        .or_else(|| members.next());
    match first.and_then(|asset| asset.effective.is_light()) {
        Some(true) => {
            sqlx::query(
                "INSERT INTO session_calibration (session_id, generation, matching_pending, \
                 updated_at) VALUES (?1, 1, 1, ?2) ON CONFLICT (session_id) DO NOTHING",
            )
            .bind(session_id.to_string())
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            camera_defaults(conn, session_id).await
        }
        Some(false) => {
            link_session_camera_by_model(conn, session_id).await?;
            calibration_arrived(conn).await
        }
        None => Ok(()),
    }
}

/// Calibration arrived (a raw set grew or was created, or a master was
/// adopted): every current session with a kind still waiting is matched
/// again. Pins and No choices are never touched.
pub async fn calibration_arrived(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query(
        "UPDATE session_calibration SET matching_pending = 1, updated_at = ?1 \
         WHERE matching_pending = 0 \
         AND session_id IN (SELECT id FROM sessions WHERE superseded_by IS NULL) \
         AND session_id IN (SELECT session_id FROM session_calibration_kinds \
             WHERE state IN ('unresolved', 'suggested'))",
    )
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A session's rig was confirmed or its rig version recorded: its camera's
/// defaults apply to waiting kinds, and it is matched again for the rig
/// version and camera it now has.
pub async fn rig_recorded(conn: &mut SqliteConnection, session_id: Uuid) -> Result<()> {
    let recorded = sqlx::query(
        "UPDATE session_calibration SET matching_pending = 1, updated_at = ?2 \
         WHERE session_id = ?1",
    )
    .bind(session_id.to_string())
    .bind(now()?)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if recorded > 0 {
        camera_defaults(conn, session_id).await?;
    }
    Ok(())
}

/// A master was adopted with digest `sha256`: Processing offers of those
/// bytes read adopted, and waiting sessions are matched again.
pub async fn master_adopted(conn: &mut SqliteConnection, sha256: &str) -> Result<()> {
    let offers: Vec<String> = sqlx::query_scalar(
        "SELECT offer FROM processing_master_offers WHERE sha256 = ?1 AND state <> 'adopted'",
    )
    .bind(sha256)
    .fetch_all(&mut *conn)
    .await?;
    let at = now()?;
    for offer in offers {
        let mut offer: ProcessingMasterOffer = from_json(&offer)?;
        offer.state = platevault_model::MasterOfferState::Adopted;
        offer.decided_at = Some(at.clone());
        write_offer(conn, &offer).await?;
    }
    calibration_arrived(conn).await
}

/// Write the camera's "Don't use darks" and "Don't use bias" as No on the
/// kinds still waiting (CAL-FR-22); a pin or the user's choice stays.
async fn camera_defaults(conn: &mut SqliteConnection, session_id: Uuid) -> Result<()> {
    let Some(camera) = load_session_camera(conn, session_id).await? else { return Ok(()) };
    let calibration = read_calibration(conn, session_id).await?;
    let at = now()?;
    for kind in [InputKind::Dark, InputKind::Bias] {
        if let Some(state) = camera_default(&camera, kind, calibration.kind(kind)) {
            write_kind(conn, session_id, kind, &state, &at).await?;
        }
    }
    Ok(())
}

/// The No a camera default gives a waiting kind.
fn camera_default(camera: &Camera, kind: InputKind, current: &PinState) -> Option<PinState> {
    let declined = match kind {
        InputKind::Dark => camera.no_darks,
        InputKind::Bias => camera.no_bias,
        InputKind::Flat => false,
    };
    (declined && waiting(current))
        .then_some(PinState::Declined { origin: DeclineOrigin::CameraDefault })
}

/// Unresolved or only suggested: what matching may fill.
const fn waiting(state: &PinState) -> bool {
    matches!(state, PinState::Unresolved | PinState::Suggested { .. })
}

// ── Matching ─────────────────────────────────────────────────────────────────

/// The current sessions whose matching is pending, in id order. A session an
/// import holds is matched only by that import's worker (`writable`), though
/// its frames are hashed beforehand like any other's.
async fn pending_sessions(conn: &mut SqliteConnection, writable: bool) -> Result<Vec<Uuid>> {
    let held = if writable {
        " AND session_id NOT IN (SELECT session_id FROM session_holds \
         WHERE op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))"
    } else {
        ""
    };
    let ids: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT session_id FROM session_calibration WHERE matching_pending = 1{held} \
         ORDER BY session_id"
    )))
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// What matching reads once per pass.
struct Facts {
    settings: WorkflowSettings,
    cameras: Vec<Camera>,
    inputs: Vec<SessionInput>,
}

impl Facts {
    async fn read<R: CalibrationRules + ?Sized>(
        conn: &mut SqliteConnection,
        rules: &R,
        digests: &Digests,
        checked: &MasterChecks,
    ) -> Result<Self> {
        let (settings, _) = read_workflow_settings(conn).await?;
        let cameras = load_cameras(conn).await?;
        let inputs = session_inputs(conn, rules, &cameras, digests, checked).await?;
        Ok(Self { settings, cameras, inputs })
    }
}

/// The new state of every waiting kind of one pending session, or `None`
/// when the session is superseded or no longer a light session.
async fn planned<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    facts: &Facts,
    session_id: Uuid,
) -> Result<Option<Vec<(InputKind, PinState)>>> {
    if load_session_row(conn, session_id).await?.superseded_by.is_some() {
        return Ok(None);
    }
    let Some(light) = session_light(conn, session_id, &facts.cameras).await? else {
        return Ok(None);
    };
    let calibration = read_calibration(conn, session_id).await?;
    let camera = load_session_camera(conn, session_id).await?;
    let mut states = Vec::new();
    for kind in KINDS {
        let current = calibration.kind(kind);
        if !waiting(current) {
            continue;
        }
        let state = match camera.as_ref().and_then(|camera| camera_default(camera, kind, current)) {
            Some(declined) => declined,
            None => rules.match_session(kind, &light, &facts.inputs, &facts.settings).state(),
        };
        if state != *current {
            states.push((kind, state));
        }
    }
    Ok(Some(states))
}

/// One frame to hash: its asset, location root, path and recorded observation.
struct FrameWork {
    asset_id: Uuid,
    root: SourceRoot,
    relative: PathBuf,
    fingerprint: ObservationFingerprint,
}

/// The frames the pending sessions' new pins and suggestions bind that have
/// no recorded digest.
async fn unhashed_work<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    checked: &MasterChecks,
) -> Result<Vec<FrameWork>> {
    let pending = pending_sessions(conn, false).await?;
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    let facts = Facts::read(conn, rules, &Digests::new(), checked).await?;
    let mut work = Vec::new();
    let mut seen = BTreeSet::new();
    for session_id in pending {
        let Some(states) = planned(conn, rules, &facts, session_id).await? else { continue };
        for target in states.iter().filter_map(|(_, state)| state.target()) {
            for frame in frames_to_hash(conn, target).await? {
                if seen.insert(frame.asset_id) {
                    work.push(frame);
                }
            }
        }
    }
    Ok(work)
}

/// A target's raw-set frames with no digest yet.
async fn frames_to_hash(conn: &mut SqliteConnection, target: &PinTarget) -> Result<Vec<FrameWork>> {
    let ids: BTreeSet<Uuid> = target
        .files
        .iter()
        .filter(|file| file.sha256.is_empty())
        .filter_map(|file| file.asset_id)
        .collect();
    let mut work = Vec::with_capacity(ids.len());
    for asset in load_assets(conn, &ids).await? {
        let location = load_location(conn, asset.location_id).await?;
        work.push(FrameWork {
            asset_id: asset.id,
            relative: asset.relative_path.relative_path()?,
            root: SourceRoot::new(location)?,
            fingerprint: asset.fingerprint,
        });
    }
    Ok(work)
}

/// Every file session `session_id` pins whose available copy [`pin_matches`]
/// can only judge by its bytes: its observation drifted from the pin's and
/// carries no digest. With each, the observation revision it was read at, so
/// a digest is never recorded on a newer observation.
async fn drifted_unhashed_work(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<(FrameWork, Revision)>> {
    let mut work = Vec::new();
    let mut seen = BTreeSet::new();
    let calibration = read_calibration(conn, session_id).await?;
    for kind in KINDS {
        let PinState::Pinned { target, .. } = calibration.kind(kind) else { continue };
        let copies: Vec<(Asset, &PinnedFile)> = match target.input {
            InputRef::RawSet { .. } => {
                let ids: BTreeSet<Uuid> =
                    target.files.iter().filter_map(|file| file.asset_id).collect();
                let mut assets: HashMap<Uuid, Asset> = load_assets(conn, &ids)
                    .await?
                    .into_iter()
                    .map(|asset| (asset.id, asset))
                    .collect();
                target
                    .files
                    .iter()
                    .filter_map(|file| {
                        file.asset_id.and_then(|id| assets.remove(&id)).map(|a| (a, file))
                    })
                    .collect()
            }
            InputRef::Master { master_id, .. } => {
                match (master_copy(conn, master_id).await?, target.files.first()) {
                    (Some((_, Some(asset))), Some(file)) => vec![(asset, file)],
                    _ => Vec::new(),
                }
            }
        };
        for (asset, file) in copies {
            let mut needs_bytes = false;
            pin_matches(file, &asset.fingerprint, || {
                needs_bytes = true;
                None
            });
            if asset.availability != Availability::Available
                || !needs_bytes
                || !seen.insert(asset.id)
            {
                continue;
            }
            let location = load_location(conn, asset.location_id).await?;
            let revision = asset.observation_revision;
            work.push((
                FrameWork {
                    asset_id: asset.id,
                    relative: asset.relative_path.relative_path()?,
                    root: SourceRoot::new(location)?,
                    fingerprint: asset.fingerprint,
                },
                revision,
            ));
        }
    }
    Ok(work)
}

/// Record `sha256`, hashed from the observation `hashed` at `revision`, on
/// asset `asset_id`, unless a scan observed it again since or it already
/// carries a digest.
async fn record_drift_digest(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    revision: Revision,
    hashed: &ObservationFingerprint,
    sha256: String,
) -> Result<()> {
    let Some(asset) = load_assets(conn, &BTreeSet::from([asset_id])).await?.into_iter().next()
    else {
        return Ok(());
    };
    if asset.fingerprint.content_sha256.is_some()
        || asset.observation_revision != revision
        || !fingerprint_matches(&asset.fingerprint, hashed)
    {
        return Ok(());
    }
    let mut fingerprint = asset.fingerprint;
    fingerprint.content_sha256 = Some(sha256);
    sqlx::query("UPDATE assets SET fingerprint = ?1, last_verified_at = ?2 WHERE id = ?3")
        .bind(to_json(&fingerprint)?)
        .bind(now()?)
        .bind(asset_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// One adopted master's library copy to rehash: its location root and
/// path, its adoption digest and, once a scan indexed it, its asset.
struct MasterCopy {
    master_id: Uuid,
    adopted: String,
    root: SourceRoot,
    relative: PathBuf,
    indexed: Option<IndexedCopy>,
}

/// An indexed copy's asset and the observation it was recorded at.
struct IndexedCopy {
    asset_id: Uuid,
    fingerprint: ObservationFingerprint,
    revision: Revision,
}

/// What a rehash found at a master's copy.
enum CopyRead {
    /// The location is live and the file is gone.
    Missing,
    /// The digest of the bytes there now, and whether they were read as the
    /// indexed copy's recorded observation.
    Hashed(String, bool),
    /// The location or file couldn't be read.
    Unread,
}

/// Each adopted master in an Active location, indexed or not, with the
/// copy's Available asset when a scan recorded one at its path.
async fn master_copy_work(conn: &mut SqliteConnection) -> Result<Vec<MasterCopy>> {
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT m.id, m.content_sha256, (SELECT a.id FROM assets a \
         WHERE a.location_id = m.location_id AND a.path_key = m.path_key \
         AND a.availability = 'available') FROM adopted_masters m \
         JOIN locations l ON l.id = m.location_id WHERE l.lifecycle = 'active' ORDER BY m.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut work = Vec::with_capacity(rows.len());
    for (master_id, adopted, asset_id) in rows {
        let master = load_master(conn, parse_uuid(&master_id)?).await?;
        let indexed = match asset_id {
            Some(id) => {
                let ids = BTreeSet::from([parse_uuid(&id)?]);
                load_assets(conn, &ids).await?.into_iter().next().map(|asset| IndexedCopy {
                    asset_id: asset.id,
                    revision: asset.observation_revision,
                    fingerprint: asset.fingerprint,
                })
            }
            None => None,
        };
        let location = load_location(conn, master.location_id).await?;
        work.push(MasterCopy {
            master_id: master.id,
            adopted,
            relative: master.relative_path.relative_path()?,
            root: SourceRoot::new(location)?,
            indexed,
        });
    }
    Ok(work)
}

/// Rehash one master's copy: against its recorded observation while an
/// indexed copy still shows it, else as the file is now.
fn check_copy<P: SourceProbe>(copy: &MasterCopy, probe: &P) -> CopyRead {
    let missing = |error: &LibraryError| error.code() == LibraryErrorCode::NotFound;
    if copy.root.verify(probe).is_err() {
        return CopyRead::Unread;
    }
    let observed = match probe.fingerprint(&copy.root.path.join(&copy.relative)) {
        Ok(observed) => observed,
        Err(error) if missing(&error) => return CopyRead::Missing,
        Err(_) => return CopyRead::Unread,
    };
    let (recorded, as_recorded) = match &copy.indexed {
        Some(indexed) if fingerprint_matches(&indexed.fingerprint, &observed) => {
            (&indexed.fingerprint, true)
        }
        _ => (&observed, false),
    };
    match hash_recorded(&copy.root, &copy.relative, recorded, probe) {
        Ok(sha256) => CopyRead::Hashed(sha256, as_recorded),
        Err(error) if missing(&error) => CopyRead::Missing,
        Err(_) => CopyRead::Unread,
    }
}

/// Record `sha256`, hashed from the indexed copy's recorded observation, on
/// its asset when it differs from the digest the asset carries, unless a
/// scan observed it again since. Bytes back at the `adopted` digest match
/// the master again: waiting sessions are marked for matching (CAL-AC-10).
async fn record_master_digest(
    conn: &mut SqliteConnection,
    indexed: &IndexedCopy,
    sha256: String,
    adopted: &str,
) -> Result<()> {
    let IndexedCopy { asset_id, fingerprint: hashed, revision } = indexed;
    let Some(asset) = load_assets(conn, &BTreeSet::from([*asset_id])).await?.into_iter().next()
    else {
        return Ok(());
    };
    if asset.observation_revision != *revision
        || !fingerprint_matches(&asset.fingerprint, hashed)
        || asset.fingerprint.content_sha256.as_deref() == Some(sha256.as_str())
    {
        return Ok(());
    }
    let restored = sha256 == adopted;
    let mut fingerprint = asset.fingerprint;
    fingerprint.content_sha256 = Some(sha256);
    sqlx::query("UPDATE assets SET fingerprint = ?1, last_verified_at = ?2 WHERE id = ?3")
        .bind(to_json(&fingerprint)?)
        .bind(now()?)
        .bind(asset_id.to_string())
        .execute(&mut *conn)
        .await?;
    if restored {
        calibration_arrived(conn).await?;
    }
    Ok(())
}

/// Record an indexed copy the rehash found gone from its live location as
/// Missing, as a complete scan would, unless a scan observed it again since.
async fn record_master_missing(conn: &mut SqliteConnection, indexed: &IndexedCopy) -> Result<()> {
    sqlx::query(
        "UPDATE assets SET availability = 'missing', verification_pending = 0 \
         WHERE id = ?1 AND observation_revision = ?2 AND availability = 'available'",
    )
    .bind(indexed.asset_id.to_string())
    .bind(crate::db_revision(indexed.revision)?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The sessions and kinds a suggestion of an adopted master whose copy is
/// missing or drifted still waits on.
async fn stale_master_suggestions(
    conn: &mut SqliteConnection,
    checked: &MasterChecks,
) -> Result<Vec<(Uuid, InputKind, Uuid)>> {
    let unusable = inventory::copy_states(conn, checked).await?;
    if unusable.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT session_id, kind, input_master_id FROM session_calibration_kinds \
         WHERE state = 'suggested' AND input_master_id IS NOT NULL ORDER BY session_id, kind",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut stale = Vec::new();
    for (session_id, kind, master_id) in rows {
        let master_id = parse_uuid(&master_id)?;
        if unusable.contains_key(&master_id) {
            stale.push((parse_uuid(&session_id)?, from_text(&kind)?, master_id));
        }
    }
    Ok(stale)
}

/// Withdraw the `stale` suggestions that still offer an unusable master:
/// each kind waits again and its session is matched again.
async fn withdraw_suggestions(
    conn: &mut SqliteConnection,
    stale: &[(Uuid, InputKind, Uuid)],
    checked: &MasterChecks,
) -> Result<()> {
    let current = stale_master_suggestions(conn, checked).await?;
    let at = now()?;
    for (session_id, kind, master_id) in stale {
        if !current.contains(&(*session_id, *kind, *master_id)) {
            continue;
        }
        write_kind(conn, *session_id, *kind, &PinState::Unresolved, &at).await?;
        sqlx::query(
            "UPDATE session_calibration SET matching_pending = 1, updated_at = ?2 \
             WHERE session_id = ?1",
        )
        .bind(session_id.to_string())
        .bind(&at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Hash each frame against its recorded observation, outside the writer. A
/// frame that can't be read, or that changed, is left out.
async fn hash_frames<P: SourceProbe>(
    work: Vec<FrameWork>,
    probe: std::sync::Arc<P>,
) -> Result<Digests> {
    if work.is_empty() {
        return Ok(Digests::new());
    }
    blocking(move || {
        let probe = &*probe;
        let mut roots: BTreeMap<Uuid, bool> = BTreeMap::new();
        let mut digests = Digests::new();
        for frame in work {
            let verified = *roots
                .entry(frame.root.location.id)
                .or_insert_with(|| frame.root.verify(probe).is_ok());
            if !verified {
                continue;
            }
            if let Ok(sha256) =
                current_digest(&frame.root, &frame.relative, &frame.fingerprint, probe)
            {
                digests.insert(frame.asset_id, (sha256, frame.fingerprint));
            }
        }
        Ok(digests)
    })
    .await
}

/// Match and write every pending session in the writer's transaction. A
/// kind whose match still lacks a digest is not written and keeps its
/// session pending.
async fn reconcile<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    digests: &Digests,
    checked: &MasterChecks,
) -> Result<Vec<Uuid>> {
    let pending = pending_sessions(conn, true).await?;
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    let facts = Facts::read(conn, rules, digests, checked).await?;
    let at = now()?;
    let mut matched = Vec::new();
    for session_id in pending {
        let mut complete = true;
        if let Some(states) = planned(conn, rules, &facts, session_id).await? {
            for (kind, state) in states {
                if state.target().is_some_and(|target| !hashed(target)) {
                    complete = false;
                    continue;
                }
                if let Some(target) = state.target() {
                    record_digests(conn, target, &at).await?;
                }
                write_kind(conn, session_id, kind, &state, &at).await?;
            }
            matched.push(session_id);
        }
        if complete {
            sqlx::query(
                "UPDATE session_calibration SET matching_pending = 0, updated_at = ?2 \
                 WHERE session_id = ?1",
            )
            .bind(session_id.to_string())
            .bind(&at)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(matched)
}

/// Every file of the target carries its digest.
fn hashed(target: &PinTarget) -> bool {
    target.files.iter().all(|file| !file.sha256.is_empty())
}

/// Record the digests matching hashed on the raw-set frames a target binds,
/// as a verification records them (D19).
async fn record_digests(conn: &mut SqliteConnection, target: &PinTarget, at: &str) -> Result<()> {
    for file in &target.files {
        let Some(asset_id) = file.asset_id else { continue };
        sqlx::query(
            "UPDATE assets SET fingerprint = ?1, last_verified_at = ?2 \
             WHERE id = ?3 AND json_extract(fingerprint, '$.contentSha256') IS NULL",
        )
        .bind(to_json(&file.fingerprint)?)
        .bind(at)
        .bind(asset_id.to_string())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Whether the last rehash read the master's copy as the adopted bytes of a
/// regular file. Every path that pins or suggests a master requires it.
fn master_verified(checked: &MasterChecks, master_id: Uuid) -> bool {
    checked.get(&master_id) == Some(&CopyCheck::Verified)
}

/// Refuse an adopted master whose library copy is missing or drifted
/// (CAL-FR-08), or that the last rehash did not read as the adopted bytes of
/// a regular file; a raw set passes.
async fn require_usable_master(
    conn: &mut SqliteConnection,
    input: &InputRef,
    checked: &MasterChecks,
) -> Result<()> {
    let InputRef::Master { master_id, .. } = *input else { return Ok(()) };
    if camera_conflict(conn, master_id).await? {
        return Err(refused(
            MasterRefusalReason::CameraConflict,
            master_id,
            format!(
                "the records of the bytes of {} chose different cameras; name the camera",
                input_label(input)
            ),
        ));
    }
    let problem = match inventory::copy_states(conn, checked).await?.get(&master_id) {
        Some(CopyCheck::Missing) => "is missing",
        Some(CopyCheck::Drifted) => "holds other bytes than it was adopted with",
        _ if master_verified(checked, master_id) => return Ok(()),
        _ => "could not be read as a file",
    };
    Err(LibraryError::InvalidInput(format!("the library copy of {} {problem}", input_label(input))))
}

/// Whether the cautions the user reviewed are the input's cautions now, in
/// full: any caution added, removed or changed, a ranking tie included, is a
/// difference. Order is not.
fn same_cautions(reviewed: &[MatchCaution], now: &[MatchCaution]) -> bool {
    let mut left: Vec<&MatchCaution> = now.iter().collect();
    reviewed.len() == now.len()
        && reviewed.iter().all(|caution| {
            left.iter().position(|other| *other == caution).map(|at| left.swap_remove(at)).is_some()
        })
}

/// The offer a reassignment writes: `input` as the session's ranking offers
/// it among every input of its kind, so its cautions include a tie; refused
/// when a hard check fails or its master's copy is missing or drifted.
async fn reassigned<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    session_id: Uuid,
    kind: InputKind,
    input: InputRef,
    digests: &Digests,
    checked: &MasterChecks,
) -> Result<MatchOffer> {
    load_session_row(conn, session_id).await?;
    require_usable_master(conn, &input, checked).await?;
    let facts = Facts::read(conn, rules, digests, checked).await?;
    let candidate = facts
        .inputs
        .iter()
        .find(|candidate| candidate.input.id() == input.id())
        .ok_or_else(|| LibraryError::NotFound(format!("calibration input {}", input.id())))?;
    if candidate.input != input {
        return Err(LibraryError::Conflict {
            id: input.id(),
            current: candidate.input.revision(),
            successors: Vec::new(),
        });
    }
    if candidate.kind != kind {
        return Err(LibraryError::InvalidInput(format!(
            "{} holds {} frames, not {}",
            input_label(&input),
            candidate.kind.as_str(),
            kind.as_str()
        )));
    }
    let light = session_light(conn, session_id, &facts.cameras).await?.ok_or_else(|| {
        LibraryError::InvalidInput(format!("session {session_id} is not a light session"))
    })?;
    let offered = rules.match_session(kind, &light, &facts.inputs, &facts.settings);
    offered.offers.into_iter().find(|offer| offer.target.input == input).ok_or_else(|| {
        LibraryError::InvalidInput(format!(
            "{} fails a hard {} check for session {session_id}",
            input_label(&input),
            kind.as_str()
        ))
    })
}

// ── Test hooks ───────────────────────────────────────────────────────────────

/// Test hook: hold one session's `confirm_calibration` after it read the
/// master checks and before it takes the writer, so a test can rehash the
/// masters inside that window.
#[cfg(feature = "test-counters")]
mod pause {
    use std::sync::Mutex;
    use tokio::sync::oneshot;
    use uuid::Uuid;

    type Pause = (Uuid, oneshot::Sender<()>, oneshot::Receiver<()>);
    static PAUSE: Mutex<Option<Pause>> = Mutex::new(None);

    pub(super) fn arm(session: Uuid) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (reached, reached_rx) = oneshot::channel();
        let (resume, resume_rx) = oneshot::channel();
        *PAUSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((session, reached, resume_rx));
        (reached_rx, resume)
    }

    pub(super) async fn before_confirm_write(session: Uuid) {
        let armed = {
            let mut slot = PAUSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match slot.take() {
                Some((id, reached, resume)) if id == session => Some((reached, resume)),
                other => {
                    *slot = other;
                    None
                }
            }
        };
        if let Some((reached, resume)) = armed {
            let _ = reached.send(());
            let _ = resume.await;
        }
    }
}

#[cfg(feature = "test-counters")]
impl Catalog {
    /// Arm the pause for session `id`'s next Confirm. The first receiver
    /// fires once it read the master checks; Confirm resumes when the sender
    /// is used or dropped.
    #[must_use]
    pub fn pause_confirm_write_for_test(
        id: Uuid,
    ) -> (tokio::sync::oneshot::Receiver<()>, tokio::sync::oneshot::Sender<()>) {
        pause::arm(id)
    }
}

// ── Facts ────────────────────────────────────────────────────────────────────

/// The calendar date of a capture key's night.
fn key_night(key: &CaptureKey) -> Option<Date> {
    Date::parse(night_of(key)?.split('@').next()?, DATE).ok()
}

/// The date part of a header date such as DATE-OBS.
pub(super) fn header_date(text: Option<&str>) -> Option<Date> {
    Date::parse(text?.get(..10)?, DATE).ok()
}

/// The camera one side names: a confirmed link, a model link while its model
/// still names one camera, else the one camera of the header model.
fn match_camera(cameras: &[Camera], link: Option<CameraLink>, model: Option<&str>) -> MatchCamera {
    let by_model =
        |model: Option<&str>| match model.map(|model| Camera::resolve_model(cameras, model)) {
            Some(CameraResolution::Model { camera_id }) => MatchCamera::Known { camera_id },
            Some(CameraResolution::Choose { .. }) => MatchCamera::Ambiguous,
            Some(CameraResolution::Unknown) | None => MatchCamera::Unlinked,
        };
    match link {
        Some(CameraLink { camera_id, basis: CameraBasis::Confirmed }) => {
            MatchCamera::Known { camera_id }
        }
        Some(CameraLink { camera_id, basis: CameraBasis::Model }) => {
            let model = cameras.iter().find(|camera| camera.id == camera_id).map(|c| &c.model);
            match by_model(model.map(String::as_str)) {
                MatchCamera::Known { camera_id: only } if only == camera_id => {
                    MatchCamera::Known { camera_id }
                }
                _ => MatchCamera::Ambiguous,
            }
        }
        None => by_model(model),
    }
}

/// The camera a raw set's side of a match names: the camera its raw set
/// derives to, never a fresh match of its header model. A set that needs an
/// answer, or one whose header model names a camera it was never linked to,
/// waits for the camera to be named, so no pin is made on it; a model the
/// rigs hold no camera of compares by header.
fn raw_set_camera(cameras: &[Camera], derived: DerivedCamera, model: Option<&str>) -> MatchCamera {
    match derived {
        DerivedCamera::Link(link) => match_camera(cameras, Some(link), None),
        DerivedCamera::NeedsAnswer => MatchCamera::Ambiguous,
        DerivedCamera::Unset => match match_camera(cameras, None, model) {
            MatchCamera::Unlinked => MatchCamera::Unlinked,
            MatchCamera::Known { .. } | MatchCamera::Ambiguous => MatchCamera::Ambiguous,
        },
    }
}

/// One light session's side of a match; `None` when it is not a light
/// session of known type.
async fn session_light(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    cameras: &[Camera],
) -> Result<Option<SessionLight>> {
    let members = current_member_assets(conn, session_id).await?;
    let ids: BTreeSet<Uuid> = members.iter().map(|asset| asset.id).collect();
    let Some(capture) = light_capture(conn, session_id, &ids).await? else { return Ok(None) };
    let row = load_session_row(conn, session_id).await?;
    let rig = match super::confirmed_equipment(conn, session_id).await? {
        Some(rig_id) => Some(LightRig {
            rig_id,
            version: load_session_rig_version(conn, session_id).await?,
            versions: load_rig_versions(conn, rig_id).await?,
        }),
        None => None,
    };
    let recorded = rig
        .as_ref()
        .and_then(|rig| rig.version.as_ref())
        .and_then(|version| version.optics.camera_id);
    let model = members.iter().find_map(|asset| asset.effective.camera.clone());
    let camera = match recorded {
        Some(camera_id) => MatchCamera::Known { camera_id },
        None => match_camera(cameras, None, model.as_deref()),
    };
    let rotator_deg = row
        .session
        .framing
        .as_ref()
        .and_then(|framing| framing.rotator_deg)
        .or_else(|| members.iter().find_map(|asset| asset.effective.mechanical_rotation_deg));
    Ok(Some(SessionLight {
        session_id,
        capture,
        night: key_night(&row.session.key),
        camera,
        rig,
        rotator_deg,
    }))
}

/// Every raw set and adopted master a light session may use. Superseded raw
/// sets, drifted or missing masters, masters whose bytes' records chose
/// different cameras ([`camera_conflict`]) and detected candidates are never
/// inputs. A frame
/// with no recorded digest takes the one matching hashed, if its
/// observation is unchanged, and otherwise an empty digest that keeps a
/// target from being written.
async fn session_inputs<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    cameras: &[Camera],
    digests: &Digests,
    checked: &MasterChecks,
) -> Result<Vec<SessionInput>> {
    let mut inputs = Vec::new();
    for listed in Box::pin(inventory::list_inputs(conn, rules, checked)).await? {
        let summary = &listed.summary;
        let missing_master = summary.form == InputForm::Master
            && summary.state.availability == Availability::Missing;
        if summary.state.superseded
            || summary.state.drifted
            || summary.state.hidden
            || missing_master
        {
            continue;
        }
        let Some(input) = summary.input.input() else { continue };
        if let InputRef::Master { master_id, .. } = input {
            if !master_verified(checked, master_id) || camera_conflict(conn, master_id).await? {
                continue;
            }
        }
        let side = match input {
            InputRef::RawSet { session_id, .. } => {
                raw_set_side(conn, session_id, &listed, cameras, digests).await?
            }
            InputRef::Master { master_id, .. } => master_side(conn, master_id, cameras).await?,
        };
        inputs.push(SessionInput {
            input,
            kind: summary.kind,
            capture: summary.evidence.clone(),
            captured: side.captured,
            camera: side.camera,
            rig_version_id: side.rig_version_id,
            rotator_deg: side.rotator_deg,
            files: side.files,
            available: summary.state.available(),
        });
    }
    Ok(inputs)
}

/// Whether the records of a master's bytes chose different cameras
/// (`camera_for` is Conflict, astro_plan-00yon). The one check for every
/// path that offers or pins a master: [`session_inputs`] leaves such a
/// master out of the candidate set, so no match, suggestion, auto-assign or
/// better match names it, and [`require_usable_master`] refuses to pin it
/// (`MasterRefused` with `CameraConflict`), and
/// [`crate::admission::shown_calibration`] shows a suggestion of it as
/// unresolved.
pub async fn camera_conflict(conn: &mut SqliteConnection, master_id: Uuid) -> Result<bool> {
    use super::adoption::camera::{camera_for, CameraFor};

    let sha256: String =
        sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    Ok(camera_for(conn, &sha256).await? == CameraFor::Conflict)
}

/// The pinned side of a pin, ranked as recorded, never as the set is now. A
/// raw set's grouping revision can stay while its listing changes (a quality
/// mark), or move on as it grows; either way only the recorded files count as
/// pinned. Kind and rig version are the set's own. Any listing of the pinned
/// set is not a candidate, so a frame it gained is neither pinned nor better.
/// `None` when the pinned input is no longer an input.
async fn pinned_side(
    conn: &mut SqliteConnection,
    facts: &Facts,
    target: &PinTarget,
) -> Result<Option<SessionInput>> {
    match target.input {
        InputRef::RawSet { session_id: set_id, .. } => {
            let Some(current) = facts.inputs.iter().find(|input| {
                matches!(input.input, InputRef::RawSet { session_id, .. } if session_id == set_id)
            }) else {
                return Ok(None);
            };
            Ok(Some(recorded_raw_set(conn, set_id, target, current, &facts.cameras).await?))
        }
        InputRef::Master { .. } => {
            Ok(facts.inputs.iter().find(|input| input.input == target.input).cloned())
        }
    }
}

/// What an input side adds to its inventory listing.
struct InputSide {
    captured: Option<Date>,
    camera: MatchCamera,
    rig_version_id: Option<Uuid>,
    rotator_deg: Vec<Option<f64>>,
    files: Vec<PinnedFile>,
}

/// A raw-set pin as its recorded files make it: their angles, availability,
/// capture evidence and camera, the pin's date and files. Only the kind and
/// rig version, which are the set's own, come from `current`.
async fn recorded_raw_set(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    target: &PinTarget,
    current: &SessionInput,
    cameras: &[Camera],
) -> Result<SessionInput> {
    let files = &target.files;
    let ids: BTreeSet<Uuid> = files.iter().filter_map(|file| file.asset_id).collect();
    let assets = load_assets(conn, &ids).await?;
    let available = !files.is_empty()
        && ids.len() == files.len()
        && assets.iter().all(|asset| asset.availability == Availability::Available);
    let model = assets.iter().find_map(|asset| asset.effective.camera.clone());
    let derived = load_derived_camera(conn, session_id).await?;
    let first = files
        .iter()
        .find_map(|file| file.asset_id)
        .and_then(|id| assets.iter().find(|asset| asset.id == id));
    let capture = match first {
        Some(asset) => {
            let row = load_session_row(conn, session_id).await?;
            CaptureEvidence::from_metadata(
                &asset.effective,
                &super::corrected_fields(conn, asset.id).await?,
                night_of(&row.session.key).as_deref(),
                super::confirmed_equipment(conn, session_id).await?,
            )
        }
        // shortcut: a pin with no recorded asset has no file to read; it ranks
        // as unavailable on the set's evidence. Upgrade if such pins appear.
        None => current.capture.clone(),
    };
    Ok(SessionInput {
        input: target.input,
        kind: current.kind,
        capture,
        captured: target.captured,
        camera: raw_set_camera(cameras, derived, model.as_deref()),
        rig_version_id: current.rig_version_id,
        rotator_deg: assets.iter().map(|asset| asset.effective.mechanical_rotation_deg).collect(),
        files: files.clone(),
        available,
    })
}

async fn raw_set_side(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    listed: &Listed,
    cameras: &[Camera],
    digests: &Digests,
) -> Result<InputSide> {
    let row = load_session_row(conn, session_id).await?;
    let chosen: BTreeSet<Uuid> = listed
        .members
        .iter()
        .filter_map(|member| {
            member
                .copies
                .iter()
                .find(|copy| copy.availability == Availability::Available)
                .or_else(|| member.copies.first())
                .map(|copy| copy.asset_id)
        })
        .collect();
    let assets = load_assets(conn, &chosen).await?;
    let model = assets.iter().find_map(|asset| asset.effective.camera.clone());
    let derived = load_derived_camera(conn, session_id).await?;
    let files = assets
        .iter()
        .map(|asset| {
            let mut fingerprint = asset.fingerprint.clone();
            if fingerprint.content_sha256.is_none() {
                fingerprint.content_sha256 = digests
                    .get(&asset.id)
                    .filter(|(_, hashed)| fingerprint_matches(&asset.fingerprint, hashed))
                    .map(|(sha256, _)| sha256.clone());
            }
            PinnedFile {
                asset_id: Some(asset.id),
                sha256: fingerprint.content_sha256.clone().unwrap_or_default(),
                fingerprint,
            }
        })
        .collect();
    Ok(InputSide {
        captured: key_night(&row.session.key),
        camera: raw_set_camera(cameras, derived, model.as_deref()),
        rig_version_id: load_session_rig_version(conn, session_id).await?.map(|version| version.id),
        rotator_deg: assets.iter().map(|asset| asset.effective.mechanical_rotation_deg).collect(),
        files,
    })
}

async fn master_side(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    cameras: &[Camera],
) -> Result<InputSide> {
    let master = load_master(conn, master_id).await?;
    let sha256: String =
        sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    let observed = &master.observed;
    let mut fingerprint = master.fingerprint.clone();
    fingerprint.content_sha256 = Some(sha256.clone());
    Ok(InputSide {
        captured: header_date(observed.date_obs.as_deref())
            .or_else(|| header_date(observed.date_local.as_deref())),
        camera: master_camera(conn, master_id, cameras).await?,
        rig_version_id: None,
        rotator_deg: vec![observed.mechanical_rotation_deg],
        files: vec![PinnedFile { asset_id: None, sha256, fingerprint }],
    })
}

// ── Writes ───────────────────────────────────────────────────────────────────

/// One session's No for `kind` at the generation the user saw; its
/// calibration afterwards. A kind already declined by the user is left as is.
async fn decline_kind(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    expected: Revision,
    kind: InputKind,
    at: &str,
    write: SessionWrite<'_>,
) -> Result<SessionCalibration> {
    let state = PinState::Declined { origin: DeclineOrigin::User };
    let calibration = require_generation(conn, session_id, expected, write).await?;
    if *calibration.kind(kind) != state {
        write_kind(conn, session_id, kind, &state, at).await?;
    }
    read_calibration(conn, session_id).await
}

/// The session's calibration when its generation is `expected`, past the
/// session guard for `write` ([`crate::import::guard_session_write`]).
async fn require_generation(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    expected: Revision,
    write: SessionWrite<'_>,
) -> Result<SessionCalibration> {
    let row = load_session_row(conn, session_id).await?;
    let calibration = read_calibration(conn, session_id).await?;
    if row.superseded_by.is_some() {
        return Err(LibraryError::Conflict {
            id: session_id,
            current: calibration.generation,
            successors: successors_of(conn, &row).await?,
        });
    }
    if calibration.generation == 0 {
        return Err(LibraryError::InvalidInput(format!(
            "session {session_id} is not a light session with calibration"
        )));
    }
    if calibration.generation != expected {
        return Err(LibraryError::Conflict {
            id: session_id,
            current: calibration.generation,
            successors: Vec::new(),
        });
    }
    crate::import::guard_session_write(conn, session_id, write).await?;
    Ok(calibration)
}

/// Version 39 to 40 (J11 S6): a catalog whose `session_calibration_history`
/// predates the `actor` column gains it, each saved row marked "legacy" (its
/// actor was never recorded) and kept as it is. The trigger that wrote rows
/// without an actor is dropped; the schema creates the one that writes it. A
/// catalog with no history table, or one that already has the column, is
/// left to the schema, so the step is safe on any catalog.
pub async fn upgrade_from_39(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("DROP TRIGGER IF EXISTS session_calibration_kinds_history")
        .execute(&mut *conn)
        .await?;
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('session_calibration_history')")
            .fetch_all(&mut *conn)
            .await?;
    if columns.is_empty() {
        return Ok(());
    }
    if columns.iter().any(|name| name == "actor") {
        return widen_actor_check(conn).await;
    }
    sqlx::query(
        "ALTER TABLE session_calibration_history ADD COLUMN actor TEXT NOT NULL \
         DEFAULT 'legacy' CHECK (actor IN ('user', 'system', 'legacy', 'unknown'))",
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A history table whose `actor` check predates "unknown" and "legacy"
/// (#2354 at fe58c0c97) is rebuilt with the wider check, every row kept with
/// its sequence, pins and actor; the schema recreates the index and triggers
/// the drop removed. A table with the wider check is left as it is.
async fn widen_actor_check(conn: &mut SqliteConnection) -> Result<()> {
    let ddl: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'session_calibration_history'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if ddl.contains("'unknown'") {
        return Ok(());
    }
    // AUTOINCREMENT's counter outlives the deleted highest row; the copy
    // below only restores the highest surviving one.
    let issued: Option<i64> = sqlx::query_scalar(
        "SELECT seq FROM sqlite_sequence WHERE name = 'session_calibration_history'",
    )
    .fetch_optional(&mut *conn)
    .await?;
    sqlx::raw_sql(
        "CREATE TABLE session_calibration_history_widened (
            sequence INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('bias', 'dark', 'flat')),
            before_pin TEXT NOT NULL,
            after_pin TEXT NOT NULL,
            actor TEXT NOT NULL CHECK (actor IN ('user', 'system', 'legacy', 'unknown')),
            recorded_at TEXT NOT NULL
        ) STRICT;
        INSERT INTO session_calibration_history_widened
            (sequence, session_id, kind, before_pin, after_pin, actor, recorded_at)
            SELECT sequence, session_id, kind, before_pin, after_pin, actor, recorded_at
            FROM session_calibration_history ORDER BY sequence;
        DROP TABLE session_calibration_history;
        ALTER TABLE session_calibration_history_widened RENAME TO session_calibration_history;",
    )
    .execute(&mut *conn)
    .await?;
    if let Some(issued) = issued {
        let raised = sqlx::query(
            "UPDATE sqlite_sequence SET seq = MAX(seq, ?1) WHERE name = 'session_calibration_history'",
        )
        .bind(issued)
        .execute(&mut *conn)
        .await?;
        if raised.rows_affected() == 0 {
            sqlx::query("INSERT INTO sqlite_sequence (name, seq) VALUES ('session_calibration_history', ?1)")
                .bind(issued)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

/// Write one kind's state; the schema advances the session's generation.
async fn write_kind(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    kind: InputKind,
    state: &PinState,
    at: &str,
) -> Result<()> {
    write_kind_as(conn, session_id, kind, state, at, "system").await
}

/// `write_kind` for a change `actor` ("user" or "system") made. The
/// schema's trigger records a pin change in the session's calibration history
/// with the actor named in `session_calibration_actor` (J11 S6).
async fn write_kind_as(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    kind: InputKind,
    state: &PinState,
    at: &str,
    actor: &str,
) -> Result<()> {
    if let Some(target) = state.target() {
        target.validate()?;
    }
    let (raw_set, master, input_revision) = match state.target().map(|target| target.input) {
        Some(InputRef::RawSet { session_id, grouping_revision }) => {
            (Some(session_id.to_string()), None, Some(crate::db_revision(grouping_revision)?))
        }
        Some(InputRef::Master { master_id, revision }) => {
            (None, Some(master_id.to_string()), Some(crate::db_revision(revision)?))
        }
        None => (None, None, None),
    };
    sqlx::query("INSERT OR REPLACE INTO session_calibration_actor (id, actor) VALUES (1, ?1)")
        .bind(actor)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE session_calibration_kinds SET state = ?3, input_session_id = ?4, \
         input_master_id = ?5, input_revision = ?6, pin = ?7, decided_at = ?8 \
         WHERE session_id = ?1 AND kind = ?2",
    )
    .bind(session_id.to_string())
    .bind(to_text(&kind)?)
    .bind(state.name())
    .bind(raw_set)
    .bind(master)
    .bind(input_revision)
    .bind(to_json(state)?)
    .bind(at)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM session_calibration_actor").execute(&mut *conn).await?;
    sqlx::query("UPDATE session_calibration SET updated_at = ?2 WHERE session_id = ?1")
        .bind(session_id.to_string())
        .bind(at)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

// ── Health and the queue ─────────────────────────────────────────────────────

/// Whether a pin's files still hold what it recorded, from the catalog's
/// latest observation of them (D-W113): a file the catalog records as
/// missing, trashed or retired, or a pinned master gone from the library, is
/// missing; one whose observation or digest differs is changed. An offline
/// file makes no claim; Apply re-reads every file it places. This is the one
/// statement of a pin's health for Needs calibration, session details and
/// admission.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn pin_health(conn: &mut SqliteConnection, target: &PinTarget) -> Result<PinHealth> {
    Ok(pin_observation(conn, target).await?.0)
}

/// A pin's health and whether any of its files sits on an offline drive.
/// Offline is carried apart from health: an offline file makes no claim on
/// integrity, so a pin that reads intact can still be offline.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn pin_observation(
    conn: &mut SqliteConnection,
    target: &PinTarget,
) -> Result<(PinHealth, bool)> {
    // The locations the pin's files live on, read now: a drive unplugged
    // before any scan indexed a file is still offline (an adopted master's
    // copy has no asset until its location is rescanned).
    let mut locations: BTreeSet<Uuid> = BTreeSet::new();
    let observed: Vec<(Option<Asset>, &PinnedFile)> = match target.input {
        InputRef::RawSet { .. } => {
            let ids: BTreeSet<Uuid> =
                target.files.iter().filter_map(|file| file.asset_id).collect();
            let mut assets: HashMap<Uuid, Asset> =
                load_assets(conn, &ids).await?.into_iter().map(|asset| (asset.id, asset)).collect();
            target
                .files
                .iter()
                .map(|file| (file.asset_id.and_then(|id| assets.remove(&id)), file))
                .collect()
        }
        InputRef::Master { master_id, .. } => {
            let Some((location_id, copy)) = master_copy(conn, master_id).await? else {
                return Ok((PinHealth::Missing, false));
            };
            locations.insert(location_id);
            let Some(file) = target.files.first() else { return Ok((PinHealth::Missing, false)) };
            match copy {
                Some(asset) => vec![(Some(asset), file)],
                None => Vec::new(),
            }
        }
    };
    locations
        .extend(observed.iter().filter_map(|(asset, _)| asset.as_ref()).map(|a| a.location_id));
    let (health, mut offline) = judge_pin(observed);
    for location_id in locations {
        if offline {
            break;
        }
        offline = load_location(conn, location_id).await?.availability == Availability::Offline;
    }
    Ok((health, offline))
}

/// A pin's health from each pinned file's observed copy, and whether any of
/// those copies is offline.
fn judge_pin(observed: Vec<(Option<Asset>, &PinnedFile)>) -> (PinHealth, bool) {
    let mut health = PinHealth::Intact;
    let mut offline = false;
    for (asset, file) in observed {
        if let Some(asset) = &asset {
            offline |= asset.availability == Availability::Offline;
        }
        let file_health = match asset {
            None => PinHealth::Missing,
            Some(asset) => match asset.availability {
                Availability::Missing | Availability::Trashed | Availability::Retired => {
                    PinHealth::Missing
                }
                Availability::Offline
                | Availability::Unreadable
                | Availability::IdentityConflict => PinHealth::Intact,
                Availability::Available if pin_matches(file, &asset.fingerprint, || None) => {
                    PinHealth::Intact
                }
                Availability::Available => PinHealth::Changed,
            },
        };
        health = match (health, file_health) {
            (PinHealth::Missing, _) | (_, PinHealth::Missing) => PinHealth::Missing,
            (PinHealth::Changed, _) | (_, PinHealth::Changed) => PinHealth::Changed,
            (PinHealth::Intact, PinHealth::Intact) => PinHealth::Intact,
        };
    }
    (health, offline)
}

/// [`session_needs`] for each listed session, reading the calibration
/// records, the pinned raw-set copies and each pinned master once for all of
/// them.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn sessions_needs(
    conn: &mut SqliteConnection,
    session_ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<CalibrationNeed>>> {
    let calibrations = crate::admission::read_calibrations(conn, session_ids).await?;
    let pins = || {
        calibrations.values().flat_map(|calibration| {
            KINDS.into_iter().filter_map(move |kind| match calibration.kind(kind) {
                PinState::Pinned { target, .. } => Some(target),
                _ => None,
            })
        })
    };
    let mut raw_ids = BTreeSet::new();
    let mut masters = BTreeSet::new();
    for target in pins() {
        match target.input {
            InputRef::RawSet { .. } => {
                raw_ids.extend(target.files.iter().filter_map(|file| file.asset_id));
            }
            InputRef::Master { master_id, .. } => {
                masters.insert(master_id);
            }
        }
    }
    let assets: HashMap<Uuid, Asset> =
        load_assets(conn, &raw_ids).await?.into_iter().map(|asset| (asset.id, asset)).collect();
    let mut copies = HashMap::with_capacity(masters.len());
    for master_id in masters {
        copies.insert(master_id, master_copy(conn, master_id).await?);
    }
    let health_of = |target: &PinTarget| match target.input {
        InputRef::RawSet { .. } => {
            judge_pin(
                target
                    .files
                    .iter()
                    .map(|file| (file.asset_id.and_then(|id| assets.get(&id).cloned()), file))
                    .collect(),
            )
            .0
        }
        InputRef::Master { master_id, .. } => {
            match (copies.get(&master_id), target.files.first()) {
                (None | Some(None), _) | (_, None) => PinHealth::Missing,
                (Some(Some((_, Some(asset)))), Some(file)) => {
                    judge_pin(vec![(Some(asset.clone()), file)]).0
                }
                (Some(Some((_, None))), Some(_)) => PinHealth::Intact,
            }
        }
    };
    let mut needs = HashMap::with_capacity(calibrations.len());
    for (id, calibration) in &calibrations {
        let mut health = CalibrationHealth::INTACT;
        for kind in KINDS {
            let PinState::Pinned { target, .. } = calibration.kind(kind) else { continue };
            let observed = health_of(target);
            match kind {
                InputKind::Bias => health.bias = observed,
                InputKind::Dark => health.dark = observed,
                InputKind::Flat => health.flat = observed,
            }
        }
        needs.insert(*id, calibration.needs(|kind| health.kind(kind)));
    }
    Ok(needs)
}

/// A pinned master's location and its library copy as a scan last observed
/// it: `None` when the master left the library, a `None` copy while no scan
/// indexed it.
async fn master_copy(
    conn: &mut SqliteConnection,
    master_id: Uuid,
) -> Result<Option<(Uuid, Option<Asset>)>> {
    let row = sqlx::query("SELECT location_id, path_key FROM adopted_masters WHERE id = ?1")
        .bind(master_id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    let Some(row) = row else { return Ok(None) };
    let location: String = row.try_get("location_id")?;
    let location_id = parse_uuid(&location)?;
    let asset: Option<String> = sqlx::query_scalar(
        "SELECT id FROM assets WHERE location_id = ?1 AND path_key = ?2 \
         ORDER BY availability = 'available' DESC, last_observed_at DESC LIMIT 1",
    )
    .bind(location)
    .bind(row.try_get::<Vec<u8>, _>("path_key")?)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(asset) = asset else { return Ok(Some((location_id, None))) };
    let ids = BTreeSet::from([parse_uuid(&asset)?]);
    Ok(Some((location_id, load_assets(conn, &ids).await?.into_iter().next())))
}

/// Each pinned kind's health and the pinned kinds with a file on an offline
/// drive, in kind order, both from one observation per pin, so a scan that
/// commits between two reads cannot pair one pin's health with another
/// state's offline flag.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn read_observations(
    conn: &mut SqliteConnection,
    calibration: &SessionCalibration,
) -> Result<(CalibrationHealth, Vec<InputKind>)> {
    let mut health = CalibrationHealth::INTACT;
    let mut offline = Vec::new();
    for kind in KINDS {
        let PinState::Pinned { target, .. } = calibration.kind(kind) else { continue };
        let (observed, is_offline) = pin_observation(conn, target).await?;
        match kind {
            InputKind::Bias => health.bias = observed,
            InputKind::Dark => health.dark = observed,
            InputKind::Flat => health.flat = observed,
        }
        if is_offline {
            offline.push(kind);
        }
    }
    Ok((health, offline))
}

/// Each pinned kind's health.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn read_health(
    conn: &mut SqliteConnection,
    calibration: &SessionCalibration,
) -> Result<CalibrationHealth> {
    let mut health = CalibrationHealth::INTACT;
    for kind in KINDS {
        let PinState::Pinned { target, .. } = calibration.kind(kind) else { continue };
        let observed = pin_health(conn, target).await?;
        match kind {
            InputKind::Bias => health.bias = observed,
            InputKind::Dark => health.dark = observed,
            InputKind::Flat => health.flat = observed,
        }
    }
    Ok(health)
}

/// The Needs calibration queue over `listed`, in their order: each session
/// with a need. The one definition of "needs calibration" that the queue,
/// the Sessions filter's count and the issues read.
pub async fn calibration_queue(
    conn: &mut SqliteConnection,
    listed: &[Uuid],
) -> Result<Vec<SessionNeeds>> {
    let mut queue = Vec::new();
    for &session_id in listed {
        let needs = session_needs(conn, session_id).await?;
        if !needs.is_empty() {
            queue.push(SessionNeeds { session_id, needs });
        }
    }
    Ok(queue)
}

/// Why a listed session waits in Needs calibration: a session with no
/// record reads every kind unresolved.
pub async fn session_needs(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<CalibrationNeed>> {
    let calibration = crate::admission::shown_calibration(conn, session_id).await?;
    let health = read_health(conn, &calibration).await?;
    Ok(calibration.needs(|kind| health.kind(kind)))
}

// ── Projects ─────────────────────────────────────────────────────────────────

async fn project_calibration_changes(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Vec<PendingChange>> {
    let lifecycle: Option<String> =
        sqlx::query_scalar("SELECT lifecycle FROM projects WHERE id = ?1")
            .bind(project_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let lifecycle: ProjectLifecycle = from_text(
        &lifecycle.ok_or_else(|| LibraryError::NotFound(format!("project {project_id}")))?,
    )?;
    if !lifecycle.is_open() {
        return Ok(Vec::new());
    }
    let basis: Option<String> = sqlx::query_scalar(
        "SELECT basis FROM view_manifests WHERE project_id = ?1 AND state = 'installed'",
    )
    .bind(project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    let Some(basis) = basis else { return Ok(Vec::new()) };
    let basis: ProjectBasis = from_json(&basis)?;
    let mut changes = Vec::new();
    for session in basis.groups.iter().flat_map(|group| &group.sessions) {
        let current = read_calibration(conn, session.session_id).await?;
        changes.extend(current.changes_since(&session.calibration));
    }
    Ok(changes)
}

/// "raw set <id>" or "master <id>".
fn input_label(input: &InputRef) -> String {
    match input {
        InputRef::RawSet { session_id, .. } => format!("raw set {session_id}"),
        InputRef::Master { master_id, .. } => format!("master {master_id}"),
    }
}

/// The id column of the pin index an input uses.
const fn input_column(input: &InputRef) -> &'static str {
    match input {
        InputRef::RawSet { .. } => "input_session_id",
        InputRef::Master { .. } => "input_master_id",
    }
}

async fn input_use(conn: &mut SqliteConnection, input: &InputRef) -> Result<CalibrationInputUse> {
    let column = input_column(input);
    let sessions: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT session_id FROM session_calibration_kinds \
         WHERE {column} = ?1 AND state = 'pinned' ORDER BY session_id"
    )))
    .bind(input.id().to_string())
    .fetch_all(&mut *conn)
    .await?;
    let id_key = match input {
        InputRef::RawSet { .. } => "sessionId",
        InputRef::Master { .. } => "masterId",
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT p.id, p.name, p.lifecycle FROM projects p WHERE p.id IN ( \
             SELECT ps.project_id FROM project_sessions ps \
             JOIN session_calibration_kinds k ON k.session_id = ps.session_id \
             WHERE k.{column} = ?1 AND k.state = 'pinned' \
             UNION SELECT s.project_id FROM project_snapshots s, json_tree(s.snapshot) t \
             WHERE t.key = '{id_key}' AND t.value = ?1) \
         ORDER BY p.name, p.id"
    )))
    .bind(input.id().to_string())
    .fetch_all(&mut *conn)
    .await?;
    let projects = rows
        .iter()
        .map(|row| {
            Ok(CalibrationInputProject {
                project_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                name: row.try_get("name")?,
                lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(CalibrationInputUse {
        projects,
        sessions: sessions.iter().map(|id| parse_uuid(id)).collect::<Result<_>>()?,
    })
}

/// Who uses `input`; for a master, every version of its library master
/// (CAL-FR-16), so Hide's confirmation lists each Project it refuses on and
/// each pin it releases. An unknown master reads as unused.
pub(super) async fn record_input_use(
    conn: &mut SqliteConnection,
    input: &InputRef,
) -> Result<CalibrationInputUse> {
    let InputRef::Master { master_id, .. } = input else {
        return input_use(conn, input).await;
    };
    let record: Option<String> =
        sqlx::query_scalar("SELECT master_id FROM adopted_master_versions WHERE version_id = ?1")
            .bind(master_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let record = record.map(|id| parse_uuid(&id)).transpose()?.unwrap_or(*master_id);
    let versions = record_versions(conn, record).await?;
    if versions.is_empty() {
        return input_use(conn, input).await;
    }
    let mut projects = BTreeMap::new();
    let mut sessions = BTreeSet::new();
    for version in versions {
        let input = InputRef::Master { master_id: version.id, revision: version.revision };
        let used = input_use(conn, &input).await?;
        for project in used.projects {
            projects.entry(project.project_id).or_insert(project);
        }
        sessions.extend(used.sessions);
    }
    let mut projects: Vec<_> = projects.into_values().collect();
    projects.sort_by(|a, b| (&a.name, a.project_id).cmp(&(&b.name, b.project_id)));
    Ok(CalibrationInputUse { projects, sessions: sessions.into_iter().collect() })
}

/// The camera a master names (LIB-FR-26), resolved as matching resolves it:
/// by `adoption::camera::camera_for` the master's digest, whatever its row
/// stores (astro_plan-00yon). A chosen camera is its camera; a conflict
/// leaves it out until the user names the camera; only with no choice does
/// it match by its header model.
pub(super) async fn master_camera(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    cameras: &[Camera],
) -> Result<MatchCamera> {
    use super::adoption::camera::{camera_for, CameraFor};

    let master = load_master(conn, master_id).await?;
    let sha256: String =
        sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    Ok(match camera_for(conn, &sha256).await? {
        CameraFor::Chosen(camera_id) => match_camera(
            cameras,
            Some(CameraLink { camera_id, basis: CameraBasis::Confirmed }),
            None,
        ),
        CameraFor::Conflict => MatchCamera::Ambiguous,
        CameraFor::None => match_camera(cameras, None, master.observed.camera.as_deref()),
    })
}

/// Refuse `master_id` while any Project, open, Closed or Archived, uses it or
/// one of its versions (CAL-FR-16, CAL-FR-17), naming the Projects. Returns
/// who uses it otherwise: the sessions its pins hold.
pub(super) async fn refuse_project_use(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    input: &InputRef,
) -> Result<CalibrationInputUse> {
    let used = record_input_use(conn, input).await?;
    if used.projects.is_empty() {
        return Ok(used);
    }
    let names: Vec<&str> = used.projects.iter().map(|project| project.name.as_str()).collect();
    let message = format!("master {master_id} is used by the Project(s) {}", names.join(", "));
    Err(LibraryError::MasterRefused {
        refusal: MasterRefusal {
            reason: MasterRefusalReason::UsedByProject,
            master: master_id,
            projects: names.iter().map(|name| (*name).to_owned()).collect(),
        },
        message,
    })
}

async fn release_input(conn: &mut SqliteConnection, input: &InputRef) -> Result<Vec<Uuid>> {
    let used = input_use(conn, input).await?;
    if !used.projects.is_empty() {
        let names: Vec<&str> = used.projects.iter().map(|project| project.name.as_str()).collect();
        return Err(LibraryError::InvalidInput(format!(
            "{} is used by the Project(s) {}",
            input_label(input),
            names.join(", ")
        )));
    }
    release_pins(conn, input).await
}

/// Clear every pin and suggestion on `input` and queue its sessions for
/// matching again. Refuses nothing on a Project's use: the caller decided.
pub(super) async fn release_pins(
    conn: &mut SqliteConnection,
    input: &InputRef,
) -> Result<Vec<Uuid>> {
    let column = input_column(input);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT session_id, kind FROM session_calibration_kinds \
         WHERE {column} = ?1 AND state IN ('pinned', 'suggested') ORDER BY session_id, kind"
    )))
    .bind(input.id().to_string())
    .fetch_all(&mut *conn)
    .await?;
    let at = now()?;
    let mut released = BTreeSet::new();
    for row in rows {
        let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let kind: InputKind = from_text(&row.try_get::<String, _>("kind")?)?;
        // Hide and Move to Trash are the user's: a session an import job
        // holds keeps its decisions until the job ends.
        crate::import::guard_session_write(conn, session_id, SessionWrite::User).await?;
        write_kind(conn, session_id, kind, &PinState::Unresolved, &at).await?;
        released.insert(session_id);
    }
    for session_id in &released {
        sqlx::query(
            "UPDATE session_calibration SET matching_pending = 1, updated_at = ?2 \
             WHERE session_id = ?1 AND matching_pending = 0",
        )
        .bind(session_id.to_string())
        .bind(&at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(released.into_iter().collect())
}

// ── Processing master offers ─────────────────────────────────────────────────

async fn load_offer(conn: &mut SqliteConnection, offer_id: Uuid) -> Result<ProcessingMasterOffer> {
    let offer: Option<String> =
        sqlx::query_scalar("SELECT offer FROM processing_master_offers WHERE id = ?1")
            .bind(offer_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    from_json(&offer.ok_or_else(|| LibraryError::NotFound(format!("master offer {offer_id}")))?)
}

async fn write_offer(conn: &mut SqliteConnection, offer: &ProcessingMasterOffer) -> Result<()> {
    offer.validate()?;
    sqlx::query(
        "UPDATE processing_master_offers SET offer = ?2, state = ?3, decided_at = ?4 WHERE id = ?1",
    )
    .bind(offer.id.to_string())
    .bind(to_json(offer)?)
    .bind(to_text(&offer.state)?)
    .bind(offer.decided_at.as_deref())
    .execute(&mut *conn)
    .await?;
    Ok(())
}
