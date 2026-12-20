// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Apply's catalog side (spec 066 VSEL-FR-14/20/21, 069 PREP-FR-03/06/09/19,
//! 071 STO-FR-10; D-W98 to D-W100, D-W110, D-W113, D-W114, D-W122): the
//! inputs one Apply builds from, its manifest, journal, foreign files and
//! leftovers, written in the order `project_view.sql` expects.
//!
//! The inputs are the Project's desired state read together with the live
//! Library state in one snapshot: a capture added Usable and since rejected
//! in the Library leaves the build, one added Unusable and since restored
//! joins it, and an explicit choice holds either way. Each held session
//! brings its current settled calibration pins, and each included copy the
//! corrections recorded at intake on it. A digest of that basis is what the
//! Apply sheet records; reserving the Apply recomputes it inside the write
//! transaction and refuses a sheet that no longer matches.

use std::collections::{BTreeMap, BTreeSet};

use platevault_model::{
    ApplyJournal, ApplyPhase, ApplyProgress, ApplyReport, ApplyWait, Asset, Availability,
    BasisCapture, BasisGroup, BasisSession, CaptureKey, CaptureMetadata, CopyBasis, EntryEvidence,
    EntryInput, EntryName, EntryPlacement, EntrySource, ExpectedTree, FileIdentity, ForeignItem,
    GroupKeywords, GroupName, ImageFormat, InputKind, InputRef, LibraryError, Location,
    ManifestEntry, ManifestState, NativePath, PreviousItem, PreviousItemReason, PreviousItemReview,
    Profile, ProjectBasis, ProjectLifecycle, ProjectOperation, ProjectOperationKind, Revision,
    SessionPlacement, SessionReadiness, SettledPin, UnresolvedInput, UnresolvedReason, ViewDrift,
    ViewManifest, ViewMode, ViewStatus,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use time::Date;
use uuid::Uuid;

use super::{
    admission, calibration, from_json, from_text, load_assets, load_location, now, parse_uuid,
    path_from_key, path_key, profiles, project_inputs, project_operations, revision, to_json,
    to_text, Catalog, Result,
};

/// Where one original is now: its location and absolute path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourcePath {
    pub location_id: Uuid,
    pub path: NativePath,
}

/// An included copy whose metadata the corrections recorded at intake
/// change (LIB-FR-20, D-W122): Apply delivers it as an isolated patched
/// copy (PREP-FR-03).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CorrectedSource {
    /// The held session it is in.
    pub session_id: Uuid,
    pub format: ImageFormat,
    /// What its header holds.
    pub observed: CaptureMetadata,
    /// That with the recorded corrections.
    pub effective: CaptureMetadata,
}

/// Everything one Apply reads, in one catalog snapshot.
#[derive(Clone, Debug)]
pub struct ApplyInputs {
    pub project_id: Uuid,
    pub name: String,
    pub lifecycle: ProjectLifecycle,
    /// `projects.revision`, which every desired-state edit advances.
    pub desired_revision: Revision,
    /// How many subjects and rigs the Project has: Apply needs one of each
    /// (J20 S9), read here so the refusal and the build share one snapshot.
    pub subjects: usize,
    pub rigs: usize,
    /// The processing location; `None` until the user chooses one.
    pub parent: Option<NativePath>,
    /// The profile the Project's View opens in (`projects.profile_id`), with
    /// the capability evidence a Symlinks View is checked against
    /// (PREP-AC-11); `None` until the user sets one.
    pub profile: Option<Profile>,
    /// The desired state with the live Library state: what the next build
    /// places.
    pub basis: ProjectBasis,
    /// SHA-256 of the basis, the Project revision, the installed generation,
    /// the Project folder and the reserved entry names.
    pub basis_digest: String,
    /// Held sessions whose calibration isn't settled, with the kinds; they
    /// are left out of `basis`.
    pub unsettled: Vec<(Uuid, Vec<InputKind>)>,
    /// Those sessions' captures, so a held file that went missing is
    /// reported while the calibration is still unsettled.
    pub unsettled_captures: Vec<(Uuid, Vec<BasisCapture>)>,
    /// Held sessions the Library doesn't have Ready, with their readiness;
    /// Apply waits for them (FR-034; D-W100, D-W140). They stay in `basis`.
    pub not_ready: Vec<(Uuid, SessionReadiness)>,
    /// One included light's effective metadata per session of `basis`.
    pub metadata: BTreeMap<Uuid, CaptureMetadata>,
    /// Every included copy the recorded corrections change, by asset id.
    pub corrected: BTreeMap<Uuid, CorrectedSource>,
    /// The current path of every copy, calibration frame and master that
    /// `basis` or the installed and previous manifests name, by asset or
    /// master id. Trashed and retired copies are left out.
    pub sources: BTreeMap<Uuid, SourcePath>,
    pub locations: BTreeMap<Uuid, Location>,
    /// Every entry name the Project reserved, fixed for life.
    pub names: BTreeMap<EntryInput, String>,
    pub installed: Option<ViewManifest>,
    pub previous: Option<ViewManifest>,
    /// Leftovers still pending review or kept.
    pub leftovers: Vec<PreviousItem>,
    pub running: Option<ProjectOperation>,
    /// The identity of the `View (building)/` the last failed Apply left.
    pub failed_building: Option<FileIdentity>,
    /// The identity of the `View/` folder the installed generation's Apply
    /// built and installed; `None` with no installed View.
    pub installed_view: Option<FileIdentity>,
    /// Held, included captures with no copy left that isn't Trashed or
    /// retired, with the last path of one (VSEL-FR-09, VSEL-FR-15).
    pub unresolved: Vec<UnresolvedInput>,
    /// The Project folder the Project's latest Apply recorded as its own,
    /// with its identity (PREP-FR-06); `None` before any such Apply.
    pub owned_root: Option<(NativePath, FileIdentity)>,
}

/// What reserving an Apply records before any file effect.
#[derive(Clone, Debug)]
pub struct ApplyReservation<'a> {
    pub project_id: Uuid,
    pub desired_revision: Revision,
    pub basis_digest: &'a str,
    /// Names reserved now for inputs that never had one.
    pub names: &'a [EntryName],
    pub expected: &'a ExpectedTree,
    /// `View (previous)/` is gone: the manifest still read as previous
    /// retires, and kept leftovers left with it.
    pub previous_gone: bool,
}

/// The reserved Apply: its Project operation, which is also its journal's
/// key, the manifest generation it builds and when it reserved the Project
/// (RFC 3339, UTC).
#[derive(Clone, Debug)]
pub struct ApplyReserved {
    pub operation_id: Uuid,
    pub generation: Revision,
    pub reserved_at: String,
}

/// One kept file's move from `View (previous)/` to `View (kept)/` (D-W110),
/// claimed before it starts. Paths are relative to the Project folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeptMove {
    /// The file in `View (previous)/`.
    pub path: NativePath,
    /// The name it takes in `View (kept)/`.
    pub kept: NativePath,
    /// What leaves, read below `View (previous)/` right before the move.
    pub evidence: EntryEvidence,
}

/// One Apply as its journal records it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyRecord {
    Unsettled(ApplyProgress),
    Settled(ApplyReport),
}

