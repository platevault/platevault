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

mod inputs;
pub use inputs::*;
mod writes;
#[allow(clippy::wildcard_imports)]
use writes::*;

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
    /// The name of the registered location the processing location overlaps
    /// (PREP-FR-22); `None` when it overlaps none.
    pub parent_overlap: Option<String>,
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

#[cfg(all(test, unix))]
use crate::test_support as support;
#[cfg(all(test, unix))]
#[path = "../tests/support/project_state.rs"]
pub mod project_state_support;

#[cfg(all(test, unix))]
mod tests;