impl Catalog {
    /// The inputs one Apply builds from, read in one snapshot.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn apply_inputs(&self, project_id: Uuid) -> Result<ApplyInputs> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let inputs = read_inputs(&mut snapshot, project_id).await?;
        snapshot.rollback().await?;
        Ok(inputs)
    }

    /// Reserve the Project for one Apply (PREP-FR-19) and record, before any
    /// file effect, its building manifest, the names newcomers take and its
    /// journal at Reserved with the folder identities it expects.
    ///
    /// # Errors
    /// `Conflict` when the Project revision or the basis moved since the
    /// sheet (VSEL-FR-21); `InvalidInput` naming a running operation, a
    /// locked Project or a pending leftover; `NotFound` for an unknown
    /// Project.
    pub async fn reserve_apply(&self, reservation: &ApplyReservation<'_>) -> Result<ApplyReserved> {
        Ok(write_txn!(self, |conn| reserve(conn, reservation).await?))
    }

    /// Record `phase` of an Apply, and optionally the identities it now
    /// expects.
    ///
    /// # Errors
    /// `NotFound` for an unknown Apply; `PersistenceFailure` for a phase that
    /// isn't forward.
    pub async fn advance_apply(
        &self,
        operation_id: Uuid,
        phase: ApplyPhase,
        expected: Option<&ExpectedTree>,
    ) -> Result<()> {
        write_txn!(self, |conn| advance(conn, operation_id, phase, expected).await?);
        Ok(())
    }

    /// Record a verified build: its entries with the identities they were
    /// written with and the files `PlateVault` didn't place in the current
    /// View with the user's ticks, at `BuildVerified`.
    ///
    /// # Errors
    /// `PersistenceFailure` for an entry the manifest refuses.
    pub async fn record_apply_build(
        &self,
        journal: &ApplyJournal,
        entries: &[ManifestEntry],
        foreign: &[ForeignItem],
    ) -> Result<()> {
        write_txn!(self, |conn| {
            insert_entries(conn, journal.project_id, journal.generation, entries).await?;
            for item in foreign {
                insert_foreign(conn, journal.operation_id, item).await?;
            }
            advance(conn, journal.operation_id, ApplyPhase::BuildVerified, None).await?;
        });
        Ok(())
    }

    /// End an Apply that never installed its View: record what it wrote, if
    /// anything, discard its manifest, settle its journal Failed or Canceled
    /// with `report`, whose stop says which and why, and release the Project.
    ///
    /// # Errors
    /// `PersistenceFailure` when the journal is past `NewInstalled`.
    pub async fn discard_apply(
        &self,
        journal: &ApplyJournal,
        entries: &[ManifestEntry],
        report: &ApplyReport,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let built: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM view_manifest_entries WHERE project_id = ?1 \
                 AND generation = ?2",
            )
            .bind(journal.project_id.to_string())
            .bind(generation_value(journal.generation)?)
            .fetch_one(&mut *conn)
            .await?;
            if built == 0 {
                insert_entries(conn, journal.project_id, journal.generation, entries).await?;
            }
            set_manifest_state(conn, journal.project_id, journal.generation, "discarded", None)
                .await?;
            settle_journal(conn, report).await?;
            project_operations::settle_operation(conn, journal.operation_id).await?;
        });
        Ok(())
    }

    /// The new View is in place: the previous installed manifest becomes
    /// previous and this one installed, at `ManifestCommitted`.
    ///
    /// # Errors
    /// `PersistenceFailure` for a manifest state the schema refuses.
    pub async fn commit_apply(&self, journal: &ApplyJournal) -> Result<()> {
        write_txn!(self, |conn| {
            let at = now()?;
            sqlx::query(
                "UPDATE view_manifests SET state = 'previous' \
                 WHERE project_id = ?1 AND state = 'installed'",
            )
            .bind(journal.project_id.to_string())
            .execute(&mut *conn)
            .await?;
            set_manifest_state(
                conn,
                journal.project_id,
                journal.generation,
                "installed",
                Some(&at),
            )
            .await?;
            advance(conn, journal.operation_id, ApplyPhase::ManifestCommitted, None).await?;
        });
        Ok(())
    }

    /// Claim a pending ticked foreign file's destination before its move
    /// starts (e6tgr): only a claimed file's destination may lose the
    /// unfinished copy an interrupted move left there.
    ///
    /// # Errors
    /// `InvalidInput` for a file that isn't ticked and pending.
    pub async fn claim_apply_foreign(&self, operation_id: Uuid, seq: u32) -> Result<()> {
        write_txn!(self, |conn| {
            let claimed = sqlx::query(
                "UPDATE apply_foreign_items SET claimed = 1 \
                 WHERE operation_id = ?1 AND seq = ?2 AND ticked = 1 AND state = 'pending'",
            )
            .bind(operation_id.to_string())
            .bind(i64::from(seq))
            .execute(&mut *conn)
            .await?;
            if claimed.rows_affected() != 1 {
                return Err(LibraryError::InvalidInput(format!(
                    "foreign file {seq} of Apply {operation_id} isn't a pending ticked file"
                )));
            }
        });
        Ok(())
    }

    /// The foreign files of one Apply whose destination it claimed, by seq.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn apply_foreign_claims(&self, operation_id: Uuid) -> Result<BTreeSet<u32>> {
        let mut conn = self.reader().await?;
        let seqs: Vec<i64> = sqlx::query_scalar(
            "SELECT seq FROM apply_foreign_items WHERE operation_id = ?1 AND claimed = 1",
        )
        .bind(operation_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        seqs.into_iter()
            .map(|seq| {
                u32::try_from(seq).map_err(|_| {
                    LibraryError::PersistenceFailure("corrupt foreign item seq".into())
                })
            })
            .collect()
    }

    /// Record how one foreign file ended, right after its move.
    ///
    /// # Errors
    /// `PersistenceFailure` for a state the schema refuses.
    pub async fn record_apply_foreign(&self, operation_id: Uuid, item: &ForeignItem) -> Result<()> {
        write_txn!(self, |conn| {
            sqlx::query(
                "UPDATE apply_foreign_items SET state = ?3, reason = ?4 \
                 WHERE operation_id = ?1 AND seq = ?2",
            )
            .bind(operation_id.to_string())
            .bind(i64::from(item.seq))
            .bind(to_text(&item.state)?)
            .bind(item.reason.map(|reason| to_text(&reason)).transpose()?)
            .execute(&mut *conn)
            .await?;
        });
        Ok(())
    }

    /// Claim a kept file's move to `View (kept)/` before it starts (D-W110),
    /// replacing an earlier claim of this Apply for the same file.
    ///
    /// # Errors
    /// `PersistenceFailure` for a kept name another of its claims holds.
    pub async fn claim_kept_move(&self, operation_id: Uuid, claim: &KeptMove) -> Result<()> {
        write_txn!(self, |conn| {
            sqlx::query(
                "INSERT INTO apply_kept_moves (operation_id, path_key, kept_key, evidence, \
                 claimed_at) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT (operation_id, path_key) DO UPDATE SET kept_key = excluded.kept_key, \
                 evidence = excluded.evidence, claimed_at = excluded.claimed_at",
            )
            .bind(operation_id.to_string())
            .bind(path_key(&claim.path))
            .bind(path_key(&claim.kept))
            .bind(to_json(&claim.evidence)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
        });
        Ok(())
    }

    /// The kept moves one Apply claimed and hasn't recorded.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn kept_move_claims(&self, operation_id: Uuid) -> Result<Vec<KeptMove>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT path_key, kept_key, evidence FROM apply_kept_moves WHERE operation_id = ?1 \
             ORDER BY path_key",
        )
        .bind(operation_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(KeptMove {
                    path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
                    kept: path_from_key(&row.try_get::<Vec<u8>, _>("kept_key")?)?,
                    evidence: from_json(&row.try_get::<String, _>("evidence")?)?,
                })
            })
            .collect()
    }

    /// Record how one kept file's move ended, right after it: its claim, if
    /// any, goes, and when the file left `View (previous)/` (moved, or gone
    /// from disk) its kept leftover reads Moved (D-W110, D-W137).
    ///
    /// # Errors
    /// `PersistenceFailure` for a review the schema refuses.
    pub async fn record_kept_move(
        &self,
        project_id: Uuid,
        operation_id: Uuid,
        path: &NativePath,
        left: bool,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            sqlx::query("DELETE FROM apply_kept_moves WHERE operation_id = ?1 AND path_key = ?2")
                .bind(operation_id.to_string())
                .bind(path_key(path))
                .execute(&mut *conn)
                .await?;
            if left {
                sqlx::query(
                    "UPDATE view_previous_items SET review = 'moved', reviewed_at = ?3 \
                     WHERE project_id = ?1 AND path_key = ?2 AND review = 'kept'",
                )
                .bind(project_id.to_string())
                .bind(path_key(path))
                .bind(now()?)
                .execute(&mut *conn)
                .await?;
            }
        });
        Ok(())
    }

    /// Settle an installed Apply Applied with `report`: record what
    /// `View (previous)/` still holds for review, retire the previous
    /// manifest when its folder is gone, and release the Project.
    ///
    /// # Errors
    /// `PersistenceFailure` for a record the schema refuses.
    pub async fn settle_apply(
        &self,
        journal: &ApplyJournal,
        leftovers: &[PreviousItem],
        previous_gone: bool,
        report: &ApplyReport,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let project = journal.project_id.to_string();
            if previous_gone {
                retire_previous(conn, journal.project_id).await?;
            }
            let at = now()?;
            for item in leftovers {
                let key = path_key(&item.path);
                sqlx::query(
                    "DELETE FROM view_previous_items WHERE project_id = ?1 AND path_key = ?2 \
                     AND review IN ('moved', 'trashed')",
                )
                .bind(&project)
                .bind(&key)
                .execute(&mut *conn)
                .await?;
                sqlx::query(
                    "INSERT INTO view_previous_items (project_id, path_key, reason, evidence, \
                     review, operation_id, recorded_at) VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6)",
                )
                .bind(&project)
                .bind(&key)
                .bind(to_text(&item.reason)?)
                .bind(to_json(&item.evidence)?)
                .bind(journal.operation_id.to_string())
                .bind(&at)
                .execute(&mut *conn)
                .await?;
            }
            settle_journal(conn, report).await?;
            project_operations::settle_operation(conn, journal.operation_id).await?;
        });
        Ok(())
    }

    /// Every Apply journal that hasn't settled, for startup reconciliation.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn unsettled_applies(&self) -> Result<Vec<ApplyJournal>> {
        let mut conn = self.reader().await?;
        read_unsettled_applies(&mut conn, || async {}).await
    }

    /// One Apply's journal.
    ///
    /// # Errors
    /// `NotFound` for an unknown Apply.
    pub async fn apply_journal(&self, operation_id: Uuid) -> Result<ApplyJournal> {
        let mut conn = self.reader().await?;
        read_journal(&mut conn, operation_id).await
    }

    /// Record that the `BuildVerified` Apply `operation_id` waits for a tool
    /// holding a file in `held` (PREP-FR-18), named `holder` when Windows
    /// Restart Manager names it, from now; the wait it records.
    ///
    /// # Errors
    /// `NotFound` unless `operation_id` is an Apply at `BuildVerified`.
    pub async fn record_apply_wait(
        &self,
        operation_id: Uuid,
        held: &NativePath,
        holder: Option<&str>,
    ) -> Result<ApplyWait> {
        let wait =
            ApplyWait { held: held.clone(), holder: holder.map(str::to_owned), since: now()? };
        let stored = StoredHeld::Named { held: wait.held.clone(), holder: wait.holder.clone() };
        let updated = write_txn!(self, |conn| {
            sqlx::query(
                "UPDATE apply_operations SET waiting_held = ?2, waiting_since = ?3, \
                 updated_at = ?3 WHERE operation_id = ?1 AND phase = 'build_verified'",
            )
            .bind(operation_id.to_string())
            .bind(to_json(&stored)?)
            .bind(&wait.since)
            .execute(&mut *conn)
            .await?
        });
        if updated.rows_affected() == 1 {
            Ok(wait)
        } else {
            Err(LibraryError::NotFound(format!("Apply {operation_id} at build_verified")))
        }
    }

    /// One Apply as its journal records it: where it stands while unsettled,
    /// with its wait for a tool, or the report it settled with.
    ///
    /// # Errors
    /// `NotFound` for an unknown Apply; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn apply_record(&self, operation_id: Uuid) -> Result<ApplyRecord> {
        let mut conn = self.reader().await?;
        let row = sqlx::query(
            "SELECT a.project_id, a.phase, a.waiting_held, a.waiting_since, a.report, \
             o.reserved_at FROM apply_operations a \
             JOIN project_operations o ON o.id = a.operation_id WHERE a.operation_id = ?1",
        )
        .bind(operation_id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("Apply {operation_id}")))?;
        if let Some(report) = row.try_get::<Option<String>, _>("report")? {
            return Ok(ApplyRecord::Settled(from_json(&report)?));
        }
        let held: Option<String> = row.try_get("waiting_held")?;
        let since: Option<String> = row.try_get("waiting_since")?;
        let waiting = match held.zip(since) {
            Some((held, since)) => {
                let (held, holder) = match from_json(&held)? {
                    StoredHeld::Named { held, holder } => (held, holder),
                    StoredHeld::Bare(held) => (held, None),
                };
                Some(ApplyWait { held, holder, since })
            }
            None => None,
        };
        Ok(ApplyRecord::Unsettled(ApplyProgress {
            operation_id,
            project_id: parse_uuid(&row.try_get::<String, _>("project_id")?)?,
            phase: from_text(&row.try_get::<String, _>("phase")?)?,
            started_at: row.try_get("reserved_at")?,
            waiting,
            // Counted by the process that runs the Apply; nothing is stored.
            placed: 0,
            total: 0,
        }))
    }

    /// The Project's latest Apply journal, settled or not: the one with the
    /// highest manifest generation, since every Apply builds a new one. `None`
    /// when the Project was never applied. Home's Next action reads it for
    /// "Apply didn't finish" (PRJ-FR-18 rule 2).
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn latest_apply_journal(&self, project_id: Uuid) -> Result<Option<ApplyJournal>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let latest: Option<String> = sqlx::query_scalar(
            "SELECT operation_id FROM apply_operations WHERE project_id = ?1 \
             ORDER BY generation DESC LIMIT 1",
        )
        .bind(project_id.to_string())
        .fetch_optional(&mut *snapshot)
        .await?;
        let journal = match latest {
            Some(id) => Some(read_journal(&mut snapshot, parse_uuid(&id)?).await?),
            None => None,
        };
        snapshot.rollback().await?;
        Ok(journal)
    }

    /// Record that Open found `drift` in the installed View of generation
    /// `generation`, replacing an earlier record (PREP-FR-10). Nothing is
    /// recorded when that generation is no longer the installed one.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be written.
    pub async fn record_view_drift(
        &self,
        project_id: Uuid,
        generation: Revision,
        drift: &ViewDrift,
    ) -> Result<()> {
        let at = now()?;
        write_txn!(self, |conn| {
            sqlx::query(
                "INSERT INTO view_drift (project_id, generation, drift, recorded_at) \
                 SELECT project_id, generation, ?3, ?4 FROM view_manifests \
                 WHERE project_id = ?1 AND generation = ?2 AND state = 'installed' \
                 ON CONFLICT (project_id, generation) DO UPDATE SET \
                 drift = excluded.drift, recorded_at = excluded.recorded_at",
            )
            .bind(project_id.to_string())
            .bind(generation_value(generation)?)
            .bind(to_json(drift)?)
            .bind(&at)
            .execute(&mut *conn)
            .await?;
            Ok(())
        })
    }

    /// Forget the drift recorded for generation `generation`: an Open found
    /// its bytes back.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be written.
    pub async fn clear_view_drift(&self, project_id: Uuid, generation: Revision) -> Result<()> {
        write_txn!(self, |conn| {
            sqlx::query("DELETE FROM view_drift WHERE project_id = ?1 AND generation = ?2")
                .bind(project_id.to_string())
                .bind(generation_value(generation)?)
                .execute(&mut *conn)
                .await?;
            Ok(())
        })
    }

    /// Whether the Project's installed View is unverified, with what the last
    /// refused Open named (PREP-FR-10).
    ///
    /// # Errors
    /// `NotFound` without an installed View; `PersistenceFailure` for a
    /// corrupt record.
    pub async fn view_status(&self, project_id: Uuid) -> Result<ViewStatus> {
        let mut conn = self.reader().await?;
        let row: Option<Option<String>> = sqlx::query_scalar(
            "SELECT d.drift FROM view_manifests m LEFT JOIN view_drift d \
             ON d.project_id = m.project_id AND d.generation = m.generation \
             WHERE m.project_id = ?1 AND m.state = 'installed'",
        )
        .bind(project_id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
        match row {
            None => Err(LibraryError::NotFound("the Project has no applied View".into())
                .concerning(project_id)),
            Some(None) => Ok(ViewStatus::Verified),
            Some(Some(drift)) => Ok(ViewStatus::Unverified { drift: from_json(&drift)? }),
        }
    }

    /// One manifest with its entries.
    ///
    /// # Errors
    /// `NotFound` for an unknown manifest.
    pub async fn view_manifest(
        &self,
        project_id: Uuid,
        generation: Revision,
    ) -> Result<ViewManifest> {
        let mut conn = self.reader().await?;
        read_manifest(&mut conn, project_id, generation).await
    }

    /// The foreign files one Apply recorded.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn apply_foreign_items(&self, operation_id: Uuid) -> Result<Vec<ForeignItem>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT seq, path_key, evidence, ticked, state, reason FROM apply_foreign_items \
             WHERE operation_id = ?1 ORDER BY seq",
        )
        .bind(operation_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(ForeignItem {
                    seq: u32::try_from(row.try_get::<i64, _>("seq")?).map_err(|_| {
                        LibraryError::PersistenceFailure("corrupt foreign item seq".into())
                    })?,
                    path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
                    evidence: from_json(&row.try_get::<String, _>("evidence")?)?,
                    ticked: row.try_get::<i64, _>("ticked")? == 1,
                    state: from_text(&row.try_get::<String, _>("state")?)?,
                    reason: row
                        .try_get::<Option<String>, _>("reason")?
                        .map(|text| from_text(&text))
                        .transpose()?,
                })
            })
            .collect()
    }

    /// What `View (previous)/` holds that still waits for review or was
    /// kept, relative to the Project folder.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn previous_items(&self, project_id: Uuid) -> Result<Vec<PreviousItem>> {
        let mut conn = self.reader().await?;
        read_leftovers(&mut conn, project_id).await
    }

    /// Record the user's review of one leftover (D-W110). A kept file is
    /// never asked about again; it may still be moved or trashed.
    ///
    /// # Errors
    /// `NotFound` for an unknown leftover; `InvalidInput` for a review the
    /// leftover can't take.
    pub async fn review_previous_item(
        &self,
        project_id: Uuid,
        path: &NativePath,
        review: PreviousItemReview,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let current: Option<String> = sqlx::query_scalar(
                "SELECT review FROM view_previous_items WHERE project_id = ?1 AND path_key = ?2",
            )
            .bind(project_id.to_string())
            .bind(path_key(path))
            .fetch_optional(&mut *conn)
            .await?;
            let current: PreviousItemReview =
                from_text(&current.ok_or_else(|| {
                    LibraryError::NotFound(format!("leftover {}", path.display()))
                })?)?;
            if !current.can_become(review) {
                return Err(LibraryError::InvalidInput(format!(
                    "{} was already reviewed ({current:?}); it can't become {review:?}",
                    path.display()
                )));
            }
            sqlx::query(
                "UPDATE view_previous_items SET review = ?3, reviewed_at = ?4 \
                 WHERE project_id = ?1 AND path_key = ?2",
            )
            .bind(project_id.to_string())
            .bind(path_key(path))
            .bind(to_text(&review)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
        });
        Ok(())
    }

    /// Record what one leftover is now, once a file an interrupted move
    /// left moved aside is put back at its name: on a volume without a
    /// no-replace rename that is a copy with an identity of its own, which
    /// its later review acts on.
    ///
    /// # Errors
    /// `NotFound` for an unknown leftover; `PersistenceFailure` for a record
    /// the schema refuses.
    pub async fn record_previous_item_evidence(
        &self,
        project_id: Uuid,
        path: &NativePath,
        evidence: &EntryEvidence,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let updated = sqlx::query(
                "UPDATE view_previous_items SET evidence = ?3 \
                 WHERE project_id = ?1 AND path_key = ?2",
            )
            .bind(project_id.to_string())
            .bind(path_key(path))
            .bind(to_json(evidence)?)
            .execute(&mut *conn)
            .await?;
            if updated.rows_affected() == 0 {
                return Err(LibraryError::NotFound(format!("leftover {}", path.display())));
            }
        });
        Ok(())
    }

    /// `View (previous)/` is gone: its manifest retires.
    ///
    /// # Errors
    /// `PersistenceFailure` for a state the schema refuses.
    pub async fn retire_previous_view(&self, project_id: Uuid) -> Result<()> {
        write_txn!(self, |conn| retire_previous(conn, project_id).await?);
        Ok(())
    }
}

// ── Inputs ───────────────────────────────────────────────────────────────────

/// The Project row's View settings.
struct ProjectRow {
    name: String,
    lifecycle: ProjectLifecycle,
    desired_revision: Revision,
    mode: ViewMode,
    keywords: GroupKeywords,
    profile_id: Option<Uuid>,
    parent: Option<NativePath>,
}

async fn read_project(conn: &mut SqliteConnection, project_id: Uuid) -> Result<ProjectRow> {
    let row = sqlx::query(
        "SELECT name, lifecycle, revision, view_mode, group_keyword, panel_keyword, profile_id, \
         processing_parent FROM projects WHERE id = ?1",
    )
    .bind(project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("project {project_id}")))?;
    let keywords = match (
        row.try_get::<Option<String>, _>("group_keyword")?,
        row.try_get::<Option<String>, _>("panel_keyword")?,
    ) {
        (Some(group), Some(panel)) => GroupKeywords::recorded(&group, &panel)?,
        _ => settings_keywords(conn).await?,
    };
    Ok(ProjectRow {
        name: row.try_get("name")?,
        lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        desired_revision: revision(row.try_get("revision")?)?,
        mode: from_text(&row.try_get::<String, _>("view_mode")?)?,
        keywords,
        profile_id: row
            .try_get::<Option<String>, _>("profile_id")?
            .as_deref()
            .map(parse_uuid)
            .transpose()?,
        parent: row
            .try_get::<Option<String>, _>("processing_parent")?
            .map(|parent| from_json::<NativePath>(&parent))
            .transpose()?,
    })
}

/// The basis of what the Project holds, with each session's representative
/// light metadata, the included copies the recorded corrections change, the
/// sessions whose calibration isn't settled and those that aren't Ready;
/// every source it names goes into `relative`.
struct HeldBasis {
    groups: Vec<BasisGroup>,
    metadata: BTreeMap<Uuid, CaptureMetadata>,
    corrected: BTreeMap<Uuid, CorrectedSource>,
    unsettled: Vec<(Uuid, Vec<InputKind>)>,
    unsettled_captures: Vec<(Uuid, Vec<BasisCapture>)>,
    not_ready: Vec<(Uuid, SessionReadiness)>,
    unresolved: Vec<Unavailable>,
}

async fn held_basis(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    relative: &mut Relative,
) -> Result<HeldBasis> {
    let mut held = Held::read(conn, project_id).await?;
    let mut basis = HeldBasis {
        groups: Vec::new(),
        metadata: BTreeMap::new(),
        corrected: BTreeMap::new(),
        unsettled: Vec::new(),
        unsettled_captures: Vec::new(),
        not_ready: Vec::new(),
        unresolved: std::mem::take(&mut held.unresolved),
    };
    for mut group in std::mem::take(&mut held.groups) {
        let mut sessions = Vec::new();
        for held_session in held.sessions.remove(&group.id).unwrap_or_default() {
            let session_id = held_session.session_id;
            let calibration = admission::read_calibration(conn, session_id).await?;
            let readiness = admission::read_intake(conn, session_id).await?.readiness();
            if readiness != SessionReadiness::Ready {
                basis.not_ready.push((session_id, readiness));
            }
            let captures = held.captures.remove(&session_id).unwrap_or_default();
            let live: Vec<&Asset> = captures
                .iter()
                .filter(|capture| capture.included)
                .flat_map(|capture| &capture.copies)
                .filter_map(|copy| held.live.get(&copy.asset_id))
                .collect();
            // Light metadata feeds the dark settings key; an unresolved flat or bias must not hide it.
            if let Some(first) = live.first() {
                basis.metadata.insert(session_id, first.effective.clone());
            }
            let Some(settled) = calibration.settled() else {
                for asset in captures
                    .iter()
                    .flat_map(|capture| &capture.copies)
                    .filter_map(|copy| held.live.get(&copy.asset_id))
                {
                    relative.insert(asset.id, (asset.location_id, asset.relative_path.clone()));
                }
                basis.unsettled.push((session_id, calibration.unsettled_kinds()));
                basis.unsettled_captures.push((session_id, captures));
                continue;
            };
            for asset in live.into_iter().filter(|asset| asset.observed != asset.effective) {
                basis.corrected.insert(
                    asset.id,
                    CorrectedSource {
                        session_id,
                        format: asset.format,
                        observed: asset.observed.clone(),
                        effective: asset.effective.clone(),
                    },
                );
            }
            for asset in captures
                .iter()
                .flat_map(|capture| &capture.copies)
                .filter_map(|copy| held.live.get(&copy.asset_id))
            {
                relative.insert(asset.id, (asset.location_id, asset.relative_path.clone()));
            }
            for pin in [&settled.dark, &settled.flat, &settled.bias] {
                pin_sources(conn, pin, relative).await?;
            }
            sessions.push(BasisSession {
                session_id,
                night: held_session.night,
                placement: held_session.placement,
                target_id: held_session.target_id,
                captures,
                calibration: settled,
            });
        }
        group.sessions = sessions;
        basis.groups.push(group);
    }
    Ok(basis)
}

/// Each source's absolute path, with the locations they are on.
async fn resolve_sources(
    conn: &mut SqliteConnection,
    relative: Relative,
) -> Result<(BTreeMap<Uuid, SourcePath>, BTreeMap<Uuid, Location>)> {
    let mut locations: BTreeMap<Uuid, Location> = BTreeMap::new();
    let mut sources = BTreeMap::new();
    for (id, (location_id, path)) in relative {
        let root = match locations.entry(location_id) {
            std::collections::btree_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::btree_map::Entry::Vacant(free) => {
                free.insert(load_location(conn, location_id).await?)
            }
        };
        sources.insert(id, SourcePath { location_id, path: joined(&root.path, &path)? });
    }
    Ok((sources, locations))
}

/// The identity of the folder the Apply that built generation `generation`
/// installed as `View/`, from its journal.
async fn installed_view(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    generation: Revision,
) -> Result<Option<FileIdentity>> {
    let expected: Option<String> = sqlx::query_scalar(
        "SELECT expected FROM apply_operations WHERE project_id = ?1 AND generation = ?2 \
         AND outcome = 'applied' ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(project_id.to_string())
    .bind(generation_value(generation)?)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(expected
        .map(|text| from_json::<ExpectedTree>(&text))
        .transpose()?
        .and_then(|expected| expected.building))
}

/// The `View (building)/` identity the Project's last failed Apply recorded.
async fn failed_building(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Option<FileIdentity>> {
    let expected: Option<String> = sqlx::query_scalar(
        "SELECT expected FROM apply_operations WHERE project_id = ?1 AND outcome = 'failed' \
         ORDER BY updated_at DESC, generation DESC LIMIT 1",
    )
    .bind(project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(expected
        .map(|text| from_json::<ExpectedTree>(&text))
        .transpose()?
        .and_then(|expected| expected.building))
}

/// The Project folder and identity the Project's latest Apply journal
/// recorded as its own; a journal from before ownership was recorded owns
/// nothing.
async fn owned_root(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Option<(NativePath, FileIdentity)>> {
    let expected: Option<String> = sqlx::query_scalar(
        "SELECT expected FROM apply_operations WHERE project_id = ?1 \
         ORDER BY updated_at DESC, generation DESC LIMIT 1",
    )
    .bind(project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(expected
        .map(|text| from_json::<ExpectedTree>(&text))
        .transpose()?
        .filter(|expected| expected.root_owned)
        .map(|expected| (expected.root, expected.root_identity)))
}

async fn subject_rig_counts(conn: &mut SqliteConnection, project_id: Uuid) -> Result<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT (SELECT count(*) FROM project_subjects WHERE project_id = ?1), \
         (SELECT count(*) FROM project_rigs WHERE project_id = ?1)",
    )
    .bind(project_id.to_string())
    .fetch_one(&mut *conn)
    .await?)
}

/// Locate each held capture left with no live copy, loading the Location
/// of any not already resolved into `locations`.
async fn unresolved_inputs(
    conn: &mut SqliteConnection,
    gone_all: Vec<Unavailable>,
    locations: &mut BTreeMap<Uuid, Location>,
) -> Result<Vec<UnresolvedInput>> {
    let mut unresolved = Vec::new();
    for gone in gone_all {
        let root = match locations.entry(gone.location_id) {
            std::collections::btree_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::btree_map::Entry::Vacant(free) => {
                free.insert(load_location(conn, gone.location_id).await?)
            }
        };
        unresolved.push(UnresolvedInput {
            session_id: gone.session_id,
            capture_key: gone.capture_key,
            path: joined(&root.path, &gone.relative_path)?,
            reason: gone.reason,
        });
    }
    Ok(unresolved)
}

pub async fn read_inputs(conn: &mut SqliteConnection, project_id: Uuid) -> Result<ApplyInputs> {
    let project = read_project(conn, project_id).await?;
    let (subjects, rigs) = subject_rig_counts(conn, project_id).await?;
    let mut relative = Relative::new();
    let held = held_basis(conn, project_id, &mut relative).await?;
    let basis =
        ProjectBasis { mode: project.mode, keywords: project.keywords, groups: held.groups };
    basis.validate()?;
    let profile = match project.profile_id {
        Some(id) => Some(profiles::load_profile(conn, id).await?),
        None => None,
    };
    let installed = read_manifest_in(conn, project_id, "installed").await?;
    let previous = read_manifest_in(conn, project_id, "previous").await?;
    for manifest in installed.iter().chain(&previous) {
        manifest_sources(conn, manifest, &mut relative).await?;
    }
    let (sources, mut locations) = resolve_sources(conn, relative).await?;
    let unresolved = unresolved_inputs(conn, held.unresolved, &mut locations).await?;
    let names = read_names(conn, project_id).await?;
    let installed_view = match &installed {
        Some(manifest) => installed_view(conn, project_id, manifest.generation).await?,
        None => None,
    };
    let basis_digest = digest(&Digested {
        desired_revision: project.desired_revision,
        applied_generation: installed.as_ref().map(|manifest| manifest.generation),
        name: &project.name,
        parent: project.parent.as_ref(),
        basis: &basis,
        names: names.iter().collect(),
        corrected: (!held.corrected.is_empty()).then_some(&held.corrected),
        not_ready: &held.not_ready,
    })?;
    Ok(ApplyInputs {
        project_id,
        name: project.name,
        lifecycle: project.lifecycle,
        desired_revision: project.desired_revision,
        subjects: usize::try_from(subjects).unwrap_or(usize::MAX),
        rigs: usize::try_from(rigs).unwrap_or(usize::MAX),
        parent: project.parent,
        profile,
        basis,
        basis_digest,
        unsettled: held.unsettled,
        unsettled_captures: held.unsettled_captures,
        not_ready: held.not_ready,
        metadata: held.metadata,
        corrected: held.corrected,
        sources,
        locations,
        names,
        installed,
        previous,
        leftovers: read_leftovers(conn, project_id).await?,
        running: project_operations::active_operation(conn, project_id).await?,
        failed_building: failed_building(conn, project_id).await?,
        installed_view,
        unresolved,
        owned_root: owned_root(conn, project_id).await?,
    })
}

/// The Settings keyword names, or the defaults with no Settings row.
async fn settings_keywords(conn: &mut SqliteConnection) -> Result<GroupKeywords> {
    let settings: Option<String> =
        sqlx::query_scalar("SELECT settings FROM workflow_settings WHERE id = 1")
            .fetch_optional(&mut *conn)
            .await?;
    let keywords = settings
        .map(|text| crate::workflow_settings::decode_document(&text))
        .transpose()?
        .map(|settings| settings.keywords)
        .unwrap_or_default();
    keywords.check_recorded().map_err(|error| {
        LibraryError::PersistenceFailure(format!("recorded workflow settings: {error}"))
    })?;
    Ok(keywords)
}

/// One held session before its calibration is read.
struct HeldSession {
    session_id: Uuid,
    night: Option<Date>,
    placement: SessionPlacement,
    target_id: Uuid,
}

/// What a Project holds, before calibration is read.
struct Held {
    /// Every group in position order, its sessions not filled in yet.
    groups: Vec<BasisGroup>,
    /// Each group's sessions.
    sessions: BTreeMap<Uuid, Vec<HeldSession>>,
    /// Each session's captures, inclusion resolved against the live Library.
    captures: BTreeMap<Uuid, Vec<BasisCapture>>,
    /// Every held copy that is neither Trashed nor retired.
    live: BTreeMap<Uuid, Asset>,
    /// Each included capture left with no live copy, by session.
    unresolved: Vec<Unavailable>,
}

/// An included capture whose every copy is Trashed or retired: the last
/// place its copy was, for the sheet to name (VSEL-FR-09, VSEL-FR-15).
struct Unavailable {
    session_id: Uuid,
    capture_key: Uuid,
    reason: UnresolvedReason,
    location_id: Uuid,
    relative_path: NativePath,
}

impl Held {
    /// Every group of the Project in position order, sessions not filled in.
    async fn groups(conn: &mut SqliteConnection, project: &str) -> Result<Vec<BasisGroup>> {
        let mut groups = Vec::new();
        for row in sqlx::query(
            "SELECT id, name, panel, rig_id, origin, optics, framing, position \
             FROM project_groups WHERE project_id = ?1 ORDER BY position, id",
        )
        .bind(project)
        .fetch_all(&mut *conn)
        .await?
        {
            groups.push(BasisGroup {
                id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                name: GroupName::new(&row.try_get::<String, _>("name")?)?,
                panel: row.try_get::<i64, _>("panel")? == 1,
                rig_id: parse_uuid(&row.try_get::<String, _>("rig_id")?)?,
                origin: from_text(&row.try_get::<String, _>("origin")?)?,
                optics: from_json(&row.try_get::<String, _>("optics")?)?,
                framing: row
                    .try_get::<Option<String>, _>("framing")?
                    .map(|framing| from_json(&framing))
                    .transpose()?,
                position: u32::try_from(row.try_get::<i64, _>("position")?).map_err(|_| {
                    LibraryError::PersistenceFailure("corrupt group position".into())
                })?,
                sessions: Vec::new(),
            });
        }
        Ok(groups)
    }

    async fn read(conn: &mut SqliteConnection, project_id: Uuid) -> Result<Self> {
        let project = project_id.to_string();
        let groups = Self::groups(conn, &project).await?;
        let mut sessions: BTreeMap<Uuid, Vec<HeldSession>> = BTreeMap::new();
        for row in sqlx::query(
            "SELECT ps.session_id, ps.group_id, ps.placement, ps.target_id, s.capture_key \
             FROM project_sessions ps JOIN sessions s ON s.id = ps.session_id \
             WHERE ps.project_id = ?1 ORDER BY ps.session_id",
        )
        .bind(&project)
        .fetch_all(&mut *conn)
        .await?
        {
            let key = CaptureKey(row.try_get("capture_key")?);
            sessions.entry(parse_uuid(&row.try_get::<String, _>("group_id")?)?).or_default().push(
                HeldSession {
                    session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
                    night: night_of(&key),
                    placement: from_text(&row.try_get::<String, _>("placement")?)?,
                    target_id: parse_uuid(&row.try_get::<String, _>("target_id")?)?,
                },
            );
        }
        let mut copies: BTreeMap<Uuid, Vec<CopyBasis>> = BTreeMap::new();
        for row in sqlx::query(
            "SELECT capture_key, asset_id, decision_revision, fingerprint \
             FROM project_capture_copies WHERE project_id = ?1 ORDER BY capture_key, asset_id",
        )
        .bind(&project)
        .fetch_all(&mut *conn)
        .await?
        {
            copies.entry(parse_uuid(&row.try_get::<String, _>("capture_key")?)?).or_default().push(
                CopyBasis {
                    asset_id: parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                    decision_revision: revision(row.try_get("decision_revision")?)?,
                    fingerprint: from_json(&row.try_get::<String, _>("fingerprint")?)?,
                },
            );
        }
        let ids: BTreeSet<Uuid> = copies.values().flatten().map(|copy| copy.asset_id).collect();
        let (gone, live): (Vec<Asset>, Vec<Asset>) =
            load_assets(conn, &ids).await?.into_iter().partition(|asset| {
                matches!(asset.availability, Availability::Trashed | Availability::Retired)
            });
        let gone: BTreeMap<Uuid, Asset> = gone.into_iter().map(|asset| (asset.id, asset)).collect();
        let live: BTreeMap<Uuid, Asset> = live.into_iter().map(|asset| (asset.id, asset)).collect();
        let mut unresolved = Vec::new();
        let mut captures: BTreeMap<Uuid, Vec<BasisCapture>> = BTreeMap::new();
        for row in sqlx::query(
            "SELECT capture_key, session_id, inclusion, basis, quality_when_added \
             FROM project_captures WHERE project_id = ?1 ORDER BY capture_key",
        )
        .bind(&project)
        .fetch_all(&mut *conn)
        .await?
        {
            let capture_key = parse_uuid(&row.try_get::<String, _>("capture_key")?)?;
            let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
            let copies = copies.remove(&capture_key).unwrap_or_default();
            let assets: Vec<&Asset> =
                copies.iter().filter_map(|copy| live.get(&copy.asset_id)).collect();
            let inclusion = project_inputs::capture_inclusion(
                &row.try_get::<String, _>("inclusion")?,
                &row.try_get::<String, _>("basis")?,
            )?;
            // The Project holds it and means it in, yet no copy is left: the
            // sheet names it and Apply refuses, rather than drop it.
            if inclusion.is_included() && assets.is_empty() {
                let trashed = copies
                    .iter()
                    .filter_map(|copy| gone.get(&copy.asset_id))
                    .find(|asset| asset.availability == Availability::Trashed);
                if let Some(last) =
                    trashed.or_else(|| copies.iter().find_map(|copy| gone.get(&copy.asset_id)))
                {
                    unresolved.push(Unavailable {
                        session_id,
                        capture_key,
                        reason: if last.availability == Availability::Trashed {
                            UnresolvedReason::Trashed
                        } else {
                            UnresolvedReason::Retired
                        },
                        location_id: last.location_id,
                        relative_path: last.relative_path.clone(),
                    });
                }
            }
            captures.entry(session_id).or_default().push(BasisCapture {
                capture_key,
                included: inclusion.admits(project_inputs::live_quality(&assets)),
                inclusion,
                copies,
                quality_when_added: from_json(&row.try_get::<String, _>("quality_when_added")?)?,
            });
        }
        Ok(Self { groups, sessions, captures, live, unresolved })
    }
}

/// The calendar date of a session key's `night=YYYY-MM-DD@basis`.
fn night_of(key: &CaptureKey) -> Option<Date> {
    let night = calibration::night_of(key)?;
    let date = night.split('@').next()?;
    Date::parse(date, time::macros::format_description!("[year]-[month]-[day]")).ok()
}

/// Each source's location and its path relative to the location root, by
/// asset or master id, until the roots are joined.
type Relative = BTreeMap<Uuid, (Uuid, NativePath)>;

/// The current paths of a pin's files: raw set frames that are neither
/// Trashed nor retired, or the master's one file.
async fn pin_sources(
    conn: &mut SqliteConnection,
    pin: &SettledPin,
    sources: &mut Relative,
) -> Result<()> {
    let Some(target) = pin.target() else { return Ok(()) };
    match target.input {
        InputRef::Master { master_id, .. } => master_source(conn, master_id, sources).await,
        InputRef::RawSet { .. } => {
            let ids: BTreeSet<Uuid> =
                target.files.iter().filter_map(|file| file.asset_id).collect();
            asset_sources(conn, &ids, sources).await
        }
    }
}

async fn asset_sources(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
    sources: &mut Relative,
) -> Result<()> {
    let missing: BTreeSet<Uuid> =
        ids.iter().filter(|id| !sources.contains_key(id)).copied().collect();
    if missing.is_empty() {
        return Ok(());
    }
    for asset in load_assets(conn, &missing).await? {
        if !matches!(asset.availability, Availability::Trashed | Availability::Retired) {
            sources.insert(asset.id, (asset.location_id, asset.relative_path));
        }
    }
    Ok(())
}

async fn master_source(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    sources: &mut Relative,
) -> Result<()> {
    if sources.contains_key(&master_id) {
        return Ok(());
    }
    let row = sqlx::query("SELECT location_id, path_key FROM adopted_masters WHERE id = ?1")
        .bind(master_id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(row) = row {
        let location_id = parse_uuid(&row.try_get::<String, _>("location_id")?)?;
        let relative = path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?;
        sources.insert(master_id, (location_id, relative));
    }
    Ok(())
}

async fn manifest_sources(
    conn: &mut SqliteConnection,
    manifest: &ViewManifest,
    sources: &mut Relative,
) -> Result<()> {
    let mut assets = BTreeSet::new();
    for entry in &manifest.entries {
        match entry.source {
            EntrySource::Light { asset_id, .. }
            | EntrySource::CalibrationFrame { asset_id, .. } => {
                assets.insert(asset_id);
            }
            EntrySource::Master { master_id, .. } => {
                master_source(conn, master_id, sources).await?;
            }
        }
    }
    asset_sources(conn, &assets, sources).await
}

fn joined(root: &NativePath, relative: &NativePath) -> Result<NativePath> {
    Ok(NativePath::from_path(&root.to_path_buf()?.join(relative.relative_path()?)))
}

async fn read_names(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<BTreeMap<EntryInput, String>> {
    let rows = sqlx::query(
        "SELECT input, input_id, basename FROM project_entry_names WHERE project_id = ?1",
    )
    .bind(project_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut names = BTreeMap::new();
    for row in rows {
        let id = parse_uuid(&row.try_get::<String, _>("input_id")?)?;
        let input = match row.try_get::<String, _>("input")?.as_str() {
            "capture" => EntryInput::Capture { capture_key: id },
            "calibration_frame" => EntryInput::CalibrationFrame { asset_id: id },
            "master" => EntryInput::Master { master_id: id },
            other => {
                return Err(LibraryError::PersistenceFailure(format!(
                    "corrupt entry input {other}"
                )));
            }
        };
        names.insert(input, row.try_get("basename")?);
    }
    Ok(names)
}

/// The id an entry name is reserved under and the stored input name.
fn name_key(input: EntryInput) -> (&'static str, Uuid) {
    match input {
        EntryInput::Capture { capture_key } => ("capture", capture_key),
        EntryInput::CalibrationFrame { asset_id } => ("calibration_frame", asset_id),
        EntryInput::Master { master_id } => ("master", master_id),
    }
}

async fn read_leftovers(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Vec<PreviousItem>> {
    let rows = sqlx::query(
        "SELECT path_key, reason, evidence, review FROM view_previous_items \
         WHERE project_id = ?1 AND review IN ('pending', 'kept') ORDER BY path_key",
    )
    .bind(project_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(PreviousItem {
                path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
                reason: from_text::<PreviousItemReason>(&row.try_get::<String, _>("reason")?)?,
                evidence: from_json::<EntryEvidence>(&row.try_get::<String, _>("evidence")?)?,
                review: from_text(&row.try_get::<String, _>("review")?)?,
            })
        })
        .collect()
}

async fn read_manifest_in(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    state: &str,
) -> Result<Option<ViewManifest>> {
    let generation: Option<i64> = sqlx::query_scalar(
        "SELECT generation FROM view_manifests WHERE project_id = ?1 AND state = ?2",
    )
    .bind(project_id.to_string())
    .bind(state)
    .fetch_optional(&mut *conn)
    .await?;
    match generation {
        Some(generation) => Ok(Some(read_manifest(conn, project_id, revision(generation)?).await?)),
        None => Ok(None),
    }
}

pub async fn read_manifest(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    generation: Revision,
) -> Result<ViewManifest> {
    let row = sqlx::query(
        "SELECT state, operation_id, desired_revision, basis FROM view_manifests \
         WHERE project_id = ?1 AND generation = ?2",
    )
    .bind(project_id.to_string())
    .bind(generation_value(generation)?)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("View {generation} of project {project_id}")))?;
    let entries: Vec<String> = sqlx::query_scalar(
        "SELECT entry FROM view_manifest_entries WHERE project_id = ?1 AND generation = ?2 \
         ORDER BY seq",
    )
    .bind(project_id.to_string())
    .bind(generation_value(generation)?)
    .fetch_all(&mut *conn)
    .await?;
    Ok(ViewManifest {
        project_id,
        generation,
        state: from_text::<ManifestState>(&row.try_get::<String, _>("state")?)?,
        operation_id: parse_uuid(&row.try_get::<String, _>("operation_id")?)?,
        desired_revision: revision(row.try_get("desired_revision")?)?,
        basis: from_json(&row.try_get::<String, _>("basis")?)?,
        entries: entries.iter().map(|entry| from_json(entry)).collect::<Result<_>>()?,
    })
}

// The unsettled journals, ids and rows read in one read transaction, so a
// commit between the reads cannot name an Apply the rows no longer hold.
// `between` runs after the ids are read; production passes a no-op.
async fn read_unsettled_applies<F, Fut>(
    conn: &mut SqliteConnection,
    between: F,
) -> Result<Vec<ApplyJournal>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT operation_id FROM apply_operations WHERE phase <> 'settled'")
            .fetch_all(&mut *snapshot)
            .await?;
    between().await;
    let mut journals = Vec::with_capacity(ids.len());
    for id in ids {
        journals.push(read_journal(&mut snapshot, parse_uuid(&id)?).await?);
    }
    snapshot.rollback().await?;
    Ok(journals)
}

async fn read_journal(conn: &mut SqliteConnection, operation_id: Uuid) -> Result<ApplyJournal> {
    let row = sqlx::query(
        "SELECT project_id, generation, phase, settled_from, outcome, expected, stop \
         FROM apply_operations WHERE operation_id = ?1",
    )
    .bind(operation_id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("Apply {operation_id}")))?;
    Ok(ApplyJournal {
        operation_id,
        project_id: parse_uuid(&row.try_get::<String, _>("project_id")?)?,
        generation: revision(row.try_get("generation")?)?,
        phase: from_text(&row.try_get::<String, _>("phase")?)?,
        settled_from: row
            .try_get::<Option<String>, _>("settled_from")?
            .map(|text| from_text(&text))
            .transpose()?,
        outcome: row
            .try_get::<Option<String>, _>("outcome")?
            .map(|text| from_text(&text))
            .transpose()?,
        expected: from_json(&row.try_get::<String, _>("expected")?)?,
        stop: row.try_get::<Option<String>, _>("stop")?.map(|text| from_json(&text)).transpose()?,
    })
}

/// `apply_operations.waiting_held` as stored: the folder a tool holds a file
/// in and the application holding it (astro_plan-b5497). A row written
/// before the holder was recorded holds the bare `NativePath`, read as
/// naming no application.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredHeld {
    Named { held: NativePath, holder: Option<String> },
    Bare(NativePath),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Digested<'a> {
    desired_revision: Revision,
    applied_generation: Option<Revision>,
    name: &'a str,
    parent: Option<&'a NativePath>,
    basis: &'a ProjectBasis,
    names: Vec<(&'a EntryInput, &'a String)>,
    /// A correction recorded after the sheet changes what Apply writes, so
    /// it moves the digest; a Project without one keeps its earlier digest.
    #[serde(skip_serializing_if = "Option::is_none")]
    corrected: Option<&'a BTreeMap<Uuid, CorrectedSource>>,
    /// A held session that stopped being Ready after the sheet moves the
    /// digest, so reserving refuses it; a Project whose sessions are all
    /// Ready keeps its earlier digest.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    not_ready: &'a [(Uuid, SessionReadiness)],
}

fn digest(value: &Digested<'_>) -> Result<String> {
    Ok(hex::encode(Sha256::digest(to_json(value)?.as_bytes())))
}

// ── Writes ───────────────────────────────────────────────────────────────────

fn generation_value(generation: Revision) -> Result<i64> {
    i64::try_from(generation)
        .map_err(|_| LibraryError::InvalidInput(format!("generation {generation} is too large")))
}

async fn reserve(
    conn: &mut SqliteConnection,
    reservation: &ApplyReservation<'_>,
) -> Result<ApplyReserved> {
    let project_id = reservation.project_id;
    let inputs = read_inputs(conn, project_id).await?;
    if inputs.desired_revision != reservation.desired_revision
        || inputs.basis_digest != reservation.basis_digest
    {
        return Err(LibraryError::Conflict {
            id: project_id,
            current: inputs.desired_revision,
            successors: Vec::new(),
        });
    }
    let operation =
        project_operations::reserve_operation(conn, project_id, ProjectOperationKind::Apply)
            .await?;
    let project = project_id.to_string();
    let at = now()?;
    if reservation.previous_gone {
        sqlx::query(
            "UPDATE view_previous_items SET review = 'moved' WHERE project_id = ?1 \
             AND review = 'kept'",
        )
        .bind(&project)
        .execute(&mut *conn)
        .await?;
        retire_previous(conn, project_id).await?;
    }
    let last: Option<i64> =
        sqlx::query_scalar("SELECT max(generation) FROM view_manifests WHERE project_id = ?1")
            .bind(&project)
            .fetch_one(&mut *conn)
            .await?;
    let generation = revision(last.unwrap_or(0))? + 1;
    sqlx::query(
        "INSERT INTO view_manifests (project_id, generation, state, operation_id, \
         desired_revision, mode, basis, created_at) VALUES (?1, ?2, 'building', ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(&project)
    .bind(generation_value(generation)?)
    .bind(operation.id.to_string())
    .bind(generation_value(inputs.desired_revision)?)
    .bind(to_text(&inputs.basis.mode)?)
    .bind(to_json(&inputs.basis)?)
    .bind(&at)
    .execute(&mut *conn)
    .await?;
    for name in reservation.names {
        if inputs.names.contains_key(&name.input) {
            return Err(LibraryError::Conflict {
                id: project_id,
                current: inputs.desired_revision,
                successors: Vec::new(),
            });
        }
        let (input, id) = name_key(name.input);
        sqlx::query(
            "INSERT INTO project_entry_names (project_id, input, input_id, basename, reserved_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(&project)
        .bind(input)
        .bind(id.to_string())
        .bind(&name.basename)
        .bind(&at)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query(
        "INSERT INTO apply_operations (operation_id, project_id, generation, phase, expected, \
         updated_at) VALUES (?1, ?2, ?3, 'reserved', ?4, ?5)",
    )
    .bind(operation.id.to_string())
    .bind(&project)
    .bind(generation_value(generation)?)
    .bind(to_json(reservation.expected)?)
    .bind(&at)
    .execute(&mut *conn)
    .await?;
    Ok(ApplyReserved { operation_id: operation.id, generation, reserved_at: operation.reserved_at })
}

async fn advance(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    phase: ApplyPhase,
    expected: Option<&ExpectedTree>,
) -> Result<()> {
    let expected = expected.map(to_json).transpose()?;
    // Moving the phase on ends any wait for a tool, which only `BuildVerified` holds.
    let updated = sqlx::query(
        "UPDATE apply_operations SET phase = ?2, expected = coalesce(?3, expected), \
         waiting_held = NULL, waiting_since = NULL, updated_at = ?4 WHERE operation_id = ?1",
    )
    .bind(operation_id.to_string())
    .bind(to_text(&phase)?)
    .bind(expected)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    if updated.rows_affected() == 1 {
        Ok(())
    } else {
        Err(LibraryError::NotFound(format!("Apply {operation_id}")))
    }
}

/// Settle the journal of `report`'s Apply with its outcome, its stop and the
/// report itself, in one write: ending it ends any wait for a tool too.
async fn settle_journal(conn: &mut SqliteConnection, report: &ApplyReport) -> Result<()> {
    let outcome = report.outcome.ok_or_else(|| {
        LibraryError::PersistenceFailure(format!(
            "Apply {} settles only with an outcome",
            report.operation_id
        ))
    })?;
    sqlx::query(
        "UPDATE apply_operations SET settled_from = phase, phase = 'settled', outcome = ?2, \
         stop = ?3, report = ?4, waiting_held = NULL, waiting_since = NULL, updated_at = ?5 \
         WHERE operation_id = ?1 AND phase <> 'settled'",
    )
    .bind(report.operation_id.to_string())
    .bind(to_text(&outcome)?)
    .bind(report.stop.map(|stop| to_json(&stop)).transpose()?)
    .bind(to_json(report)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn set_manifest_state(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    generation: Revision,
    state: &str,
    installed_at: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "UPDATE view_manifests SET state = ?3, installed_at = coalesce(installed_at, ?4) \
         WHERE project_id = ?1 AND generation = ?2",
    )
    .bind(project_id.to_string())
    .bind(generation_value(generation)?)
    .bind(state)
    .bind(installed_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn retire_previous(conn: &mut SqliteConnection, project_id: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE view_manifests SET state = 'retired' WHERE project_id = ?1 AND state = 'previous'",
    )
    .bind(project_id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn insert_entries(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    generation: Revision,
    entries: &[ManifestEntry],
) -> Result<()> {
    for entry in entries {
        let (input, capture_key, asset_id, master_id) = match entry.source {
            EntrySource::Light { capture_key, asset_id } => {
                ("light".to_owned(), Some(capture_key), Some(asset_id), None)
            }
            EntrySource::CalibrationFrame { kind, asset_id, .. } => {
                (to_text(&kind)?, None, Some(asset_id), None)
            }
            EntrySource::Master { kind, master_id, .. } => {
                (to_text(&kind)?, None, None, Some(master_id))
            }
        };
        let placement = match entry.placement {
            EntryPlacement::Symlink => "symlink",
            EntryPlacement::Copy => "copy",
            EntryPlacement::Clone => "clone",
        };
        sqlx::query(
            "INSERT INTO view_manifest_entries (project_id, generation, seq, path_key, input, \
             placement, capture_key, asset_id, master_id, group_id, source_sha256, entry) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )
        .bind(project_id.to_string())
        .bind(generation_value(generation)?)
        .bind(i64::from(entry.seq))
        .bind(path_key(&entry.path))
        .bind(input)
        .bind(placement)
        .bind(capture_key.map(|id| id.to_string()))
        .bind(asset_id.map(|id| id.to_string()))
        .bind(master_id.map(|id| id.to_string()))
        .bind(entry.group_id.map(|id| id.to_string()))
        .bind(&entry.source_sha256)
        .bind(to_json(entry)?)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn insert_foreign(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    item: &ForeignItem,
) -> Result<()> {
    item.validate()?;
    sqlx::query(
        "INSERT INTO apply_foreign_items (operation_id, seq, path_key, evidence, ticked, state, \
         reason) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(operation_id.to_string())
    .bind(i64::from(item.seq))
    .bind(path_key(&item.path))
    .bind(to_json(&item.evidence)?)
    .bind(i64::from(item.ticked))
    .bind(to_text(&item.state)?)
    .bind(item.reason.map(|reason| to_text(&reason)).transpose()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[cfg(all(test, unix))]
use crate::test_support as support;
#[cfg(all(test, unix))]
#[path = "../tests/support/project_state.rs"]
pub mod project_state_support;

#[cfg(all(test, unix))]
mod tests {
    use platevault_model::{ExpectedTree, NativePath};

    use super::*;
    use super::{project_state_support, support};

    // A reserved Apply that a second connection then drops between the id
    // read and the journal read: the snapshot reader still returns it whole.
    #[tokio::test]
    async fn unsettled_applies_read_ids_and_journals_from_one_snapshot() {
        let world = project_state_support::world().await;
        let project = world.project("Apply", Vec::new()).await;
        let inputs = world.catalog.apply_inputs(project.id).await.unwrap();
        let dir = world.fx.temp.path();
        let expected = ExpectedTree {
            root: NativePath::from_path(dir),
            root_identity: support::folder_identity(dir).unwrap(),
            view: None,
            building: None,
            previous: None,
            root_owned: true,
        };
        let reserved = world
            .catalog
            .reserve_apply(&ApplyReservation {
                project_id: project.id,
                desired_revision: inputs.desired_revision,
                basis_digest: &inputs.basis_digest,
                names: &[],
                expected: &expected,
                previous_gone: false,
            })
            .await
            .unwrap();
        let mut conn = world.catalog.reader().await.unwrap();
        let read = read_unsettled_applies(&mut conn, || async {
            let mut writer = world.catalog.writer().await.unwrap();
            sqlx::query("DELETE FROM apply_operations WHERE operation_id = ?1")
                .bind(reserved.operation_id.to_string())
                .execute(&mut *writer)
                .await
                .unwrap();
            drop(writer);
        })
        .await
        .unwrap();
        drop(conn);
        assert_eq!(read.len(), 1, "{read:?}");
        assert_eq!(world.catalog.unsettled_applies().await.unwrap(), []);
    }
}
