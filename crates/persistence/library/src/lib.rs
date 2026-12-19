// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Clean durable `SQLite` library catalog: the sanctioned library schema and sole writer.
//!
//! One serialized writer connection commits every mutation inside `BEGIN IMMEDIATE`
//! and reports success only after `COMMIT`; a writer connection that a failed
//! rollback left unusable is replaced before its next use. Readers use separate
//! read-only connections. Decision revisions are per record and independent of
//! scan observation sequences. Source files are only ever opened for reading:
//! content digests are computed lazily for reviewed decisions and verified remaps,
//! and the digest lives in the fingerprint it was computed for, so a changed
//! observation invalidates it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use platevault_model::{
    file_ids_match, logical_quality, ApplicableQuality, Asset, AssetReference, Association,
    AssociationKind, AssociationState, Availability, CaptureKey, CaptureMetadata, CorrectionInput,
    CoverageContribution, DigestEvidence, Equipment, EvidenceItem, ExpectedAsset, ExpectedSession,
    FileIdentity, GroupingResult, LibraryError, LibraryErrorCode, Location, LocationLifecycle,
    LocationRole, NativePath, ObservationFingerprint, PathSensitivity, Provenance, Quality,
    RecordedAssociation, ReferenceKind, RemapBlock, RemapBlockReason, RemapItem, RemapReview,
    RetireAsset, RetireBlock, RetirePinProject, RetireReview, RetireSession, Revision, ScanBatch,
    ScanFile, ScanIssue, ScanIssueKind, ScanObservation, ScanOperation, ScanProgress, ScanState,
    Session, SessionCandidate, SessionFraming, SessionLineage, StandingSession, TargetCandidate,
    TargetCone, TargetCoverage, TargetRecord, VolumeIdentity, VolumeKind, NETWORK_ADDRESS_REFUSED,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePool, SqlitePoolOptions,
    SqliteRow, SqliteSynchronous,
};
use sqlx::{Connection, Row};
use tokio::sync::{Mutex, MutexGuard};
use uuid::Uuid;

type Result<T, E = LibraryError> = std::result::Result<T, E>;

/// Join schema module files in order, each followed by a newline so a file
/// ending in a `--` comment cannot swallow the next file's first statement.
macro_rules! schema_modules {
    ($($file:literal),+ $(,)?) => {
        concat!($(include_str!($file), "\n"),+)
    };
}

/// The catalog schema, applied in this order on every open: `schema.sql` holds
/// `catalog_meta` and the spec 064 library tables, and each feature module
/// appends its own idempotent `<feature>.sql`, one file per line. The F4
/// Project model modules (cameras and rig versions, session intake and
/// calibration pins, workflow settings, Project inputs, lifecycle, View and
/// Output) come after the tables they reference.
#[rustfmt::skip]
const SCHEMA: &str = schema_modules![
    "schema.sql",
    "naming.sql",
    "rigs.sql",
    "rig_versions.sql",
    "planning.sql",
    "target_plan.sql",
    "calibration.sql",
    "session_intake.sql",
    "trash.sql",
    "projects.sql",
    "measurements.sql",
    "frame_thumbnails.sql",
    "storage.sql",
    "import.sql",
    "activity.sql",
    "duplicate_scan.sql",
    "targets_list.sql",
    "profiles.sql",
    "workflow_settings.sql",
    "plan_criteria.sql",
    "lookup_provider.sql",
    "setup.sql",
    "project_inputs.sql",
    "project_lifecycle.sql",
    "project_view.sql",
    "project_output.sql",
    "project_wrap_up.sql",
    "issues.sql",
    "entity_versions.sql",
];
/// The one version of the whole [`SCHEMA`] list, recorded by `schema.sql`'s
/// `catalog_meta` row. There are no migrations: a catalog recording any other
/// version is refused before any module's DDL runs. Version 19 was the F4
/// greenfield catalog (D-W115): no earlier catalog is upgraded. That refuses
/// main's version 17 (remap reviews' `proposed_volume_kind`) and F4's own 18,
/// whose `project_sessions_admit_ready` trigger predates D-W124. Version 20
/// records each session's intake split limits in framing JSON and changes
/// `measurement_run_issues` to store issue codes/parameters and measurement
/// outcomes to store failure codes/parameters; version 19 has neither shape.
/// Version 21 lets the admission triggers keep a successor a regroup carries
/// into an open Project holding its predecessor (D-W100); version 20 refuses
/// it. Version 22 records why an Apply failed or was canceled as an
/// `ApplyStop` code (`apply_operations.stop`) and why a foreign file didn't
/// move as a `ForeignItemFailure` code, where version 21 stored English text.
/// Version 23 journals each ticked foreign file's claim
/// (`apply_foreign_items.claimed`) and each kept file's move
/// (`apply_kept_moves`) before the move starts; version 22 has neither.
/// Version 24 adds the calibration settings and the per-band Moon-avoidance
/// curves to the `workflow_settings` JSON, which a version 23 row lacks.
/// Version 25 lets `reminder_subscriptions.lead_minutes` run from 31 minutes
/// to 7 days (PLAN-FR-06), where version 24's CHECK took 1 to 1440, and adds
/// `reminder_lead_time`.
/// Version 26 records an Apply's wait for a tool (`apply_operations.waiting_held`,
/// `waiting_since`) and the report it settled with (`apply_operations.report`),
/// which version 25 has neither of.
/// Version 28 adds `adopted_masters.hidden_at` (Hide and Restore of a master);
/// a version 27 catalog lacks the column and is refused.
/// Version 29 gives each goal its own quality bars
/// (`project_goals.quality_bars`, `project_hidden_goals.quality_bars`) and
/// drops the per-subject `quality_bar` goal kind (PRJ-FR-03, D-W90); a version
/// 28 catalog is refused, not upgraded (D-W115).
/// Version 30 adds telescope, reducer and filter records (`telescopes`,
/// `reducers`, `filters`): `rig_filters` selects filter records instead of
/// holding per-rig filters, and a rig version names its telescope and
/// reducer by id (`OpticsSignature` JSON, D-W155) where version 29 stored the
/// reducer as text. A version 29 catalog is refused, with no migration
/// (D-W115).
/// Version 31 adds the library and Project override planning criteria
/// (`library_plan_criteria`, `project_plan_criteria_override`, D-W175) and
/// `observing_sites.obstruction_floor_deg`, and retires `home_criteria`; the
/// library row is seeded on creation. A version 30 catalog is upgraded to it
/// (`plan_criteria::upgrade_from_30`), the one exception to D-W115, by the
/// owner's ruling of 2026-12-10 (contract `plan-criteria-ipc.md` v3,
/// Migration); a version 29 catalog is refused, as version 30 rules.
/// Version 32 stores each night's plan (`night_plans`, `night_plan_targets`,
/// D-W151) and drops the per-Target `target_plans` mark, which names no
/// night: a version 31 catalog is upgraded to it
/// (`planning::upgrade_from_31`), its marks not carried into any night's
/// plan. Version 33 replaces the `project_sessions_admit_ready` trigger: a
/// Suggested Target counts as confirmed on qualified pointing alone, where
/// version 32 also required an agreeing `OBJECT` alias (D-W124); a version 32
/// catalog is upgraded to it (`project_inputs::upgrade_from_32`). Version 34
/// adds `associations.recorded`, the association the library had recorded
/// before a user's confirmation replaced it; a version 33 catalog is upgraded
/// to it.
/// Version 35 adds the editable session name and notes (`sessions.name`,
/// `sessions.notes`, LIB-FR-28): a version 34 catalog is upgraded to it
/// (`session_edit::upgrade_from_34`), every name and note unset. Version 36
/// stores a camera's Mono or OSC kind and sensor geometry on the camera, so a
/// camera no rig mounts keeps them (J15 S2); a version 35 catalog is upgraded
/// to it (`rigs::cameras::upgrade_from_35`). Version 37 stores a subject's
/// optional deadline and a goal template's deadline rule
/// (`project_subjects.deadline`, `goal_templates.deadline`, PRJ-FR-23); a
/// version 36 catalog is upgraded to it (`projects::upgrade_from_36`), with
/// no deadline anywhere. Version 38 records when an adoption review is spent
/// (`adoption_reviews.spent_at`, CAL-AC-09) and each Move to Trash of an
/// adoption's own leftover copy (`own_copy_trash_attempts`); a version 37
/// catalog is upgraded to it (`calibration::upgrade_from_37`), spending each
/// open review an earlier source-drift failure left. Version 39 records who
/// decided each correction (`corrections.source`, `corrections.confidence`,
/// spec 053 FR-010): a version 38 catalog is upgraded to it
/// (`upgrade_from_38`), every existing correction a `manual_override` with no
/// confidence. Version 40 records who changed a calibration pin
/// (`session_calibration_history.actor`, J11 S6); a version 39 catalog's saved
/// history rows are kept, marked "legacy" (`calibration::upgrade_from_39`).
/// Version 41 records the framing margins an import started with
/// (`import_operations.started_margins`, LIB-FR-24); a version 40 catalog is
/// upgraded to it (`import::upgrade_from_40`), its started imports keeping
/// none. Version 42 makes the plan global, as PLAN-TGT-FR-18 rules: a Target
/// is planned or not, whatever the night. `target_plan` and
/// `target_plan_members` replace the per-night tables, and a version 41
/// catalog is upgraded to it (`planning::upgrade_from_41`) with every Target
/// any night's plan held. Version 43 records the goal template a Project was
/// created from (`projects.goal_template_id`, `projects.goal_template_goals`,
/// PRJ-AC-50): a version 42 catalog is upgraded to it
/// (`projects::upgrade_from_42`), its Projects keeping no template. Every schema
/// change takes the next version, and an older catalog is upgraded one
/// version at a time ([`upgrade_step`]); a version
/// before [`UPGRADE_FROM`] or after this one is refused.
/// Bump it with any DDL change that `IF NOT EXISTS` would leave stale in an
/// existing catalog, and with any stored JSON shape an existing catalog's rows
/// can't be read as.
pub const SCHEMA_VERSION: i64 = 43;
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// Test seam, read only in debug builds: with `PV_CATALOG_OPEN_PROBE=<dir>`
/// set, every [`Catalog::open`] first writes `<dir>/catalog-open-<pid>`, so a
/// test of another process can tell that it opened a catalog at all, by any
/// path.
pub const CATALOG_OPEN_PROBE_ENV: &str = "PV_CATALOG_OPEN_PROBE";

fn record_open_for_probe() {
    if !cfg!(debug_assertions) {
        return;
    }
    let Some(dir) = std::env::var_os(CATALOG_OPEN_PROBE_ENV).filter(|dir| !dir.is_empty()) else {
        return;
    };
    let path = Path::new(&dir).join(format!("catalog-open-{}", std::process::id()));
    // Only a test sets the probe; an open it cannot record must not pass unseen.
    if let Err(error) = std::fs::write(&path, "") {
        panic!("cannot write the catalog open probe {}: {error}", path.display());
    }
}
const READER_CONNECTIONS: u32 = 4;
const MAX_PAGE: u32 = 1000;
/// The most bytes one list reply carries as JSON, its `next` cursor included.
/// Each row is counted with the cursor the reply would end on if it stopped
/// there, so the reply never passes this. A page always holds one row, so a
/// walk moves on: a row that alone is larger than the budget goes on a page of
/// its own, and that reply is the one exception to the cap. The other is a
/// reply whose envelope (group totals, facets) is itself over the cap: it is
/// never cut, and the page holds its one row. shortcut: spec 073 and 064 name
/// no reply size, so 512 KiB is the r6 review's figure; replace it when a spec
/// sets one.
const MAX_REPLY_BYTES: usize = 512 * 1024;

/// What one reply has used of its [`MAX_REPLY_BYTES`].
struct ReplyBudget {
    used: usize,
    rows: usize,
}

impl ReplyBudget {
    /// The budget of a reply that is `envelope`, serialized with no rows and a
    /// null `next`, plus its rows.
    fn new(envelope: &impl Serialize) -> Result<Self> {
        Ok(Self { used: json_len(envelope)?, rows: 0 })
    }

    /// Whether `row` fits, and takes it if so. `cursor` is the `next` the
    /// reply would carry if it ended at `row`, `None` when `row` is the last
    /// there is. The first row always fits.
    fn take(&mut self, row: &impl Serialize, cursor: Option<&str>) -> Result<bool> {
        let bytes = json_len(row)?.saturating_add(usize::from(self.rows > 0));
        // A cursor takes the place of the 4 bytes of `null`.
        let next = match cursor {
            Some(cursor) => json_len(&cursor)?.saturating_sub(4),
            None => 0,
        };
        let total = self.used.saturating_add(bytes).saturating_add(next);
        if self.rows > 0 && total > MAX_REPLY_BYTES {
            return Ok(false);
        }
        self.used = self.used.saturating_add(bytes);
        self.rows += 1;
        Ok(true)
    }
}

/// `value`'s size as JSON, the form the shell replies in.
fn json_len(value: &impl Serialize) -> Result<usize> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value)?;
    Ok(count.0)
}
const HASH_BUFFER: usize = 1 << 20;

/// Run one writer transaction: `BEGIN IMMEDIATE`, body, `COMMIT`. An early `?`
/// drops the transaction, which queues its rollback before the writer is reused.
/// The commit consumes the [`WriteTxn`] and the writer it holds, so no
/// statement can follow it on that handle.
macro_rules! write_txn {
    ($catalog:expr, |$conn:ident| $body:expr) => {{
        let mut txn = $crate::WriteTxn::begin($catalog.writer().await?).await?;
        let $conn: &mut SqliteConnection = txn.conn();
        let value = $body;
        // An import worker's ownership of its held sessions lasts one
        // transaction (`session_hold_owner`); it never outlives the commit.
        $crate::import::disown_and_commit(txn, value).await?
    }};
}

/// [`write_txn!`] that records the save as one settings edit in the same
/// transaction (FR-130..132): `$snapshot` reads the settings the save can
/// change, before and after the body; they differing, one `settings_edit`
/// row is written before the commit, and an early `?` writes nothing. The
/// value is `(body, row)`; the row is announced by [`audited_write!`].
macro_rules! audited_txn {
    ($catalog:expr, $audit:expr, $snapshot:path, |$conn:ident| $body:expr) => {{
        let audit: &$crate::settings_activity::Audit = $audit;
        let mut txn = $crate::WriteTxn::begin($catalog.writer().await?).await?;
        let $conn: &mut SqliteConnection = txn.conn();
        let before = $snapshot(&mut *$conn).await?;
        let value = $body;
        let after = $snapshot(&mut *$conn).await?;
        let row = $crate::settings_audit::record_audited(&mut *$conn, audit, before, after).await?;
        txn.commit_with((value, row)).await?
    }};
}

/// One write transaction on the writer (063 FR-029): it holds the writer for
/// its whole life, and [`Self::commit`] takes it by value, so no statement can
/// run on the handle after the commit. Dropped open, it queues a rollback.
///
/// A statement on the handle after the commit does not compile:
///
/// ```compile_fail,E0382
/// async fn late(mut txn: persistence_library::WriteTxn<'_>) {
///     txn.commit().await.unwrap();
///     let _ = sqlx::query("SELECT 1").execute(txn.conn()).await;
/// }
/// ```
///
/// while the same statement before it does:
///
/// ```no_run
/// async fn early(mut txn: persistence_library::WriteTxn<'_>) {
///     let _ = sqlx::query("SELECT 1").execute(txn.conn()).await;
///     txn.commit().await.unwrap();
/// }
/// ```
#[doc(hidden)]
pub struct WriteTxn<'a> {
    writer: Option<MutexGuard<'a, SqliteConnection>>,
}

impl<'a> WriteTxn<'a> {
    /// `BEGIN IMMEDIATE` on `writer`.
    async fn begin(mut writer: MutexGuard<'a, SqliteConnection>) -> Result<Self> {
        use sqlx::SqlSafeStr as _;
        use sqlx_core::transaction::TransactionManager as _;
        sqlx::sqlite::SqliteTransactionManager::begin(
            &mut writer,
            Some("BEGIN IMMEDIATE".into_sql_str()),
        )
        .await?;
        Ok(Self { writer: Some(writer) })
    }

    /// The connection the transaction runs on.
    ///
    /// # Panics
    /// Never: only [`Self::commit`] takes the writer, and it consumes `self`.
    pub fn conn(&mut self) -> &mut SqliteConnection {
        self.writer.as_mut().expect("a write transaction holds its writer until commit")
    }

    /// `COMMIT`, then release the writer.
    ///
    /// # Errors
    /// `PersistenceFailure` when the commit fails; the transaction is then rolled back.
    ///
    /// # Panics
    /// Never, as [`Self::conn`].
    pub async fn commit(mut self) -> Result<()> {
        use sqlx_core::transaction::TransactionManager as _;
        // The writer stays held until COMMIT is acknowledged: a failed or
        // cancelled commit then queues its rollback on drop, as sqlx's own
        // `Transaction` does.
        sqlx::sqlite::SqliteTransactionManager::commit(self.conn()).await?;
        drop(self.writer.take());
        committed_for_test();
        Ok(())
    }

    /// [`Self::commit`], answering `value` once committed.
    ///
    /// # Errors
    /// As [`Self::commit`].
    pub async fn commit_with<T>(self, value: T) -> Result<T> {
        self.commit().await?;
        Ok(value)
    }
}

impl Drop for WriteTxn<'_> {
    fn drop(&mut self) {
        use sqlx_core::transaction::TransactionManager as _;
        if let Some(writer) = self.writer.as_mut() {
            sqlx::sqlite::SqliteTransactionManager::start_rollback(writer);
        }
    }
}

/// [`audited_txn!`] whose committed row is announced to the catalog's edit
/// sink; the value is the body's.
macro_rules! audited_write {
    ($catalog:expr, $audit:expr, $snapshot:path, |$conn:ident| $body:expr) => {{
        let (value, row) = audited_txn!($catalog, $audit, $snapshot, |$conn| $body);
        $catalog.announce_edit(row.as_ref());
        value
    }};
}

/// A submitted write under [`audited_write!`]: a replayed submission writes
/// nothing, so it records no edit.
macro_rules! audited_submitted_write {
    ($catalog:expr, $submission:expr, $audit:expr, $snapshot:path, |$conn:ident| $body:expr) => {{
        let submission: Option<&$crate::submissions::Submission> = $submission;
        audited_write!($catalog, $audit, $snapshot, |$conn| {
            match $crate::submissions::replayed(&mut *$conn, submission).await? {
                Some(recorded) => recorded,
                None => {
                    let value = $body;
                    $crate::submissions::record(&mut *$conn, submission, &value).await?;
                    value
                }
            }
        })
    }};
}

/// The asset row columns joined with their location's state, read from `assets`
/// (every record, Trashed ones included) or with `live` from `live_assets`.
/// `brief` reads only the columns of a [`CopyBrief`].
macro_rules! asset_sql {
    ($tail:literal) => {
        asset_sql!(@from "assets", $tail)
    };
    (live $tail:literal) => {
        asset_sql!(@from "live_assets", $tail)
    };
    (brief $tail:literal) => {
        asset_sql!(@brief "assets", $tail)
    };
    (brief live $tail:literal) => {
        asset_sql!(@brief "live_assets", $tail)
    };
    (@from $table:literal, $tail:literal) => {
        asset_sql!(@select
            "a.id, a.location_id, a.path_key, a.fingerprint, a.format, a.availability, \
             a.observed, a.effective, a.observation_revision, a.decision_revision, a.quality, \
             a.quality_basis, a.verification_pending, a.last_observed_at, a.last_verified_at, ",
            $table, $tail)
    };
    (@brief $table:literal, $tail:literal) => {
        asset_sql!(@select
            "a.id, a.location_id, a.availability, a.content_sha256, a.last_observed_at, ",
            $table, $tail)
    };
    (@select $columns:literal, $table:literal, $tail:literal) => {
        concat!(
            "SELECT ", $columns,
            "l.availability AS location_availability, l.lifecycle AS location_lifecycle ",
            "FROM ", $table, " a JOIN locations l ON l.id = a.location_id ",
            $tail
        )
    };
}

mod naming;
mod planning;
mod rigs;
mod session_edit;
mod snapshot;
mod submissions;
pub use planning::{
    plan_id, CalendarInputs, CalendarPlanning, DeliveryClaim, DeliveryOutcome, ReviewedCriteria,
    SubscriptionWrite, PLANNING_SETTINGS_ID, REMINDER_LEAD_TIME_ID,
};
pub use snapshot::ReadSnapshot;
pub use submissions::Submission;
mod calibration;
use calibration::pinned_calibration_kinds;

pub use calibration::{
    CalibrationInputDetail, CalibrationInputSummary, CalibrationPreview, CameraChoice, DraftInput,
    DraftKind, DraftLight, HeldLight, ImportMatch, ImportRead, ImportVerdict, InputCopy,
    InputGroup, InputMember, InputQuery, MasterTrashBasis, MasterTrashVersion, OfferRead,
    OwnCopyBasis, OwnCopyTrashAttempt, ProjectDarkBasis, Receiver, Receiving, StoredMaster,
};
#[cfg(all(test, unix))]
extern crate self as persistence_library;
#[cfg(feature = "test-counters")]
mod test_pauses;

/// Marks a commit of [`write_txn!`] or [`audited_txn!`] for the test fence
/// [`Catalog::fence_after_commit_for_test`]; nothing without `test-counters`.
#[doc(hidden)]
#[inline]
pub fn committed_for_test() {
    #[cfg(feature = "test-counters")]
    test_pauses::committed();
}
#[cfg(all(test, unix))]
#[path = "../tests/support/mod.rs"]
mod test_support;
mod trash;
pub use trash::{TrashEpisode, TrashedAsset, TrashedFrame, TrashedPage, TrashedQuery};
mod frame_thumbnails;
mod measurements;
mod projects;
pub use projects::ProgressBasis;

pub use frame_thumbnails::{StoredThumbnail, ThumbnailBasis};
pub use measurements::{validity, ContentIdentity, FrameRecordBasis, ImportReviewInput};
mod review_lists;
pub use review_lists::{CorrectionEntryAsset, ReviewAsset, ReviewBasis, ReviewCapture};
mod activity_feed;
mod duplicate_scan;
#[doc(hidden)]
pub use activity_feed::RUNNING_IDS_SQL;
mod import;
pub use import::{CalibrationEntry, DecidedBy};
pub use import::{Rejoin, SessionWrite};
mod json_patch;
pub use import::{ImportBefore, RawRows};
pub use json_patch::patch_text;
mod session_filters;
mod session_quality;
mod sessions_browse;
pub use session_quality::{MeasurementColumn, QualityCounts, SessionMeasurements};
pub use sessions_browse::{
    GroupTotal, QualityFacet, RigCount, RigFacet, SessionBrowse, SessionBrowseQuery, SessionFacets,
    SessionGroup, SessionRig, SessionSort, SessionSortColumn, StatusCounts,
};
mod storage;
mod storage_overview;
pub use storage_overview::{ArchiveOwner, DuplicateCopy, SessionDuplicates, VerifiedTransfer};
mod location_inventory;
pub use location_inventory::LocationFootprint;
pub mod footprint;
mod targets_list;
// Handoff profiles: the application a Project's View opens in.
mod home;
mod profiles;
pub use home::{RunningOperations, RunningProject};
// A Project's `Output/`, Copy to Output and the Processing master offer's
// hand-off (spec 070, F4).
mod project_output;
pub use project_output::{
    OutputBasis, OutputCopy, OutputFolder, OutputPanel, OutputScan, OutputScanRecord, ScannedOutput,
};
// The F4 admission contract (only Ready, calibration-settled sessions join a
// Project); its `require_admission` runs inside membership-add transactions.
mod admission;
// Finish/reopen Review writes the durable session-intake review row only.
mod session_reviews;
pub use session_reviews::SessionReviewBasis;
// One PlateVault operation per Project: Apply, Copy to Output and Wrap up
// reserve the Project before any file effect (PREP-FR-19).
mod project_operations;
// Apply's catalog side: its inputs, manifest, journal, foreign files and
// leftovers (project_view.sql).
mod project_view;
pub use project_view::{
    ApplyInputs, ApplyRecord, ApplyReservation, ApplyReserved, CorrectedSource, KeptMove,
    SourcePath,
};
// Issue dismissals and the issue sources core reads in one snapshot (issues.sql).
mod issues;
pub use issues::SessionIssueSources;
// A Project's inputs: whole-session membership through the admission rule,
// groups, frame choices, View settings, pending changes and suggestions
// (project_inputs.sql).
mod held_frames;
// Snapshot-level reads, exposed only so tests can interpose a second
// connection between them (astro_plan-d3t9w).
#[doc(hidden)]
pub use held_frames::read_held_frames;
#[doc(hidden)]
pub use project_inputs::read_desired;
mod project_inputs;
pub use project_inputs::{NewGroup, ProjectConsequence, ProjectOutcome, SessionAdd};
// The F4 workflow settings: read by intake and matching, saved by Settings.
mod lookup_provider;
pub use lookup_provider::LOOKUP_PROVIDER_ID;
// Settings edits, refused and failed saves, recorded for Activity.
mod settings_activity;
mod settings_audit;
pub use settings_activity::EditSink;
pub use settings_activity::{NamingChange, SettingsAttempt, SettingsOutcome, SETTINGS_SUBJECT};
pub use settings_audit::SETTINGS_TABLES;
mod plan_criteria;
pub use plan_criteria::{LIBRARY_CRITERIA_ID, UPGRADE_FROM};
mod undo;
pub use undo::{Preimage, Undo};
mod workflow_settings;
pub use workflow_settings::{absent_document, ABSENT_KEY, WORKFLOW_SETTINGS_ID};
// First-run setup: not started, finished or deferred (setup.sql).
mod setup;
// Wrap up's catalog side: step records, Clean up removals, Trash and archive
// journals, Close with its snapshot, and kept-View repoints
// (project_wrap_up.sql).
mod project_wrap_up;
pub use project_wrap_up::{
    ArchiveAsset, ArchiveDraft, ArchiveMoveRecord, ArchiveRun, CleanupBasis, CleanupRecord,
    ClosedProject, KeptLinkRecord, LibraryCleanupItem, TrashBasis, TrashItemDraft, WrapUpFrame,
    WrapUpTrash, WrapUpTrashItem,
};

/// Actual writer-connection settings read back with `PRAGMA` after open.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriterSettings {
    pub journal_mode: String,
    /// `SQLite` synchronous level; 2 is FULL.
    pub synchronous: i64,
    pub foreign_keys: bool,
    pub fullfsync: bool,
    pub checkpoint_fullfsync: bool,
}

impl WriterSettings {
    fn require_durable(&self) -> Result<()> {
        let platform = !cfg!(target_os = "macos") || (self.fullfsync && self.checkpoint_fullfsync);
        if self.journal_mode == "wal" && self.synchronous == 2 && self.foreign_keys && platform {
            Ok(())
        } else {
            Err(LibraryError::PersistenceFailure(format!(
                "writer durability settings were not applied: {self:?}"
            )))
        }
    }
}

/// Read-only access intent for a user-selected root; registration scans nothing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationRegistration {
    pub name: String,
    pub path: NativePath,
    pub role: LocationRole,
    /// Observed volume and root-folder identity of `path`.
    pub identity: FileIdentity,
    /// The kind of volume `path` is on, observed with its identity.
    pub volume_kind: VolumeKind,
}

/// Last recorded access failure of a location, kept until access is restored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LocationFailure {
    pub availability: Availability,
    pub reason: String,
    pub recorded_at: String,
}

/// References to one location's copies, read outside the catalog from the
/// features that hold asset ids (Projects, calibration records).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationReferences {
    /// The location's assets the references were read for.
    pub assets: BTreeSet<Uuid>,
    pub references: Vec<AssetReference>,
    /// Reference kinds whose records were read.
    pub consulted: Vec<ReferenceKind>,
}

/// A path the catalog records in a location, as new-capture discovery reads
/// it ([`Catalog::location_recorded_paths`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedPath {
    pub path: NativePath,
    /// For a Missing or Trashed record, whose file left the path, the size
    /// and modification time that file had when last observed: a file at the
    /// path is that file put back only while it still has them. Likewise for
    /// the path an archive move's record left while its original waits there
    /// to be retired. `None` for every other record, whose file the catalog
    /// holds there.
    pub vacated: Option<SizeAndTime>,
}

/// A file's size and modification time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizeAndTime {
    pub size_bytes: u64,
    /// Signed nanoseconds since the Unix epoch.
    pub modified_ns: i128,
}

/// [`Catalog::location_recorded_paths`]: a location's assets, then the paths
/// the records of its unsettled archive moves left (`archive_moves_in_flight`).
const RECORDED_PATHS: &str =
    "SELECT path_key, availability IN ('missing', 'trashed') AS vacated, size_bytes, \
     modified_ns FROM assets WHERE location_id = ?1 \
     UNION ALL SELECT from_path, 1, json_extract(from_fingerprint, '$.sizeBytes'), \
     json_extract(from_fingerprint, '$.modifiedNs') FROM archive_moves \
     WHERE from_location_id = ?1 AND repointed_at IS NOT NULL AND outcome IS NULL";

/// A Sessions filter (LIB-FR-17, LIB-FR-18).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SessionFilter {
    /// The only list that shows Trashed frames: sessions holding any, each
    /// summarized over its Trashed frames alone.
    Trashed,
    /// Sessions with no confirmed Target, whatever their automatic Target row
    /// says (Unresolved, Needs review, Suggested without agreeing evidence or
    /// none). A Target associated by agreeing evidence counts as confirmed
    /// (D-W124).
    NeedsTarget,
    /// The review queue: sessions with a confirmed Target and rig whose
    /// review is not finished, as their readiness reads (LIB-FR-17,
    /// LIB-FR-20).
    NeedsReview,
    /// Sessions with a confirmed Target, or one associated by agreeing
    /// evidence, that are neither a Project's candidate nor a member of any
    /// Project's run.
    NotInAnyProject,
    /// The calibration queue: sessions with a kind neither pinned nor No,
    /// Ready or not, and sessions whose pinned file changed or went missing.
    NeedsCalibration,
    /// Sessions with a live frame whose SHA-256 more than one live copy in
    /// registered locations holds (LIB-FR-22); see [`SessionSummary::duplicates`].
    Duplicates,
}

/// A page of Sessions: light sessions of Captures locations (LIB-FR-16), newest
/// night first. Without a filter every summary covers its live frames only, and a
/// session whose frames are all Trashed is not listed (LIB-FR-18).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuery {
    pub location_id: Option<Uuid>,
    pub include_superseded: bool,
    #[serde(default)]
    pub filter: Option<SessionFilter>,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionSummary {
    pub session: Session,
    pub location_ids: Vec<Uuid>,
    pub asset_count: u64,
    /// Logical captures: content-identical copies in different locations count once.
    pub capture_count: u64,
    pub availability: Availability,
    /// Last recorded observation; never a claim about current live bytes.
    pub last_observed_at: Option<String>,
    pub provisional: bool,
    /// Successor sessions when this record was superseded by a regroup.
    pub successors: Vec<Uuid>,
    /// The confirmed rig as named now; `None` is No rig (EQB-FR-05).
    #[serde(default)]
    pub rig: Option<SessionRig>,
    /// Copies of the session's live frames beyond one per content, and their
    /// bytes (LIB-FR-22); `None` when there are none, and under the Trashed
    /// filter, whose frames never count.
    #[serde(default)]
    pub duplicates: Option<SessionDuplicates>,
    /// Captures in each recorded quality state (VSEL-FR-05).
    #[serde(default)]
    pub quality_counts: QualityCounts,
    /// Median measurements of the session's frames; a column with no value
    /// is Not measured (VSEL-FR-05).
    #[serde(default)]
    pub measurements: SessionMeasurements,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionDetail {
    pub summary: SessionSummary,
    pub assets: Vec<Asset>,
    /// Each logical capture once, naming every physical copy (D16).
    pub members: Vec<SessionMember>,
    pub associations: Vec<Association>,
    pub lineage: Vec<SessionLineage>,
}

/// One logical capture of a session (D16): every recorded physical copy joined by
/// equal SHA-256 across registered locations or by a recorded copy link, Missing
/// ones included, listed once. An asset without such a copy is its own member.
/// Every copy stays registered and protected; each copy's availability is on its
/// asset.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionMember {
    pub copies: Vec<Uuid>,
    pub content_sha256: Option<String>,
    pub applicable_quality: ApplicableQuality,
    /// Each physical copy's own applicable decision (`Asset::applicable_quality`):
    /// a copy whose bytes changed reads so even when a sibling's decision applies.
    pub copy_qualities: BTreeMap<Uuid, ApplicableQuality>,
    /// Unhashed and matching a copy in another location by size, capture key and a
    /// known start time; totals stay provisional until it is hashed.
    pub duplicate_candidate: bool,
}

/// Result of applying (or proposing) catalog corrections plus their regroup.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CorrectionOutcome {
    pub correction_id: Uuid,
    pub assets: Vec<Asset>,
    /// Current sessions holding the corrected assets after the change.
    pub sessions: Vec<Session>,
    /// Superseded session records, preserved unchanged for traceability.
    pub predecessors: Vec<Session>,
    pub lineage: Option<SessionLineage>,
    /// What the regroup does to each Project holding a replaced session: carried
    /// into its successors, released, or kept by a frozen Project (D-W100). Empty
    /// in a plan stored before this field existed.
    #[serde(default)]
    pub project_consequences: Vec<ProjectConsequence>,
}

/// Durable reviewed correction plan; confirming it re-validates every input.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CorrectionPreview {
    pub id: Uuid,
    pub expected: Vec<ExpectedAsset>,
    pub corrections: Vec<CorrectionInput>,
    /// Proposed outcome computed in a rolled-back transaction; its ids are provisional.
    pub proposal: CorrectionOutcome,
    pub confirmed_correction: Option<Uuid>,
    pub created_at: String,
}

/// Automatic association evidence; never a confirmation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedAssociation {
    pub session_id: Uuid,
    pub grouping_revision: Revision,
    pub kind: AssociationKind,
    pub subject_id: Option<Uuid>,
    pub state: AssociationState,
    pub evidence: Vec<EvidenceItem>,
    pub provenance: Provenance,
    /// Exact current member observations the evidence was assessed against,
    /// copied from `SessionDetail.assets` (asset id → fingerprint).
    pub expected_observations: BTreeMap<Uuid, ObservationFingerprint>,
    /// Asset id → `decision_revision` (catalog corrections and decisions).
    pub expected_decisions: BTreeMap<Uuid, Revision>,
    /// Asset id → `observation_revision` (recorded header evidence sequence).
    pub expected_observation_revisions: BTreeMap<Uuid, Revision>,
    /// The `target_generation` of the saved Targets the evidence was assessed
    /// against. A Target suggestion assessed at an older generation is recorded
    /// as `NeedsReview`: its footprint may have changed since. `None` skips
    /// the check.
    pub expected_target_generation: Option<u64>,
}

/// Read-only source probing supplied by the inventory owner.
///
/// The catalog adds its own no-follow ancestor and open-handle checks below the
/// root and hashes the bytes itself; it never writes to sources.
///
/// A probe value may serve a whole run of reads, and every contained read
/// calls it three times (root, file, root). An implementation may reuse a
/// volume qualification across the run, but only while the entry it answers
/// for still natively reports the qualified volume: a swapped, reformatted or
/// remounted volume must be observed afresh, so the comparison with the
/// registered identity refuses it before a read or write is trusted.
pub trait SourceProbe: Send + Sync + 'static {
    /// No-follow fingerprint of a regular file, without a content digest.
    ///
    /// # Errors
    /// Source access errors; `InvalidInput` for directories, links and junctions.
    fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint>;
    /// No-follow revalidation of the location's registered volume and root folder.
    ///
    /// # Errors
    /// Source access errors or `IdentityConflict` when the root cannot be qualified.
    fn root_identity(&self, location: &Location) -> Result<FileIdentity>;
}

#[derive(Default)]
struct ScanMarks {
    /// The scan also verifies unreviewed frames holding a bound digest.
    verify_content: bool,
    /// Set by the scan's supervisor to stop content hashing between files.
    canceled: Option<Arc<AtomicBool>>,
    /// The frames the operation's rehash progress counts (`RunCounts`).
    counts: RunCounts,
}

/// The frames one operation's rehash progress counts, by asset id. `kept` are
/// the frames the arm counted kept that no read of this scan has revoked;
/// `owed` every frame it counted owed, from the arm, a revoked keep or a read
/// of a return the arm left out; `read` the frames of `owed` it read. Each frame
/// counts once: `rehash_kept` is `kept`, `rehash_total` is `owed`, and
/// `rehashed` is `read`. A frame the scan ends Trashed or Missing leaves all
/// three (`uncount_departed`).
#[derive(Clone, Default)]
struct RunCounts {
    kept: HashSet<Uuid>,
    owed: HashSet<Uuid>,
    read: HashSet<Uuid>,
}

pub struct Catalog {
    writer: Mutex<SqliteConnection>,
    /// Durable options the writer was opened with; a replacement writer reuses them.
    writer_options: SqliteConnectOptions,
    readers: SqlitePool,
    /// Per-operation process state (`begin_content_verify_scan`, `watch_cancel`):
    /// not schema, since a scan does not survive a restart. A verification an
    /// interruption left unfinished stays marked pending in the catalog, and the
    /// next scan, whatever its kind, reads the remaining files.
    content_verify: std::sync::Mutex<HashMap<Uuid, ScanMarks>>,
    /// The last rehash of the adopted masters' library copies
    /// ([`Catalog::verify_adopted_masters`]): a copy gone or changed that no
    /// scan has recorded yet, an unindexed copy included (CAL-FR-08).
    ///
    /// shortcut: held in memory, so a restart forgets it until the next
    /// rehash, which listing, matching, Confirm and Reassign each run first;
    /// persist it if a read without a rehash must see it. `None` until the
    /// first rehash since the catalog opened. Its revision orders matching
    /// against later rehashes ([`calibration::MasterChecksState`]).
    master_checks: std::sync::Mutex<calibration::MasterChecksState>,
    /// Told of each settings edit an audited save commits, once it has
    /// committed ([`Catalog::on_settings_edit`]).
    edit_sink: std::sync::OnceLock<settings_activity::EditSink>,
    /// The imports opening the catalog recovered ([`Catalog::take_recovered_imports`]).
    recovered_imports: std::sync::Mutex<Vec<Uuid>>,
    /// Test-only call made on the search thread before each stale-root search.
    #[cfg(test)]
    stale_search_hook: Arc<Mutex<Option<Box<dyn FnMut() + Send>>>>,
}

#[derive(Clone, Copy)]
enum Cause {
    Correction(Uuid),
    Scan(Uuid),
}

impl Cause {
    const fn id(self) -> Uuid {
        match self {
            Self::Correction(id) | Self::Scan(id) => id,
        }
    }
    const fn label(self) -> &'static str {
        match self {
            Self::Correction(_) => "correction",
            Self::Scan(_) => "scan",
        }
    }
}

struct OperationRow {
    id: Uuid,
    location_id: Uuid,
    scope: NativePath,
    state: ScanState,
    root_identity: FileIdentity,
    location_revision: Revision,
    progress: ScanProgress,
    complete: Vec<NativePath>,
    incomplete: Vec<NativePath>,
    identity_verified: bool,
    /// The operation began or resumed its rehash run (see `arm_verification`).
    verification_armed: bool,
    revision: Revision,
    started_at: String,
    finished_at: Option<String>,
}

struct SessionRow {
    session: Session,
    superseded_by: Option<i64>,
}

struct PriorSession {
    name: Option<String>,
    notes: Option<String>,
    key: CaptureKey,
    members: BTreeSet<Uuid>,
    framing: Option<SessionFraming>,
    /// The session's first frame before this regroup's change, and its rank
    /// in capture order among the other sessions' first frames.
    first_frame: Option<(usize, Uuid)>,
}

#[derive(Default)]
struct GroupPlan {
    kept: Vec<(Uuid, SessionCandidate, BTreeSet<Uuid>)>,
    created: Vec<SessionCandidate>,
    superseded: BTreeSet<Uuid>,
}

type DigestMap = HashMap<Vec<u8>, Result<String>>;
type AssociationIndex = HashMap<(Uuid, &'static str), Association>;

impl Catalog {
    /// Open or create a clean catalog file with one durable writer and separate readers.
    ///
    /// Interrupted Running scans are recorded Partial with their scope incomplete,
    /// and Running master adoptions are recorded Interrupted.
    ///
    /// # Errors
    /// `PersistenceFailure` when the file cannot be opened or WAL/FULL/foreign-key
    /// (and macOS fullfsync) settings are not in effect; `InvalidInput` for a foreign
    /// or legacy database.
    pub async fn open(path: &Path) -> Result<Self> {
        record_open_for_probe();
        let base = SqliteConnectOptions::new().filename(path).busy_timeout(BUSY_TIMEOUT);
        let writer_options = durable(
            base.clone()
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Full)
                .foreign_keys(true),
        );
        let mut writer = connect_writer(&writer_options).await?;
        install_schema(&mut writer).await?;
        let recovered_imports = recover_interrupted(&mut writer).await?;
        planning::recover_sending(&mut writer).await?;
        measurements::recover_interrupted(&mut writer).await?;
        duplicate_scan::recover_interrupted(&mut writer).await?;
        let readers = SqlitePoolOptions::new()
            .max_connections(READER_CONNECTIONS)
            .connect_with(base.read_only(true))
            .await?;
        Ok(Self {
            writer: Mutex::new(writer),
            writer_options,
            readers,
            content_verify: std::sync::Mutex::default(),
            master_checks: std::sync::Mutex::default(),
            edit_sink: std::sync::OnceLock::new(),
            recovered_imports: std::sync::Mutex::new(recovered_imports),
            #[cfg(test)]
            stale_search_hook: Arc::default(),
        })
    }

    /// The imports opening the catalog turned from Running to Interrupted
    /// (their process stopped mid-run), once: a second call reads none.
    pub fn take_recovered_imports(&self) -> Vec<Uuid> {
        std::mem::take(
            &mut *self.recovered_imports.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Close readers and the writer, flushing the WAL connection cleanly.
    ///
    /// # Errors
    /// `PersistenceFailure` when the writer cannot be closed.
    pub async fn close(self) -> Result<()> {
        self.readers.close().await;
        self.writer.into_inner().close().await?;
        Ok(())
    }

    /// Read back the settings actually applied to the writer connection.
    ///
    /// # Errors
    /// `PersistenceFailure` when a `PRAGMA` cannot be read or an unusable writer
    /// cannot be replaced.
    pub async fn writer_settings(&self) -> Result<WriterSettings> {
        let mut writer = self.writer().await?;
        let settings = read_settings(&mut writer).await;
        drop(writer);
        settings
    }

    async fn reader(&self) -> Result<sqlx::pool::PoolConnection<sqlx::Sqlite>> {
        #[cfg(feature = "test-counters")]
        test_pauses::touched();
        Ok(self.readers.acquire().await?)
    }

    /// Lock the single writer, first replacing a connection that is unusable.
    ///
    /// After `SQLITE_FULL`, I/O and similar errors `SQLite` may already have rolled
    /// the transaction back itself. The `ROLLBACK` the dropped transaction queues
    /// (on an error or a cancelled call) then fails, sqlx keeps counting an open
    /// transaction and refuses every later `BEGIN`; a connection worker that could
    /// not roll back a cancelled `BEGIN` stops. The ping runs after any queued
    /// rollback, so the depth read next is settled. An unusable connection is
    /// swapped for a fresh durable one and closed, which rolls back anything it
    /// still held; its close error is moot once it is no longer the writer.
    ///
    /// # Errors
    /// `PersistenceFailure` when the replacement cannot be opened durably; the
    /// unusable writer then stays in place and the next call tries again.
    async fn writer(&self) -> Result<MutexGuard<'_, SqliteConnection>> {
        #[cfg(feature = "test-counters")]
        test_pauses::touched();
        let mut writer = self.writer.lock().await;
        if writer.ping().await.is_err() || writer.is_in_transaction() {
            let fresh = connect_writer(&self.writer_options).await?;
            std::mem::replace(&mut *writer, fresh).close().await.ok();
        }
        Ok(writer)
    }

    /// Restrict the writer's database size so the next growth fails with `SQLITE_FULL`.
    ///
    /// # Errors
    /// `PersistenceFailure` when the limit cannot be applied.
    #[cfg(test)]
    pub async fn limit_writer_pages_for_test(&self) -> Result<i64> {
        let mut writer = self.writer().await?;
        let pages: i64 = sqlx::query_scalar("PRAGMA page_count").fetch_one(&mut *writer).await?;
        let limit: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("PRAGMA max_page_count = {pages}")))
                .fetch_one(&mut *writer)
                .await?;
        drop(writer);
        Ok(limit)
    }

    /// Lift the writer's database size limit again, as if disk space was freed.
    ///
    /// # Errors
    /// `PersistenceFailure` when the limit cannot be lifted.
    #[cfg(test)]
    pub async fn lift_writer_page_limit_for_test(&self) -> Result<i64> {
        let mut writer = self.writer().await?;
        let limit: i64 = sqlx::query_scalar("PRAGMA max_page_count = 4294967294")
            .fetch_one(&mut *writer)
            .await?;
        drop(writer);
        Ok(limit)
    }
}

// ---------------------------------------------------------------------------
// Locations
// ---------------------------------------------------------------------------

impl Catalog {
    /// Register a root for read-only indexing; nothing is scanned or modified.
    ///
    /// A registered root on the volume that no longer resolves is searched for in
    /// the folder before the writer lock is taken, so the search delays no write.
    ///
    /// # Errors
    /// `InvalidInput` for an empty name or relative path; `IdentityConflict` for an
    /// unqualified volume/root identity, a same/ancestor/descendant root already
    /// registered on the same volume, or a registered root there that no longer
    /// resolves and is not proven absent from the folder; `Conflict` on such a root
    /// when roots kept changing while the folder was searched.
    pub async fn register_location(&self, input: &LocationRegistration) -> Result<Location> {
        let name = valid_name(&input.name)?;
        require_absolute(&input.path)?;
        require_root_identity(&input.identity)?;
        let id = Uuid::new_v4();
        let mut attempt = 1;
        loop {
            let searched = self.search_stale_roots(None, &input.path, &input.identity).await?;
            let registered = audited_write!(
                self,
                &settings_audit::LOCATIONS,
                settings_audit::locations_snapshot,
                |conn| {
                    if let Some(stale) =
                        recheck_overlap(conn, None, &input.path, &input.identity, &searched).await?
                    {
                        Err(stale)
                    } else {
                        insert_location(conn, id, name, input).await?;
                        Ok(load_location(conn, id).await?)
                    }
                }
            );
            match registered {
                Ok(location) => return Ok(location),
                Err(stale) => search_again(&mut attempt, &stale)?,
            }
        }
    }

    /// Rename a location with a decision-revision check.
    ///
    /// # Errors
    /// `Conflict` with the current revision when `expected_revision` is stale.
    pub async fn update_location(
        &self,
        id: Uuid,
        expected_revision: Revision,
        name: &str,
    ) -> Result<Location> {
        let name = valid_name(name)?;
        let location = audited_write!(
            self,
            &settings_audit::LOCATIONS,
            settings_audit::locations_snapshot,
            |conn| {
                let current = load_location(conn, id).await?;
                require_revision(id, current.decision_revision, expected_revision)?;
                sqlx::query(
                    "UPDATE locations SET name = ?1, decision_revision = decision_revision + 1 \
                 WHERE id = ?2",
                )
                .bind(name)
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
                load_location(conn, id).await?
            }
        );
        Ok(location)
    }

    /// Restore access through a re-chosen path that proves the same volume and root.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `IdentityConflict` when the folder is not the
    /// registered root (a remap review is required) or overlaps another location;
    /// `InvalidInput` for a retired location.
    pub async fn reselect_location(
        &self,
        id: Uuid,
        expected_revision: Revision,
        path: &NativePath,
        identity: &FileIdentity,
    ) -> Result<Location> {
        require_absolute(path)?;
        require_root_identity(identity)?;
        let location = audited_write!(
            self,
            &settings_audit::LOCATIONS,
            settings_audit::locations_snapshot,
            |conn| {
                let current = load_location(conn, id).await?;
                require_active(&current, "reselected")?;
                require_revision(id, current.decision_revision, expected_revision)?;
                if !same_root(&current.identity, identity) {
                    return Err(scoped(
                        LibraryError::IdentityConflict(
                            "chosen folder is not the registered volume and root; review a remap"
                                .into(),
                        ),
                        path.clone(),
                        Some(id),
                    ));
                }
                plan_overlap(conn, Some(id), path, identity, StaleRoots::Compare).await?;
                issues::end_availability_issue(conn, id, Availability::Available).await?;
                sqlx::query(
                    "UPDATE locations SET path_key = ?1, availability = 'available', \
                 unavailable_reason = NULL, unavailable_at = NULL, \
                 decision_revision = decision_revision + 1 WHERE id = ?2",
                )
                .bind(path_key(path))
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
                load_location(conn, id).await?
            }
        );
        Ok(location)
    }

    /// Record that a location is offline, unreadable or a different identity.
    ///
    /// Assets keep last-observed metadata and decisions. A Running scan of the
    /// location records the same reason as an issue at its root scope.
    ///
    /// # Errors
    /// `InvalidInput` for an Available/Missing state, an empty reason or a retired
    /// location, which keeps the last-observed state it was retired with.
    pub async fn mark_location_unavailable(
        &self,
        id: Uuid,
        availability: Availability,
        reason: &str,
    ) -> Result<Location> {
        if !matches!(
            availability,
            Availability::Offline | Availability::Unreadable | Availability::IdentityConflict
        ) {
            return Err(LibraryError::InvalidInput(
                "location unavailability must be Offline, Unreadable or IdentityConflict".into(),
            ));
        }
        let reason = valid_reason(reason)?;
        let location = write_txn!(self, |conn| {
            let current = load_location(conn, id).await?;
            require_active(&current, "marked unavailable")?;
            set_location_unavailable(conn, id, availability, reason).await?;
            if let Some(operation) = running_operation(conn, id).await? {
                let op = load_operation_row(conn, operation).await?;
                let root = root_scope(&current.path);
                add_issue(conn, op.id, &root, reason, availability, ScanIssueKind::Note).await?;
                mark_scope_incomplete(conn, op.id, &root).await?;
            }
            load_location(conn, id).await?
        });
        Ok(location)
    }

    /// Last recorded access failure, or `None` while the location is available.
    ///
    /// # Errors
    /// `NotFound` for an unknown location.
    pub async fn location_failure(&self, id: Uuid) -> Result<Option<LocationFailure>> {
        let mut conn = self.reader().await?;
        read_location_failure(&mut conn, id).await
    }

    /// # Errors
    /// `NotFound` for an unknown location.
    pub async fn location(&self, id: Uuid) -> Result<Location> {
        let mut conn = self.reader().await?;
        load_location(&mut conn, id).await
    }

    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_locations(&self) -> Result<Vec<Location>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query("SELECT * FROM locations ORDER BY created_at, id")
            .fetch_all(&mut *conn)
            .await?;
        rows.iter().map(location_from_row).collect()
    }

    /// Every location with its last access failure, each pair read from one
    /// location row, so availability and reason never come from different states.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_locations_with_failures(
        &self,
    ) -> Result<Vec<(Location, Option<LocationFailure>)>> {
        let mut conn = self.reader().await?;
        read_locations_with_failures(&mut conn, || async {}).await
    }
}

// Locations with their failures, both read from the same row. `between` runs after
// the rows are read; production passes a no-op.
async fn read_locations_with_failures<F, Fut>(
    conn: &mut SqliteConnection,
    mut between: F,
) -> Result<Vec<(Location, Option<LocationFailure>)>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let rows = sqlx::query("SELECT * FROM locations ORDER BY created_at, id")
        .fetch_all(&mut *conn)
        .await?;
    let mut states = Vec::with_capacity(rows.len());
    for row in &rows {
        between().await;
        states.push((location_from_row(row)?, location_failure_from_row(row)?));
    }
    Ok(states)
}

async fn read_location_failure(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<Option<LocationFailure>> {
    let row = sqlx::query("SELECT * FROM locations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("location {id}")))?;
    location_failure_from_row(&row)
}

fn location_failure_from_row(row: &SqliteRow) -> Result<Option<LocationFailure>> {
    let availability: Availability = from_text(&row.try_get::<String, _>("availability")?)?;
    let reason: Option<String> = row.try_get("unavailable_reason")?;
    let recorded_at: Option<String> = row.try_get("unavailable_at")?;
    Ok(match (availability, reason, recorded_at) {
        (Availability::Available, _, _) | (_, None, _) | (_, _, None) => None,
        (availability, Some(reason), Some(recorded_at)) => {
            Some(LocationFailure { availability, reason, recorded_at })
        }
    })
}

// ---------------------------------------------------------------------------
// Scans
// ---------------------------------------------------------------------------

impl Catalog {
    /// Record a Running scan of the location (or a relative subtree).
    ///
    /// # Errors
    /// `InvalidInput` for an escaping scope, a retired location or when a scan is
    /// already running.
    pub async fn begin_scan(
        &self,
        location_id: Uuid,
        scope: Option<NativePath>,
    ) -> Result<ScanOperation> {
        let id = Uuid::new_v4();
        let operation = write_txn!(self, |conn| {
            let location = load_location(conn, location_id).await?;
            require_active(&location, "rescanned")?;
            let scope = scope.unwrap_or_else(|| root_scope(&location.path));
            scope
                .relative_path()
                .map_err(|error| scoped(error, scope.clone(), Some(location_id)))?;
            if running_operation(conn, location_id).await?.is_some() {
                return Err(LibraryError::InvalidInput(
                    "a scan is already running for this location".into(),
                ));
            }
            insert_operation(conn, id, &location, &scope).await?;
            load_operation(conn, id).await?
        });
        Ok(operation)
    }

    /// Record a Running scan that also rehashes every asset holding a bound digest.
    ///
    /// A scan hashes only decided, aliased and Trashed frames: stats that equal the
    /// recorded ones keep any other frame's digest, so a rewrite that restores size,
    /// mtime and file id leaves it bound to bytes that are gone. This scan hashes
    /// those frames too, and a digest that differs replaces the bound one through
    /// the usual refresh, which records the observation, links the copies that
    /// shared the old bytes and invalidates inferences made on them. Its progress
    /// counts every frame it reads. An interruption leaves the unread frames marked
    /// pending, and the next scan resumes them: a frame already verified since the
    /// run began is kept unless a scan found it Missing or Unreadable since, one
    /// verified earlier is read again, and a verification begun after a scan of the
    /// whole location ended the run reads every frame afresh. The mark lives only
    /// for this operation.
    ///
    /// The frames it will read are marked pending, and the run begun, in the
    /// transaction that follows the begin, before any file is read: a scan lost
    /// before its first batch commits still leaves them owed to the next one. A
    /// location that is not available is armed by its first readable pass instead.
    ///
    /// # Errors
    /// As [`Self::begin_scan`].
    pub async fn begin_content_verify_scan(
        &self,
        location_id: Uuid,
        scope: Option<NativePath>,
    ) -> Result<ScanOperation> {
        let operation = self.begin_scan(location_id, scope).await?;
        self.marks().entry(operation.id).or_default().verify_content = true;
        match self.arm_verify_scan(operation.id, location_id).await {
            Ok(armed) => Ok(armed),
            Err(error) => {
                let _ = self.abort_scan(operation.id, ScanState::Failed, &error.to_string()).await;
                self.end_scan_marks(operation.id);
                Err(error)
            }
        }
    }

    async fn arm_verify_scan(
        &self,
        operation_id: Uuid,
        location_id: Uuid,
    ) -> Result<ScanOperation> {
        Ok(write_txn!(self, |conn| {
            let location = load_location(conn, location_id).await?;
            if location.availability == Availability::Available {
                let op = load_operation_row(conn, operation_id).await?;
                if let Some(counts) = arm_verification(conn, &op, true).await? {
                    self.record_counts(op.id, counts);
                }
            }
            load_operation(conn, operation_id).await?
        }))
    }

    /// Let the operation's content hashing stop between files once `canceled` is
    /// set, so a cancellation does not wait for the rest of a batch to be read.
    /// The binding ends with the operation.
    pub fn watch_cancel(&self, operation_id: Uuid, canceled: Arc<AtomicBool>) {
        self.marks().entry(operation_id).or_default().canceled = Some(canceled);
    }

    fn marks(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, ScanMarks>> {
        self.content_verify.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn verifies_content(&self, operation_id: Uuid) -> bool {
        self.marks().get(&operation_id).is_some_and(|marks| marks.verify_content)
    }

    fn cancel_flag(&self, operation_id: Uuid) -> Option<Arc<AtomicBool>> {
        self.marks().get(&operation_id).and_then(|marks| marks.canceled.clone())
    }

    /// The frames the operation's progress counts. An arm or batch whose
    /// transaction rolls back leaves them as they were; the arm then runs again.
    fn record_counts(&self, operation_id: Uuid, counts: RunCounts) {
        self.marks().entry(operation_id).or_default().counts = counts;
    }

    /// shortcut: held in memory with the other scan marks, so a catalog reopened
    /// mid-scan revokes no keep and may count a return twice (never another
    /// frame's keep); persist it if a scan ever outlives its catalog.
    fn run_counts(&self, operation_id: Uuid) -> RunCounts {
        self.marks().get(&operation_id).map(|marks| marks.counts.clone()).unwrap_or_default()
    }

    /// The operation reached a terminal state: its marks end.
    fn end_scan_marks(&self, operation_id: Uuid) {
        self.marks().remove(&operation_id);
    }

    /// Record a new scan of a failed scope; uncertain scopes never imply Missing.
    /// The root is a valid scope: a full scan a restart stopped retries it whole
    /// (spec 063 FR-039).
    ///
    /// # Errors
    /// As [`Self::begin_scan`]: `InvalidInput` for an escaping path or a running scan.
    pub async fn retry_scope(&self, location_id: Uuid, scope: NativePath) -> Result<ScanOperation> {
        self.begin_scan(location_id, Some(scope)).await
    }

    /// Persist one progressive scan batch and regroup the touched assets.
    ///
    /// `root_identity` is observed immediately before this call; it is compared in
    /// the transaction with the location record and the scan's begin snapshot, and
    /// never written back. A mismatch commits only the downgrade (incomplete scope,
    /// issue, location availability) and refuses the batch.
    ///
    /// # Errors
    /// `IdentityConflict`/`SourceUnavailable` with location context on a root mismatch;
    /// `InvalidInput` for files outside the operation scope or invalid issues.
    pub async fn apply_scan_batch<G>(
        &self,
        operation_id: Uuid,
        root_identity: &FileIdentity,
        batch: &ScanBatch,
        mut grouping: G,
    ) -> Result<ScanOperation>
    where
        G: Grouping,
    {
        let files: Vec<&ScanFile> = batch.files.iter().collect();
        let issues: Vec<&ScanIssue> = batch.issues.iter().collect();
        let digests = self.decided_digests(operation_id, &files).await?;
        let mut writer = self.writer().await?;
        let mut txn = writer.begin_with("BEGIN IMMEDIATE").await?;
        let op = load_operation_row(&mut txn, operation_id).await?;
        require_running(&op)?;
        let location = load_location(&mut txn, op.location_id).await?;
        if let Err(error) = verify_root(&location, &op, root_identity) {
            downgrade(&mut txn, &op, &location, &error).await?;
            txn.commit().await?;
            drop(writer);
            return Err(scoped(error, location.path, Some(location.id)));
        }
        let mut counts = match arm_verification(&mut txn, &op, self.verifies_content(op.id)).await?
        {
            Some(armed) => armed,
            None => self.run_counts(op.id),
        };
        let changed =
            observe_batch(&mut txn, &op, &location, &files, &issues, &digests, &mut counts).await?;
        let recorded = load_operation_row(&mut txn, op.id).await?.progress;
        record_progress(&mut txn, op.id, &walked_progress(&recorded, &batch.progress)).await?;
        regroup(&mut txn, &changed.regroup, &changed.before, &mut grouping, Cause::Scan(op.id))
            .await?;
        invalidate_inferences(&mut txn, &changed.evidence).await?;
        mark_location_observed(&mut txn, location.id).await?;
        let status = load_operation(&mut txn, op.id).await?;
        txn.commit().await?;
        drop(writer);
        self.record_counts(op.id, counts);
        Ok(status)
    }

    /// Persist the terminal observation and reconcile provable absence.
    ///
    /// `root_check` revalidates the root inside this transaction. Missing is recorded
    /// only for Completed/Partial observations whose identity was verified for every
    /// batch, under a complete scope and outside every incomplete or issue scope.
    /// Files and issues this operation's batches already applied are not read,
    /// hashed or recorded again; the batch proof stands for this scan.
    ///
    /// # Errors
    /// Root mismatch errors after committing the downgrade; `InvalidInput` for a
    /// Running observation or another location's observation.
    pub async fn finish_scan<R, G>(
        &self,
        operation_id: Uuid,
        observation: &ScanObservation,
        mut root_check: R,
        mut grouping: G,
    ) -> Result<ScanOperation>
    where
        R: FnMut(&Location) -> Result<FileIdentity>,
        G: Grouping,
    {
        if observation.state == ScanState::Running {
            return Err(LibraryError::InvalidInput("final observation must be terminal".into()));
        }
        let pending = self.unapplied(operation_id, observation).await?;
        let digests = self.decided_digests(operation_id, &pending.files).await?;
        let mut writer = self.writer().await?;
        let mut txn = writer.begin_with("BEGIN IMMEDIATE").await?;
        let op = load_operation_row(&mut txn, operation_id).await?;
        require_running(&op)?;
        if observation.location_id != op.location_id {
            return Err(LibraryError::InvalidInput(
                "observation belongs to another location".into(),
            ));
        }
        let location = load_location(&mut txn, op.location_id).await?;
        let verified = root_check(&location).and_then(|current| {
            verify_root(&location, &op, &current)?;
            verify_root(&location, &op, &observation.root_identity)?;
            Ok(root_proven(&location.identity, &current)
                && root_proven(&location.identity, &observation.root_identity))
        });
        let outcome = match verified {
            Ok(proven) => {
                let finish = FinishInput {
                    observation,
                    pending: &pending,
                    digests: &digests,
                    verify_content: self.verifies_content(op.id),
                    counts: self.run_counts(op.id),
                    proven,
                };
                finish_verified(&mut txn, &op, &location, finish, &mut grouping).await?;
                Ok(())
            }
            Err(error) => {
                downgrade(&mut txn, &op, &location, &error).await?;
                finish_unverified(&mut txn, &op, observation, &self.run_counts(op.id)).await?;
                Err(scoped(error, location.path.clone(), Some(location.id)))
            }
        };
        let status = load_operation(&mut txn, op.id).await?;
        txn.commit().await?;
        drop(writer);
        self.end_scan_marks(op.id);
        outcome.map(|()| status)
    }

    /// Terminate a Running scan as Failed or Canceled with a durable reason.
    ///
    /// The reason is recorded on the operation scope only; the location and its
    /// assets keep their state. A Failed scope on an available location reads as
    /// Unreadable, a known location failure (Offline, `IdentityConflict`) is kept,
    /// and a cancellation makes no availability claim about its scope.
    ///
    /// # Errors
    /// `InvalidInput` for another state, an empty reason or a finished scan.
    pub async fn abort_scan(
        &self,
        operation_id: Uuid,
        state: ScanState,
        reason: &str,
    ) -> Result<ScanOperation> {
        if !matches!(state, ScanState::Failed | ScanState::Canceled) {
            return Err(LibraryError::InvalidInput(
                "abort state must be Failed or Canceled".into(),
            ));
        }
        let reason = valid_reason(reason)?;
        let counts = self.run_counts(operation_id);
        let operation = write_txn!(self, |conn| {
            let op = load_operation_row(conn, operation_id).await?;
            require_running(&op)?;
            let location = load_location(conn, op.location_id).await?;
            let availability = match (state, location.availability) {
                (ScanState::Failed, Availability::Available) => Availability::Unreadable,
                (_, availability) => availability,
            };
            add_issue(conn, op.id, &op.scope, reason, availability, ScanIssueKind::Note).await?;
            let mut incomplete = op.incomplete.clone();
            push_unique(&mut incomplete, op.scope.clone());
            let progress = uncount_departed(conn, &counts, op.progress.clone()).await?;
            finalize_operation(conn, op.id, state, &progress, &[], &incomplete).await?;
            load_operation(conn, op.id).await?
        });
        self.end_scan_marks(operation_id);
        Ok(operation)
    }

    /// # Errors
    /// `NotFound` for an unknown operation.
    pub async fn scan_status(&self, operation_id: Uuid) -> Result<ScanOperation> {
        let mut conn = self.reader().await?;
        read_operation(&mut conn, operation_id, || async {}).await
    }

    /// Durable Activity operations, newest first, including interrupted scans.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_operations(
        &self,
        location_id: Option<Uuid>,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ScanOperation>> {
        let mut conn = self.reader().await?;
        read_operations(&mut conn, location_id, offset, limit, || async {}).await
    }

    /// Hash reviewed frames of a batch off the writer lock, bound to their observation,
    /// plus Unreviewed copies whose recorded digest carries a decided copy's decision
    /// in another location (D16): their bytes decide whether that decision applies.
    /// A file at a Trashed frame's recorded path is hashed too: only its digest can
    /// return the frame (LIB-FR-18).
    ///
    /// The reviewed asset is found exactly as the transaction will find it, including
    /// a single case/normalization variant on insensitive volumes; the live observed
    /// path is hashed. Ambiguous variants are refused in the transaction instead.
    /// A rehash the location's unfinished run already completed is kept while the
    /// observation is unchanged, so a resumed scan hashes only the remaining files
    /// (LIB-FR-19).
    async fn decided_digests(&self, operation_id: Uuid, files: &[&ScanFile]) -> Result<DigestMap> {
        let mut conn = self.reader().await?;
        let op = load_operation_row(&mut conn, operation_id).await?;
        let location = load_location(&mut conn, op.location_id).await?;
        let run = rehash_run(&mut conn, &op).await?;
        let verify = self.verifies_content(operation_id);
        let mut work = Vec::new();
        for file in files.iter().copied() {
            let matched =
                find_asset(&mut conn, &location, &file.relative_path, &file.fingerprint, op.id)
                    .await?;
            let AssetMatch::Existing(asset) = &matched else {
                continue;
            };
            // Another volume is a recorded issue of the observation, not a read.
            if !same_volume(&file.fingerprint.identity.volume, &location.identity.volume) {
                continue;
            }
            let trashed = asset.availability == Availability::Trashed;
            let returning = restore_needs_read(asset);
            let rehash = !trashed
                && (asset.quality != Quality::Unreviewed
                    || asset.verification_pending
                    || (verify && asset.fingerprint.content_sha256.is_some())
                    || aliased_copy(&mut conn, asset).await?);
            if trashed
                || returning
                || (rehash && !(rehash_kept(asset, run) && unchanged_observation(asset, file)))
            {
                let key = path_key(&file.relative_path);
                work.push((key, file.relative_path.clone(), file.fingerprint.clone()));
            }
        }
        drop(conn);
        if work.is_empty() {
            return Ok(HashMap::new());
        }
        let root = SourceRoot::new(location)?;
        let canceled = self.cancel_flag(operation_id);
        blocking(move || {
            let mut digests = HashMap::with_capacity(work.len());
            for (key, relative, fingerprint) in work {
                // Between files: the rest of a batch on a slow share is not read for a
                // scan that was canceled. A file left unread records no digest, as an
                // unreadable one does.
                if canceled.as_ref().is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                    break;
                }
                let digest = relative
                    .relative_path()
                    .and_then(|relative| hash_observed(&root, &relative, &fingerprint));
                digests.insert(key, digest);
            }
            Ok(digests)
        })
        .await
    }

    /// The part of a terminal observation this operation's batches have not
    /// applied. A file is applied when its asset holds this operation's observation
    /// with the same fingerprint, format and metadata, or when the operation already
    /// recorded an issue at its exact path; an issue is applied when the operation
    /// already recorded it.
    async fn unapplied<'a>(
        &self,
        operation_id: Uuid,
        observation: &'a ScanObservation,
    ) -> Result<Pending<'a>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(asset_sql!("WHERE a.last_operation_id = ?1"))
            .bind(operation_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
        let mut applied = HashMap::with_capacity(rows.len());
        for row in &rows {
            let asset = asset_from_row(row)?;
            applied.insert(path_key(&asset.relative_path), asset);
        }
        let recorded = sqlx::query(
            "SELECT path_key, reason, availability FROM scan_issues WHERE operation_id = ?1",
        )
        .bind(operation_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        drop(conn);
        let mut issue_paths = HashSet::with_capacity(recorded.len());
        let mut recorded_issues = HashSet::with_capacity(recorded.len());
        for row in &recorded {
            let key: Vec<u8> = row.try_get("path_key")?;
            let reason: String = row.try_get("reason")?;
            let availability: String = row.try_get("availability")?;
            recorded_issues.insert((key.clone(), reason, availability));
            issue_paths.insert(key);
        }
        let files = observation
            .files
            .iter()
            .filter(|file| {
                let key = path_key(&file.relative_path);
                let proven = applied.get(&key).is_some_and(|asset| {
                    asset.format == file.format
                        && asset.observed == file.metadata
                        && fingerprint_matches(&asset.fingerprint, &file.fingerprint)
                });
                !proven && !issue_paths.contains(&key)
            })
            .collect();
        let mut issues = Vec::new();
        for issue in &observation.issues {
            let recorded = (
                path_key(&issue.relative_path),
                issue.reason.clone(),
                to_text(&issue.availability)?,
            );
            if !recorded_issues.contains(&recorded) {
                issues.push(issue);
            }
        }
        Ok(Pending { files, issues })
    }
}

// ---------------------------------------------------------------------------
// Assets and sessions
// ---------------------------------------------------------------------------

impl Catalog {
    /// # Errors
    /// `NotFound` for an unknown asset.
    pub async fn asset(&self, id: Uuid) -> Result<Asset> {
        let mut conn = self.reader().await?;
        load_asset(&mut conn, id).await
    }

    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn location_assets(&self, location_id: Uuid) -> Result<Vec<Asset>> {
        let mut conn = self.reader().await?;
        location_assets(&mut conn, location_id).await
    }

    /// The relative path of every asset the catalog records in `location_id`,
    /// without reading their records. A Missing or Trashed record's path
    /// carries the size and modification time its file had when last
    /// observed ([`RecordedPath::vacated`]); every other record's file,
    /// Retired ones included, the catalog holds at its path. The path an
    /// archive move's record left carries them too, from the observation the
    /// move started from, until the move settles: the original stays there
    /// meanwhile, waiting to be retired.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn location_recorded_paths(&self, location_id: Uuid) -> Result<Vec<RecordedPath>> {
        let mut conn = self.reader().await?;
        let rows =
            sqlx::query(RECORDED_PATHS).bind(location_id.to_string()).fetch_all(&mut *conn).await?;
        rows.iter()
            .map(|row| {
                let path = path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?;
                let vacated = if row.try_get::<i64, _>("vacated")? == 1 {
                    let size: i64 = row.try_get("size_bytes")?;
                    let modified: String = row.try_get("modified_ns")?;
                    let corrupt = |what: &str| {
                        LibraryError::PersistenceFailure(format!("corrupt asset {what}"))
                    };
                    Some(SizeAndTime {
                        size_bytes: u64::try_from(size).map_err(|_| corrupt("size"))?,
                        modified_ns: modified.parse().map_err(|_| corrupt("modification time"))?,
                    })
                } else {
                    None
                };
                Ok(RecordedPath { path, vacated })
            })
            .collect()
    }

    /// Sessions in list order (see [`SessionQuery`]): without a filter each
    /// summary covers the session's live frames, under [`SessionFilter::Trashed`]
    /// its Trashed frames alone.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_sessions(&self, query: &SessionQuery) -> Result<Vec<SessionSummary>> {
        let mut conn = self.reader().await?;
        read_session_page(&mut conn, query, || async {}).await
    }

    /// [`Self::list_sessions`] for the Sessions page. Under
    /// [`SessionFilter::NeedsCalibration`] the drifted pins of the sessions
    /// that filter would list in `query`'s scope are hashed first, as for the
    /// queue and its count, so the rows and the count agree whichever loads
    /// first (LIB-AC-33). Other filters read no calibration and hash nothing.
    /// `probe` revalidates the live root around each read.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_sessions_hashed<P: SourceProbe>(
        &self,
        query: &SessionQuery,
        probe: P,
    ) -> Result<Vec<SessionSummary>> {
        if query.filter == Some(SessionFilter::NeedsCalibration) {
            self.hash_listed_drift(query.include_superseded, query.location_id, probe).await?;
        }
        self.list_sessions(query).await
    }

    /// The ids of the sessions [`Self::list_sessions`] returns for `query`, in
    /// the same order, without reading their frames.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_session_ids(&self, query: &SessionQuery) -> Result<Vec<Uuid>> {
        let mut conn = self.reader().await?;
        read_session_ids(&mut conn, query, || async {}).await
    }

    /// One session over its live frames: a Trashed frame is in none of its
    /// assets, members or counts (LIB-FR-18).
    ///
    /// # Errors
    /// `NotFound` for an unknown session.
    pub async fn session(&self, id: Uuid) -> Result<SessionDetail> {
        let mut conn = self.reader().await?;
        read_session_detail(&mut conn, id, || async {}).await
    }

    /// # Errors
    /// `NotFound` for an unknown session.
    pub async fn associations(&self, session_id: Uuid) -> Result<Vec<Association>> {
        let mut conn = self.reader().await?;
        let mut tx = conn.begin().await?;
        load_session_row(&mut tx, session_id).await?;
        let associations = load_associations(&mut tx, session_id).await?;
        tx.commit().await?;
        Ok(associations)
    }
}

/// Which of a session's recorded members a Sessions read covers: the live ones,
/// or under the "Trashed" filter the Trashed ones alone (LIB-FR-18).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Members {
    Live,
    Trashed,
}

impl Members {
    fn of(filter: Option<SessionFilter>) -> Self {
        match filter {
            None
            | Some(
                SessionFilter::NeedsTarget
                | SessionFilter::NeedsReview
                | SessionFilter::NotInAnyProject
                | SessionFilter::NeedsCalibration
                | SessionFilter::Duplicates,
            ) => Self::Live,
            Some(SessionFilter::Trashed) => Self::Trashed,
        }
    }

    fn holds(self, copy: &impl CaptureCopy) -> bool {
        (copy.availability() == Availability::Trashed) == (self == Self::Trashed)
    }
}

/// Sessions with a member of the read's scope in a Captures location, one row
/// per distinct effective IMAGETYP of those members, newest night first.
macro_rules! sessions_in_captures {
    ($members:literal) => {
        concat!(
            "SELECT DISTINCT s.id, s.date_basis, s.capture_key, \
             json_extract(a.effective, '$.imageType') AS image_type FROM sessions s \
             JOIN session_members m ON m.session_id = s.id JOIN ",
            $members,
            " a ON a.id = m.asset_id JOIN locations l ON l.id = a.location_id \
             WHERE l.role = 'captures' AND (?1 = 1 OR s.superseded_by IS NULL) \
             AND (?2 IS NULL OR EXISTS (SELECT 1 FROM session_members n JOIN ",
            $members,
            " b ON b.id = n.asset_id WHERE n.session_id = s.id AND b.location_id = ?2)) \
             ORDER BY s.date_basis IS NULL, s.date_basis DESC, s.capture_key, s.id"
        )
    };
}

const LIVE_SESSIONS: &str = sessions_in_captures!("live_assets");
const TRASHED_SESSIONS: &str =
    sessions_in_captures!("(SELECT * FROM assets WHERE availability = 'trashed')");

/// Every session Sessions lists for this scope, in list order: light sessions of
/// Captures locations (LIB-FR-16). A session of known calibration frames (dark,
/// flat, bias) is never listed, wherever it is; one with an absent, blank or
/// unrecognised IMAGETYP is unknown evidence and stays listed. A session with no
/// member in the scope, such as one whose frames are all Trashed, is not listed.
async fn listed_sessions(
    conn: &mut SqliteConnection,
    include_superseded: bool,
    location_id: Option<Uuid>,
    members: Members,
) -> Result<Vec<Uuid>> {
    let sql = match members {
        Members::Live => LIVE_SESSIONS,
        Members::Trashed => TRASHED_SESSIONS,
    };
    let rows = sqlx::query(sql)
        .bind(i64::from(include_superseded))
        .bind(location_id.map(|id| id.to_string()))
        .fetch_all(&mut *conn)
        .await?;
    let mut listed: Vec<Uuid> = Vec::new();
    for row in &rows {
        let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        if listed.last() == Some(&id) {
            continue;
        }
        let image_type: Option<String> = row.try_get("image_type")?;
        let evidence = CaptureMetadata { image_type, ..CaptureMetadata::default() };
        if evidence.is_light() != Some(false) {
            listed.push(id);
        }
    }
    Ok(listed)
}

/// The page of listed session ids `query` selects, in list order. The caller
/// holds one read transaction across the listing and the filter reads.
/// `between` runs after the listing; production passes a no-op.
async fn session_page<F, Fut>(
    conn: &mut SqliteConnection,
    query: &SessionQuery,
    between: F,
) -> Result<Vec<Uuid>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let members = Members::of(query.filter);
    let listed =
        listed_sessions(conn, query.include_superseded, query.location_id, members).await?;
    between().await;
    let listed = session_filters::retain(conn, query.filter, listed).await?;
    let limit = if query.limit == 0 { MAX_PAGE } else { query.limit.min(MAX_PAGE) };
    Ok(listed
        .into_iter()
        .skip(usize::try_from(query.offset).unwrap_or(usize::MAX))
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .collect())
}

// ---------------------------------------------------------------------------
// Metadata corrections
// ---------------------------------------------------------------------------

impl Catalog {
    /// Validate and durably record a correction plan with its proposed regroup.
    ///
    /// The proposal is computed against current evidence in a rolled-back
    /// transaction; only the plan record is committed. Source files are untouched.
    ///
    /// # Errors
    /// `Conflict` for a stale expected revision/fingerprint; `InvalidInput` for an
    /// unknown field, wrong value type or an invalid grouping result.
    pub async fn preview_correction<G>(
        &self,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        grouping: G,
    ) -> Result<CorrectionPreview>
    where
        G: Grouping,
    {
        self.preview_correction_as(None, expected, corrections, grouping).await
    }

    /// [`Self::preview_correction`] in import `owner`'s worker transaction.
    ///
    /// # Errors
    /// As for [`Self::preview_correction`].
    pub async fn preview_correction_as<G>(
        &self,
        owner: Option<Uuid>,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        mut grouping: G,
    ) -> Result<CorrectionPreview>
    where
        G: Grouping,
    {
        validate_correction_request(expected, corrections)?;
        let proposal = {
            let mut writer = self.writer().await?;
            let mut txn = writer.begin_with("BEGIN IMMEDIATE").await?;
            if let Some(op) = owner {
                import::own(&mut txn, op).await?;
            }
            let proposal = correct_in_txn(
                &mut txn,
                expected,
                corrections,
                &BTreeMap::new(),
                &mut grouping,
                Uuid::new_v4(),
            )
            .await?;
            txn.rollback().await?;
            drop(writer);
            proposal
        };
        let preview = CorrectionPreview {
            id: Uuid::new_v4(),
            expected: expected.to_vec(),
            corrections: corrections.to_vec(),
            proposal,
            confirmed_correction: None,
            created_at: now()?,
        };
        write_txn!(self, |conn| {
            sqlx::query(
                "INSERT INTO correction_previews (id, expected, corrections, proposal, state, \
                 created_at) VALUES (?1, ?2, ?3, ?4, 'pending', ?5)",
            )
            .bind(preview.id.to_string())
            .bind(to_json(&preview.expected)?)
            .bind(to_json(&preview.corrections)?)
            .bind(to_json(&preview.proposal)?)
            .bind(&preview.created_at)
            .execute(&mut *conn)
            .await?;
        });
        Ok(preview)
    }

    /// # Errors
    /// `NotFound` for an unknown preview.
    pub async fn correction_preview(&self, id: Uuid) -> Result<CorrectionPreview> {
        let mut conn = self.reader().await?;
        load_preview(&mut conn, id).await
    }

    /// Confirm a pending preview: the supplied expectations must equal the reviewed
    /// ones, then corrections, regroup and lineage commit in one transaction.
    ///
    /// # Errors
    /// `Conflict` for stale assets; `InvalidInput` when the preview was already
    /// confirmed or the expectations differ from the reviewed plan.
    pub async fn confirm_correction<G>(
        &self,
        preview_id: Uuid,
        expected: &[ExpectedAsset],
        grouping: G,
    ) -> Result<CorrectionOutcome>
    where
        G: Grouping,
    {
        self.confirm_correction_as(None, preview_id, expected, grouping).await
    }

    /// [`Self::confirm_correction`] in import `owner`'s worker transaction
    /// ([`import::own`]): the review's own frame types reach the sessions
    /// that import holds.
    ///
    /// # Errors
    /// As for [`Self::confirm_correction`].
    pub async fn confirm_correction_as<G>(
        &self,
        owner: Option<Uuid>,
        preview_id: Uuid,
        expected: &[ExpectedAsset],
        mut grouping: G,
    ) -> Result<CorrectionOutcome>
    where
        G: Grouping,
    {
        let correction_id = Uuid::new_v4();
        let outcome = write_txn!(self, |conn| {
            if let Some(op) = owner {
                import::own(conn, op).await?;
            }
            let preview = load_preview(conn, preview_id).await?;
            if preview.confirmed_correction.is_some() {
                return Err(LibraryError::InvalidInput(
                    "correction preview already confirmed".into(),
                ));
            }
            if !same_expectations(&preview.expected, expected) {
                return Err(LibraryError::InvalidInput(
                    "confirmation expectations differ from the reviewed preview".into(),
                ));
            }
            let revisions = project_revisions(conn).await?;
            let outcome = correct_in_txn(
                conn,
                expected,
                &preview.corrections,
                &BTreeMap::new(),
                &mut grouping,
                correction_id,
            )
            .await?;
            if let Some(project) = changed_project(
                &preview.proposal.project_consequences,
                &outcome.project_consequences,
            ) {
                // The revision before the refused carry, not the one it bumped.
                let current = revisions.get(&project).copied().unwrap_or_default();
                return Err(LibraryError::Conflict {
                    id: project,
                    current,
                    successors: Vec::new(),
                });
            }
            sqlx::query(
                "UPDATE correction_previews SET state = 'confirmed', correction_id = ?1, \
                 confirmed_at = ?2 WHERE id = ?3 AND state = 'pending'",
            )
            .bind(correction_id.to_string())
            .bind(now()?)
            .bind(preview_id.to_string())
            .execute(&mut *conn)
            .await?;
            outcome
        });
        Ok(outcome)
    }

    /// Apply catalog corrections and the supplied pure grouping in one transaction.
    ///
    /// Every expected asset is compared with its current decision revision and
    /// observation fingerprint; any mismatch refuses the whole batch. Original
    /// observed evidence and fixed asset ids are preserved; regroup lineage is stored.
    ///
    /// # Errors
    /// `Conflict` for stale input; `InvalidInput` for an invalid correction or grouping.
    pub async fn apply_correction_and_regroup<G>(
        &self,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        mut grouping: G,
    ) -> Result<CorrectionOutcome>
    where
        G: Grouping,
    {
        validate_correction_request(expected, corrections)?;
        let correction_id = Uuid::new_v4();
        let outcome = write_txn!(self, |conn| {
            correct_in_txn(
                conn,
                expected,
                corrections,
                &BTreeMap::new(),
                &mut grouping,
                correction_id,
            )
            .await?
        });
        Ok(outcome)
    }

    /// Record the user's explicit accept of measured frame types (spec 053
    /// FR-007, FR-010): `corrections` are applied and regrouped in one
    /// transaction like [`Self::apply_correction_and_regroup`], each recorded
    /// with source `heuristic_suggestion` and the confidence `confidence` holds
    /// for its frame.
    ///
    /// A regroup that would replace a session an open Project holds is refused
    /// with `InvalidInput` and nothing changes: that consequence is reviewed in
    /// the correction preview, not accepted in passing. A closing, closed or
    /// archived Project keeps its session and does not block.
    ///
    /// `session_id` is the session the user reviewed: it must still be current
    /// and still hold every corrected frame when the write runs.
    ///
    /// # Errors
    /// `Conflict` for stale input, a superseded `session_id` (with its
    /// successors) or a frame no longer in it; `InvalidInput` for an invalid
    /// correction, a frame without a confidence, or the Project consequence
    /// above.
    pub async fn apply_suggested_corrections<G>(
        &self,
        session_id: Uuid,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        confidence: &BTreeMap<Uuid, f64>,
        mut grouping: G,
    ) -> Result<CorrectionOutcome>
    where
        G: Grouping,
    {
        validate_correction_request(expected, corrections)?;
        if let Some(missing) =
            corrections.iter().find(|item| !confidence.contains_key(&item.asset_id))
        {
            return Err(LibraryError::invalid_field(
                "confidence",
                format!("no confidence for asset {}", missing.asset_id),
            ));
        }
        let correction_id = Uuid::new_v4();
        let outcome = write_txn!(self, |conn| {
            let row = load_session_row(conn, session_id).await?;
            if let Some(lineage) = row.superseded_by {
                return Err(LibraryError::Conflict {
                    id: session_id,
                    current: row.session.grouping_revision,
                    successors: lineage_successors(conn, lineage).await?,
                });
            }
            let members: BTreeSet<Uuid> = current_member_assets(conn, session_id)
                .await?
                .into_iter()
                .map(|asset| asset.id)
                .collect();
            if corrections.iter().any(|item| !members.contains(&item.asset_id)) {
                return Err(conflict(session_id, row.session.decision_revision));
            }
            let outcome = correct_in_txn(
                conn,
                expected,
                corrections,
                confidence,
                &mut grouping,
                correction_id,
            )
            .await?;
            if outcome
                .project_consequences
                .iter()
                .any(|consequence| consequence.outcome != ProjectOutcome::Kept)
            {
                return Err(LibraryError::InvalidInput(
                    "accepting these frame types would replace a session an open Project holds; \
                     review it with Correct metadata"
                        .into(),
                ));
            }
            outcome
        });
        Ok(outcome)
    }
}

// ---------------------------------------------------------------------------
// Quality and lazy byte proof
// ---------------------------------------------------------------------------

impl Catalog {
    /// Record a library quality decision bound to the reviewed content digest.
    ///
    /// Usable/Unusable decisions hash the current source (off the writer lock, read
    /// only) after `probe` revalidates the root and proves the file still matches
    /// the recorded observation; the decision basis carries that SHA-256.
    /// Unreviewed clears the basis.
    ///
    /// # Errors
    /// `Conflict` for stale input; `InvalidInput` for a copy of a retired location,
    /// refused before its root is probed or its file hashed; source access errors
    /// with path context; and `IdentityConflict` when current bytes differ from the
    /// recorded observation.
    pub async fn set_quality<P>(
        &self,
        expected: &[ExpectedAsset],
        quality: Quality,
        probe: P,
    ) -> Result<Vec<Asset>>
    where
        P: SourceProbe,
    {
        require_unique_assets(expected)?;
        {
            let mut conn = self.reader().await?;
            for item in expected {
                require_decidable(&load_asset(&mut conn, item.asset_id).await?)?;
            }
        }
        let digests = if quality == Quality::Unreviewed {
            HashMap::new()
        } else {
            self.current_digests(expected, probe).await?
        };
        let ids: BTreeSet<Uuid> = expected.iter().map(|item| item.asset_id).collect();
        let assets = write_txn!(self, |conn| {
            let assets = check_expected_assets(conn, expected).await?;
            let decided_at = now()?;
            for asset in &assets {
                decide_quality(conn, asset, quality, digests.get(&asset.id), &decided_at).await?;
            }
            load_assets(conn, &ids).await?
        });
        Ok(assets)
    }

    /// Hash one asset's current source and bind the digest to its observation.
    /// The digest becomes the asset's durable current digest only by a
    /// compare-and-set on the identity epoch read before hashing, so a later
    /// invalidation always wins; a source that differs from its observation
    /// invalidates the identity (PIX-FR-01).
    ///
    /// # Errors
    /// Source access errors; `IdentityConflict` when bytes changed since observation.
    pub async fn verify_digest<P>(&self, asset_id: Uuid, probe: P) -> Result<DigestEvidence>
    where
        P: SourceProbe,
    {
        let (expected, read_epoch) = {
            let mut conn = self.reader().await?;
            let asset = load_asset(&mut conn, asset_id).await?;
            let epoch = measurements::identity(&mut conn, asset_id).await?.epoch;
            let expected = ExpectedAsset {
                asset_id,
                decision_revision: asset.decision_revision,
                fingerprint: asset.fingerprint,
            };
            (expected, epoch)
        };
        let digests =
            match Box::pin(self.current_digests(std::slice::from_ref(&expected), probe)).await {
                Err(error) if error.code() == LibraryErrorCode::IdentityConflict => {
                    self.invalidate_content(asset_id).await?;
                    return Err(error);
                }
                digests => digests?,
            };
        write_txn!(self, |conn| {
            let asset = load_asset(conn, asset_id).await?;
            let (sha256, hashed) = digests
                .get(&asset_id)
                .cloned()
                .ok_or_else(|| LibraryError::NoByteProof(format!("asset {asset_id}")))?;
            if !fingerprint_matches(&asset.fingerprint, &hashed) {
                // A newer write of the row since the read was itself an
                // observation and already invalidated the identity.
                return Err(conflict(asset.id, asset.decision_revision));
            }
            // A bind only by compare-and-set on the read's own epoch. A lost
            // bind writes no digest; its disagreement, when there is one, is
            // committed before the conflict is returned.
            let bound = measurements::bind_identity(conn, asset_id, read_epoch, &sha256, true)
                .await?
                .is_some();
            if bound {
                sqlx::query("UPDATE assets SET last_verified_at = ?1 WHERE id = ?2")
                    .bind(now()?)
                    .bind(asset_id.to_string())
                    .execute(&mut *conn)
                    .await?;
                let mut fingerprint = asset.fingerprint.clone();
                fingerprint.content_sha256 = Some(sha256.clone());
                Ok(DigestEvidence { sha256, fingerprint })
            } else {
                Err(conflict(asset.id, asset.decision_revision))
            }
        })
    }

    async fn current_digests<P>(
        &self,
        expected: &[ExpectedAsset],
        probe: P,
    ) -> Result<HashMap<Uuid, (String, ObservationFingerprint)>>
    where
        P: SourceProbe,
    {
        let mut conn = self.reader().await?;
        let mut work = Vec::with_capacity(expected.len());
        for item in expected {
            let asset = load_asset(&mut conn, item.asset_id).await?;
            let location = load_location(&mut conn, asset.location_id).await?;
            let relative = asset.relative_path.relative_path()?;
            work.push((asset.id, SourceRoot::new(location)?, relative, asset.fingerprint));
        }
        drop(conn);
        blocking(move || {
            verify_roots(work.iter().map(|(_, root, _, _)| root), &probe)?;
            let digests = work
                .iter()
                .map(|(id, root, relative, fingerprint)| {
                    current_digest(root, relative, fingerprint, &probe)
                        .map(|sha256| (*id, (sha256, fingerprint.clone())))
                        .map_err(|error| scoped(error, root.source(relative), Some(*id)))
                })
                .collect::<Result<HashMap<_, _>>>()?;
            verify_roots(work.iter().map(|(_, root, _, _)| root), &probe)?;
            Ok(digests)
        })
        .await
    }
}

// ---------------------------------------------------------------------------
// Targets, equipment and associations
// ---------------------------------------------------------------------------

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
        mut grouping: G,
    ) -> Result<Option<SessionLineage>> {
        let lineage = write_txn!(self, |conn| {
            if load_session_row(conn, session_id).await?.superseded_by.is_some() {
                None
            } else {
                // shortcut: recorded as a correction with its own id; give the
                // rig regroup its own lineage cause when the schema next changes.
                let cause = Cause::Correction(Uuid::new_v4());
                regroup_sessions(
                    conn,
                    &BTreeSet::from([session_id]),
                    &BTreeSet::new(),
                    &BTreeMap::new(),
                    &mut grouping,
                    cause,
                )
                .await?
                .map(|regrouped| regrouped.lineage)
            }
        });
        Ok(lineage)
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
        let confirmed = write_txn!(self, |conn| {
            require_subject(conn, kind, subject).await?;
            let sessions = check_expected_sessions(conn, expected).await?;
            for session in expected {
                import::guard_session_write(conn, session.session_id, write).await?;
            }
            let updated_at = now()?;
            let mut confirmed = Vec::with_capacity(sessions.len());
            for session in &sessions {
                confirmed.push(confirm_one(conn, session, kind, subject, &updated_at).await?);
            }
            confirmed
        });
        Ok(confirmed)
    }
}

// ---------------------------------------------------------------------------
// Coverage
// ---------------------------------------------------------------------------

impl Catalog {
    /// Target coverage from recorded observations and library decisions.
    ///
    /// Counts the current sessions whose Target is this one: a user
    /// confirmation or the one current Target holding every light's pointing
    /// ([`admission::current_target_association`]). Values are the
    /// last recorded evidence; offline contributions keep their last observation.
    /// Usable exposure counts each decision as of its last completed verification
    /// and is labelled with the oldest one it relies on (D19). Reading coverage
    /// reads no source and starts no rehash.
    ///
    /// # Errors
    /// `NotFound` for an unknown target.
    pub async fn target_coverage(&self, target_id: Uuid) -> Result<TargetCoverage> {
        let mut conn = self.reader().await?;
        read_target_coverage(&mut conn, target_id, || async {}).await
    }
}

// A target's coverage from one snapshot: the target, its sessions, their
// members and quality evidence are read in one transaction, which ends before
// the totals are computed, so a session that switches Target or a decision made
// mid-read cannot count toward a total that never existed. `between` runs after
// the sessions are selected; production passes a no-op.
async fn read_target_coverage<F, Fut>(
    conn: &mut SqliteConnection,
    target_id: Uuid,
    between: F,
) -> Result<TargetCoverage>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    load_target(&mut tx, target_id).await?;
    let targets = admission::CurrentTargets::read(&mut tx).await?;
    let resolved = admission::current_session_targets(&mut tx, &targets).await?;
    let rows = sqlx::query(
        "SELECT s.id, s.date_basis FROM sessions s WHERE s.superseded_by IS NULL \
         ORDER BY s.date_basis, s.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    between().await;
    let mut counted = Vec::new();
    let mut sessions = Vec::new();
    for row in &rows {
        if resolved.get(&parse_uuid(&row.try_get::<String, _>("id")?)?) != Some(&target_id) {
            continue;
        }
        let session_id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        let date_basis: Option<String> = row.try_get("date_basis")?;
        sessions.push(session_id);
        // Retired copies stay as history and count toward no total.
        for asset in current_member_assets(&mut tx, session_id).await? {
            if asset.availability != Availability::Retired {
                counted.push((date_basis.clone(), session_id, asset));
            }
        }
    }
    let placement: HashMap<Uuid, (Option<String>, Uuid)> =
        counted.iter().map(|(date, session, asset)| (asset.id, (date.clone(), *session))).collect();
    let assets: Vec<Asset> = counted.into_iter().map(|(_, _, asset)| asset).collect();
    let view = CaptureView::read(&mut tx, &sessions, &assets).await?;
    tx.commit().await?;
    let mut locations = BTreeSet::new();
    let mut by_session: BTreeMap<(Option<String>, Uuid), Vec<CountedCapture>> = BTreeMap::new();
    for (key, present) in view.group(&assets) {
        locations.extend(present.iter().map(|asset| asset.location_id));
        // Each logical capture counts once, on an available copy when there is one.
        let Some(primary) = present.iter().min_by_key(|asset| {
            (asset.availability != Availability::Available, asset.location_id, asset.id)
        }) else {
            continue;
        };
        let place = placement[&primary.id].clone();
        let quality = view.quality(&key);
        let verified_at =
            if quality == ApplicableQuality::Usable { view.verified_at(&key) } else { None };
        by_session.entry(place).or_default().push(CountedCapture {
            asset: (*primary).clone(),
            quality,
            verified_at,
        });
    }
    let mut contributions = Vec::new();
    for ((date_basis, session_id), entries) in &by_session {
        contributions.extend(contributions_for(
            *session_id,
            date_basis.as_ref(),
            entries,
            &view.candidates,
        ));
    }
    let provisional = locations.iter().any(|id| view.location_provisional(*id))
        || assets.iter().any(|asset| view.candidates.contains(&asset.id));
    let last_verified_at = oldest(contributions.iter().filter_map(|c| c.last_verified_at.as_ref()));
    Ok(TargetCoverage {
        target_id,
        covered_location_ids: locations.into_iter().collect(),
        provisional,
        last_verified_at,
        contributions,
    })
}

impl Catalog {
    /// Record the scan's duplicate-candidate verification work: the unhashed
    /// cross-location duplicate candidates involving the operation's location that
    /// are readable now. Their count goes into the scan's progress. Each
    /// unambiguous candidate pair (exactly one partner per other location on both
    /// sides) is recorded as one logical capture, so differing digests make it a
    /// pair of conflicting copies rather than two captures (D16).
    ///
    /// # Errors
    /// `InvalidInput` when the scan is not running; `PersistenceFailure` otherwise.
    pub async fn duplicate_verification_work(&self, operation_id: Uuid) -> Result<Vec<Uuid>> {
        let work = write_txn!(self, |conn| {
            let op = load_operation_row(conn, operation_id).await?;
            require_running(&op)?;
            let matches = matches_of_location(conn, op.location_id).await?;
            let mut ids = BTreeSet::new();
            for found in matches.iter().filter(|found| found.candidate) {
                ids.extend([found.id, found.partner]);
            }
            for (left, right) in unambiguous_candidates(&matches, op.location_id) {
                record_copy_link(conn, left, right, "candidate").await?;
            }
            let mut work = Vec::new();
            for id in ids {
                let asset = load_asset(conn, id).await?;
                if asset.fingerprint.content_sha256.is_none()
                    && asset.availability == Availability::Available
                {
                    work.push(id);
                }
            }
            let mut progress = op.progress.clone();
            progress.duplicate_candidates = u64::try_from(work.len()).unwrap_or(u64::MAX);
            progress.duplicates_verified = 0;
            record_progress(conn, op.id, &progress).await?;
            work
        });
        Ok(work)
    }

    /// Hash these duplicate candidates read-only and off the writer lock, stopping
    /// before the next file once `canceled` is set. Each digest is then bound to the
    /// exact observation it was taken from (CAS) and counted in the scan's progress,
    /// so completed work survives a later cancel or crash. A copy that cannot be
    /// read stays a candidate and keeps its totals provisional.
    ///
    /// # Errors
    /// `InvalidInput` when the scan is not running; `PersistenceFailure` otherwise.
    pub async fn verify_duplicate_candidates<P: SourceProbe>(
        &self,
        operation_id: Uuid,
        assets: &[Uuid],
        probe: P,
        canceled: Arc<AtomicBool>,
    ) -> Result<ScanOperation> {
        let (_, hashed) = self.hash_unbound(assets, probe, canceled).await?;
        let status = write_txn!(self, |conn| {
            let op = load_operation_row(conn, operation_id).await?;
            require_running(&op)?;
            let bound = bind_digests(conn, &hashed).await?;
            let mut progress = op.progress.clone();
            progress.duplicates_verified += bound;
            record_progress(conn, op.id, &progress).await?;
            load_operation(conn, op.id).await?
        });
        Ok(status)
    }

    /// Hash those of `assets` that are still unhashed and Available, read-only
    /// and off the writer lock, stopping before the next file once `canceled`
    /// is set. Returns how many it set out to hash and the digests it took,
    /// each with the observation it was taken from.
    pub(crate) async fn hash_unbound<P: SourceProbe>(
        &self,
        assets: &[Uuid],
        probe: P,
        canceled: Arc<AtomicBool>,
    ) -> Result<(usize, Vec<(Uuid, String, ObservationFingerprint)>)> {
        let mut conn = self.reader().await?;
        let mut work = Vec::with_capacity(assets.len());
        for id in assets {
            let asset = load_asset(&mut conn, *id).await?;
            if asset.fingerprint.content_sha256.is_none()
                && asset.availability == Availability::Available
            {
                let root = SourceRoot::new(load_location(&mut conn, asset.location_id).await?)?;
                work.push((
                    asset.id,
                    root,
                    asset.relative_path.relative_path()?,
                    asset.fingerprint,
                ));
            }
        }
        drop(conn);
        let attempted = work.len();
        let hashed = blocking(move || {
            let mut hashed = Vec::with_capacity(work.len());
            for (id, root, relative, fingerprint) in work {
                if canceled.load(Ordering::Acquire) {
                    break;
                }
                if root.verify(&probe).is_err() {
                    continue;
                }
                if let Ok(sha256) = current_digest(&root, &relative, &fingerprint, &probe) {
                    hashed.push((id, sha256, fingerprint));
                }
            }
            Ok(hashed)
        })
        .await?;
        Ok((attempted, hashed))
    }
}

/// Bind each digest to the exact observation it was taken from (CAS): an asset
/// hashed or changed since is left alone. Returns how many were bound.
pub(crate) async fn bind_digests(
    conn: &mut SqliteConnection,
    hashed: &[(Uuid, String, ObservationFingerprint)],
) -> Result<u64> {
    let mut bound = 0_u64;
    let verified_at = now()?;
    for (id, sha256, observed) in hashed {
        let asset = load_asset(conn, *id).await?;
        if asset.fingerprint.content_sha256.is_none()
            && fingerprint_matches(&asset.fingerprint, observed)
        {
            let mut fingerprint = asset.fingerprint.clone();
            fingerprint.content_sha256 = Some(sha256.clone());
            sqlx::query("UPDATE assets SET fingerprint = ?1, last_verified_at = ?2 WHERE id = ?3")
                .bind(to_json(&fingerprint)?)
                .bind(&verified_at)
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
            bound += 1;
        }
    }
    Ok(bound)
}

// ---------------------------------------------------------------------------
// Remap
// ---------------------------------------------------------------------------

impl Catalog {
    /// Durably review moving a location to another verified copy. Writes no images.
    ///
    /// Readable originals and candidates are hashed; an offline original uses its
    /// fingerprint-bound digest or is blocked with `NoByteProof`.
    ///
    /// # Errors
    /// `Conflict` for a stale location revision; `InvalidInput` for a relative root
    /// or a retired location.
    pub async fn review_remap<P>(
        &self,
        location_id: Uuid,
        expected_revision: Revision,
        proposed_root: &NativePath,
        proposed_identity: &FileIdentity,
        proposed_volume_kind: VolumeKind,
        probe: P,
    ) -> Result<RemapReview>
    where
        P: SourceProbe,
    {
        require_absolute(proposed_root)?;
        let (location, assets) = {
            let mut conn = self.reader().await?;
            let location = load_location(&mut conn, location_id).await?;
            require_active(&location, "remapped")?;
            require_revision(location_id, location.decision_revision, expected_revision)?;
            let assets = location_assets(&mut conn, location_id).await?;
            (location, assets)
        };
        let mut blocked = self.remap_root_blocks(&location, proposed_root, proposed_identity).await;
        let roots = RemapRoots::new(&location, proposed_root, proposed_identity)?;
        let (items, asset_blocks) =
            blocking(move || Ok(assess_remap(&roots, &assets, &probe))).await?;
        blocked.extend(asset_blocks);
        let review = RemapReview {
            id: Uuid::new_v4(),
            location_id,
            expected_revision,
            proposed_root: proposed_root.clone(),
            proposed_identity: proposed_identity.clone(),
            proposed_volume_kind,
            items,
            blocked,
        };
        write_txn!(self, |conn| insert_review(conn, &review).await?);
        Ok(review)
    }

    /// # Errors
    /// `NotFound` for an unknown review.
    pub async fn remap_review(&self, id: Uuid) -> Result<RemapReview> {
        let mut conn = self.reader().await?;
        Ok(load_review(&mut conn, id).await?.0)
    }

    /// Apply a clean review atomically: every asset is rehashed and revalidated, then
    /// the root and all fingerprints change together. Any refusal changes nothing.
    ///
    /// # Errors
    /// `NoByteProof`/`IdentityConflict` for blocked or drifted items; `Conflict` for a
    /// stale revision or changed asset set; `InvalidInput` for an applied review or a
    /// retired location.
    pub async fn apply_remap<P>(
        &self,
        review_id: Uuid,
        expected_revision: Revision,
        probe: P,
    ) -> Result<Location>
    where
        P: SourceProbe,
    {
        let (review, location, assets) = {
            let mut conn = self.reader().await?;
            let (review, state) = load_review(&mut conn, review_id).await?;
            require_reviewed(&state)?;
            let location = load_location(&mut conn, review.location_id).await?;
            require_active(&location, "remapped")?;
            let assets = location_assets(&mut conn, review.location_id).await?;
            (review, location, assets)
        };
        if !review.blocked.is_empty() {
            return Err(blocked_error(&review));
        }
        require_revision(location.id, review.expected_revision, expected_revision)?;
        require_revision(location.id, location.decision_revision, expected_revision)?;
        require_same_assets(&review, &assets)?;
        let roots = RemapRoots::new(&location, &review.proposed_root, &review.proposed_identity)?;
        let checked = review.items.clone();
        blocking(move || verify_remap(&roots, &checked, &assets, &probe)).await?;
        let new_root =
            RemapRoots::new(&location, &review.proposed_root, &review.proposed_identity)?.candidate;
        let mut attempt = 1;
        loop {
            let searched = self
                .search_stale_roots(
                    Some(location.id),
                    &review.proposed_root,
                    &review.proposed_identity,
                )
                .await?;
            let applied = audited_write!(
                self,
                &settings_audit::LOCATIONS,
                settings_audit::locations_snapshot,
                |conn| {
                    let current = load_location(conn, location.id).await?;
                    require_active(&current, "remapped")?;
                    require_revision(current.id, current.decision_revision, expected_revision)?;
                    require_reviewed(&load_review(conn, review_id).await?.1)?;
                    let assets = location_assets(conn, location.id).await?;
                    require_same_assets(&review, &assets)?;
                    if let Some(stale) = recheck_overlap(
                        conn,
                        Some(location.id),
                        &review.proposed_root,
                        &review.proposed_identity,
                        &searched,
                    )
                    .await?
                    {
                        Err(stale)
                    } else {
                        apply_remap_rows(conn, &review, &assets, &new_root).await?;
                        Ok(load_location(conn, location.id).await?)
                    }
                }
            );
            match applied {
                Ok(location) => return Ok(location),
                Err(stale) => search_again(&mut attempt, &stale)?,
            }
        }
    }

    /// Blocks on the proposed root itself: an unqualified identity, or overlap with
    /// another registered root, stale roots searched for off the writer lock.
    async fn remap_root_blocks(
        &self,
        location: &Location,
        proposed_root: &NativePath,
        proposed_identity: &FileIdentity,
    ) -> Vec<RemapBlock> {
        let (reason, error) = if let Err(error) = require_root_identity(proposed_identity) {
            (RemapBlockReason::IdentityConflict, error)
        } else if let Err(error) =
            self.search_stale_roots(Some(location.id), proposed_root, proposed_identity).await
        {
            (RemapBlockReason::Collision, error)
        } else {
            return Vec::new();
        };
        vec![RemapBlock { asset_id: None, reason, message: error.to_string() }]
    }
}

// ---------------------------------------------------------------------------
// Retire location
// ---------------------------------------------------------------------------

impl Catalog {
    /// Durably review Retire location: the location, its root and availability,
    /// its recorded copies, the current sessions holding them and the Projects
    /// and calibration records `references` read for them. Only the review is
    /// written.
    ///
    /// # Errors
    /// `InvalidInput` for a retired location; `Conflict` with the location's current
    /// revision when its copies changed after `references` were read.
    pub async fn review_retire_location(
        &self,
        location_id: Uuid,
        references: &LocationReferences,
    ) -> Result<RetireReview> {
        let read = canonical_references(references);
        let review = write_txn!(self, |conn| {
            let location = load_location(conn, location_id).await?;
            require_active(&location, "retired again")?;
            let assets = location_assets(conn, location_id).await?;
            if assets.iter().map(|asset| asset.id).collect::<BTreeSet<_>>() != read.assets {
                return Err(conflict(location.id, location.decision_revision));
            }
            let pin_kinds = pinned_calibration_kinds(conn, &read.assets).await?;
            let blocked = retire_blocks(conn, pin_kinds).await?;
            let mut projects = retire_projects(conn, &read.references).await?;
            projects.extend(blocked.iter().flat_map(|block| match block {
                RetireBlock::PinnedCalibration { projects, .. } => projects.clone(),
            }));
            projects.sort_by_key(|project| project.project_id);
            projects.dedup_by_key(|project| project.project_id);
            let project_count = projects.len();
            let review = RetireReview {
                id: Uuid::new_v4(),
                location_id,
                location_name: location.name.clone(),
                root: location.path.clone(),
                availability: location.availability,
                expected_revision: location.decision_revision,
                assets: retire_assets(&assets),
                sessions: retire_sessions(conn, location_id).await?,
                references: read.references.clone(),
                projects: projects.clone(),
                blocked,
                consulted: read.consulted,
                statement: retire_statement(&location, assets.len(), project_count),
            };
            insert_retire_review(conn, &review).await?;
            review
        });
        Ok(review)
    }

    /// # Errors
    /// `NotFound` for an unknown review.
    pub async fn retire_review(&self, id: Uuid) -> Result<RetireReview> {
        let mut conn = self.reader().await?;
        Ok(load_retire_review(&mut conn, id).await?.0)
    }

    /// Confirm a reviewed Retire location. The location becomes Retired with its
    /// last-observed state; its copies read Retired, stay as history and leave every
    /// total; its root stops counting as an overlap. Retirement is catalog-only: it
    /// reads and changes no file bytes, so no rehash applies (D19).
    ///
    /// The location is re-read in the transaction. The copies, the sessions holding
    /// them, the location's availability and `references`, read again by the
    /// caller, must still be exactly what the review named.
    ///
    /// # Errors
    /// `Conflict` naming the location for a stale revision or review or for
    /// availability that differs from the review, or naming the operation while a
    /// scan of the location is Running; `InvalidInput` for a review of another
    /// location, an applied review or a retired location.
    pub async fn retire_location(
        &self,
        review_id: Uuid,
        location_id: Uuid,
        expected_revision: Revision,
        references: &LocationReferences,
    ) -> Result<Location> {
        let read = canonical_references(references);
        let location = audited_write!(
            self,
            &settings_audit::LOCATIONS,
            settings_audit::locations_snapshot,
            |conn| {
                let (review, state) = load_retire_review(conn, review_id).await?;
                if review.location_id != location_id {
                    return Err(LibraryError::InvalidInput(format!(
                        "retire review {review_id} is for location {}",
                        review.location_id
                    )));
                }
                if state != "reviewed" {
                    return Err(LibraryError::InvalidInput(format!(
                        "retire review {review_id} was already confirmed"
                    )));
                }
                let location = load_location(conn, location_id).await?;
                require_active(&location, "retired again")?;
                require_revision(location_id, review.expected_revision, expected_revision)?;
                require_revision(location_id, location.decision_revision, expected_revision)?;
                if let Some(operation) = running_operation(conn, location_id).await? {
                    let op = load_operation_row(conn, operation).await?;
                    return Err(conflict(op.id, op.revision));
                }
                let assets = location_assets(conn, location_id).await?;
                let current_pin_kinds = pinned_calibration_kinds(conn, &read.assets).await?;
                let current_blocked = retire_blocks(conn, current_pin_kinds).await?;
                let mut current_projects = retire_projects(conn, &read.references).await?;
                current_projects.extend(current_blocked.iter().flat_map(|block| match block {
                    RetireBlock::PinnedCalibration { projects, .. } => projects.clone(),
                }));
                current_projects.sort_by_key(|project| project.project_id);
                current_projects.dedup_by_key(|project| project.project_id);
                let unchanged = retire_assets(&assets) == review.assets
                    && assets.iter().map(|asset| asset.id).collect::<BTreeSet<_>>() == read.assets
                    && retire_sessions(conn, location_id).await? == review.sessions
                    && current_blocked == review.blocked
                    && current_projects == review.projects
                    && read.references == review.references
                    && read.consulted == review.consulted
                    && location.availability == review.availability;
                if !unchanged {
                    return Err(conflict(location_id, location.decision_revision));
                }
                if !current_blocked.is_empty() {
                    return Err(LibraryError::InvalidInput(retire_block_message(&current_blocked)));
                }
                sqlx::query(
                    "UPDATE locations SET lifecycle = 'retired', \
                 decision_revision = decision_revision + 1 WHERE id = ?1",
                )
                .bind(location_id.to_string())
                .execute(&mut *conn)
                .await?;
                workflow_settings::clear_default_archive(conn, location_id).await?;
                sqlx::query(
                    "UPDATE retire_reviews SET state = 'applied', applied_at = ?1 WHERE id = ?2",
                )
                .bind(now()?)
                .bind(review_id.to_string())
                .execute(&mut *conn)
                .await?;
                load_location(conn, location_id).await?
            }
        );
        Ok(location)
    }
}

fn retire_block_message(blocked: &[RetireBlock]) -> String {
    let mut holders = BTreeSet::new();
    for block in blocked {
        let RetireBlock::PinnedCalibration { projects, .. } = block;
        for project in projects {
            holders.insert(format!("{} ({})", project.name, project.lifecycle));
        }
    }
    let suffix = if holders.is_empty() {
        String::new()
    } else {
        format!(
            "; Projects holding those sessions: {}",
            holders.into_iter().collect::<Vec<_>>().join(", ")
        )
    };
    format!(
        "cannot retire location while calibration files are pinned on {} session(s); release or reassign the pins first{suffix}",
        blocked.len()
    )
}

async fn retire_blocks(
    conn: &mut SqliteConnection,
    pin_kinds: BTreeMap<Uuid, BTreeSet<platevault_model::InputKind>>,
) -> Result<Vec<RetireBlock>> {
    let mut blocked = Vec::with_capacity(pin_kinds.len());
    for (session_id, kinds) in pin_kinds {
        let capture_key: String =
            sqlx::query_scalar("SELECT capture_key FROM sessions WHERE id = ?1")
                .bind(session_id.to_string())
                .fetch_one(&mut *conn)
                .await?;
        let projects = retire_session_projects(conn, session_id).await?;
        blocked.push(RetireBlock::PinnedCalibration {
            session_id,
            capture_key,
            kinds: kinds.into_iter().collect(),
            projects,
        });
    }
    Ok(blocked)
}

async fn retire_session_projects(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<RetirePinProject>> {
    sqlx::query(
        "SELECT p.id AS project_id, p.name, p.lifecycle FROM project_sessions ps \
         JOIN projects p ON p.id = ps.project_id WHERE ps.session_id = ?1 ORDER BY p.id",
    )
    .bind(session_id.to_string())
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|row| {
        Ok(RetirePinProject {
            project_id: parse_uuid(&row.try_get::<String, _>("project_id")?)?,
            name: row.try_get("name")?,
            lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        })
    })
    .collect()
}

async fn retire_projects(
    conn: &mut SqliteConnection,
    references: &[AssetReference],
) -> Result<Vec<RetirePinProject>> {
    let mut projects = Vec::new();
    for reference in references.iter().filter(|reference| reference.kind == ReferenceKind::Project)
    {
        let row = sqlx::query("SELECT id, name, lifecycle FROM projects WHERE id = ?1")
            .bind(reference.id.to_string())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| conflict(reference.id, reference.revision))?;
        projects.push(RetirePinProject {
            project_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
            name: row.try_get("name")?,
            lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        });
    }
    Ok(projects)
}

// ---------------------------------------------------------------------------
// Schema, settings and recovery
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn durable(options: SqliteConnectOptions) -> SqliteConnectOptions {
    options.pragma("fullfsync", "ON").pragma("checkpoint_fullfsync", "ON")
}

#[cfg(not(target_os = "macos"))]
fn durable(options: SqliteConnectOptions) -> SqliteConnectOptions {
    options
}

/// Connect the single writer and refuse it unless WAL, FULL synchronous, foreign
/// keys and (on macOS) fullfsync are in effect.
async fn connect_writer(options: &SqliteConnectOptions) -> Result<SqliteConnection> {
    let mut writer = SqliteConnection::connect_with(options).await?;
    read_settings(&mut writer).await?.require_durable()?;
    Ok(writer)
}

async fn read_settings(conn: &mut SqliteConnection) -> Result<WriterSettings> {
    let journal_mode: String =
        sqlx::query_scalar("PRAGMA journal_mode").fetch_one(&mut *conn).await?;
    let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous").fetch_one(&mut *conn).await?;
    let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys").fetch_one(&mut *conn).await?;
    let fullfsync: i64 = sqlx::query_scalar("PRAGMA fullfsync").fetch_one(&mut *conn).await?;
    let checkpoint_fullfsync: i64 =
        sqlx::query_scalar("PRAGMA checkpoint_fullfsync").fetch_one(&mut *conn).await?;
    Ok(WriterSettings {
        journal_mode: journal_mode.to_ascii_lowercase(),
        synchronous,
        foreign_keys: foreign_keys == 1,
        fullfsync: fullfsync == 1,
        checkpoint_fullfsync: checkpoint_fullfsync == 1,
    })
}

async fn install_schema(conn: &mut SqliteConnection) -> Result<()> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(&mut *conn)
    .await?;
    if !tables.is_empty() && !tables.iter().any(|name| name == "catalog_meta") {
        return Err(LibraryError::InvalidInput(
            "database is not a clean library catalog; legacy import is not supported".into(),
        ));
    }
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await?;
    // An older catalog is refused before any DDL of this version touches it,
    // and so is a nonempty one with no recorded version: it is damaged, and
    // this version's DDL would stamp it current without its columns.
    let fresh = tables.is_empty();
    if !fresh {
        let recorded: Option<i64> =
            sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
                .fetch_optional(&mut *txn)
                .await?;
        match recorded {
            None => {
                return Err(LibraryError::InvalidInput("catalog has no schema version".into()));
            }
            Some(version) if (UPGRADE_FROM..SCHEMA_VERSION).contains(&version) => {
                // One version at a time, before this version's DDL: each step
                // brings its own DDL and records the version it reached.
                for from in version..SCHEMA_VERSION {
                    upgrade_step(&mut txn, from).await?;
                }
            }
            Some(version) if version != SCHEMA_VERSION => {
                return Err(LibraryError::InvalidInput(format!(
                    "unsupported catalog schema version {version}"
                )));
            }
            Some(_) => {}
        }
    }
    settings_activity::activity_records_upgrade(&mut txn).await?;
    sqlx::raw_sql(SCHEMA).execute(&mut *txn).await?;
    if fresh {
        plan_criteria::seed_library(&mut txn, None).await?;
    }
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut *txn)
            .await?;
    if version != SCHEMA_VERSION {
        return Err(LibraryError::InvalidInput(format!(
            "unsupported catalog schema version {version}"
        )));
    }
    txn.commit().await?;
    Ok(())
}

/// Upgrade a catalog at schema version `from` to `from + 1`, in the schema
/// transaction, and record the new version. Each version has exactly one
/// step; a version with none is refused, never skipped.
/// Version 38 to 39: every correction so far was the user's own edit.
async fn upgrade_from_38(conn: &mut SqliteConnection) -> Result<()> {
    for statement in [
        "ALTER TABLE corrections ADD COLUMN source TEXT NOT NULL DEFAULT 'manual_override' \
         CHECK (source IN ('manual_override', 'heuristic_suggestion'))",
        "ALTER TABLE corrections ADD COLUMN confidence REAL CHECK (\
         (confidence IS NULL) = (source <> 'heuristic_suggestion') \
         AND (confidence IS NULL OR (confidence >= 0 AND confidence <= 1)))",
    ] {
        sqlx::query(statement).execute(&mut *conn).await?;
    }
    Ok(())
}

async fn upgrade_step(conn: &mut SqliteConnection, from: i64) -> Result<()> {
    match from {
        30 => plan_criteria::upgrade_from_30(conn).await?,
        31 => planning::upgrade_from_31(conn).await?,
        32 => project_inputs::upgrade_from_32(conn).await?,
        33 => {
            sqlx::query("ALTER TABLE associations ADD COLUMN recorded TEXT")
                .execute(&mut *conn)
                .await?;
        }
        34 => session_edit::upgrade_from_34(conn).await?,
        35 => rigs::cameras::upgrade_from_35(conn).await?,
        36 => projects::upgrade_from_36(conn).await?,
        37 => calibration::upgrade_from_37(conn).await?,
        38 => upgrade_from_38(conn).await?,
        39 => calibration::upgrade_from_39(conn).await?,
        40 => import::upgrade_from_40(conn).await?,
        41 => planning::upgrade_from_41(conn).await?,
        42 => projects::upgrade_from_42(conn).await?,
        _ => {
            return Err(LibraryError::InvalidInput(format!(
                "unsupported catalog schema version {from}"
            )));
        }
    }
    sqlx::query("UPDATE catalog_meta SET value = ?1 WHERE key = 'schema_version'")
        .bind(from + 1)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn recover_interrupted(conn: &mut SqliteConnection) -> Result<Vec<Uuid>> {
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await?;
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM scan_operations WHERE state = 'running'")
            .fetch_all(&mut *txn)
            .await?;
    for id in ids {
        let op = load_operation_row(&mut txn, parse_uuid(&id)?).await?;
        let location = load_location(&mut txn, op.location_id).await?;
        let reason = "interrupted before completion; rescan before absence reconciliation";
        add_issue(
            &mut txn,
            op.id,
            &op.scope,
            reason,
            location.availability,
            ScanIssueKind::Interrupted,
        )
        .await?;
        let mut incomplete = op.incomplete.clone();
        push_unique(&mut incomplete, op.scope.clone());
        finalize_operation(&mut txn, op.id, ScanState::Partial, &op.progress, &[], &incomplete)
            .await?;
    }
    calibration::recover_adoptions(&mut txn).await?;
    let imports = import::recover_imports(&mut txn).await?;
    txn.commit().await?;
    Ok(imports)
}

// ---------------------------------------------------------------------------
// Location helpers
// ---------------------------------------------------------------------------

fn valid_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(LibraryError::invalid_field("displayName", "display name is empty"));
    }
    Ok(name)
}

fn valid_reason(reason: &str) -> Result<&str> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(LibraryError::InvalidInput("failure reason is empty".into()));
    }
    Ok(reason)
}

/// An absolute folder path of a mounted volume. `PlateVault` mounts no share, so an
/// SMB, NFS or URL address is refused (LIB-FR-19).
fn require_absolute(path: &NativePath) -> Result<PathBuf> {
    if path.is_network_address() {
        return Err(scoped(
            LibraryError::InvalidInput(NETWORK_ADDRESS_REFUSED.into()),
            path.clone(),
            None,
        ));
    }
    let native = path.to_path_buf().map_err(|error| scoped(error, path.clone(), None))?;
    if !native.is_absolute() {
        return Err(scoped(
            LibraryError::InvalidInput("location root must be absolute".into()),
            path.clone(),
            None,
        ));
    }
    Ok(native)
}

fn require_root_identity(identity: &FileIdentity) -> Result<()> {
    identity.volume.validate()?;
    if identity.volume.file_ids_stable && identity.file_id.as_deref().is_none_or(str::is_empty) {
        return Err(LibraryError::IdentityConflict(
            "root folder identity is missing on a volume with stable file ids".into(),
        ));
    }
    Ok(())
}

fn same_volume(left: &VolumeIdentity, right: &VolumeIdentity) -> bool {
    left.filesystem == right.filesystem
        && left.stable_id.is_some()
        && left.stable_id == right.stable_id
}

/// Remount-stable identity of the same root folder.
fn same_root(registered: &FileIdentity, observed: &FileIdentity) -> bool {
    same_volume(&registered.volume, &observed.volume)
        && match (&registered.file_id, &observed.file_id) {
            (Some(registered), Some(observed)) => file_ids_match(Some(registered), Some(observed)),
            (Some(_), None) => false,
            (None, _) => !registered.volume.file_ids_stable,
        }
}

/// Byte-free folder proof needed before absence: a remount-stable root file id.
fn root_proven(registered: &FileIdentity, observed: &FileIdentity) -> bool {
    same_volume(&registered.volume, &observed.volume)
        && registered.volume.file_ids_stable
        && registered.file_id.is_some()
        && file_ids_match(registered.file_id.as_deref(), observed.file_id.as_deref())
}

fn require_revision(id: Uuid, current: Revision, expected: Revision) -> Result<()> {
    if current == expected {
        Ok(())
    } else {
        Err(conflict(id, current))
    }
}

const fn conflict(id: Uuid, current: Revision) -> LibraryError {
    LibraryError::Conflict { id, current, successors: Vec::new() }
}

fn scoped(error: LibraryError, scope: NativePath, identity: Option<Uuid>) -> LibraryError {
    if matches!(error, LibraryError::Context { .. } | LibraryError::Conflict { .. }) {
        return error;
    }
    LibraryError::Context { error: Box::new(error), scope: Some(scope), identity }
}

/// Refuse what a retired location never takes again, naming the location.
fn require_active(location: &Location, refused: &str) -> Result<()> {
    if location.lifecycle == LocationLifecycle::Active {
        return Ok(());
    }
    Err(scoped(
        LibraryError::InvalidInput(format!(
            "location {name:?} is retired and cannot be {refused}; register its folder again \
             as a new location",
            name = location.name
        )),
        location.path.clone(),
        Some(location.id),
    ))
}

/// One canonical form of references read for a location: each record names only
/// the location's assets it holds (and a View only its entries placing them),
/// sorted; records naming none are dropped.
fn canonical_references(read: &LocationReferences) -> LocationReferences {
    let mut references: Vec<AssetReference> = read
        .references
        .iter()
        .filter_map(|reference| {
            let held: BTreeSet<Uuid> =
                reference.asset_ids.iter().copied().filter(|id| read.assets.contains(id)).collect();
            (!held.is_empty()).then(|| AssetReference {
                kind: reference.kind,
                id: reference.id,
                name: reference.name.clone(),
                revision: reference.revision,
                asset_ids: held.iter().copied().collect(),
                entries: reference
                    .entries
                    .iter()
                    .filter(|entry| held.contains(&entry.asset_id))
                    .cloned()
                    .collect(),
            })
        })
        .collect();
    references.sort_by_key(|reference| (reference.kind, reference.id, reference.revision));
    references.dedup();
    let consulted: BTreeSet<ReferenceKind> = read.consulted.iter().copied().collect();
    LocationReferences {
        assets: read.assets.clone(),
        references,
        consulted: consulted.into_iter().collect(),
    }
}

fn retire_assets(assets: &[Asset]) -> Vec<RetireAsset> {
    assets
        .iter()
        .map(|asset| RetireAsset { asset_id: asset.id, relative_path: asset.relative_path.clone() })
        .collect()
}

/// Current sessions holding a location's copies, each naming those copies.
async fn retire_sessions(
    conn: &mut SqliteConnection,
    location_id: Uuid,
) -> Result<Vec<RetireSession>> {
    let rows = sqlx::query(
        "SELECT a.id AS asset_id, s.id AS session_id, s.grouping_revision FROM assets a \
         JOIN sessions s ON s.id = a.session_id WHERE a.location_id = ?1 \
         AND s.superseded_by IS NULL ORDER BY s.id, a.id",
    )
    .bind(location_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut sessions: Vec<RetireSession> = Vec::new();
    for row in &rows {
        let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let asset_id = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
        match sessions.last_mut() {
            Some(last) if last.session_id == session_id => last.asset_ids.push(asset_id),
            _ => sessions.push(RetireSession {
                session_id,
                grouping_revision: revision(row.try_get("grouping_revision")?)?,
                asset_ids: vec![asset_id],
            }),
        }
    }
    Ok(sessions)
}

fn retire_statement(location: &Location, copies: usize, references: usize) -> String {
    format!(
        "Retiring {name:?} at {root} deletes, moves or modifies no file. Its {copies} recorded \
         copies will read Retired and stay as history, leave captured, usable and Unreviewed \
         totals and Project progress, and stay named unresolved in the {references} Projects \
         and calibration records that hold them. Its folder can then be registered again as \
         a new location; no decision transfers to it.",
        name = location.name,
        root = location.path.display(),
    )
}

async fn insert_retire_review(conn: &mut SqliteConnection, review: &RetireReview) -> Result<()> {
    sqlx::query(
        "INSERT INTO retire_reviews (id, location_id, expected_revision, review, state, \
         created_at) VALUES (?1, ?2, ?3, ?4, 'reviewed', ?5)",
    )
    .bind(review.id.to_string())
    .bind(review.location_id.to_string())
    .bind(db_revision(review.expected_revision)?)
    .bind(to_json(review)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn load_retire_review(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<(RetireReview, String)> {
    let row = sqlx::query("SELECT review, state FROM retire_reviews WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("retire review {id}")))?;
    Ok((from_json(&row.try_get::<String, _>("review")?)?, row.try_get("state")?))
}

/// How a registered root that no longer resolves is treated by an overlap check.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StaleRoots {
    /// Reselecting a location: `same_root` already proved the candidate is that
    /// location's recorded folder, so a stale sibling is compared on what the
    /// catalog recorded instead of blocking the recovery.
    Compare,
    /// Registration and remap: a stale root may sit at a new path below the
    /// candidate, so beyond that comparison it is collected for a search of the
    /// candidate's folders for its recorded folder identity. Without a stable folder
    /// identity the change is refused, naming the root and the way out.
    Search,
}

/// Limits of one search of a candidate's folders for stale registered roots. A
/// search that reaches either is incomplete, and the change is refused.
#[derive(Clone, Copy)]
#[cfg_attr(not(unix), allow(dead_code))]
struct SearchBounds {
    folders: usize,
    time: Duration,
}

const STALE_ROOT_SEARCH: SearchBounds =
    SearchBounds { folders: 100_000, time: Duration::from_secs(10) };

/// Searches made for one change before stale roots that keep changing under it are
/// refused with a `Conflict`, to be retried.
const STALE_ROOT_SEARCH_ATTEMPTS: usize = 3;

/// A registered root on the candidate's volume whose stored path no longer
/// resolves, with the `(device, inode)` its recorded folder would have there.
struct StaleRoot {
    location: Location,
    folder: (u64, u64),
    error: LibraryError,
}

/// The overlap of a candidate with the registered roots on its volume, short of
/// searching the candidate for the stale ones.
struct OverlapPlan {
    candidate: CanonicalRoot,
    stale: Vec<StaleRoot>,
}

/// A candidate folder as it was searched, with the recorded folders of the stale
/// roots the search proved absent from it.
struct Searched {
    candidate: CanonicalRoot,
    absent: Vec<(u64, u64)>,
}

/// A stale root the writer transaction found that the search did not cover.
struct Unsearched {
    id: Uuid,
    revision: Revision,
}

/// Refuse a root that is, contains or lies inside another registered root on the
/// same volume. Overlap is decided on canonical ancestry and folder identity, never
/// on the path text the user chose: links anywhere above either root (macOS
/// `/var` → `/private/var`, a linked home folder) resolve first. The candidate must
/// resolve. A registered root that no longer resolves (a renamed, moved or deleted
/// folder, a volume remounted under another name) is handled by `mode`; in `Search`
/// mode the ones the candidate must still be searched for are returned.
async fn plan_overlap(
    conn: &mut SqliteConnection,
    exclude: Option<Uuid>,
    path: &NativePath,
    identity: &FileIdentity,
    mode: StaleRoots,
) -> Result<OverlapPlan> {
    let rows = sqlx::query(
        "SELECT * FROM locations WHERE volume_filesystem = ?1 AND volume_stable_id = ?2 \
         AND lifecycle = 'active'",
    )
    .bind(identity.volume.filesystem.as_str())
    .bind(identity.volume.stable_id.as_deref())
    .fetch_all(&mut *conn)
    .await?;
    let candidate =
        CanonicalRoot::resolve(path).map_err(|error| scoped(error, path.clone(), None))?;
    let volume = &identity.volume;
    let mut stale = Vec::new();
    for row in &rows {
        let other = location_from_row(row)?;
        if Some(other.id) == exclude {
            continue;
        }
        // Only a remount-stable id proves the same folder; an unstable id (FAT entry
        // positions, SMB) can be reused by an unrelated folder.
        let overlaps = root_proven(&other.identity, identity)
            || match CanonicalRoot::resolve(&other.path) {
                Ok(resolved) => resolved.overlaps(&candidate, volume),
                Err(error) => {
                    let recorded = candidate.descends_from(&other.identity)
                        || roots_overlap(&other.path, path, volume)
                        || roots_overlap(&other.path, &candidate.path, volume);
                    if !recorded && mode == StaleRoots::Search {
                        let Some(folder) = candidate.recorded_folder(&other.identity) else {
                            return Err(unprovable_stale_root(&other, &error, path));
                        };
                        stale.push(StaleRoot { location: other, folder, error });
                        continue;
                    }
                    recorded
                }
            };
        if overlaps {
            return Err(scoped(
                LibraryError::IdentityConflict(format!(
                    "folder overlaps registered location {:?}",
                    other.name
                )),
                path.clone(),
                Some(other.id),
            ));
        }
    }
    Ok(OverlapPlan { candidate, stale })
}

/// Inside the writer transaction: repeat the overlap checks on the current catalog
/// and filesystem. Every stale root must be one `searched` proved absent from this
/// same candidate folder; the first that is not is returned, so the candidate is
/// searched again.
async fn recheck_overlap(
    conn: &mut SqliteConnection,
    exclude: Option<Uuid>,
    path: &NativePath,
    identity: &FileIdentity,
    searched: &Searched,
) -> Result<Option<Unsearched>> {
    let plan = plan_overlap(conn, exclude, path, identity, StaleRoots::Search).await?;
    let same_folder = plan.candidate == searched.candidate;
    Ok(plan
        .stale
        .iter()
        .find(|stale| !same_folder || !searched.absent.contains(&stale.folder))
        .map(|stale| Unsearched {
            id: stale.location.id,
            revision: stale.location.decision_revision,
        }))
}

impl Catalog {
    /// Plan a candidate's overlap on a reader snapshot, then search its folders for
    /// every stale root on the blocking pool without the writer lock, so a long walk
    /// delays no catalog write.
    async fn search_stale_roots(
        &self,
        exclude: Option<Uuid>,
        path: &NativePath,
        identity: &FileIdentity,
    ) -> Result<Searched> {
        let plan = {
            let mut conn = self.reader().await?;
            plan_overlap(&mut conn, exclude, path, identity, StaleRoots::Search).await?
        };
        let absent: Vec<(u64, u64)> = plan.stale.iter().map(|stale| stale.folder).collect();
        if !absent.is_empty() {
            let root = plan.candidate.path.to_path_buf()?;
            let wanted = absent.clone();
            #[cfg(test)]
            let hook = Arc::clone(&self.stale_search_hook);
            let search = blocking(move || {
                #[cfg(test)]
                if let Some(hook) = hook.blocking_lock().as_mut() {
                    hook();
                }
                Ok(search_folders(&root, &wanted, STALE_ROOT_SEARCH))
            })
            .await?;
            refuse_held_stale_roots(&search, &plan.stale, path)?;
        }
        Ok(Searched { candidate: plan.candidate, absent })
    }

    /// Run `hook` on the search thread before each stale-root search.
    #[cfg(test)]
    async fn set_stale_search_hook(&self, hook: impl FnMut() + Send + 'static) {
        *self.stale_search_hook.lock().await = Some(Box::new(hook));
    }
}

/// After a writer transaction found a stale root the last search did not cover,
/// count another search, or refuse with a `Conflict` on that root, to be retried,
/// once `STALE_ROOT_SEARCH_ATTEMPTS` searches were made.
fn search_again(attempt: &mut usize, stale: &Unsearched) -> Result<()> {
    if *attempt >= STALE_ROOT_SEARCH_ATTEMPTS {
        return Err(conflict(stale.id, stale.revision));
    }
    *attempt += 1;
    Ok(())
}

/// A root resolved through every link to its canonical folder. On Unix it also
/// carries the `(device, inode)` of that folder and of each folder above it; other
/// hosts have no stable folder identity here, so they compare canonical paths only.
#[derive(PartialEq, Eq)]
struct CanonicalRoot {
    path: NativePath,
    ancestry: Option<Vec<(u64, u64)>>,
}

impl CanonicalRoot {
    fn resolve(root: &NativePath) -> Result<Self> {
        let given = root.to_path_buf()?;
        let canonical =
            std::fs::canonicalize(&given).map_err(|error| LibraryError::from_io(&given, &error))?;
        let ancestry = folder_ancestry(&canonical)?;
        Ok(Self { path: NativePath::from_path(&canonical), ancestry })
    }

    /// Same folder, ancestor or descendant, by folder identity or canonical path.
    fn overlaps(&self, other: &Self, volume: &VolumeIdentity) -> bool {
        let by_identity = match (&self.ancestry, &other.ancestry) {
            (Some(own), Some(theirs)) => match (own.first(), theirs.first()) {
                (Some(root), Some(their_root)) => theirs.contains(root) || own.contains(their_root),
                _ => true,
            },
            _ => false,
        };
        by_identity || roots_overlap(&self.path, &other.path, volume)
    }

    /// The recorded root folder is this root or one of its ancestors on its volume.
    fn descends_from(&self, recorded: &FileIdentity) -> bool {
        match (&self.ancestry, self.recorded_folder(recorded)) {
            (Some(ancestry), Some(folder)) => ancestry.contains(&folder),
            _ => false,
        }
    }

    /// The `(device, inode)` the recorded root folder has on this root's device, when
    /// this host carries folder identity and the recorded id is remount-stable.
    fn recorded_folder(&self, recorded: &FileIdentity) -> Option<(u64, u64)> {
        let &(device, _) = self.ancestry.as_ref()?.first()?;
        if !recorded.volume.file_ids_stable {
            return None;
        }
        Some((device, FileIdentity::unix_inode(recorded.file_id.as_deref()?)?))
    }
}

#[cfg(unix)]
fn folder_ancestry(canonical: &Path) -> Result<Option<Vec<(u64, u64)>>> {
    let mut ancestry = Vec::new();
    for folder in canonical.ancestors() {
        ancestry.push(stamp_of(&real_directory(folder)?));
    }
    Ok(Some(ancestry))
}

// Creation times are not identity: copies and extraction preserve them, FAT/exFAT
// round them and some filesystems report none. Canonicalization already resolved
// junctions and links, so the canonical path is the comparison.
#[cfg(not(unix))]
fn folder_ancestry(canonical: &Path) -> Result<Option<Vec<(u64, u64)>>> {
    real_directory(canonical)?;
    Ok(None)
}

/// A stale root on a volume or host without stable folder identity: nothing proves
/// the candidate does not hold it at a new path. The ways out are reselecting it
/// where it now is, or a reviewed Retire location when it was deleted or cannot be
/// verified again; a folder made at its stored path would let a renamed or moved
/// root be registered a second time where it now is.
fn unprovable_stale_root(
    stale: &Location,
    error: &LibraryError,
    path: &NativePath,
) -> LibraryError {
    scoped(
        LibraryError::IdentityConflict(format!(
            "registered location {name:?} at {stored} no longer resolves ({error}), and without \
             a stable folder identity this folder cannot be proven not to hold it; reselect \
             {name:?} at its current folder (where it was renamed or moved to, or where its \
             volume is now mounted), or, if it was deleted or will not be verified again, \
             review and confirm Retire location for {name:?}, then try again",
            name = stale.name,
            stored = stale.path.display(),
        )),
        path.clone(),
        Some(stale.id),
    )
}

/// Refuse a candidate whose folders hold a stale root's recorded folder, naming
/// both, or whose folders could not all be searched for it.
fn refuse_held_stale_roots(
    search: &FolderSearch,
    stale: &[StaleRoot],
    path: &NativePath,
) -> Result<()> {
    let (held, message) = match search {
        FolderSearch::Absent => return Ok(()),
        FolderSearch::Found { index, path: found } => {
            let held = &stale[*index];
            let message = format!(
                "registered location {name:?} at {stored} no longer resolves ({error}); its \
                 folder is now {found}, inside this folder, so reselect it there first",
                name = held.location.name,
                stored = held.location.path.display(),
                error = held.error,
                found = NativePath::from_path(found).display(),
            );
            (held, message)
        }
        FolderSearch::Incomplete(reason) => {
            let held = &stale[0];
            let message = format!(
                "registered location {name:?} at {stored} no longer resolves ({error}), and this \
                 folder cannot be searched for it: {reason}; reselect {name:?} at its current \
                 folder first, review and confirm Retire location for {name:?} if it was \
                 deleted, or choose a folder that can be searched completely",
                name = held.location.name,
                stored = held.location.path.display(),
                error = held.error,
            );
            (held, message)
        }
    };
    Err(scoped(LibraryError::IdentityConflict(message), path.clone(), Some(held.location.id)))
}

/// Outcome of searching a root's folders for recorded folder identities.
#[cfg_attr(not(unix), allow(dead_code))]
enum FolderSearch {
    Absent,
    /// `index` is the position of the matched identity in the search.
    Found {
        index: usize,
        path: PathBuf,
    },
    Incomplete(String),
}

/// Search `root` and the real folders below it on its own device for any `wanted`
/// `(device, inode)`, reading at most `bounds.folders` folders within `bounds.time`.
/// Links are never followed, folders on another device are not entered, and a
/// folder that cannot be read leaves the search incomplete rather than skipped.
#[cfg(unix)]
fn search_folders(root: &Path, wanted: &[(u64, u64)], bounds: SearchBounds) -> FolderSearch {
    let deadline = std::time::Instant::now() + bounds.time;
    let too_slow = || {
        (std::time::Instant::now() >= deadline).then(|| {
            FolderSearch::Incomplete(format!(
                "it took longer than {} s to search, and the search can be retried",
                bounds.time.as_secs()
            ))
        })
    };
    let unreadable = |folder: &Path, error: &dyn std::fmt::Display| {
        FolderSearch::Incomplete(format!("{} cannot be read ({error})", folder.display()))
    };
    let metadata = match real_directory(root) {
        Ok(metadata) => metadata,
        Err(error) => return unreadable(root, &error),
    };
    let device = device_of(&metadata);
    if let Some(index) = wanted.iter().position(|folder| *folder == stamp_of(&metadata)) {
        return FolderSearch::Found { index, path: root.to_path_buf() };
    }
    let mut pending = vec![root.to_path_buf()];
    let mut read = 0_usize;
    while let Some(folder) = pending.pop() {
        read += 1;
        if read > bounds.folders {
            return FolderSearch::Incomplete(format!(
                "it holds more than {} folders",
                bounds.folders
            ));
        }
        if let Some(incomplete) = too_slow() {
            return incomplete;
        }
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => return unreadable(&folder, &error),
        };
        for entry in entries {
            if let Some(incomplete) = too_slow() {
                return incomplete;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => return unreadable(&folder, &error),
            };
            // The entry's own type: a link to a folder is a link, never followed.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {}
                Ok(_) => continue,
                Err(error) => return unreadable(&entry.path(), &error),
            }
            let path = entry.path();
            let metadata = match lstat(&path) {
                Ok(metadata) => metadata,
                Err(error) => return unreadable(&path, &error),
            };
            if fs_pathsafe::is_link_or_junction_metadata(&metadata) || !metadata.is_dir() {
                continue;
            }
            if let Some(index) = wanted.iter().position(|folder| *folder == stamp_of(&metadata)) {
                return FolderSearch::Found { index, path };
            }
            if device_of(&metadata) == device {
                pending.push(path);
            }
        }
    }
    FolderSearch::Absent
}

// Only reached through a recorded folder identity, which this host never carries.
#[cfg(not(unix))]
fn search_folders(_root: &Path, _wanted: &[(u64, u64)], _bounds: SearchBounds) -> FolderSearch {
    FolderSearch::Incomplete("this host has no folder identity".into())
}

async fn insert_location(
    conn: &mut SqliteConnection,
    id: Uuid,
    name: &str,
    input: &LocationRegistration,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO locations (id, name, path_key, role, identity, volume_filesystem, \
         volume_stable_id, volume_kind, decision_revision, availability, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 'available', ?9)",
    )
    .bind(id.to_string())
    .bind(name)
    .bind(path_key(&input.path))
    .bind(to_text(&input.role)?)
    .bind(to_json(&input.identity)?)
    .bind(input.identity.volume.filesystem.as_str())
    .bind(input.identity.volume.stable_id.as_deref())
    .bind(to_text(&input.volume_kind)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn set_location_unavailable(
    conn: &mut SqliteConnection,
    id: Uuid,
    availability: Availability,
    reason: &str,
) -> Result<()> {
    issues::end_availability_issue(conn, id, availability).await?;
    sqlx::query(
        "UPDATE locations SET availability = ?1, unavailable_reason = ?2, unavailable_at = ?3 \
         WHERE id = ?4",
    )
    .bind(to_text(&availability)?)
    .bind(reason)
    .bind(now()?)
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn mark_location_observed(conn: &mut SqliteConnection, id: Uuid) -> Result<()> {
    issues::end_availability_issue(conn, id, Availability::Available).await?;
    sqlx::query(
        "UPDATE locations SET availability = 'available', unavailable_reason = NULL, \
         unavailable_at = NULL, last_observed_at = ?1 WHERE id = ?2",
    )
    .bind(now()?)
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn load_location(conn: &mut SqliteConnection, id: Uuid) -> Result<Location> {
    let row = sqlx::query("SELECT * FROM locations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("location {id}")))?;
    location_from_row(&row)
}

fn location_from_row(row: &SqliteRow) -> Result<Location> {
    Ok(Location {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
        role: from_text(&row.try_get::<String, _>("role")?)?,
        identity: from_json(&row.try_get::<String, _>("identity")?)?,
        decision_revision: revision(row.try_get("decision_revision")?)?,
        availability: from_text(&row.try_get::<String, _>("availability")?)?,
        free_bytes: None,
        used_bytes: None,
        low_space: None,
        last_observed_at: row.try_get("last_observed_at")?,
        lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        volume_kind: from_text(&row.try_get::<String, _>("volume_kind")?)?,
    })
}

/// Provisional until the latest scan completed and every decided asset it covered
/// finished its rehash. Two indexed lookups; duplicate candidates are judged per
/// read request over the assets it reports.
async fn location_provisional(conn: &mut SqliteConnection, id: Uuid) -> Result<bool> {
    count_read("location_provisional");
    let state: Option<String> = sqlx::query_scalar(
        "SELECT state FROM scan_operations WHERE location_id = ?1 ORDER BY sequence DESC LIMIT 1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    let pending: bool =
        sqlx::query_scalar(PENDING_IN_LOCATION).bind(id.to_string()).fetch_one(&mut *conn).await?;
    Ok(state.as_deref() != Some("completed") || pending)
}

/// The first readable pass of an operation (its first verified batch, or its
/// terminal pass) begins or resumes the location's rehash run (D19) over every
/// decided live asset in its scope, and every live copy whose recorded digest
/// carries a live decided copy's decision in another location.
///
/// With no unfinished run (`unfinished_rehash`), a new run begins at the
/// operation's start and marks each of them pending. Otherwise an interruption
/// or unmount left the run unfinished and this operation resumes it
/// (LIB-FR-19): an asset the run already rehashed is kept, and only the
/// remaining ones are pending, so their count is what this scan sets out to
/// hash. A resume with no remaining file reads nothing: trashing the last one
/// does not finish the run, only a scan that reaches its end does. Each
/// successful rehash clears the mark; a canceled scan or a failed
/// rehash leaves it. Offline scans never get here, so offline inputs keep their
/// last-observed quality. A Trashed frame is in the OS Trash, so it awaits no
/// rehash (LIB-FR-18).
///
/// A content-verify scan (`verify_content`) also counts and marks every unreviewed
/// frame with a bound digest, so its progress and an interrupted run's resume
/// cover the reads it makes. A frame still marked pending from an interrupted
/// verification is part of any later scan's run, ordinary or not.
async fn arm_verification(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    verify_content: bool,
) -> Result<Option<RunCounts>> {
    let armed = sqlx::query(
        "UPDATE scan_operations SET verification_armed = 1 WHERE id = ?1 AND verification_armed = 0",
    )
    .bind(op.id.to_string())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if armed == 0 {
        return Ok(None);
    }
    let run = unfinished_rehash(conn, op.location_id).await?;
    if run.is_none() {
        sqlx::query("UPDATE locations SET rehash_started_at = ?1 WHERE id = ?2")
            .bind(&op.started_at)
            .bind(op.location_id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    let key = path_key(&op.scope);
    let rows = sqlx::query(
        "SELECT a.id, a.path_key, a.content_sha256, a.verification_pending, a.last_verified_at, \
         a.availability \
         FROM live_assets a WHERE a.location_id = ?1 \
         AND a.availability <> 'missing' AND substr(a.path_key, 1, ?2) = ?3 \
         AND (a.quality <> 'unreviewed' OR a.verification_pending = 1 OR (a.content_sha256 IS NOT NULL AND (?4 = 1 OR EXISTS ( \
             SELECT 1 FROM live_assets d WHERE d.content_sha256 = a.content_sha256 \
             AND d.location_id <> a.location_id) \
             OR EXISTS (SELECT 1 FROM copy_links k JOIN live_assets r ON r.id = k.right_id \
                 WHERE k.left_id = a.id) \
             OR EXISTS (SELECT 1 FROM copy_links k JOIN live_assets r ON r.id = k.left_id \
                 WHERE k.right_id = a.id))))",
    )
    .bind(op.location_id.to_string())
    .bind(i64::try_from(key.len()).map_err(|_| LibraryError::InvalidInput("path too long".into()))?)
    .bind(key)
    .bind(i64::from(verify_content))
    .fetch_all(&mut *conn)
    .await?;
    let mut progress =
        ScanProgress { rehash_total: 0, rehashed: 0, rehash_kept: 0, ..op.progress.clone() };
    let mut counts = RunCounts::default();
    for row in &rows {
        if !within(&path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?, &op.scope) {
            continue;
        }
        let pending = row.try_get::<i64, _>("verification_pending")? == 1;
        let digest: Option<String> = row.try_get("content_sha256")?;
        let verified_at: Option<String> = row.try_get("last_verified_at")?;
        let stored: Availability = from_text(&row.try_get::<String, _>("availability")?)?;
        let verified = verified_since(verified_at.as_deref(), run);
        let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        // Provisional: a read of this scan revokes it (`revoke_keep`).
        if rehash_arm(pending, digest.is_some(), stored, verified) == RehashArm::Kept {
            progress.rehash_kept += 1;
            counts.kept.insert(id);
            continue;
        }
        progress.rehash_total += 1;
        counts.owed.insert(id);
        if !pending {
            sqlx::query("UPDATE assets SET verification_pending = 1 WHERE id = ?1")
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
        }
    }
    record_progress(conn, op.id, &progress).await?;
    Ok(Some(counts))
}

/// When the location's unfinished rehash run began: a scan began or resumed it
/// and no scan has finished it since (`end_rehash_run`). Whether any asset is
/// still pending does not decide it: a remaining file trashed or read before a
/// cancel leaves the run unfinished, so its completed hashes stay kept
/// (LIB-FR-19, LIB-AC-20).
async fn unfinished_rehash(
    conn: &mut SqliteConnection,
    location_id: Uuid,
) -> Result<Option<time::OffsetDateTime>> {
    rehash_started_at(conn, location_id).await
}

/// When the location's latest rehash run began.
async fn rehash_started_at(
    conn: &mut SqliteConnection,
    location_id: Uuid,
) -> Result<Option<time::OffsetDateTime>> {
    let started: Option<String> =
        sqlx::query_scalar("SELECT rehash_started_at FROM locations WHERE id = ?1")
            .bind(location_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    Ok(started.as_deref().and_then(instant))
}

/// End the location's rehash run once a scan reached its end (Completed or
/// Partial) over the whole location, or over a subtree with none of the
/// location's assets left pending. A decided frame it could not hash stays
/// pending, but the next scan begins a new run that rechecks every decided frame
/// instead of keeping this run's rehashes (D19). A canceled, failed or root-lost
/// scan, or a subtree scan that leaves files pending elsewhere, leaves the run
/// for the next scan to resume (LIB-FR-19).
async fn end_rehash_run(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    terminal: bool,
) -> Result<()> {
    if !terminal {
        return Ok(());
    }
    if !components(&op.scope).is_empty() {
        let pending: bool = sqlx::query_scalar(PENDING_IN_LOCATION)
            .bind(op.location_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
        if pending {
            return Ok(());
        }
    }
    sqlx::query("UPDATE locations SET rehash_started_at = NULL WHERE id = ?1")
        .bind(op.location_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// The operation's incomplete scopes plus those the terminal observation adds.
fn recorded_incomplete(
    op: &OperationRow,
    observation: &ScanObservation,
) -> Result<Vec<NativePath>> {
    let mut incomplete = op.incomplete.clone();
    for scope in &observation.incomplete_scopes {
        scope
            .relative_path()
            .map_err(|error| scoped(error, scope.clone(), Some(op.location_id)))?;
        push_unique(&mut incomplete, scope.clone());
    }
    Ok(incomplete)
}

/// The rehash run an operation takes part in: the one it began or resumed once
/// armed, and before that the unfinished run it is going to resume, if any.
async fn rehash_run(
    conn: &mut SqliteConnection,
    op: &OperationRow,
) -> Result<Option<time::OffsetDateTime>> {
    if op.verification_armed {
        rehash_started_at(conn, op.location_id).await
    } else {
        unfinished_rehash(conn, op.location_id).await
    }
}

/// A rehash the current run already completed (LIB-FR-19): the asset is no longer
/// pending and its digest was verified since the run began, so its bytes are not
/// hashed again while its observation is unchanged. A frame `restore_needs_read`
/// holds never keeps it: its return is a read.
fn rehash_kept(asset: &Asset, run: Option<time::OffsetDateTime>) -> bool {
    !restore_needs_read(asset)
        && !asset.verification_pending
        && asset.fingerprint.content_sha256.is_some()
        && verified_since(asset.last_verified_at.as_deref(), run)
}

/// INVARIANT (restore): a frame that holds a bound digest and whose stored item
/// state is Missing, Unreadable or in an identity conflict becomes Available only with a
/// digest a scan read from its current bytes after that finding. Without that
/// read it keeps its state, and the scan records an issue on its path and leaves
/// that scope incomplete. Matching stats and a verification made before the
/// finding never stand in for the read, whatever the scan's kind (ordinary,
/// content-verify, retry), how an earlier one ended (canceled, resumed) or
/// whether the location was Offline in between.
///
/// This is the one predicate: `decided_digests` reads every frame it holds,
/// `rehash_kept` never keeps one, `rehash_arm` never counts one kept, and
/// `refresh_asset`, the only scan write of `availability = 'available'`, refuses
/// one without a digest. It reads the item's stored state (`scan_asset_from_row`),
/// never the state reads report: until a batch marks a remounted location
/// observed it still reads Offline, which would mask the finding.
///
/// Offline is the location's absence, not evidence about an item: it neither
/// sets nor clears the hold. A frame the location took Offline as Available
/// keeps its identity and a rehash the run completed across the remount
/// (LIB-FR-19), on the same stats any ordinary scan trusts; only a read proves
/// its bytes. A Trashed frame has the stricter rule of `observe_trashed`: any
/// return needs a read. A frame with no bound digest claims nothing about its
/// bytes and returns on its stats.
fn restore_needs_read(asset: &Asset) -> bool {
    held_for_read(asset.availability, asset.fingerprint.content_sha256.is_some())
}

/// The restore predicate over a stored item state and whether a digest is bound.
fn held_for_read(stored: Availability, digest_bound: bool) -> bool {
    digest_bound
        && matches!(
            stored,
            Availability::Missing | Availability::Unreadable | Availability::IdentityConflict
        )
}

/// How a rehash run's arm counts one frame it covers (`RunCounts`). A frame is
/// never both kept and read.
///
/// A scan arms its frames before the walk observes them, so the arm's `Kept` is
/// provisional: it stands for the bytes the run hashed. When the walk reads the
/// frame anyway (its stats moved while the location was Offline or not, or it
/// was put back from the Trash), the frame is a remaining file of the run, not a
/// completed hash (LIB-FR-19, LIB-AC-20): `revoke_keep` makes it `Owed`, and its
/// read counts once, as the rehash it settles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RehashArm {
    /// Verified since the run began and not held by the restore predicate.
    Kept,
    /// Owed a read in this scan.
    Owed,
}

fn rehash_arm(
    pending: bool,
    digest_bound: bool,
    stored: Availability,
    verified_since_run: bool,
) -> RehashArm {
    if !pending && digest_bound && verified_since_run && !held_for_read(stored, digest_bound) {
        RehashArm::Kept
    } else {
        RehashArm::Owed
    }
}

fn verified_since(verified_at: Option<&str>, run: Option<time::OffsetDateTime>) -> bool {
    run.zip(verified_at.and_then(instant)).is_some_and(|(started, verified)| verified >= started)
}

/// The walk observed exactly the recorded evidence: format, metadata and a
/// fingerprint whose recorded digest stands for otherwise identical stats.
fn unchanged_observation(stored: &Asset, file: &ScanFile) -> bool {
    fingerprint_matches(&stored.fingerprint, &file.fingerprint)
        && stored.format == file.format
        && stored.observed == file.metadata
}

// ---------------------------------------------------------------------------
// Scan helpers
// ---------------------------------------------------------------------------
impl Catalog {
    /// Saved targets in stable order for merged ranking with the seed index.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_targets(&self, offset: u32, limit: u32) -> Result<Vec<TargetRecord>> {
        let mut conn = self.reader().await?;
        read_target_page(&mut conn, offset, limit, || async {}).await
    }
}

struct FinishInput<'a> {
    observation: &'a ScanObservation,
    /// The observation's files and issues no batch of this operation applied.
    pending: &'a Pending<'a>,
    digests: &'a DigestMap,
    /// The operation also verifies the content of unreviewed frames with a bound digest.
    verify_content: bool,
    /// The frames the operation's progress counts (`ScanMarks::counts`).
    counts: RunCounts,
    proven: bool,
}

struct Pending<'a> {
    files: Vec<&'a ScanFile>,
    issues: Vec<&'a ScanIssue>,
}

fn require_running(op: &OperationRow) -> Result<()> {
    if op.state == ScanState::Running {
        Ok(())
    } else {
        Err(LibraryError::InvalidInput(format!("scan {} is not running", op.id)))
    }
}

fn verify_root(location: &Location, op: &OperationRow, observed: &FileIdentity) -> Result<()> {
    observed.volume.validate()?;
    if location.decision_revision != op.location_revision || location.identity != op.root_identity {
        return Err(LibraryError::IdentityConflict(
            "location was reselected or remapped during this scan".into(),
        ));
    }
    if !same_root(&location.identity, observed) {
        return Err(LibraryError::IdentityConflict(
            "root volume or folder identity differs from the registered location".into(),
        ));
    }
    Ok(())
}

fn unavailable_for(error: &LibraryError) -> Availability {
    match error.code() {
        LibraryErrorCode::AccessDenied => Availability::Unreadable,
        LibraryErrorCode::IdentityConflict => Availability::IdentityConflict,
        _ => Availability::Offline,
    }
}

async fn downgrade(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    error: &LibraryError,
) -> Result<()> {
    let availability = unavailable_for(error);
    let reason = error.to_string();
    sqlx::query(
        "UPDATE scan_operations SET identity_verified = 0, revision = revision + 1 WHERE id = ?1",
    )
    .bind(op.id.to_string())
    .execute(&mut *conn)
    .await?;
    add_issue(conn, op.id, &op.scope, &reason, availability, ScanIssueKind::Note).await?;
    mark_scope_incomplete(conn, op.id, &op.scope).await?;
    set_location_unavailable(conn, location.id, availability, &reason).await
}

async fn finish_verified<G>(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    input: FinishInput<'_>,
    grouping: &mut G,
) -> Result<()>
where
    G: Grouping,
{
    let observation = input.observation;
    let mut counts =
        arm_verification(conn, op, input.verify_content).await?.unwrap_or(input.counts);
    let changed = observe_batch(
        conn,
        op,
        location,
        &input.pending.files,
        &input.pending.issues,
        input.digests,
        &mut counts,
    )
    .await?;
    regroup(conn, &changed.regroup, &changed.before, grouping, Cause::Scan(op.id)).await?;
    invalidate_inferences(conn, &changed.evidence).await?;
    mark_location_observed(conn, location.id).await?;
    let op = load_operation_row(conn, op.id).await?;
    let mut incomplete = recorded_incomplete(&op, observation)?;
    let terminal = matches!(observation.state, ScanState::Completed | ScanState::Partial);
    if !terminal {
        push_unique(&mut incomplete, op.scope.clone());
    }
    let mut complete = Vec::new();
    if terminal && !input.proven {
        push_unique(&mut incomplete, op.scope.clone());
    }
    if terminal && op.identity_verified && input.proven {
        for scope in &observation.complete_scopes {
            scope
                .relative_path()
                .map_err(|error| scoped(error, scope.clone(), Some(op.location_id)))?;
            if within(scope, &op.scope) {
                push_unique(&mut complete, scope.clone());
            }
        }
    }
    if !complete.is_empty() {
        reconcile_absence(conn, &op, &complete, &incomplete).await?;
    }
    let issues = load_issue_paths(conn, op.id).await?;
    end_rehash_run(conn, &op, terminal).await?;
    let state = match observation.state {
        ScanState::Completed
            if !incomplete.is_empty() || !issues.is_empty() || complete.is_empty() =>
        {
            ScanState::Partial
        }
        other => other,
    };
    finalize_with_progress(conn, &op, observation, &counts, state, &complete, &incomplete).await
}

/// Finalize with the scan's final progress: the walk's counts plus its own
/// hashing (`walked_progress`), less the frames it ends Trashed or Missing.
async fn finalize_with_progress(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    observation: &ScanObservation,
    counts: &RunCounts,
    state: ScanState,
    complete: &[NativePath],
    incomplete: &[NativePath],
) -> Result<()> {
    let progress = walked_progress(&op.progress, &observation.progress);
    let progress = uncount_departed(conn, counts, progress).await?;
    finalize_operation(conn, op.id, state, &progress, complete, incomplete).await
}

/// Drop from the scan's counts every frame it ends Trashed or Missing: every
/// query and total excludes a Trashed frame (LIB-FR-18), so a frame trashed
/// mid-scan is neither owed nor kept, and a frame the scan marks Missing has no
/// bytes left to hash. Counts a reopened catalog lost (`run_counts`) drop
/// nothing.
async fn uncount_departed(
    conn: &mut SqliteConnection,
    counts: &RunCounts,
    mut progress: ScanProgress,
) -> Result<ScanProgress> {
    for id in counts.owed.union(&counts.kept) {
        let availability: String =
            sqlx::query_scalar("SELECT availability FROM assets WHERE id = ?1")
                .bind(id.to_string())
                .fetch_one(&mut *conn)
                .await?;
        if !matches!(from_text(&availability)?, Availability::Trashed | Availability::Missing) {
            continue;
        }
        let drop = |count: &mut u64, set: &HashSet<Uuid>| {
            if set.contains(id) {
                *count = count.saturating_sub(1);
            }
        };
        drop(&mut progress.rehash_total, &counts.owed);
        drop(&mut progress.rehashed, &counts.read);
        drop(&mut progress.rehash_kept, &counts.kept);
    }
    Ok(progress)
}

async fn finish_unverified(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    observation: &ScanObservation,
    counts: &RunCounts,
) -> Result<()> {
    let op = load_operation_row(conn, op.id).await?;
    let mut incomplete = op.incomplete.clone();
    push_unique(&mut incomplete, op.scope.clone());
    for scope in &observation.incomplete_scopes {
        push_unique(&mut incomplete, scope.clone());
    }
    let state = match observation.state {
        ScanState::Completed | ScanState::Partial => ScanState::Partial,
        other => other,
    };
    finalize_with_progress(conn, &op, observation, counts, state, &[], &incomplete).await
}

/// The walk's counts plus the hashing this operation recorded itself: duplicate
/// verification and the rehash of decided assets (D19, LIB-FR-19).
fn walked_progress(recorded: &ScanProgress, walked: &ScanProgress) -> ScanProgress {
    ScanProgress {
        duplicate_candidates: recorded.duplicate_candidates,
        duplicates_verified: recorded.duplicates_verified,
        rehash_total: recorded.rehash_total,
        rehashed: recorded.rehashed,
        rehash_kept: recorded.rehash_kept,
        ..walked.clone()
    }
}

/// Mark Missing every live record of a complete scope the scan did not observe.
/// A Trashed frame is in the OS Trash, never Missing (LIB-FR-18).
async fn reconcile_absence(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    complete: &[NativePath],
    incomplete: &[NativePath],
) -> Result<()> {
    let issues = load_issue_paths(conn, op.id).await?;
    let rows = sqlx::query(
        "SELECT id, path_key FROM live_assets WHERE location_id = ?1 \
         AND availability <> 'missing' \
         AND (last_operation_id IS NULL OR last_operation_id <> ?2)",
    )
    .bind(op.location_id.to_string())
    .bind(op.id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    for row in &rows {
        let path = path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?;
        let uncertain = incomplete.iter().chain(&issues).any(|scope| within(&path, scope));
        if within(&path, &op.scope)
            && complete.iter().any(|scope| within(&path, scope))
            && !uncertain
        {
            sqlx::query(
                "UPDATE assets SET availability = 'missing', verification_pending = 0 WHERE id = ?1",
            )
                .bind(row.try_get::<String, _>("id")?)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

async fn observe_batch(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    files: &[&ScanFile],
    issues: &[&ScanIssue],
    digests: &DigestMap,
    counts: &mut RunCounts,
) -> Result<BatchChanges> {
    let observed_at = now()?;
    // Runs after `arm_verification`, so the operation has begun or resumed its run.
    let run = rehash_started_at(conn, op.location_id).await?;
    let mut changed = BatchChanges::default();
    for file in files.iter().copied() {
        let read = digests.get(&path_key(&file.relative_path));
        if read.is_some() {
            revoke_keep(conn, op, location, file, counts).await?;
        }
        match read {
            Some(Err(error)) => {
                let issue = ScanIssue {
                    relative_path: file.relative_path.clone(),
                    reason: format!("frame could not be content-verified: {error}"),
                    availability: Availability::Unreadable,
                };
                record_issue(conn, op, &issue).await?;
            }
            digest => {
                let digest = digest.and_then(|digest| digest.as_ref().ok()).cloned();
                let observed = ObservedFile { file, digest, run, counts: &mut *counts };
                match observe_file(conn, op, location, observed, &observed_at).await? {
                    Change::Unchanged => {}
                    Change::Inserted(id) => {
                        changed.regroup.insert(id);
                        changed.evidence.insert(id);
                    }
                    Change::Refreshed { id, regroup } => {
                        if let Some(before) = regroup {
                            changed.regroup.insert(id);
                            changed.before.insert(id, *before);
                        }
                        changed.evidence.insert(id);
                    }
                }
            }
        }
    }
    for issue in issues.iter().copied() {
        validate_issue(issue)?;
        record_issue(conn, op, issue).await?;
    }
    Ok(changed)
}

struct ObservedFile<'a> {
    file: &'a ScanFile,
    digest: Option<String>,
    /// When the rehash run this operation takes part in began.
    run: Option<time::OffsetDateTime>,
    counts: &'a mut RunCounts,
}

enum Change {
    Unchanged,
    Inserted(Uuid),
    /// Recorded evidence (fingerprint, format or observed metadata) changed.
    Refreshed {
        id: Uuid,
        /// The asset before the refresh, when its effective metadata changed
        /// and it needs regrouping.
        regroup: Option<Box<Asset>>,
    },
}

/// Assets a batch changed: `regroup` need capture regrouping; `evidence` are new
/// members or had their recorded observation replaced, so any inference about
/// the sessions now holding them was made without their current evidence.
#[derive(Default)]
struct BatchChanges {
    regroup: BTreeSet<Uuid>,
    evidence: BTreeSet<Uuid>,
    /// The `regroup` assets as they were before the batch.
    before: BTreeMap<Uuid, Asset>,
}

/// The walk reads a frame (`decided_digests` put it in its work). A keep the arm
/// counted for it stood for the bytes the run hashed, and a frame read is never
/// also kept: its stats moved or it came back from the Trash, so it is a remaining
/// file of the run (LIB-FR-19). It becomes owed, and the read that follows settles
/// it once in `clear_verified`; a failed read leaves it owed. Only a frame of
/// `counts.kept` gives up a keep, so a frame the arm left out (Trashed, Missing,
/// outside the filter) never takes another frame's.
async fn revoke_keep(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    file: &ScanFile,
    counts: &mut RunCounts,
) -> Result<()> {
    let matched = find_asset(conn, location, &file.relative_path, &file.fingerprint, op.id).await?;
    let AssetMatch::Existing(stored) = matched else {
        return Ok(());
    };
    if !counts.kept.remove(&stored.id) {
        return Ok(());
    }
    counts.owed.insert(stored.id);
    sqlx::query("UPDATE assets SET verification_pending = 1 WHERE id = ?1")
        .bind(stored.id.to_string())
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE scan_operations SET progress = json_set(progress, '$.rehashKept', \
         max(coalesce(json_extract(progress, '$.rehashKept'), 0) - 1, 0), '$.rehashTotal', \
         coalesce(json_extract(progress, '$.rehashTotal'), 0) + 1) WHERE id = ?1",
    )
    .bind(op.id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn observe_file(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    observed: ObservedFile<'_>,
    observed_at: &str,
) -> Result<Change> {
    let file = observed.file;
    file.relative_path
        .relative_path()
        .map_err(|error| scoped(error, file.relative_path.clone(), Some(location.id)))?;
    if !within(&file.relative_path, &op.scope) {
        return Err(scoped(
            LibraryError::InvalidInput("observed file is outside the scan scope".into()),
            file.relative_path.clone(),
            Some(location.id),
        ));
    }
    if !same_volume(&file.fingerprint.identity.volume, &location.identity.volume) {
        let issue = ScanIssue {
            relative_path: file.relative_path.clone(),
            reason: "file is on another volume; boundary scope excluded".into(),
            availability: Availability::IdentityConflict,
        };
        record_issue(conn, op, &issue).await?;
        return Ok(Change::Unchanged);
    }
    let mut fingerprint = file.fingerprint.clone();
    fingerprint.content_sha256 = observed.digest;
    match find_asset(conn, location, &file.relative_path, &fingerprint, op.id).await? {
        AssetMatch::Existing(stored) if stored.availability == Availability::Trashed => {
            observe_trashed(conn, op, *stored, file, fingerprint, observed_at, observed.counts)
                .await
        }
        // A rehash the resumed run already completed stands for these unchanged
        // bytes: they are not hashed again (LIB-FR-19).
        AssetMatch::Existing(stored)
            if fingerprint.content_sha256.is_none()
                && rehash_kept(&stored, observed.run)
                && unchanged_observation(&stored, file) =>
        {
            refresh_asset(conn, op, &stored, file, fingerprint, observed_at, observed.counts).await
        }
        // A frame `restore_needs_read` holds is refused by `refresh_asset` instead.
        AssetMatch::Existing(stored)
            if stored.quality != Quality::Unreviewed
                && fingerprint.content_sha256.is_none()
                && !restore_needs_read(&stored) =>
        {
            let issue = ScanIssue {
                relative_path: file.relative_path.clone(),
                reason: "reviewed frame was not content-verified in this scan".into(),
                availability: Availability::Unreadable,
            };
            record_issue(conn, op, &issue).await?;
            Ok(Change::Unchanged)
        }
        AssetMatch::Existing(stored) => {
            refresh_asset(conn, op, &stored, file, fingerprint, observed_at, observed.counts).await
        }
        AssetMatch::Unproven(candidates) => {
            let reason = "path is a case/normalization variant of a catalog record \
                          without qualified file identity";
            let paths = candidates.into_iter().map(|asset| asset.relative_path);
            for relative_path in std::iter::once(file.relative_path.clone()).chain(paths) {
                let issue = ScanIssue {
                    relative_path,
                    reason: reason.into(),
                    availability: Availability::IdentityConflict,
                };
                record_issue(conn, op, &issue).await?;
            }
            Ok(Change::Unchanged)
        }
        AssetMatch::Distinct(variants) => {
            // Proven different files: the variant records stay unchanged and are
            // excluded from this scan's absence reconciliation.
            for variant in &variants {
                mark_scope_incomplete(conn, op.id, variant).await?;
            }
            insert_asset(conn, op, location, file, &fingerprint, observed_at)
                .await
                .map(Change::Inserted)
        }
        AssetMatch::New => insert_asset(conn, op, location, file, &fingerprint, observed_at)
            .await
            .map(Change::Inserted),
    }
}

/// A file at a Trashed frame's recorded path (LIB-FR-18): the user put it back,
/// or other bytes now sit there. Without a digest the frame stays Trashed and the
/// path is an issue. With one, the record leaves Trashed and its episode becomes
/// history. The record is compared against the bytes the episode trashed, so a
/// matching SHA-256 returns the frame with its decision (Unusable) and different
/// bytes are a new observation that follows the `ChangedContent` rule (LIB-FR-09).
async fn observe_trashed(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    mut stored: Asset,
    file: &ScanFile,
    fingerprint: ObservationFingerprint,
    observed_at: &str,
    counts: &mut RunCounts,
) -> Result<Change> {
    if fingerprint.content_sha256.is_none() {
        let issue = ScanIssue {
            relative_path: file.relative_path.clone(),
            reason: "a file at a Trashed frame's path was not content-verified in this scan".into(),
            availability: Availability::Unreadable,
        };
        record_issue(conn, op, &issue).await?;
        return Ok(Change::Unchanged);
    }
    if let Some(episode) = trash::open_episode(conn, stored.id).await? {
        stored.fingerprint.content_sha256 = Some(episode.sha256);
    }
    trash::close_episode(conn, stored.id, observed_at).await?;
    // The session holding the record regains a live member either way.
    match refresh_asset(conn, op, &stored, file, fingerprint, observed_at, counts).await? {
        Change::Unchanged => Ok(Change::Refreshed { id: stored.id, regroup: None }),
        changed => Ok(changed),
    }
}

enum AssetMatch {
    New,
    Existing(Box<Asset>),
    /// Name variants whose qualified file identity differs from the observed file.
    Distinct(Vec<NativePath>),
    /// Name variants that cannot be told apart without qualified file identity.
    Unproven(Vec<Asset>),
}

/// Exact path, or on a case/normalization-insensitive volume the name variant
/// with identical size, nanosecond mtime and qualified stable file id, not yet
/// seen by this scan. Path equivalence alone never adopts another record.
async fn find_asset(
    conn: &mut SqliteConnection,
    location: &Location,
    path: &NativePath,
    fingerprint: &ObservationFingerprint,
    operation_id: Uuid,
) -> Result<AssetMatch> {
    let exact = sqlx::query(asset_sql!("WHERE a.location_id = ?1 AND a.path_key = ?2"))
        .bind(location.id.to_string())
        .bind(path_key(path))
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(row) = exact {
        return scan_asset_from_row(&row).map(|asset| AssetMatch::Existing(Box::new(asset)));
    }
    let volume = &location.identity.volume;
    if volume.case != PathSensitivity::Insensitive
        && volume.normalization != PathSensitivity::Insensitive
    {
        return Ok(AssetMatch::New);
    }
    let rows = sqlx::query(asset_sql!(
        "WHERE a.location_id = ?1 AND a.size_bytes = ?2 AND a.modified_ns = ?3 \
         AND (a.last_operation_id IS NULL OR a.last_operation_id <> ?4)"
    ))
    .bind(location.id.to_string())
    .bind(db_size(fingerprint.size_bytes)?)
    .bind(fingerprint.modified_ns.to_string())
    .bind(operation_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut variants = Vec::new();
    for row in &rows {
        let asset = scan_asset_from_row(row)?;
        if asset.relative_path.same_on(path, volume) {
            variants.push(asset);
        }
    }
    if variants.is_empty() {
        return Ok(AssetMatch::New);
    }
    let observed_id = fingerprint.identity.file_id.as_deref().filter(|_| volume.file_ids_stable);
    let qualified =
        |asset: &Asset| observed_id.is_some() && asset.fingerprint.identity.file_id.is_some();
    if let Some(index) = variants.iter().position(|asset| {
        qualified(asset)
            && file_ids_match(asset.fingerprint.identity.file_id.as_deref(), observed_id)
    }) {
        return Ok(AssetMatch::Existing(Box::new(variants.swap_remove(index))));
    }
    Ok(if variants.iter().all(qualified) {
        AssetMatch::Distinct(variants.into_iter().map(|asset| asset.relative_path).collect())
    } else {
        AssetMatch::Unproven(variants)
    })
}

async fn refresh_asset(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    stored: &Asset,
    file: &ScanFile,
    fingerprint: ObservationFingerprint,
    observed_at: &str,
    counts: &mut RunCounts,
) -> Result<Change> {
    // The restore invariant is enforced here, at the one scan write that makes a
    // frame Available: a held frame whose bytes were not read keeps its state.
    let returning = restore_needs_read(stored);
    if returning && fingerprint.content_sha256.is_none() {
        add_issue(
            conn,
            op.id,
            &file.relative_path,
            "returning frame was not content-verified in this scan",
            Availability::Unreadable,
            ScanIssueKind::Item,
        )
        .await?;
        mark_scope_incomplete(conn, op.id, &file.relative_path).await?;
        return Ok(Change::Unchanged);
    }
    // A return from a state the arm leaves out: held by the restore predicate,
    // or put back from the Trash (LIB-FR-18).
    let returned = returning || stored.availability == Availability::Trashed;
    let unchanged = fingerprint_matches(&stored.fingerprint, &fingerprint)
        && stored.format == file.format
        && stored.observed == file.metadata;
    if unchanged {
        let mut retained = stored.fingerprint.clone();
        if retained.content_sha256.is_none() {
            retained.content_sha256.clone_from(&fingerprint.content_sha256);
        }
        sqlx::query(
            "UPDATE assets SET path_key = ?1, fingerprint = ?2, availability = 'available', \
             last_observed_at = ?3, last_operation_id = ?4 WHERE id = ?5",
        )
        .bind(path_key(&file.relative_path))
        .bind(to_json(&retained)?)
        .bind(observed_at)
        .bind(op.id.to_string())
        .bind(stored.id.to_string())
        .execute(&mut *conn)
        .await?;
        // After the row holds the digest, so the verification it records is
        // judged against it (PIX-FR-01).
        clear_verified(conn, op.id, stored.id, &fingerprint, observed_at, returned, counts).await?;
        return Ok(Change::Unchanged);
    }
    if let Some(previous) = stored.fingerprint.content_sha256.as_deref() {
        if fingerprint.content_sha256.as_deref() != Some(previous) {
            // The copy diverges from the bytes it shared with copies elsewhere: record
            // that they were one capture before the digest is replaced (D16).
            sqlx::query(LINK_IDENTICAL_COPIES)
                .bind(stored.id.to_string())
                .bind(previous)
                .bind(stored.location_id.to_string())
                .execute(&mut *conn)
                .await?;
        }
    }
    // Changed stats: the bytes may have changed (PIX-FR-01).
    if !fingerprint_matches(&stored.fingerprint, &fingerprint) {
        measurements::invalidate_identity(conn, stored.id, false).await?;
    }
    let sequence = stored.observation_revision + 1;
    let effective = effective_metadata(conn, stored.id, &file.metadata).await?;
    sqlx::query(
        "UPDATE assets SET path_key = ?1, fingerprint = ?2, size_bytes = ?3, modified_ns = ?4, \
         format = ?5, availability = 'available', observed = ?6, effective = ?7, \
         observation_revision = ?8, last_observed_at = ?9, last_operation_id = ?10 WHERE id = ?11",
    )
    .bind(path_key(&file.relative_path))
    .bind(to_json(&fingerprint)?)
    .bind(db_size(fingerprint.size_bytes)?)
    .bind(fingerprint.modified_ns.to_string())
    .bind(to_text(&file.format)?)
    .bind(to_json(&file.metadata)?)
    .bind(to_json(&effective)?)
    .bind(db_revision(sequence)?)
    .bind(observed_at)
    .bind(op.id.to_string())
    .bind(stored.id.to_string())
    .execute(&mut *conn)
    .await?;
    insert_observation(conn, stored.id, op.id, sequence, &fingerprint, file, observed_at).await?;
    clear_verified(conn, op.id, stored.id, &fingerprint, observed_at, returned, counts).await?;
    let regroup = (effective != stored.effective).then(|| Box::new(stored.clone()));
    Ok(Change::Refreshed { id: stored.id, regroup })
}

/// A content digest taken in this scan finishes the asset's pending rehash and
/// is its last completed verification. A read that finishes a pending rehash or
/// returns the frame (`returned`) counts once in `rehashed`. It counts in
/// `rehash_total` too only when the scan had not counted the frame owed yet
/// (`RunCounts::owed`): a return the arm left out, Missing or Trashed, and not a
/// frame the arm counted owed and that was trashed and put back before the walk.
async fn clear_verified(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    id: Uuid,
    fingerprint: &ObservationFingerprint,
    verified_at: &str,
    returned: bool,
    counts: &mut RunCounts,
) -> Result<()> {
    let Some(sha256) = fingerprint.content_sha256.as_deref() else {
        return Ok(());
    };
    // The scan hashed the bytes: a digest other than the bound one is an
    // observation (PIX-FR-01), whichever branch wrote the row.
    measurements::reconcile_hashed(conn, id, sha256).await?;
    let finished = sqlx::query(
        "UPDATE assets SET verification_pending = 0, last_verified_at = ?1 \
         WHERE id = ?2 AND verification_pending = 1",
    )
    .bind(verified_at)
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if finished == 0 {
        sqlx::query("UPDATE assets SET last_verified_at = ?1 WHERE id = ?2")
            .bind(verified_at)
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    if finished == 0 && !returned {
        return Ok(());
    }
    // A pending frame was counted owed when it was marked, by this scan's arm or
    // revoke or, after a reopen lost `counts`, by the arm that marked it.
    let newly_owed = counts.owed.insert(id) && finished == 0;
    counts.read.insert(id);
    sqlx::query(
        "UPDATE scan_operations SET progress = json_set(progress, '$.rehashTotal', \
         coalesce(json_extract(progress, '$.rehashTotal'), 0) + ?2, '$.rehashed', \
         coalesce(json_extract(progress, '$.rehashed'), 0) + 1) WHERE id = ?1",
    )
    .bind(operation_id.to_string())
    .bind(i64::from(newly_owed))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn insert_asset(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    file: &ScanFile,
    fingerprint: &ObservationFingerprint,
    observed_at: &str,
) -> Result<Uuid> {
    let id = Uuid::new_v4();
    let metadata = to_json(&file.metadata)?;
    sqlx::query(
        "INSERT INTO assets (id, location_id, path_key, fingerprint, size_bytes, modified_ns, \
         format, availability, observed, effective, observation_revision, decision_revision, \
         quality, last_observed_at, last_operation_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'available', ?8, ?8, 1, 0, 'unreviewed', ?9, ?10)",
    )
    .bind(id.to_string())
    .bind(location.id.to_string())
    .bind(path_key(&file.relative_path))
    .bind(to_json(fingerprint)?)
    .bind(db_size(fingerprint.size_bytes)?)
    .bind(fingerprint.modified_ns.to_string())
    .bind(to_text(&file.format)?)
    .bind(metadata)
    .bind(observed_at)
    .bind(op.id.to_string())
    .execute(&mut *conn)
    .await?;
    insert_observation(conn, id, op.id, 1, fingerprint, file, observed_at).await?;
    Ok(id)
}

async fn insert_observation(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    operation_id: Uuid,
    sequence: Revision,
    fingerprint: &ObservationFingerprint,
    file: &ScanFile,
    observed_at: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO observations (asset_id, operation_id, sequence, fingerprint, format, \
         metadata, observed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(asset_id.to_string())
    .bind(operation_id.to_string())
    .bind(db_revision(sequence)?)
    .bind(to_json(fingerprint)?)
    .bind(to_text(&file.format)?)
    .bind(to_json(&file.metadata)?)
    .bind(observed_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

fn validate_issue(issue: &ScanIssue) -> Result<()> {
    issue
        .relative_path
        .relative_path()
        .map_err(|error| scoped(error, issue.relative_path.clone(), None))?;
    if matches!(issue.availability, Availability::Available | Availability::Missing) {
        return Err(scoped(
            LibraryError::InvalidInput("scan issues cannot assert Available or Missing".into()),
            issue.relative_path.clone(),
            None,
        ));
    }
    Ok(())
}

/// Record a scan issue under its reported path, and apply it to the part of the
/// location this operation covers. A failure at or above the operation's scope
/// (root continuity loss during a subtree retry) marks only that scope incomplete
/// and changes availability only for assets inside it.
async fn record_issue(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    issue: &ScanIssue,
) -> Result<()> {
    let scope = if within(&issue.relative_path, &op.scope) {
        issue.relative_path.clone()
    } else if within(&op.scope, &issue.relative_path) {
        op.scope.clone()
    } else {
        return Err(scoped(
            LibraryError::InvalidInput("scan issue is outside the scan scope".into()),
            issue.relative_path.clone(),
            Some(op.location_id),
        ));
    };
    // The location root is the location itself, not an item inside it: a
    // walker reports a lost root there, and that is why the scan stopped.
    let kind =
        if is_root(&issue.relative_path) { ScanIssueKind::Note } else { ScanIssueKind::Item };
    add_issue(conn, op.id, &issue.relative_path, &issue.reason, issue.availability, kind).await?;
    mark_scope_incomplete(conn, op.id, &scope).await?;
    let key = path_key(&scope);
    let rows = sqlx::query(
        "SELECT id, path_key, availability, content_sha256 FROM live_assets \
         WHERE location_id = ?1 AND substr(path_key, 1, ?2) = ?3",
    )
    .bind(op.location_id.to_string())
    .bind(i64::try_from(key.len()).map_err(|_| LibraryError::InvalidInput("path too long".into()))?)
    .bind(key)
    .fetch_all(&mut *conn)
    .await?;
    let availability = to_text(&issue.availability)?;
    let issue_holds = held_for_read(issue.availability, true);
    for row in &rows {
        let path = path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?;
        let stored: Availability = from_text(&row.try_get::<String, _>("availability")?)?;
        let bound = row.try_get::<Option<String>, _>("content_sha256")?.is_some();
        // An Offline root issue is the location's absence: it never clears the
        // restore hold an item finding set (`restore_needs_read`).
        if within(&path, &scope) && (issue_holds || !held_for_read(stored, bound)) {
            sqlx::query("UPDATE assets SET availability = ?1 WHERE id = ?2")
                .bind(availability.as_str())
                .bind(row.try_get::<String, _>("id")?)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

async fn add_issue(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    path: &NativePath,
    reason: &str,
    availability: Availability,
    kind: ScanIssueKind,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO scan_issues (operation_id, path_key, reason, availability, kind) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(operation_id.to_string())
    .bind(path_key(path))
    .bind(reason)
    .bind(to_text(&availability)?)
    .bind(to_text(&kind)?)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE scan_operations SET revision = revision + 1 WHERE id = ?1")
        .bind(operation_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn mark_scope_incomplete(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    scope: &NativePath,
) -> Result<()> {
    let stored: String =
        sqlx::query_scalar("SELECT incomplete_scopes FROM scan_operations WHERE id = ?1")
            .bind(operation_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    let mut scopes: Vec<NativePath> = from_json(&stored)?;
    if push_unique(&mut scopes, scope.clone()) {
        sqlx::query("UPDATE scan_operations SET incomplete_scopes = ?1 WHERE id = ?2")
            .bind(to_json(&scopes)?)
            .bind(operation_id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

fn push_unique(paths: &mut Vec<NativePath>, path: NativePath) -> bool {
    if paths.contains(&path) {
        false
    } else {
        paths.push(path);
        true
    }
}

async fn running_operation(conn: &mut SqliteConnection, location_id: Uuid) -> Result<Option<Uuid>> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM scan_operations WHERE location_id = ?1 AND state = 'running'",
    )
    .bind(location_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    id.as_deref().map(parse_uuid).transpose()
}

async fn insert_operation(
    conn: &mut SqliteConnection,
    id: Uuid,
    location: &Location,
    scope: &NativePath,
) -> Result<()> {
    let sequence = next_counter(conn, "scan_sequence").await?;
    sqlx::query(
        "INSERT INTO scan_operations (id, location_id, scope_key, state, root_identity, \
         location_revision, progress, complete_scopes, incomplete_scopes, identity_verified, \
         sequence, started_at) VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6, '[]', '[]', 1, ?7, ?8)",
    )
    .bind(id.to_string())
    .bind(location.id.to_string())
    .bind(path_key(scope))
    .bind(to_json(&location.identity)?)
    .bind(db_revision(location.decision_revision)?)
    .bind(to_json(&ScanProgress::default())?)
    .bind(db_revision(sequence)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn finalize_operation(
    conn: &mut SqliteConnection,
    id: Uuid,
    state: ScanState,
    progress: &ScanProgress,
    complete: &[NativePath],
    incomplete: &[NativePath],
) -> Result<()> {
    sqlx::query(
        "UPDATE scan_operations SET state = ?1, progress = ?2, complete_scopes = ?3, \
         incomplete_scopes = ?4, finished_at = ?5, revision = revision + 1 WHERE id = ?6",
    )
    .bind(to_text(&state)?)
    .bind(to_json(progress)?)
    .bind(to_json(&complete)?)
    .bind(to_json(&incomplete)?)
    .bind(now()?)
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn load_operation_row(conn: &mut SqliteConnection, id: Uuid) -> Result<OperationRow> {
    let row = sqlx::query("SELECT * FROM scan_operations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("scan operation {id}")))?;
    Ok(OperationRow {
        id,
        location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
        scope: path_from_key(&row.try_get::<Vec<u8>, _>("scope_key")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        root_identity: from_json(&row.try_get::<String, _>("root_identity")?)?,
        location_revision: revision(row.try_get("location_revision")?)?,
        progress: from_json(&row.try_get::<String, _>("progress")?)?,
        complete: from_json(&row.try_get::<String, _>("complete_scopes")?)?,
        incomplete: from_json(&row.try_get::<String, _>("incomplete_scopes")?)?,
        identity_verified: row.try_get::<i64, _>("identity_verified")? == 1,
        verification_armed: row.try_get::<i64, _>("verification_armed")? == 1,
        revision: revision(row.try_get("revision")?)?,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("finished_at")?,
    })
}

async fn load_operation(conn: &mut SqliteConnection, id: Uuid) -> Result<ScanOperation> {
    let row = load_operation_row(conn, id).await?;
    load_operation_issues(conn, row).await
}

// The issue half of `load_operation`, for a row already read.
async fn load_operation_issues(
    conn: &mut SqliteConnection,
    row: OperationRow,
) -> Result<ScanOperation> {
    let id = row.id;
    let rows = sqlx::query(
        "SELECT path_key, reason, availability, kind FROM scan_issues WHERE operation_id = ?1 ORDER BY id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut interrupted_scope = None;
    for issue in &rows {
        let kind: ScanIssueKind = from_text(&issue.try_get::<String, _>("kind")?)?;
        if kind == ScanIssueKind::Interrupted {
            interrupted_scope = Some(path_from_key(&issue.try_get::<Vec<u8>, _>("path_key")?)?);
            break;
        }
    }
    // One Retry of the stopped scope must cover every incomplete scope; when one
    // lies outside it (the location went offline mid-scan), retry the root.
    if let Some(scope) = &interrupted_scope {
        if row.incomplete.iter().any(|incomplete| !within(incomplete, scope)) {
            interrupted_scope = Some(root_scope(scope));
        }
    }
    let issues = rows
        .iter()
        .map(|issue| {
            Ok(ScanIssue {
                relative_path: path_from_key(&issue.try_get::<Vec<u8>, _>("path_key")?)?,
                reason: issue.try_get("reason")?,
                availability: from_text(&issue.try_get::<String, _>("availability")?)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ScanOperation {
        id: row.id,
        location_id: row.location_id,
        state: row.state,
        revision: row.revision,
        progress: row.progress,
        issues,
        complete_scopes: row.complete,
        incomplete_scopes: row.incomplete,
        interrupted_scope,
        started_at: row.started_at,
        finished_at: row.finished_at,
    })
}

// One scan, its state and issues read in one read transaction, so a commit
// between the two reads cannot mix them. `between` runs after the row is read;
// production passes a no-op.
async fn read_operation<F, Fut>(
    conn: &mut SqliteConnection,
    id: Uuid,
    between: F,
) -> Result<ScanOperation>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let row = load_operation_row(&mut tx, id).await?;
    between().await;
    let operation = load_operation_issues(&mut tx, row).await?;
    tx.commit().await?;
    Ok(operation)
}

// One page of scans, newest first, in one read transaction started before the
// id query (see `read_operation`).
async fn read_operations<F, Fut>(
    conn: &mut SqliteConnection,
    location_id: Option<Uuid>,
    offset: u32,
    limit: u32,
    mut between: F,
) -> Result<Vec<ScanOperation>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let mut operations = Vec::new();
    for id in operation_ids(&mut tx, location_id, offset, limit).await? {
        let row = load_operation_row(&mut tx, id).await?;
        between().await;
        operations.push(load_operation_issues(&mut tx, row).await?);
    }
    tx.commit().await?;
    Ok(operations)
}

// One page of Sessions read in one read transaction, so a commit between the
// page query and the session rows (an association, a regroup) cannot mix them.
// `between` runs after the page query; production passes a no-op.
async fn read_session_page<F, Fut>(
    conn: &mut SqliteConnection,
    query: &SessionQuery,
    between: F,
) -> Result<Vec<SessionSummary>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let ids = session_page(&mut tx, query, || async {}).await?;
    between().await;
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.push(load_session_row(&mut tx, id).await?);
    }
    let summaries = summarize_rows(&mut tx, rows, Members::of(query.filter)).await?;
    tx.commit().await?;
    Ok(summaries)
}

// One page of Sessions ids from one snapshot, so a filter (a confirmed Target,
// a Project, calibration) is judged on the same commit as the listing. `between`
// runs after the listing; production passes a no-op.
async fn read_session_ids<F, Fut>(
    conn: &mut SqliteConnection,
    query: &SessionQuery,
    between: F,
) -> Result<Vec<Uuid>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let ids = session_page(&mut tx, query, between).await?;
    tx.commit().await?;
    Ok(ids)
}

// One session's row, members and associations from one snapshot (see
// `read_session_page`). `between` runs after the session row is read.
async fn read_session_detail<F, Fut>(
    conn: &mut SqliteConnection,
    id: Uuid,
    between: F,
) -> Result<SessionDetail>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let mut row = load_session_row(&mut tx, id).await?;
    between().await;
    let assets: Vec<Asset> = scoped_members(&mut tx, &mut row, Members::Live).await?;
    let view = CaptureView::read(&mut tx, &[id], &assets).await?;
    let members = view.members(&assets);
    let associations = load_associations(&mut tx, id).await?;
    let lineage = session_lineage(&mut tx, id).await?;
    let successors = successors_of(&mut tx, &row).await?;
    let rig = sessions_browse::session_rig(&mut tx, id).await?;
    let duplicates = storage_overview::session_duplicates(&mut tx, &[id]).await?.remove(&id);
    let mut summary = view.summary(row, &assets, successors, Members::Live);
    summary.rig = rig;
    summary.duplicates = duplicates;
    let full = view.full_copies();
    view.fill_quality(&mut tx, &mut summary, &assets, Members::Live, &full).await?;
    tx.commit().await?;
    Ok(SessionDetail { summary, assets, members, associations, lineage })
}

// One page of saved targets, their rows and aliases from one snapshot (see
// `read_session_page`). `between` runs after the id query.
async fn read_target_page<F, Fut>(
    conn: &mut SqliteConnection,
    offset: u32,
    limit: u32,
    between: F,
) -> Result<Vec<TargetRecord>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM targets ORDER BY designation, id LIMIT ?1 OFFSET ?2")
            .bind(i64::from(if limit == 0 { MAX_PAGE } else { limit.min(MAX_PAGE) }))
            .bind(i64::from(offset))
            .fetch_all(&mut *tx)
            .await?;
    between().await;
    let mut records = Vec::with_capacity(ids.len());
    for id in ids {
        records.push(load_target(&mut tx, parse_uuid(&id)?).await?);
    }
    tx.commit().await?;
    Ok(records)
}

// One read transaction for the whole Activity page: a scan's state, issues and
// reasons come from one snapshot, so a commit between the reads (an abort adding
// its note and failing the scan) cannot yield a row that never existed. `between`
// runs after each scan row is read; production passes a no-op.
#[cfg(test)]
async fn read_activity_page<F, Fut>(
    conn: &mut SqliteConnection,
    location_id: Option<Uuid>,
    offset: u32,
    limit: u32,
    mut between: F,
) -> Result<Vec<platevault_model::ActivityOperation>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let ids = operation_ids(&mut tx, location_id, offset, limit).await?;
    let rows = scan_activity_rows(&mut tx, &ids, &mut between).await?;
    tx.commit().await?;
    Ok(rows)
}

// The Activity rows of the given scans, read inside the caller's snapshot.
async fn scan_activity_rows<F, Fut>(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
    between: &mut F,
) -> Result<Vec<platevault_model::ActivityOperation>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut rows = Vec::with_capacity(ids.len());
    for &id in ids {
        let row = load_operation_row(&mut *conn, id).await?;
        between().await;
        let scan = load_operation_issues(&mut *conn, row).await?;
        let kinds = load_issue_kinds(&mut *conn, id).await?;
        rows.push(platevault_model::ActivityOperation::from_scan(&scan, &kinds));
    }
    Ok(rows)
}

// One page of scan operation ids, newest first.
async fn operation_ids(
    conn: &mut SqliteConnection,
    location_id: Option<Uuid>,
    offset: u32,
    limit: u32,
) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM scan_operations WHERE (?1 IS NULL OR location_id = ?1) \
         ORDER BY sequence DESC LIMIT ?2 OFFSET ?3",
    )
    .bind(location_id.map(|id| id.to_string()))
    .bind(i64::from(limit.min(MAX_PAGE)))
    .bind(i64::from(offset))
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

// The kind of each issue, in the order `load_operation` returns the issues.
async fn load_issue_kinds(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
) -> Result<Vec<ScanIssueKind>> {
    let kinds: Vec<String> =
        sqlx::query_scalar("SELECT kind FROM scan_issues WHERE operation_id = ?1 ORDER BY id")
            .bind(operation_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    kinds.iter().map(|kind| from_text(kind)).collect()
}

async fn load_issue_paths(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
) -> Result<Vec<NativePath>> {
    let keys: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT path_key FROM scan_issues WHERE operation_id = ?1")
            .bind(operation_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    keys.iter().map(|key| path_from_key(key)).collect()
}

async fn next_counter(conn: &mut SqliteConnection, key: &'static str) -> Result<Revision> {
    let value: i64 = sqlx::query_scalar(
        "UPDATE catalog_meta SET value = value + 1 WHERE key = ?1 RETURNING value",
    )
    .bind(key)
    .fetch_one(&mut *conn)
    .await?;
    revision(value)
}

// ---------------------------------------------------------------------------
// Grouping: supplied pure callback inside the current transaction
// ---------------------------------------------------------------------------

/// The capture grouping a regroup runs inside its transaction. It must be
/// pure and deterministic over its inputs: every asset belongs to exactly
/// one returned candidate.
///
/// A plain `FnMut(&[Asset]) -> GroupingResult` is a grouping that reads the
/// assets alone and ignores the standing sessions; intake's grouping keeps
/// each standing session's members in it (D-W107).
pub trait Grouping {
    /// Group `assets`. `standing` are the current sessions among them, each
    /// with its members whose evidence this regroup did not change.
    fn group(&mut self, assets: &[Asset], standing: &[StandingSession]) -> GroupingResult;

    /// Indices of `assets` in capture order, the order `group` assigns frames
    /// in. A session's name and notes follow its first frame in this order
    /// (LIB-FR-28). The default, for a grouping with no capture order, is
    /// ascending asset id.
    fn capture_order(&self, assets: &[&Asset]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..assets.len()).collect();
        order.sort_by_key(|&index| assets[index].id);
        order
    }
}

impl<F> Grouping for F
where
    F: FnMut(&[Asset]) -> GroupingResult,
{
    fn group(&mut self, assets: &[Asset], _standing: &[StandingSession]) -> GroupingResult {
        self(assets)
    }
}

/// `before` holds the changed assets as they were before this change, so a
/// session's first frame is the one it had when its name and notes were set.
async fn regroup<G>(
    conn: &mut SqliteConnection,
    changed: &BTreeSet<Uuid>,
    before: &BTreeMap<Uuid, Asset>,
    grouping: &mut G,
    cause: Cause,
) -> Result<Option<Regrouped>>
where
    G: Grouping,
{
    if changed.is_empty() {
        return Ok(None);
    }
    let changed_assets = load_assets(conn, changed).await?;
    let first = checked_grouping(grouping.group(&changed_assets, &[]), changed)?;
    let mut affected: BTreeSet<Uuid> =
        current_session_of(conn, changed).await?.into_values().collect();
    for candidate in &first.sessions {
        affected.extend(current_sessions_with_key(conn, &candidate.key).await?);
    }
    regroup_sessions(conn, &affected, changed, before, grouping, cause).await
}

/// Regroup the `affected` sessions with the `changed` assets: each keeps, as
/// standing, its members this change did not touch.
async fn regroup_sessions<G>(
    conn: &mut SqliteConnection,
    affected: &BTreeSet<Uuid>,
    changed: &BTreeSet<Uuid>,
    before: &BTreeMap<Uuid, Asset>,
    grouping: &mut G,
    cause: Cause,
) -> Result<Option<Regrouped>>
where
    G: Grouping,
{
    let mut prior = BTreeMap::new();
    let mut standing = Vec::new();
    let mut closure = changed.clone();
    for id in affected {
        let row = load_session_row(conn, *id).await?;
        let members = current_members(conn, *id).await?;
        closure.extend(members.iter().copied());
        let unchanged: Vec<Uuid> = members.difference(changed).copied().collect();
        if !unchanged.is_empty() {
            standing.push(StandingSession {
                key: row.session.key.clone(),
                asset_ids: unchanged,
                framing: row.session.framing.clone(),
            });
        }
        prior.insert(
            *id,
            PriorSession {
                name: row.session.name,
                notes: row.session.notes,
                key: row.session.key,
                members,
                framing: row.session.framing,
                first_frame: None,
            },
        );
    }
    let closure_assets = load_assets(conn, &closure).await?;
    rank_first_frames(&mut prior, before, &closure_assets, grouping);
    let result = checked_grouping(grouping.group(&closure_assets, &standing), &closure)?;
    let old_session_of = current_session_of(conn, &closure).await?;
    let plan = plan_grouping(&prior, &old_session_of, result);
    let context =
        GroupContext { prior: &prior, old_session_of: &old_session_of, assets: &closure_assets };
    commit_plan(conn, plan, &context, cause).await
}

/// A regroup's lineage with what it did to the Projects holding the sessions
/// it replaced.
struct Regrouped {
    lineage: SessionLineage,
    consequences: Vec<ProjectConsequence>,
}

/// Every input asset must belong to exactly one candidate and nothing else,
/// and a candidate's framing is anchored at one of its own assets.
fn checked_grouping(result: GroupingResult, expected: &BTreeSet<Uuid>) -> Result<GroupingResult> {
    let mut seen = BTreeSet::new();
    for candidate in &result.sessions {
        if candidate.key.0.is_empty() || candidate.asset_ids.is_empty() {
            return Err(LibraryError::InvalidInput("grouping returned an empty session".into()));
        }
        if let Some(framing) = &candidate.framing {
            framing.validate()?;
            if !candidate.asset_ids.contains(&framing.anchor_asset_id) {
                return Err(LibraryError::InvalidInput(format!(
                    "grouping anchored a framing at asset {} outside its session",
                    framing.anchor_asset_id
                )));
            }
        }
        for id in &candidate.asset_ids {
            if !expected.contains(id) || !seen.insert(*id) {
                return Err(LibraryError::InvalidInput(format!(
                    "grouping returned asset {id} outside its input or twice"
                )));
            }
        }
    }
    if seen.len() != expected.len() {
        return Err(LibraryError::InvalidInput("grouping omitted input assets".into()));
    }
    Ok(result)
}

/// Keep a session id only when identical capture evidence adds previously
/// ungrouped assets; every other membership change creates successor records.
/// Sessions of one key are told apart by their framing, so a kept session is
/// the one whose members the candidate holds.
fn plan_grouping(
    prior: &BTreeMap<Uuid, PriorSession>,
    old_session_of: &HashMap<Uuid, Uuid>,
    result: GroupingResult,
) -> GroupPlan {
    let mut plan = GroupPlan::default();
    let mut kept = BTreeSet::new();
    for candidate in result.sessions {
        let members: BTreeSet<Uuid> = candidate.asset_ids.iter().copied().collect();
        let keeper = prior.iter().find(|(id, session)| {
            !kept.contains(*id)
                && session.key == candidate.key
                && !session.members.is_empty()
                && session.members.is_subset(&members)
                && members
                    .difference(&session.members)
                    .all(|asset| !old_session_of.contains_key(asset))
        });
        match keeper {
            Some((id, session)) => {
                let added = members.difference(&session.members).copied().collect();
                kept.insert(*id);
                plan.kept.push((*id, candidate, added));
            }
            None => plan.created.push(candidate),
        }
    }
    plan.superseded = prior.keys().filter(|id| !kept.contains(*id)).copied().collect();
    plan
}

/// Record each prior session's first frame, read from its members as they were
/// before the change, and rank those frames in capture order.
fn rank_first_frames<G: Grouping>(
    prior: &mut BTreeMap<Uuid, PriorSession>,
    before: &BTreeMap<Uuid, Asset>,
    current: &[Asset],
    grouping: &G,
) {
    let current: HashMap<Uuid, &Asset> = current.iter().map(|asset| (asset.id, asset)).collect();
    let firsts: Vec<(Uuid, &Asset)> = prior
        .iter()
        .filter_map(|(id, session)| {
            let members: Vec<&Asset> = session
                .members
                .iter()
                .filter_map(|member| before.get(member).or_else(|| current.get(member).copied()))
                .collect();
            let first = *grouping.capture_order(&members).first()?;
            Some((*id, members[first]))
        })
        .collect();
    let frames: Vec<&Asset> = firsts.iter().map(|(_, frame)| *frame).collect();
    for (rank, index) in grouping.capture_order(&frames).into_iter().enumerate() {
        let (id, frame) = firsts[index];
        if let Some(session) = prior.get_mut(&id) {
            session.first_frame = Some((rank, frame.id));
        }
    }
}

struct GroupContext<'a> {
    prior: &'a BTreeMap<Uuid, PriorSession>,
    old_session_of: &'a HashMap<Uuid, Uuid>,
    assets: &'a [Asset],
}

/// Calibration frames a kept session gained: calibration arrived, so the
/// sessions still waiting are matched again (LIB-FR-25).
fn calibration_frames_added<'a>(
    added: impl IntoIterator<Item = &'a BTreeSet<Uuid>>,
    assets: &[Asset],
) -> bool {
    let added: BTreeSet<&Uuid> = added.into_iter().flatten().collect();
    assets
        .iter()
        .any(|asset| added.contains(&asset.id) && asset.effective.is_light() == Some(false))
}

/// What a new session keeps and records beside its members: its frames'
/// recorded rig version and camera, and, for a light session, its
/// calibration record, matched after the commit (LIB-FR-23).
async fn record_new_session(
    conn: &mut SqliteConnection,
    id: Uuid,
    members: &BTreeSet<Uuid>,
    context: &GroupContext<'_>,
) -> Result<()> {
    let frame_sessions: Vec<Option<Uuid>> =
        members.iter().map(|asset| context.old_session_of.get(asset).copied()).collect();
    rigs::versions::inherit_successor(conn, id, &frame_sessions).await?;
    calibration::session_ingested(conn, id, members, context.assets).await
}

/// Attach the frames each kept session gained at `grouping_revision`.
/// Calibration frames among them are calibration arriving: the sessions
/// still waiting are matched again (LIB-FR-25).
async fn grow_kept_sessions(
    conn: &mut SqliteConnection,
    kept: &[(Uuid, SessionCandidate, BTreeSet<Uuid>)],
    grouping_revision: Revision,
    assets: &[Asset],
) -> Result<()> {
    for (id, _, added) in kept {
        if !added.is_empty() {
            attach_members(conn, *id, added).await?;
            sqlx::query("UPDATE sessions SET grouping_revision = ?1 WHERE id = ?2")
                .bind(db_revision(grouping_revision)?)
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
        }
    }
    if calibration_frames_added(kept.iter().map(|(_, _, added)| added), assets) {
        calibration::calibration_arrived(conn).await?;
    }
    Ok(())
}

async fn commit_plan(
    conn: &mut SqliteConnection,
    plan: GroupPlan,
    context: &GroupContext<'_>,
    cause: Cause,
) -> Result<Option<Regrouped>> {
    for (id, candidate, _) in &plan.kept {
        // The framing's ordinal follows its anchor's capture order, which an
        // earlier framing arriving later moves on.
        sqlx::query(
            "UPDATE sessions SET provisional = ?1, date_basis = ?2, framing = ?3 WHERE id = ?4",
        )
        .bind(to_json(&candidate.provisional)?)
        .bind(candidate.date_basis.as_deref())
        .bind(candidate.framing.as_ref().map(to_json).transpose()?)
        .bind(id.to_string())
        .execute(&mut *conn)
        .await?;
    }
    let grew = plan.kept.iter().any(|(_, _, added)| !added.is_empty());
    if plan.created.is_empty() && plan.superseded.is_empty() && !grew {
        return Ok(None);
    }
    let created_at = now()?;
    let grouping_revision = next_counter(conn, "grouping_revision").await?;
    let prior_associations = associations_of(conn, &plan.superseded).await?;
    let mut successors = Vec::new();
    let mut moved = BTreeSet::new();
    for candidate in &plan.created {
        let id = Uuid::new_v4();
        let members: BTreeSet<Uuid> = candidate.asset_ids.iter().copied().collect();
        insert_session(conn, id, candidate, grouping_revision, &created_at).await?;
        attach_members(conn, id, &members).await?;
        session_edit::carry_text(conn, id, &members, &plan.superseded, context).await?;
        let mut successor = false;
        for asset in &members {
            if let Some(old) = context.old_session_of.get(asset) {
                successor |= plan.superseded.contains(old);
                if context.prior.get(old).is_some_and(|prior| moved_by(prior, candidate)) {
                    moved.insert(*asset);
                }
            }
        }
        if successor {
            successors.push(id);
        }
        let inherit = Inheritance { session_id: id, members: &members, prior: &prior_associations };
        for association in inherit.associations(context) {
            upsert_association(conn, &association, &created_at).await?;
        }
        record_new_session(conn, id, &members, context).await?;
    }
    grow_kept_sessions(conn, &plan.kept, grouping_revision, context.assets).await?;
    if plan.superseded.is_empty() {
        return Ok(None);
    }
    let lineage = SessionLineage {
        correction_id: cause.id(),
        predecessors: plan.superseded.iter().copied().collect(),
        successors,
        moved_assets: moved.into_iter().collect(),
        grouping_revision,
    };
    insert_lineage(conn, &lineage, cause, &created_at).await?;
    let consequences = project_inputs::carry_regrouped(conn, &lineage).await?;
    Ok(Some(Regrouped { lineage, consequences }))
}

/// An asset moved when its capture key or its framing's anchor changed.
fn moved_by(prior: &PriorSession, candidate: &SessionCandidate) -> bool {
    let anchor = |framing: Option<&SessionFraming>| framing.map(|framing| framing.anchor_asset_id);
    prior.key != candidate.key
        || anchor(prior.framing.as_ref()) != anchor(candidate.framing.as_ref())
}

struct Inheritance<'a> {
    session_id: Uuid,
    members: &'a BTreeSet<Uuid>,
    prior: &'a AssociationIndex,
}

impl Inheritance<'_> {
    /// A successor inherits a confirmation only when every asset shared it.
    fn associations(&self, context: &GroupContext<'_>) -> Vec<Association> {
        let basis: BTreeMap<Uuid, ObservationFingerprint> = context
            .assets
            .iter()
            .filter(|asset| self.members.contains(&asset.id))
            .map(|asset| (asset.id, asset.fingerprint.clone()))
            .collect();
        [AssociationKind::Target, AssociationKind::Equipment]
            .into_iter()
            .filter_map(|kind| self.inherited(kind, context.old_session_of, basis.clone()))
            .collect()
    }

    fn inherited(
        &self,
        kind: AssociationKind,
        old_session_of: &HashMap<Uuid, Uuid>,
        observation_basis: BTreeMap<Uuid, ObservationFingerprint>,
    ) -> Option<Association> {
        let mut first: Option<&Association> = None;
        let mut shared = true;
        let mut recorded_agrees = true;
        let mut user_decided = false;
        let mut values = BTreeSet::new();
        for asset in self.members {
            let prior = old_session_of
                .get(asset)
                .and_then(|session| self.prior.get(&(*session, kind_text(kind))));
            match prior {
                Some(association) if association.state == AssociationState::Confirmed => {
                    user_decided = true;
                    values.insert(
                        association
                            .subject_id
                            .map_or_else(|| "none".to_owned(), |id| id.to_string()),
                    );
                    let first = *first.get_or_insert(association);
                    shared &= association.subject_id == first.subject_id;
                    recorded_agrees &= association.recorded == first.recorded;
                }
                // A conflict still waiting for the user's review is carried
                // forward with its values; it never dissolves into a fresh guess.
                Some(association) if pending_inheritance(association) => {
                    user_decided = true;
                    shared = false;
                    for item in &association.evidence {
                        if let EvidenceItem::Conflict { values: pending, .. } = item {
                            values.extend(pending.iter().cloned());
                        }
                    }
                }
                _ => {
                    shared = false;
                    values.insert("unconfirmed".to_owned());
                }
            }
        }
        if !user_decided {
            return None;
        }
        if shared {
            let first = first?;
            return Some(Association {
                session_id: self.session_id,
                observation_basis,
                decision_revision: 0,
                // Predecessors that recorded different histories leave the
                // merged session's history unknown.
                recorded: if recorded_agrees { first.recorded.clone() } else { None },
                ..first.clone()
            });
        }
        Some(Association {
            session_id: self.session_id,
            kind,
            subject_id: None,
            state: AssociationState::NeedsReview,
            evidence: vec![EvidenceItem::Conflict {
                field: kind_text(kind).to_owned(),
                values: values.into_iter().collect(),
            }],
            provenance: Provenance::Inferred { rule: INHERITANCE_RULE.into() },
            observation_basis,
            decision_revision: 0,
            recorded: None,
        })
    }
}

const INHERITANCE_RULE: &str = "regroup-confirmation-inheritance";
const ASSESSMENT_CONFLICT_RULE: &str = "assessment-conflict";

/// A regroup conflict between user confirmations, waiting for the user's review.
fn pending_inheritance(association: &Association) -> bool {
    association.state == AssociationState::NeedsReview
        && matches!(&association.provenance, Provenance::Inferred { rule } if rule == INHERITANCE_RULE)
}

/// Rows only an explicit confirmation may replace: user confirmations and the
/// review conflicts they produced. Automatic assessments replace only automatic rows.
fn user_owned(association: &Association) -> bool {
    association.state == AssociationState::Confirmed || pending_inheritance(association)
}

async fn insert_session(
    conn: &mut SqliteConnection,
    id: Uuid,
    candidate: &SessionCandidate,
    grouping_revision: Revision,
    created_at: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO sessions (id, capture_key, grouping_revision, decision_revision, \
         provisional, date_basis, framing, created_at) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7)",
    )
    .bind(id.to_string())
    .bind(candidate.key.0.as_str())
    .bind(db_revision(grouping_revision)?)
    .bind(to_json(&candidate.provisional)?)
    .bind(candidate.date_basis.as_deref())
    .bind(candidate.framing.as_ref().map(to_json).transpose()?)
    .bind(created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn attach_members(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    members: &BTreeSet<Uuid>,
) -> Result<()> {
    for asset in members {
        sqlx::query("INSERT OR IGNORE INTO session_members (session_id, asset_id) VALUES (?1, ?2)")
            .bind(session_id.to_string())
            .bind(asset.to_string())
            .execute(&mut *conn)
            .await?;
        sqlx::query("UPDATE assets SET session_id = ?1 WHERE id = ?2")
            .bind(session_id.to_string())
            .bind(asset.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

async fn insert_lineage(
    conn: &mut SqliteConnection,
    lineage: &SessionLineage,
    cause: Cause,
    created_at: &str,
) -> Result<()> {
    let lineage_id: i64 = sqlx::query_scalar(
        "INSERT INTO session_lineage (correction_id, cause, grouping_revision, predecessors, \
         successors, moved_assets, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING id",
    )
    .bind(lineage.correction_id.to_string())
    .bind(cause.label())
    .bind(db_revision(lineage.grouping_revision)?)
    .bind(to_json(&lineage.predecessors)?)
    .bind(to_json(&lineage.successors)?)
    .bind(to_json(&lineage.moved_assets)?)
    .bind(created_at)
    .fetch_one(&mut *conn)
    .await?;
    let roles = [("predecessor", &lineage.predecessors), ("successor", &lineage.successors)];
    for (role, ids) in roles {
        for id in ids {
            sqlx::query(
                "INSERT INTO lineage_sessions (lineage_id, session_id, role) VALUES (?1, ?2, ?3)",
            )
            .bind(lineage_id)
            .bind(id.to_string())
            .bind(role)
            .execute(&mut *conn)
            .await?;
        }
    }
    for id in &lineage.predecessors {
        sqlx::query("UPDATE sessions SET superseded_by = ?1 WHERE id = ?2")
            .bind(lineage_id)
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

async fn current_session_of(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
) -> Result<HashMap<Uuid, Uuid>> {
    let rows = sqlx::query(
        "SELECT id, session_id FROM assets WHERE session_id IS NOT NULL \
         AND id IN (SELECT value FROM json_each(?1))",
    )
    .bind(json_ids(ids)?)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                parse_uuid(&row.try_get::<String, _>("id")?)?,
                parse_uuid(&row.try_get::<String, _>("session_id")?)?,
            ))
        })
        .collect()
}

/// Current sessions with this capture key that can still absorb new assets. A
/// session whose assets all belong to Retired locations never does: re-registered
/// copies of a retired folder form new sessions from their own evidence and
/// inherit none of its associations (LIB-FR-15, D11).
async fn current_sessions_with_key(
    conn: &mut SqliteConnection,
    key: &CaptureKey,
) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT s.id FROM sessions s WHERE s.capture_key = ?1 AND s.superseded_by IS NULL \
         AND EXISTS (SELECT 1 FROM assets a JOIN locations l ON l.id = a.location_id \
         WHERE a.session_id = s.id AND l.lifecycle = 'active')",
    )
    .bind(key.0.as_str())
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

async fn current_members(conn: &mut SqliteConnection, session_id: Uuid) -> Result<BTreeSet<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM assets WHERE session_id = ?1")
        .bind(session_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// A session's live current members: Trashed ones are in no session read,
/// assessment basis or total (LIB-FR-18).
async fn current_member_assets(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<Asset>> {
    let rows = sqlx::query(asset_sql!(live "WHERE a.session_id = ?1 ORDER BY a.id"))
        .bind(session_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(asset_from_row).collect()
}

/// The session's live copies are all available, as its summary reads it.
///
/// # Errors
/// `SourceUnavailable` naming the session and its availability otherwise.
pub(crate) async fn require_available_session(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<()> {
    match session_availability(&current_member_assets(conn, session_id).await?) {
        Availability::Available => Ok(()),
        state => Err(LibraryError::SourceUnavailable(format!("session {session_id} is {state:?}"))),
    }
}

async fn load_session_row(conn: &mut SqliteConnection, id: Uuid) -> Result<SessionRow> {
    let row = sqlx::query(
        "SELECT id, capture_key, grouping_revision, decision_revision, provisional, date_basis, \
         framing, name, notes, superseded_by FROM sessions WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("session {id}")))?;
    let members: Vec<String> = sqlx::query_scalar(
        "SELECT asset_id FROM session_members WHERE session_id = ?1 ORDER BY asset_id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut asset_ids = members.iter().map(|id| parse_uuid(id)).collect::<Result<Vec<_>>>()?;
    asset_ids.sort_unstable();
    Ok(SessionRow {
        session: Session {
            id,
            key: CaptureKey(row.try_get("capture_key")?),
            grouping_revision: revision(row.try_get("grouping_revision")?)?,
            decision_revision: revision(row.try_get("decision_revision")?)?,
            asset_ids,
            provisional: from_json(&row.try_get::<String, _>("provisional")?)?,
            date_basis: row.try_get("date_basis")?,
            framing: row
                .try_get::<Option<String>, _>("framing")?
                .as_deref()
                .map(from_json)
                .transpose()?,
            name: row.try_get("name")?,
            notes: row.try_get("notes")?,
        },
        superseded_by: row.try_get("superseded_by")?,
    })
}

async fn load_sessions(conn: &mut SqliteConnection, ids: &[Uuid]) -> Result<Vec<Session>> {
    let mut sessions = Vec::with_capacity(ids.len());
    for id in ids {
        sessions.push(load_session_row(conn, *id).await?.session);
    }
    Ok(sessions)
}

async fn lineage_successors(conn: &mut SqliteConnection, lineage_id: i64) -> Result<Vec<Uuid>> {
    let successors: String =
        sqlx::query_scalar("SELECT successors FROM session_lineage WHERE id = ?1")
            .bind(lineage_id)
            .fetch_one(&mut *conn)
            .await?;
    from_json(&successors)
}

async fn session_lineage(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<SessionLineage>> {
    let rows = sqlx::query(
        "SELECT DISTINCT l.id, l.correction_id, l.grouping_revision, l.predecessors, \
         l.successors, l.moved_assets FROM session_lineage l \
         JOIN lineage_sessions ls ON ls.lineage_id = l.id WHERE ls.session_id = ?1 ORDER BY l.id",
    )
    .bind(session_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(SessionLineage {
                correction_id: parse_uuid(&row.try_get::<String, _>("correction_id")?)?,
                predecessors: from_json(&row.try_get::<String, _>("predecessors")?)?,
                successors: from_json(&row.try_get::<String, _>("successors")?)?,
                moved_assets: from_json(&row.try_get::<String, _>("moved_assets")?)?,
                grouping_revision: revision(row.try_get("grouping_revision")?)?,
            })
        })
        .collect()
}

async fn successors_of(conn: &mut SqliteConnection, row: &SessionRow) -> Result<Vec<Uuid>> {
    match row.superseded_by {
        Some(lineage) => lineage_successors(conn, lineage).await,
        None => Ok(Vec::new()),
    }
}

/// The row's recorded members within `members`, with the row's asset ids
/// narrowed to them, so no Trashed id leaks into a live read or the reverse.
async fn scoped_members<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    row: &mut SessionRow,
    members: Members,
) -> Result<Vec<T>> {
    let ids: BTreeSet<Uuid> = row.session.asset_ids.iter().copied().collect();
    let assets: Vec<T> =
        load_copies(conn, &ids).await?.into_iter().filter(|asset| members.holds(asset)).collect();
    let kept: BTreeSet<Uuid> = assets.iter().map(CaptureCopy::id).collect();
    row.session.asset_ids.retain(|id| kept.contains(id));
    Ok(assets)
}

/// Summaries of these sessions over their `members`, with one D16 view for the
/// whole request. A summary reads only [`CopyBrief`]s; each session's copies
/// are one span of the request's copies.
async fn summarize_rows(
    conn: &mut SqliteConnection,
    mut rows: Vec<SessionRow>,
    members: Members,
) -> Result<Vec<SessionSummary>> {
    let mut spans = Vec::with_capacity(rows.len());
    let mut all: Vec<CopyBrief> = Vec::new();
    for row in &mut rows {
        let start = all.len();
        all.extend(scoped_members::<CopyBrief>(conn, row, members).await?);
        spans.push(start..all.len());
    }
    let sessions: Vec<Uuid> = rows.iter().map(|row| row.session.id).collect();
    let view = CaptureView::read(conn, &sessions, &all).await?;
    let mut duplicates = match members {
        Members::Live => storage_overview::session_duplicates(conn, &sessions).await?,
        Members::Trashed => HashMap::new(),
    };
    let mut summaries = Vec::with_capacity(rows.len());
    // Quality and measurements read the copies' decisions and fingerprints.
    let full: HashMap<Uuid, Asset> = load_copies::<Asset>(conn, &view.copy_ids())
        .await?
        .into_iter()
        .map(|asset| (asset.id, asset))
        .collect();
    for (row, span) in rows.into_iter().zip(spans) {
        let successors = successors_of(conn, &row).await?;
        let mut summary = view.summary(row, &all[span.clone()], successors, members);
        summary.rig = sessions_browse::session_rig(conn, summary.session.id).await?;
        summary.duplicates = duplicates.remove(&summary.session.id);
        view.fill_quality(conn, &mut summary, &all[span], members, &full).await?;
        summaries.push(summary);
    }
    Ok(summaries)
}

/// The worst availability among a session's copies that are neither retired nor
/// Trashed. When none is: Retired if any copy is, otherwise Trashed (a summary
/// of the "Trashed" filter).
fn session_availability<T: CaptureCopy>(assets: &[T]) -> Availability {
    let live: Vec<Availability> = assets
        .iter()
        .map(CaptureCopy::availability)
        .filter(|state| !matches!(state, Availability::Retired | Availability::Trashed))
        .collect();
    if live.is_empty() && !assets.is_empty() {
        return if assets.iter().any(|asset| asset.availability() == Availability::Retired) {
            Availability::Retired
        } else {
            Availability::Trashed
        };
    }
    [
        Availability::Offline,
        Availability::IdentityConflict,
        Availability::Unreadable,
        Availability::Missing,
    ]
    .into_iter()
    .find(|state| live.contains(state))
    .unwrap_or(Availability::Available)
}

// ---------------------------------------------------------------------------
// Asset rows and corrections
// ---------------------------------------------------------------------------

async fn load_asset(conn: &mut SqliteConnection, id: Uuid) -> Result<Asset> {
    let row = sqlx::query(asset_sql!("WHERE a.id = ?1"))
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("asset {id}")))?;
    asset_from_row(&row)
}

async fn load_assets(conn: &mut SqliteConnection, ids: &BTreeSet<Uuid>) -> Result<Vec<Asset>> {
    load_copies(conn, ids).await
}

/// Every recorded copy (Trashed ones included) with these ids, by id.
///
/// # Errors
/// `NotFound` when any id has no record.
async fn load_copies<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
) -> Result<Vec<T>> {
    let rows = sqlx::query(T::RECORDED_BY_IDS).bind(json_ids(ids)?).fetch_all(&mut *conn).await?;
    if rows.len() != ids.len() {
        return Err(LibraryError::NotFound("one or more assets".into()));
    }
    rows.iter().map(T::from_row).collect()
}

async fn location_assets(conn: &mut SqliteConnection, location_id: Uuid) -> Result<Vec<Asset>> {
    let rows = sqlx::query(asset_sql!("WHERE a.location_id = ?1 ORDER BY a.path_key"))
        .bind(location_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(asset_from_row).collect()
}

/// A recorded copy as D16 grouping, scoping and session summaries read it: a
/// full [`Asset`], or a [`CopyBrief`] for reads that need no observation.
trait CaptureCopy: Clone + Send + Sync {
    /// Every recorded copy with the ids bound as a JSON array, by id.
    const RECORDED_BY_IDS: &'static str;
    /// See [`COPIES_BY_DIGEST`].
    const BY_DIGEST: &'static str;
    /// See [`ASSETS_BY_IDS`].
    const BY_IDS: &'static str;

    fn from_row(row: &SqliteRow) -> Result<Self>;
    fn id(&self) -> Uuid;
    fn location_id(&self) -> Uuid;
    fn availability(&self) -> Availability;
    fn content_sha256(&self) -> Option<&str>;
    fn last_observed_at(&self) -> &String;
}

impl CaptureCopy for Asset {
    const RECORDED_BY_IDS: &'static str =
        asset_sql!("WHERE a.id IN (SELECT value FROM json_each(?1)) ORDER BY a.id");
    const BY_DIGEST: &'static str = COPIES_BY_DIGEST;
    const BY_IDS: &'static str = ASSETS_BY_IDS;

    fn from_row(row: &SqliteRow) -> Result<Self> {
        asset_from_row(row)
    }
    fn id(&self) -> Uuid {
        self.id
    }
    fn location_id(&self) -> Uuid {
        self.location_id
    }
    fn availability(&self) -> Availability {
        self.availability
    }
    fn content_sha256(&self) -> Option<&str> {
        self.fingerprint.content_sha256.as_deref()
    }
    fn last_observed_at(&self) -> &String {
        &self.last_observed_at
    }
}

/// The columns of a copy a session summary reads, without the observation and
/// fingerprint JSON a full [`Asset`] decodes: a 20,000-frame Sessions page
/// would otherwise decode tens of megabytes it never shows.
#[derive(Clone, Debug)]
struct CopyBrief {
    id: Uuid,
    location_id: Uuid,
    availability: Availability,
    /// The recorded fingerprint's digest (the generated `content_sha256` column).
    content_sha256: Option<String>,
    last_observed_at: String,
}

impl CaptureCopy for CopyBrief {
    const RECORDED_BY_IDS: &'static str =
        asset_sql!(brief "WHERE a.id IN (SELECT value FROM json_each(?1)) ORDER BY a.id");
    const BY_DIGEST: &'static str = BRIEFS_BY_DIGEST;
    const BY_IDS: &'static str = BRIEFS_BY_IDS;

    fn from_row(row: &SqliteRow) -> Result<Self> {
        Ok(Self {
            id: parse_uuid(&row.try_get::<String, _>("id")?)?,
            location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
            availability: read_availability(row)?,
            content_sha256: row.try_get("content_sha256")?,
            last_observed_at: row.try_get("last_observed_at")?,
        })
    }
    fn id(&self) -> Uuid {
        self.id
    }
    fn location_id(&self) -> Uuid {
        self.location_id
    }
    fn availability(&self) -> Availability {
        self.availability
    }
    fn content_sha256(&self) -> Option<&str> {
        self.content_sha256.as_deref()
    }
    fn last_observed_at(&self) -> &String {
        &self.last_observed_at
    }
}

/// A copy's availability as reads report it, from its stored state and its
/// location's (`asset_sql!` columns).
fn read_availability(row: &SqliteRow) -> Result<Availability> {
    let stored: Availability = from_text(&row.try_get::<String, _>("availability")?)?;
    let location: Availability = from_text(&row.try_get::<String, _>("location_availability")?)?;
    let lifecycle: LocationLifecycle = from_text(&row.try_get::<String, _>("location_lifecycle")?)?;
    // A Trashed copy reads Trashed whatever its location reads: the user moved it
    // to the OS Trash, so that wins even over a retired location. Otherwise a
    // retired location's copies read Retired, never Missing; the stored state
    // stays as their last observation.
    Ok(match (lifecycle, location, stored) {
        (_, _, Availability::Trashed) => Availability::Trashed,
        (LocationLifecycle::Retired, _, _) => Availability::Retired,
        (_, Availability::Available, stored) | (_, _, stored @ Availability::Missing) => stored,
        (_, location, _) => location,
    })
}

/// A copy as a scan judges it: with its stored item state instead of the state
/// reads report. A scan's first batch marks a remounted location observed only
/// after it decided which files to hash and restore, so until then the location
/// still reads Offline, which masks an item a scan found Unreadable or in an
/// identity conflict (the restore invariant at `restore_needs_read`).
fn scan_asset_from_row(row: &SqliteRow) -> Result<Asset> {
    let mut asset = asset_from_row(row)?;
    asset.availability = from_text(&row.try_get::<String, _>("availability")?)?;
    Ok(asset)
}

fn asset_from_row(row: &SqliteRow) -> Result<Asset> {
    let availability = read_availability(row)?;
    let quality_basis: Option<String> = row.try_get("quality_basis")?;
    Ok(Asset {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
        relative_path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
        fingerprint: from_json(&row.try_get::<String, _>("fingerprint")?)?,
        observation_revision: revision(row.try_get("observation_revision")?)?,
        decision_revision: revision(row.try_get("decision_revision")?)?,
        format: from_text(&row.try_get::<String, _>("format")?)?,
        availability,
        observed: from_json(&row.try_get::<String, _>("observed")?)?,
        effective: from_json(&row.try_get::<String, _>("effective")?)?,
        quality: from_text(&row.try_get::<String, _>("quality")?)?,
        quality_basis: quality_basis.as_deref().map(from_json).transpose()?,
        verification_pending: row.try_get::<i64, _>("verification_pending")? == 1,
        last_observed_at: row.try_get("last_observed_at")?,
        last_verified_at: row.try_get("last_verified_at")?,
    })
}

/// Compare observations; an expectation without a digest accepts the recorded
/// digest of otherwise identical evidence, but differing digests never match.
fn fingerprint_matches(
    current: &ObservationFingerprint,
    expected: &ObservationFingerprint,
) -> bool {
    if expected.content_sha256.is_none() && current.content_sha256.is_some() {
        let mut enriched = expected.clone();
        enriched.content_sha256.clone_from(&current.content_sha256);
        return current.equivalent(&enriched);
    }
    if current.content_sha256.is_none() && expected.content_sha256.is_some() {
        let mut enriched = current.clone();
        enriched.content_sha256.clone_from(&expected.content_sha256);
        return enriched.equivalent(expected);
    }
    current.equivalent(expected)
}

/// # Errors
/// `InvalidInput` naming the empty `expected` list, or the
/// `expected.<index>.assetId` listed again.
fn require_unique_assets(expected: &[ExpectedAsset]) -> Result<()> {
    const MESSAGE: &str = "expected assets must be unique and non-empty";
    if expected.is_empty() {
        return Err(LibraryError::invalid_field("expected", MESSAGE));
    }
    let mut seen = BTreeSet::new();
    if let Some(index) = expected.iter().position(|item| !seen.insert(item.asset_id)) {
        return Err(LibraryError::invalid_field(&format!("expected.{index}.assetId"), MESSAGE));
    }
    Ok(())
}

async fn check_expected_assets(
    conn: &mut SqliteConnection,
    expected: &[ExpectedAsset],
) -> Result<Vec<Asset>> {
    require_unique_assets(expected)?;
    let mut assets = Vec::with_capacity(expected.len());
    for item in expected {
        let asset = load_asset(conn, item.asset_id).await?;
        require_decidable(&asset)?;
        if asset.decision_revision != item.decision_revision
            || !fingerprint_matches(&asset.fingerprint, &item.fingerprint)
        {
            return Err(conflict(asset.id, asset.decision_revision));
        }
        assets.push(asset);
    }
    Ok(assets)
}

/// Refuse a new decision or correction on a copy of a retired location or a
/// Trashed frame (LIB-FR-18), naming the copy.
fn require_decidable(asset: &Asset) -> Result<()> {
    let refusal = match asset.availability {
        Availability::Retired => "is a copy of a retired location",
        Availability::Trashed => "is Trashed",
        _ => return Ok(()),
    };
    Err(scoped(
        LibraryError::InvalidInput(format!(
            "asset {} {refusal} and takes no new decision",
            asset.id
        )),
        asset.relative_path.clone(),
        Some(asset.id),
    ))
}

fn capture_fields() -> Result<BTreeSet<String>> {
    let value = serde_json::to_value(CaptureMetadata::default())?;
    Ok(value
        .as_object()
        .map(|object| object.keys().filter(|key| *key != "raw").cloned().collect())
        .unwrap_or_default())
}

fn validate_correction_request(
    expected: &[ExpectedAsset],
    corrections: &[CorrectionInput],
) -> Result<()> {
    require_unique_assets(expected)?;
    if corrections.is_empty() {
        return Err(LibraryError::invalid_field("corrections", "no corrections supplied"));
    }
    let fields = capture_fields()?;
    let ids: BTreeSet<Uuid> = expected.iter().map(|item| item.asset_id).collect();
    let mut targets = BTreeSet::new();
    for (index, correction) in corrections.iter().enumerate() {
        let refuse = |name: &str, message: String| {
            Err(LibraryError::invalid_field(&format!("corrections.{index}.{name}"), message))
        };
        if !fields.contains(&correction.field) {
            return refuse(
                "field",
                format!("{} is not a correctable capture field", correction.field),
            );
        }
        if !ids.contains(&correction.asset_id) {
            return refuse(
                "assetId",
                format!("correction for asset {} lacks an expected revision", correction.asset_id),
            );
        }
        if !targets.insert((correction.asset_id, correction.field.as_str())) {
            return refuse("field", "duplicate correction field".into());
        }
    }
    Ok(())
}

fn same_expectations(reviewed: &[ExpectedAsset], supplied: &[ExpectedAsset]) -> bool {
    let index = |items: &[ExpectedAsset]| -> BTreeMap<Uuid, (Revision, ObservationFingerprint)> {
        items
            .iter()
            .map(|item| (item.asset_id, (item.decision_revision, item.fingerprint.clone())))
            .collect()
    };
    let (reviewed, supplied) = (index(reviewed), index(supplied));
    reviewed.len() == supplied.len()
        && reviewed.iter().all(|(id, (revision, fingerprint))| {
            supplied.get(id).is_some_and(|(other, expected)| {
                other == revision && fingerprint_matches(fingerprint, expected)
            })
        })
}

/// `error` from applying one asset's `corrections`, each with its position
/// in the request, naming the correction whose value alone is refused as
/// `corrections.<index>.value` (063 FR-045): the one refused for the same
/// reason, else the first refused at all.
fn refused_value(error: LibraryError, corrections: &[(usize, &CorrectionInput)]) -> LibraryError {
    let LibraryError::InvalidInput(message) = &error else {
        return error;
    };
    let alone = |correction: &CorrectionInput| {
        let alone = [(correction.field.clone(), correction.value.clone())];
        apply_corrections(&CaptureMetadata::default(), &alone).err()
    };
    let same = |refusal: &LibraryError| matches!(refusal, LibraryError::InvalidInput(other) if other == message);
    let refused = corrections
        .iter()
        .find(|(_, correction)| alone(correction).is_some_and(|refusal| same(&refusal)))
        .or_else(|| corrections.iter().find(|(_, correction)| alone(correction).is_some()));
    match refused {
        Some((index, _)) => error.within_field(&format!("corrections.{index}.value")),
        None => error,
    }
}

fn apply_corrections(
    observed: &CaptureMetadata,
    corrections: &[(String, serde_json::Value)],
) -> Result<CaptureMetadata> {
    if corrections.is_empty() {
        return Ok(observed.clone());
    }
    let mut value = serde_json::to_value(observed)?;
    let object = value.as_object_mut().ok_or_else(|| {
        LibraryError::PersistenceFailure("capture metadata is not an object".into())
    })?;
    for (field, corrected) in corrections {
        if field == "raw" || !object.contains_key(field) {
            return Err(LibraryError::InvalidInput(format!("{field} is not a correctable field")));
        }
        object.insert(field.clone(), corrected.clone());
    }
    let effective: CaptureMetadata = serde_json::from_value(value)
        .map_err(|error| LibraryError::InvalidInput(format!("correction value type: {error}")))?;
    if effective.exposure_seconds.is_some_and(|seconds| seconds < 0.0) {
        return Err(LibraryError::InvalidInput("exposure cannot be negative".into()));
    }
    Ok(effective)
}

async fn effective_metadata(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    observed: &CaptureMetadata,
) -> Result<CaptureMetadata> {
    let rows = sqlx::query(
        "SELECT field, value FROM corrections c WHERE c.asset_id = ?1 AND c.id = \
         (SELECT MAX(id) FROM corrections WHERE asset_id = c.asset_id AND field = c.field) \
         ORDER BY field",
    )
    .bind(asset_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let corrections = rows
        .iter()
        .map(|row| {
            Ok((
                row.try_get::<String, _>("field")?,
                from_json(&row.try_get::<String, _>("value")?)?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    apply_corrections(observed, &corrections)
}

/// A correction is the user's write: the sessions its frames are in keep
/// their decisions while an import job holds them ([`SessionWrite::User`]).
async fn guard_corrected_sessions(
    conn: &mut SqliteConnection,
    corrections: &[CorrectionInput],
) -> Result<()> {
    for correction in corrections {
        let session: Option<String> =
            sqlx::query_scalar("SELECT session_id FROM assets WHERE id = ?1")
                .bind(correction.asset_id.to_string())
                .fetch_optional(&mut *conn)
                .await?
                .flatten();
        if let Some(session) = session {
            import::guard_session_write(conn, parse_uuid(&session)?, SessionWrite::User).await?;
        }
    }
    Ok(())
}

async fn correct_in_txn<G>(
    conn: &mut SqliteConnection,
    expected: &[ExpectedAsset],
    corrections: &[CorrectionInput],
    suggested: &BTreeMap<Uuid, f64>,
    grouping: &mut G,
    correction_id: Uuid,
) -> Result<CorrectionOutcome>
where
    G: Grouping,
{
    check_expected_assets(conn, expected).await?;
    guard_corrected_sessions(conn, corrections).await?;
    let created_at = now()?;
    let mut by_asset: BTreeMap<Uuid, Vec<(usize, &CorrectionInput)>> = BTreeMap::new();
    for (index, correction) in corrections.iter().enumerate() {
        by_asset.entry(correction.asset_id).or_default().push((index, correction));
    }
    let mut changed = BTreeSet::new();
    let mut before = BTreeMap::new();
    for (asset_id, items) in &by_asset {
        let asset = load_asset(conn, *asset_id).await?;
        let decision_revision = asset.decision_revision + 1;
        for (_, item) in items {
            // `suggested` names the frames whose value is an accepted
            // suggestion, with the confidence it carried; any other
            // correction is the user's own edit.
            let confidence = suggested.get(asset_id).copied();
            sqlx::query(
                "INSERT INTO corrections (correction_id, asset_id, field, value, \
                 decision_revision, observation_basis, created_at, source, confidence) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind(correction_id.to_string())
            .bind(asset_id.to_string())
            .bind(item.field.as_str())
            .bind(to_json(&item.value)?)
            .bind(db_revision(decision_revision)?)
            .bind(to_json(&asset.fingerprint)?)
            .bind(created_at.as_str())
            .bind(if confidence.is_some() { "heuristic_suggestion" } else { "manual_override" })
            .bind(confidence)
            .execute(&mut *conn)
            .await?;
        }
        let effective = effective_metadata(conn, *asset_id, &asset.observed)
            .await
            .map_err(|error| refused_value(error, items))?;
        sqlx::query("UPDATE assets SET effective = ?1, decision_revision = ?2 WHERE id = ?3")
            .bind(to_json(&effective)?)
            .bind(db_revision(decision_revision)?)
            .bind(asset_id.to_string())
            .execute(&mut *conn)
            .await?;
        if effective != asset.effective {
            changed.insert(*asset_id);
            before.insert(*asset_id, asset);
        }
    }
    let regrouped =
        regroup(conn, &changed, &before, grouping, Cause::Correction(correction_id)).await?;
    let (lineage, project_consequences) = match regrouped {
        Some(Regrouped { lineage, consequences }) => (Some(lineage), consequences),
        None => (None, Vec::new()),
    };
    invalidate_inferences(conn, &changed).await?;
    let ids: BTreeSet<Uuid> = by_asset.keys().copied().collect();
    let assets = load_assets(conn, &ids).await?;
    let current: BTreeSet<Uuid> = current_session_of(conn, &ids).await?.into_values().collect();
    let current: Vec<Uuid> = current.into_iter().collect();
    let sessions = load_sessions(conn, &current).await?;
    let predecessors = match &lineage {
        Some(lineage) => load_sessions(conn, &lineage.predecessors).await?,
        None => Vec::new(),
    };
    Ok(CorrectionOutcome {
        correction_id,
        assets,
        sessions,
        predecessors,
        lineage,
        project_consequences,
    })
}

/// The committed revision of every Project, read before a correction's carry
/// advances the ones it writes.
async fn project_revisions(conn: &mut SqliteConnection) -> Result<BTreeMap<Uuid, Revision>> {
    let rows = sqlx::query("SELECT id, revision FROM projects").fetch_all(&mut *conn).await?;
    rows.iter()
        .map(|row| {
            Ok((parse_uuid(&row.try_get::<String, _>("id")?)?, revision(row.try_get("revision")?)?))
        })
        .collect()
}

/// The first Project whose reviewed consequence no longer holds, if any. Rows
/// are matched by Project and replaced session, so an added or removed hold
/// names the Project that gained or lost it. Session ids are new on every run,
/// so a successor is compared by `successor_keys` (its frames and the place it
/// takes); every other field is compared as reviewed.
fn changed_project(
    reviewed: &[ProjectConsequence],
    current: &[ProjectConsequence],
) -> Option<Uuid> {
    let stable = |items: &[ProjectConsequence]| -> BTreeMap<(Uuid, Uuid), ProjectConsequence> {
        items
            .iter()
            .cloned()
            .map(|mut item| {
                item.successor_session_ids.clear();
                ((item.project_id, item.predecessor_session_id), item)
            })
            .collect()
    };
    let (reviewed, current) = (stable(reviewed), stable(current));
    reviewed
        .keys()
        .chain(current.keys())
        .filter(|key| reviewed.get(key) != current.get(key))
        .min()
        .map(|(project, _)| *project)
}

/// Inferred (non-Confirmed) associations of the current sessions holding changed
/// assets were assessed on other evidence; they are marked `NeedsReview` in the
/// same transaction so coverage never counts them. Their recorded basis stays
/// the historical one they were assessed against until a fresh assessment is
/// recorded. Confirmed and already invalidated associations are left untouched.
async fn invalidate_inferences(
    conn: &mut SqliteConnection,
    changed: &BTreeSet<Uuid>,
) -> Result<()> {
    // Every regroup ends here: hold the sessions it made visible for the
    // started imports their landed lights belong to, in its transaction.
    import::publish_holds(conn).await?;
    if changed.is_empty() {
        return Ok(());
    }
    let sessions: BTreeSet<Uuid> = current_session_of(conn, changed).await?.into_values().collect();
    let updated_at = now()?;
    for session in sessions {
        // shortcut: a session another import holds keeps its suggestions;
        // the refresh after that import settles reassesses its Target.
        if import::held_by_another(conn, session).await? {
            continue;
        }
        for mut association in load_associations(conn, session).await? {
            if matches!(
                association.state,
                AssociationState::Confirmed | AssociationState::NeedsReview
            ) {
                continue;
            }
            association.state = AssociationState::NeedsReview;
            upsert_association(conn, &association, &updated_at).await?;
        }
    }
    Ok(())
}

async fn load_preview(conn: &mut SqliteConnection, id: Uuid) -> Result<CorrectionPreview> {
    let row = sqlx::query("SELECT * FROM correction_previews WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("correction preview {id}")))?;
    let confirmed: Option<String> = row.try_get("correction_id")?;
    Ok(CorrectionPreview {
        id,
        expected: from_json(&row.try_get::<String, _>("expected")?)?,
        corrections: from_json(&row.try_get::<String, _>("corrections")?)?,
        proposal: from_json(&row.try_get::<String, _>("proposal")?)?,
        confirmed_correction: confirmed.as_deref().map(parse_uuid).transpose()?,
        created_at: row.try_get("created_at")?,
    })
}

async fn decide_quality(
    conn: &mut SqliteConnection,
    asset: &Asset,
    quality: Quality,
    digest: Option<&(String, ObservationFingerprint)>,
    decided_at: &str,
) -> Result<()> {
    let decision_revision = asset.decision_revision + 1;
    let (fingerprint, basis) = if quality == Quality::Unreviewed {
        (asset.fingerprint.clone(), None)
    } else {
        let (sha256, hashed) = digest.ok_or_else(|| {
            LibraryError::NoByteProof("a reviewed decision needs a current content digest".into())
        })?;
        if !fingerprint_matches(&asset.fingerprint, hashed) {
            return Err(conflict(asset.id, asset.decision_revision));
        }
        let root = SourceRoot::new(load_location(conn, asset.location_id).await?)?;
        require_unchanged_contained(
            &root,
            &asset.relative_path.relative_path()?,
            &asset.fingerprint,
        )?;
        let mut bound = asset.fingerprint.clone();
        bound.content_sha256 = Some(sha256.clone());
        (bound.clone(), Some(bound))
    };
    let basis = basis.as_ref().map(to_json).transpose()?;
    // Review hashed the bytes: its time is their last completed verification.
    let verified_at = (quality != Quality::Unreviewed).then_some(decided_at);
    sqlx::query(
        "UPDATE assets SET fingerprint = ?1, quality = ?2, quality_basis = ?3, \
         decision_revision = ?4, verification_pending = 0, \
         last_verified_at = coalesce(?5, last_verified_at) WHERE id = ?6",
    )
    .bind(to_json(&fingerprint)?)
    .bind(to_text(&quality)?)
    .bind(basis.as_deref())
    .bind(db_revision(decision_revision)?)
    .bind(verified_at)
    .bind(asset.id.to_string())
    .execute(&mut *conn)
    .await?;
    if let Some(sha256) = fingerprint.content_sha256.as_deref().filter(|_| verified_at.is_some()) {
        // The decision hashed the bytes with no epoch: it reconciles, never binds.
        measurements::reconcile_hashed(conn, asset.id, sha256).await?;
    }
    sqlx::query(
        "INSERT INTO quality_decisions (asset_id, quality, basis, decision_revision, decided_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(asset.id.to_string())
    .bind(to_text(&quality)?)
    .bind(basis.as_deref())
    .bind(db_revision(decision_revision)?)
    .bind(decided_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Targets, equipment and associations helpers
// ---------------------------------------------------------------------------

fn next_revision(
    id: Uuid,
    current: Option<i64>,
    expected: Option<Revision>,
    what: &str,
) -> Result<Revision> {
    match (current.map(revision).transpose()?, expected) {
        (None, None) => Ok(1),
        (None, Some(_)) => Err(LibraryError::NotFound(format!("{what} {id}"))),
        (Some(current), Some(expected)) if current == expected => Ok(current + 1),
        (Some(current), _) => Err(conflict(id, current)),
    }
}

fn validate_target(candidate: &TargetCandidate) -> Result<()> {
    if candidate.designation.trim().is_empty() {
        return Err(LibraryError::invalid_field("designation", "target designation is empty"));
    }
    if let Some(coordinates) = &candidate.coordinates {
        let invalid = |field| Err(LibraryError::invalid_field(field, "invalid target coordinates"));
        if !(0.0..360.0).contains(&coordinates.ra_deg) {
            return invalid("coordinates.raDeg");
        }
        if !(-90.0..=90.0).contains(&coordinates.dec_deg) {
            return invalid("coordinates.decDeg");
        }
        if coordinates.frame.trim().is_empty() {
            return invalid("coordinates.frame");
        }
    }
    let mut keys = BTreeSet::new();
    if let Some(size) = &candidate.angular_size {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        if !positive(size.major_arcmin)
            || !size.minor_arcmin.is_none_or(positive)
            || !size.pa_deg.is_none_or(f64::is_finite)
        {
            return Err(LibraryError::invalid_field("angularSize", "invalid target angular size"));
        }
    }
    for (index, alias) in candidate.aliases.iter().enumerate() {
        if alias.normalized.is_empty() || !keys.insert(alias.normalized.as_str()) {
            return Err(LibraryError::invalid_field(
                &format!("aliases.{index}.normalized"),
                "alias keys must be non-empty and unique",
            ));
        }
    }
    Ok(())
}

async fn upsert_target(
    conn: &mut SqliteConnection,
    candidate: &TargetCandidate,
    decision_revision: Revision,
) -> Result<()> {
    let coordinates = candidate.coordinates.as_ref();
    let size = candidate.angular_size.as_ref();
    sqlx::query(
        "INSERT INTO targets (id, designation, common_name, object_type, ra_deg, dec_deg, frame, \
         provenance, provider_id, decision_revision, updated_at, size_major_arcmin, \
         size_minor_arcmin, size_pa_deg) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) \
         ON CONFLICT (id) DO UPDATE SET \
         designation = excluded.designation, common_name = excluded.common_name, \
         object_type = excluded.object_type, ra_deg = excluded.ra_deg, dec_deg = excluded.dec_deg, \
         frame = excluded.frame, provenance = excluded.provenance, \
         provider_id = excluded.provider_id, decision_revision = excluded.decision_revision, \
         updated_at = excluded.updated_at, size_major_arcmin = excluded.size_major_arcmin, \
         size_minor_arcmin = excluded.size_minor_arcmin, size_pa_deg = excluded.size_pa_deg",
    )
    .bind(candidate.id.to_string())
    .bind(candidate.designation.trim())
    .bind(candidate.common_name.as_deref())
    .bind(candidate.object_type.as_str())
    .bind(coordinates.map(|value| value.ra_deg))
    .bind(coordinates.map(|value| value.dec_deg))
    .bind(coordinates.map(|value| value.frame.as_str()))
    .bind(to_json(&candidate.provenance)?)
    .bind(candidate.provider_id.as_deref())
    .bind(db_revision(decision_revision)?)
    .bind(now()?)
    .bind(size.map(|value| value.major_arcmin))
    .bind(size.and_then(|value| value.minor_arcmin))
    .bind(size.and_then(|value| value.pa_deg))
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM target_aliases WHERE target_id = ?1")
        .bind(candidate.id.to_string())
        .execute(&mut *conn)
        .await?;
    for (position, alias) in (0_i64..).zip(&candidate.aliases) {
        sqlx::query(
            "INSERT INTO target_aliases (target_id, normalized, text, kind, provenance, position) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(candidate.id.to_string())
        .bind(alias.normalized.as_str())
        .bind(alias.text.as_str())
        .bind(alias.kind.as_str())
        .bind(to_json(&alias.provenance)?)
        .bind(position)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn load_target(conn: &mut SqliteConnection, id: Uuid) -> Result<TargetRecord> {
    #[cfg(feature = "test-counters")]
    test_pauses::target_read(id).await;
    let row = sqlx::query("SELECT * FROM targets WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("target {id}")))?;
    let aliases = sqlx::query(
        "SELECT text, normalized, kind, provenance FROM target_aliases WHERE target_id = ?1 \
         ORDER BY position",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|alias| {
        Ok(platevault_model::TargetAlias {
            text: alias.try_get("text")?,
            normalized: alias.try_get("normalized")?,
            kind: alias.try_get("kind")?,
            provenance: from_json(&alias.try_get::<String, _>("provenance")?)?,
        })
    })
    .collect::<Result<Vec<_>>>()?;
    let ra: Option<f64> = row.try_get("ra_deg")?;
    let dec: Option<f64> = row.try_get("dec_deg")?;
    let frame: Option<String> = row.try_get("frame")?;
    let coordinates = match (ra, dec, frame) {
        (Some(ra_deg), Some(dec_deg), Some(frame)) => {
            Some(platevault_model::SkyCoordinates { ra_deg, dec_deg, frame })
        }
        _ => None,
    };
    let angular_size = row.try_get::<Option<f64>, _>("size_major_arcmin")?.map(|major_arcmin| {
        Ok::<_, LibraryError>(platevault_model::AngularSize {
            major_arcmin,
            minor_arcmin: row.try_get("size_minor_arcmin")?,
            pa_deg: row.try_get("size_pa_deg")?,
        })
    });
    Ok(TargetRecord {
        candidate: TargetCandidate {
            id,
            designation: row.try_get("designation")?,
            aliases,
            common_name: row.try_get("common_name")?,
            object_type: row.try_get("object_type")?,
            coordinates,
            provenance: from_json(&row.try_get::<String, _>("provenance")?)?,
            provider_id: row.try_get("provider_id")?,
            angular_size: angular_size.transpose()?,
            catalogues: Vec::new(),
        },
        decision_revision: revision(row.try_get("decision_revision")?)?,
    })
}

async fn targets_in_cone(db: &mut SqliteConnection, cone: &TargetCone) -> Result<BTreeSet<Uuid>> {
    let rows = sqlx::query(
        "SELECT id, ra_deg, dec_deg FROM targets WHERE ra_deg IS NOT NULL \
         AND dec_deg BETWEEN ?1 AND ?2",
    )
    .bind(cone.dec_deg - cone.radius_deg)
    .bind(cone.dec_deg + cone.radius_deg)
    .fetch_all(&mut *db)
    .await?;
    let mut inside = BTreeSet::new();
    for row in &rows {
        let (ra, dec): (f64, f64) = (row.try_get("ra_deg")?, row.try_get("dec_deg")?);
        if within_cone(cone, ra, dec) {
            inside.insert(parse_uuid(&row.try_get::<String, _>("id")?)?);
        }
    }
    Ok(inside)
}

fn within_cone(cone: &TargetCone, ra_deg: f64, dec_deg: f64) -> bool {
    use skymath::{separation, Angle, Equatorial};
    let center =
        Equatorial::j2000(Angle::from_degrees(cone.ra_deg), Angle::from_degrees(cone.dec_deg));
    let point = Equatorial::j2000(Angle::from_degrees(ra_deg), Angle::from_degrees(dec_deg));
    match (center, point) {
        (Ok(center), Ok(point)) => separation(center, point).degrees() <= cone.radius_deg,
        _ => false,
    }
}

fn validate_equipment(equipment: &Equipment) -> Result<()> {
    if equipment.name.trim().is_empty() {
        return Err(LibraryError::invalid_field("name", "equipment name is empty"));
    }
    let positive = |value: Option<f64>| value.is_none_or(|value| value.is_finite() && value > 0.0);
    for (field, value) in
        [("focalLengthMm", equipment.focal_length_mm), ("pixelSizeUm", equipment.pixel_size_um)]
    {
        if !positive(value) {
            return Err(LibraryError::invalid_field(
                field,
                "equipment dimensions must be positive",
            ));
        }
    }
    for (field, value) in [
        ("sensorWidthPx", equipment.sensor_width_px),
        ("sensorHeightPx", equipment.sensor_height_px),
    ] {
        if value == Some(0) {
            return Err(LibraryError::invalid_field(field, "sensor size must be positive"));
        }
    }
    Ok(())
}

/// A rig whose latest version mounts a camera reads its kind and sensor from
/// that camera, so its own value is a fallback the save keeps as stored, never
/// read back: writing it must not change what the rig reads (§3.5).
macro_rules! keep_if_mounted {
    ($column:literal) => {
        concat!(
            "CASE WHEN (SELECT v.camera_id FROM rig_versions v \
             WHERE v.equipment_id = excluded.id ORDER BY v.valid_from DESC LIMIT 1) \
             IS NOT NULL THEN equipment.",
            $column,
            " ELSE excluded.",
            $column,
            " END"
        )
    };
}

async fn upsert_equipment(
    conn: &mut SqliteConnection,
    equipment: &Equipment,
    decision_revision: Revision,
) -> Result<()> {
    sqlx::query(concat!(
        "INSERT INTO equipment (id, name, camera, telescope, focal_length_mm, pixel_size_um, \
         sensor_width_px, sensor_height_px, color_kind, state, provenance, decision_revision, \
         updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
         ON CONFLICT (id) DO UPDATE SET \
         name = excluded.name, camera = excluded.camera, telescope = excluded.telescope, \
         focal_length_mm = excluded.focal_length_mm, \
         pixel_size_um = ",
        keep_if_mounted!("pixel_size_um"),
        ", \
         sensor_width_px = ",
        keep_if_mounted!("sensor_width_px"),
        ", \
         sensor_height_px = ",
        keep_if_mounted!("sensor_height_px"),
        ", \
         color_kind = ",
        keep_if_mounted!("color_kind"),
        ", \
         state = excluded.state, provenance = excluded.provenance, \
         decision_revision = excluded.decision_revision, updated_at = excluded.updated_at"
    ))
    .bind(equipment.id.to_string())
    .bind(equipment.name.trim())
    .bind(equipment.camera.as_deref())
    .bind(equipment.telescope.as_deref())
    .bind(equipment.focal_length_mm)
    .bind(equipment.pixel_size_um)
    .bind(equipment.sensor_width_px)
    .bind(equipment.sensor_height_px)
    .bind(equipment.color_kind.as_ref().map(to_text).transpose()?)
    .bind(to_text(&equipment.state)?)
    .bind(to_json(&equipment.provenance)?)
    .bind(db_revision(decision_revision)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A rig row with the camera its latest version mounts: the camera's kind and
/// sensor geometry are the source, and the rig's own values stand only where
/// the camera has none or no version mounts a camera (PLAN-EQ-FR-02/05).
macro_rules! equipment_select {
    () => {
        "SELECT e.*, c.color_kind AS camera_color_kind, \
         c.pixel_size_um AS camera_pixel_size_um, c.sensor_width_px AS camera_sensor_width_px, \
         c.sensor_height_px AS camera_sensor_height_px FROM equipment e \
         LEFT JOIN cameras c ON c.id = (SELECT v.camera_id FROM rig_versions v \
         WHERE v.equipment_id = e.id ORDER BY v.valid_from DESC LIMIT 1)"
    };
}

async fn load_equipment(conn: &mut SqliteConnection, id: Uuid) -> Result<Equipment> {
    let row = sqlx::query(concat!(equipment_select!(), " WHERE e.id = ?1"))
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("equipment {id}")))?;
    equipment_from_row(&row)
}

/// Every saved rig, by name and then id.
async fn load_all_equipment(conn: &mut SqliteConnection) -> Result<Vec<Equipment>> {
    let rows = sqlx::query(concat!(equipment_select!(), " ORDER BY e.name, e.id"))
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(equipment_from_row).collect()
}

fn equipment_from_row(row: &SqliteRow) -> Result<Equipment> {
    Ok(Equipment {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        camera: row.try_get("camera")?,
        telescope: row.try_get("telescope")?,
        focal_length_mm: row.try_get("focal_length_mm")?,
        pixel_size_um: camera_or_rig(row, "pixel_size_um")?,
        sensor_width_px: camera_or_rig(row, "sensor_width_px")?,
        sensor_height_px: camera_or_rig(row, "sensor_height_px")?,
        color_kind: camera_or_rig::<String>(row, "color_kind")?
            .as_deref()
            .map(from_text)
            .transpose()?,
        decision_revision: revision(row.try_get("decision_revision")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        provenance: from_json(&row.try_get::<String, _>("provenance")?)?,
    })
}

/// A rig field from `equipment_select!`: the mounted camera's value, else
/// the rig's own.
fn camera_or_rig<'r, T>(row: &'r SqliteRow, column: &str) -> Result<Option<T>>
where
    T: sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
{
    let camera: Option<T> = row.try_get(format!("camera_{column}").as_str())?;
    match camera {
        Some(value) => Ok(Some(value)),
        None => Ok(row.try_get(column)?),
    }
}

const fn kind_text(kind: AssociationKind) -> &'static str {
    match kind {
        AssociationKind::Target => "target",
        AssociationKind::Equipment => "equipment",
    }
}

async fn require_subject(
    conn: &mut SqliteConnection,
    kind: AssociationKind,
    subject: Uuid,
) -> Result<()> {
    match kind {
        AssociationKind::Target => load_target(conn, subject).await.map(drop),
        AssociationKind::Equipment => load_equipment(conn, subject).await.map(drop),
    }
}

async fn check_expected_sessions(
    conn: &mut SqliteConnection,
    expected: &[ExpectedSession],
) -> Result<Vec<Session>> {
    let mut seen = BTreeSet::new();
    if expected.is_empty() || !expected.iter().all(|item| seen.insert(item.session_id)) {
        return Err(LibraryError::InvalidInput(
            "expected sessions must be unique and non-empty".into(),
        ));
    }
    let mut sessions = Vec::with_capacity(expected.len());
    for item in expected {
        let row = load_session_row(conn, item.session_id).await?;
        if let Some(lineage) = row.superseded_by {
            return Err(LibraryError::Conflict {
                id: item.session_id,
                current: row.session.grouping_revision,
                successors: lineage_successors(conn, lineage).await?,
            });
        }
        if row.session.grouping_revision != item.grouping_revision
            || row.session.decision_revision != item.decision_revision
        {
            return Err(conflict(item.session_id, row.session.decision_revision));
        }
        sessions.push(row.session);
    }
    Ok(sessions)
}

async fn member_basis(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<BTreeMap<Uuid, ObservationFingerprint>> {
    Ok(current_member_assets(conn, session_id)
        .await?
        .into_iter()
        .map(|asset| (asset.id, asset.fingerprint))
        .collect())
}

async fn confirm_one(
    conn: &mut SqliteConnection,
    session: &Session,
    kind: AssociationKind,
    subject: Uuid,
    updated_at: &str,
) -> Result<Association> {
    let decision_revision = session.decision_revision + 1;
    let prior = load_association(conn, session.id, kind).await?;
    // The first confirmation keeps what was recorded before it; a later one
    // keeps that snapshot rather than the user's own earlier choice.
    let recorded = match &prior {
        Some(prior) if prior.state == AssociationState::Confirmed => prior.recorded.clone(),
        Some(prior) => Some(RecordedAssociation {
            subject_id: prior.subject_id,
            state: prior.state.clone(),
            evidence: prior.evidence.clone(),
            provenance: prior.provenance.clone(),
        }),
        None => Some(RecordedAssociation {
            subject_id: None,
            state: AssociationState::Unresolved,
            evidence: Vec::new(),
            provenance: Provenance::Inferred { rule: "none-recorded".into() },
        }),
    };
    let evidence = prior
        .filter(|prior| prior.subject_id == Some(subject))
        .map(|prior| prior.evidence)
        .unwrap_or_default();
    let association = Association {
        session_id: session.id,
        kind,
        subject_id: Some(subject),
        state: AssociationState::Confirmed,
        evidence,
        provenance: Provenance::User,
        observation_basis: member_basis(conn, session.id).await?,
        decision_revision,
        recorded,
    };
    upsert_association(conn, &association, updated_at).await?;
    if kind == AssociationKind::Equipment {
        // Confirming a rig records the version the session was captured with.
        rigs::versions::record_session_rig_version(conn, session.id, subject).await?;
        // Its camera's defaults apply, and its calibration is matched again
        // for the rig version and camera it now has.
        calibration::rig_recorded(conn, session.id).await?;
    }
    sqlx::query("UPDATE sessions SET decision_revision = ?1 WHERE id = ?2")
        .bind(db_revision(decision_revision)?)
        .bind(session.id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(association)
}

/// The suggestion names exactly the current members with their current
/// observation, observation sequence and decision revision.
fn assessed_current(item: &SuggestedAssociation, members: &[Asset]) -> bool {
    let count = members.len();
    count == item.expected_observations.len()
        && count == item.expected_decisions.len()
        && count == item.expected_observation_revisions.len()
        && members.iter().all(|asset| {
            item.expected_observations
                .get(&asset.id)
                .is_some_and(|expected| fingerprint_matches(&asset.fingerprint, expected))
                && item.expected_decisions.get(&asset.id) == Some(&asset.decision_revision)
                && item.expected_observation_revisions.get(&asset.id)
                    == Some(&asset.observation_revision)
        })
}

async fn record_suggestion(
    conn: &mut SqliteConnection,
    item: &SuggestedAssociation,
    updated_at: &str,
) -> Result<Association> {
    let row = load_session_row(conn, item.session_id).await?;
    if let Some(lineage) = row.superseded_by {
        return Err(LibraryError::Conflict {
            id: item.session_id,
            current: row.session.grouping_revision,
            successors: lineage_successors(conn, lineage).await?,
        });
    }
    if row.session.grouping_revision != item.grouping_revision {
        return Err(conflict(item.session_id, row.session.grouping_revision));
    }
    let members = current_member_assets(conn, item.session_id).await?;
    if !assessed_current(item, &members) {
        return Err(conflict(item.session_id, row.session.grouping_revision));
    }
    let basis: BTreeMap<Uuid, ObservationFingerprint> =
        members.into_iter().map(|asset| (asset.id, asset.fingerprint)).collect();
    if let Some(subject) = item.subject_id {
        require_subject(conn, item.kind, subject).await?;
    }
    if let Some(existing) = load_association(conn, item.session_id, item.kind).await? {
        if user_owned(&existing) {
            return Ok(existing);
        }
    }
    let mut state = item.state.clone();
    if item.kind == AssociationKind::Target && state == AssociationState::Suggested {
        if let Some(expected) = item.expected_target_generation {
            let generation: i64 = sqlx::query_scalar(
                "SELECT value FROM catalog_meta WHERE key = 'target_generation'",
            )
            .fetch_one(&mut *conn)
            .await?;
            if revision(generation)? != expected {
                state = AssociationState::NeedsReview;
            }
        }
    }
    let association = Association {
        session_id: item.session_id,
        kind: item.kind,
        subject_id: item.subject_id,
        state,
        evidence: item.evidence.clone(),
        provenance: item.provenance.clone(),
        observation_basis: basis,
        decision_revision: row.session.decision_revision,
        recorded: None,
    };
    upsert_association(conn, &association, updated_at).await?;
    Ok(association)
}

async fn upsert_association(
    conn: &mut SqliteConnection,
    association: &Association,
    updated_at: &str,
) -> Result<()> {
    let subject = association.subject_id.map(|id| id.to_string());
    let (target, equipment) = match association.kind {
        AssociationKind::Target => (subject, None),
        AssociationKind::Equipment => (None, subject),
    };
    sqlx::query(
        "INSERT INTO associations (session_id, kind, target_id, equipment_id, state, evidence, \
         provenance, observation_basis, decision_revision, updated_at, recorded) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) ON CONFLICT (session_id, kind) DO UPDATE \
         SET target_id = excluded.target_id, equipment_id = excluded.equipment_id, \
         state = excluded.state, evidence = excluded.evidence, provenance = excluded.provenance, \
         observation_basis = excluded.observation_basis, \
         decision_revision = excluded.decision_revision, updated_at = excluded.updated_at, \
         recorded = excluded.recorded",
    )
    .bind(association.session_id.to_string())
    .bind(kind_text(association.kind))
    .bind(target)
    .bind(equipment)
    .bind(to_text(&association.state)?)
    .bind(to_json(&association.evidence)?)
    .bind(to_json(&association.provenance)?)
    .bind(to_json(&association.observation_basis)?)
    .bind(db_revision(association.decision_revision)?)
    .bind(updated_at)
    .bind(association.recorded.as_ref().map(to_json).transpose()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

fn association_from_row(row: &SqliteRow) -> Result<Association> {
    let kind: AssociationKind = from_text(&row.try_get::<String, _>("kind")?)?;
    let subject: Option<String> = match kind {
        AssociationKind::Target => row.try_get("target_id")?,
        AssociationKind::Equipment => row.try_get("equipment_id")?,
    };
    Ok(Association {
        session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
        kind,
        subject_id: subject.as_deref().map(parse_uuid).transpose()?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        evidence: from_json(&row.try_get::<String, _>("evidence")?)?,
        provenance: from_json(&row.try_get::<String, _>("provenance")?)?,
        observation_basis: from_json(&row.try_get::<String, _>("observation_basis")?)?,
        decision_revision: revision(row.try_get("decision_revision")?)?,
        recorded: row
            .try_get::<Option<String>, _>("recorded")?
            .as_deref()
            .map(from_json)
            .transpose()?,
    })
}

async fn load_association(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    kind: AssociationKind,
) -> Result<Option<Association>> {
    sqlx::query("SELECT * FROM associations WHERE session_id = ?1 AND kind = ?2")
        .bind(session_id.to_string())
        .bind(kind_text(kind))
        .fetch_optional(&mut *conn)
        .await?
        .as_ref()
        .map(association_from_row)
        .transpose()
}

async fn load_associations(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<Association>> {
    let rows = sqlx::query("SELECT * FROM associations WHERE session_id = ?1 ORDER BY kind")
        .bind(session_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(association_from_row).collect()
}

async fn associations_of(
    conn: &mut SqliteConnection,
    sessions: &BTreeSet<Uuid>,
) -> Result<AssociationIndex> {
    let mut index = HashMap::new();
    for session in sessions {
        for association in load_associations(conn, *session).await? {
            index.insert((*session, kind_text(association.kind)), association);
        }
    }
    Ok(index)
}

/// D16 state of one read request: logical captures of its copies, their
/// duplicate candidates and the provisional state of their locations, each read
/// with one indexed query (location state once per location). Session
/// summaries read it over [`CopyBrief`]s; reads that judge a capture's quality
/// over full [`Asset`]s.
struct CaptureView<T = Asset> {
    /// Asset id → capture key: the capture's smallest asset id.
    key_of: HashMap<Uuid, String>,
    /// Capture key → every recorded copy, including Missing ones.
    copies: HashMap<String, Vec<T>>,
    candidates: BTreeSet<Uuid>,
    provisional: HashMap<Uuid, bool>,
}

impl<T: CaptureCopy> CaptureView<T> {
    async fn read(conn: &mut SqliteConnection, sessions: &[Uuid], assets: &[T]) -> Result<Self> {
        let candidates = candidates_in_sessions(conn, sessions).await?;
        let (key_of, copies) = logical_captures(conn, assets).await?;
        // A retired location is never scanned again and a Trashed copy is in no
        // total, so a location whose read copies are all either keeps no scope
        // provisional.
        let mut locations: BTreeMap<Uuid, bool> = BTreeMap::new();
        for asset in assets {
            let counted =
                !matches!(asset.availability(), Availability::Retired | Availability::Trashed);
            *locations.entry(asset.location_id()).or_default() |= counted;
        }
        let mut provisional = HashMap::with_capacity(locations.len());
        for (id, counted) in locations {
            provisional.insert(id, counted && location_provisional(conn, id).await?);
        }
        Ok(Self { key_of, copies, candidates, provisional })
    }

    fn key(&self, asset: &T) -> &str {
        self.key_of.get(&asset.id()).map_or("", String::as_str)
    }

    fn location_provisional(&self, id: Uuid) -> bool {
        self.provisional.get(&id).copied().unwrap_or(true)
    }

    /// The session's summary over `assets`, its recorded members within `members`.
    /// Retired copies count no capture; a live read counts no Trashed copy.
    fn summary(
        &self,
        row: SessionRow,
        assets: &[T],
        successors: Vec<Uuid>,
        members: Members,
    ) -> SessionSummary {
        let location_ids: BTreeSet<Uuid> = assets.iter().map(CaptureCopy::location_id).collect();
        let provisional = location_ids.iter().any(|id| self.location_provisional(*id))
            || assets.iter().any(|asset| self.candidates.contains(&asset.id()));
        let captures: BTreeSet<&str> = assets
            .iter()
            .filter(|asset| asset.availability() != Availability::Retired && members.holds(*asset))
            .map(|asset| self.key(asset))
            .collect();
        SessionSummary {
            asset_count: u64::try_from(assets.len()).unwrap_or(u64::MAX),
            capture_count: u64::try_from(captures.len()).unwrap_or(u64::MAX),
            availability: session_availability(assets),
            last_observed_at: latest(assets.iter().map(CaptureCopy::last_observed_at)),
            provisional,
            successors,
            location_ids: location_ids.into_iter().collect(),
            session: row.session,
            rig: None,
            duplicates: None,
            quality_counts: QualityCounts::default(),
            measurements: SessionMeasurements::default(),
        }
    }

    /// Every copy the view read, across its captures.
    fn copy_ids(&self) -> BTreeSet<Uuid> {
        self.copies.values().flatten().map(CaptureCopy::id).collect()
    }

    /// A summary's quality counts and measurements over the copies it counts
    /// as captures, each capture judged over all of its copies in `full`. The
    /// browse rows and the session detail both read them here.
    async fn fill_quality(
        &self,
        conn: &mut SqliteConnection,
        summary: &mut SessionSummary,
        assets: &[T],
        members: Members,
        full: &HashMap<Uuid, Asset>,
    ) -> Result<()> {
        let counted: Vec<&T> = assets
            .iter()
            .filter(|asset| asset.availability() != Availability::Retired && members.holds(*asset))
            .collect();
        summary.quality_counts = session_quality::quality_counts(counted.iter().map(|asset| {
            let key = self.key(asset);
            let copies: Vec<&Asset> = self
                .copies
                .get(key)
                .into_iter()
                .flatten()
                .filter_map(|copy| full.get(&copy.id()))
                .collect();
            (key, capture_quality(&copies))
        }));
        let measured: Vec<&Asset> =
            counted.iter().filter_map(|asset| full.get(&asset.id())).collect();
        summary.measurements = session_quality::session_measurements(conn, &measured).await?;
        Ok(())
    }
}

impl CaptureView {
    /// Every copy the view read, by id.
    fn full_copies(&self) -> HashMap<Uuid, Asset> {
        self.copies.values().flatten().map(|copy| (copy.id, copy.clone())).collect()
    }

    /// These assets grouped by logical capture.
    fn group<'a>(&self, assets: &'a [Asset]) -> BTreeMap<String, Vec<&'a Asset>> {
        let mut groups: BTreeMap<String, Vec<&Asset>> = BTreeMap::new();
        for asset in assets {
            groups.entry(self.key(asset).to_owned()).or_default().push(asset);
        }
        groups
    }

    fn copies_of(&self, key: &str) -> Vec<&Asset> {
        self.copies.get(key).map(|copies| copies.iter().collect()).unwrap_or_default()
    }

    fn quality(&self, key: &str) -> ApplicableQuality {
        capture_quality(&self.copies_of(key))
    }

    /// Oldest last completed verification of the copies whose decision speaks
    /// for this capture as Usable.
    fn verified_at(&self, key: &str) -> Option<String> {
        oldest(
            self.copies_of(key)
                .into_iter()
                .filter(|copy| copy.applicable_quality() == ApplicableQuality::Usable)
                .filter_map(|copy| copy.last_verified_at.as_ref()),
        )
    }

    fn members(&self, assets: &[Asset]) -> Vec<SessionMember> {
        self.group(assets)
            .into_iter()
            .map(|(key, present)| {
                let copies = self.copies_of(&key);
                let digests = digests_of(&copies);
                SessionMember {
                    copies: copies.iter().map(|copy| copy.id).collect(),
                    content_sha256: (digests.len() == 1)
                        .then(|| digests.first().map(|digest| (*digest).to_owned()))
                        .flatten(),
                    applicable_quality: capture_quality(&copies),
                    copy_qualities: copies
                        .iter()
                        .map(|copy| (copy.id, copy.applicable_quality()))
                        .collect(),
                    duplicate_candidate: present
                        .iter()
                        .any(|asset| self.candidates.contains(&asset.id)),
                }
            })
            .collect()
    }
}

fn digests_of<'a>(copies: &[&'a Asset]) -> Vec<&'a str> {
    let digests: BTreeSet<&str> =
        copies.iter().filter_map(|copy| copy.fingerprint.content_sha256.as_deref()).collect();
    digests.into_iter().collect()
}

/// Applicable quality of one logical capture (D16). Copies whose SHA-256 differ
/// are conflicting copies: neither substitutes for the other. A decision speaks for
/// the capture only once every readable copy carries the proven digest.
fn capture_quality(copies: &[&Asset]) -> ApplicableQuality {
    if digests_of(copies).len() > 1 {
        return ApplicableQuality::ConflictingCopies;
    }
    let unproven = copies.len() > 1
        && copies.iter().any(|copy| {
            copy.fingerprint.content_sha256.is_none() && copy.availability != Availability::Missing
        });
    match logical_quality(copies) {
        ApplicableQuality::Usable if unproven => {
            ApplicableQuality::VerificationPending { previous: Quality::Usable }
        }
        ApplicableQuality::Unusable if unproven => {
            ApplicableQuality::VerificationPending { previous: Quality::Unusable }
        }
        quality => quality,
    }
}

/// Each session's capture states over its live copies and over its Trashed
/// ones, each capture judged as the session's members judge it (D16).
async fn session_quality_states(
    conn: &mut SqliteConnection,
) -> Result<(HashMap<Uuid, HashSet<Quality>>, HashMap<Uuid, HashSet<Quality>>)> {
    let rows = sqlx::query(
        "SELECT id, session_id FROM assets WHERE session_id IS NOT NULL \
         AND availability <> 'retired'",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut session_of = HashMap::with_capacity(rows.len());
    for row in &rows {
        let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        session_of.insert(id, parse_uuid(&row.try_get::<String, _>("session_id")?)?);
    }
    let ids: BTreeSet<Uuid> = session_of.keys().copied().collect();
    let assets: Vec<Asset> = load_copies(conn, &ids).await?;
    let (key_of, copies) = logical_captures(conn, &assets).await?;
    let mut quality_of: HashMap<&str, ApplicableQuality> = HashMap::new();
    let (mut live, mut trashed): (HashMap<Uuid, HashSet<Quality>>, HashMap<_, _>) =
        (HashMap::new(), HashMap::new());
    for asset in &assets {
        let key = key_of.get(&asset.id).map_or("", String::as_str);
        let quality = *quality_of.entry(key).or_insert_with(|| {
            capture_quality(
                &copies.get(key).map(|found| found.iter().collect::<Vec<_>>()).unwrap_or_default(),
            )
        });
        let (Some(state), Some(session)) =
            (session_quality::counted_state(quality), session_of.get(&asset.id))
        else {
            continue;
        };
        let held =
            if asset.availability == Availability::Trashed { &mut trashed } else { &mut live };
        held.entry(*session).or_default().insert(state);
    }
    Ok((live, trashed))
}

/// Each D16 copy query, read as full assets (`$full`) and as copy briefs
/// (`$brief`), so both readings select the same copies.
macro_rules! copy_queries {
    ($(#[$doc:meta])* $full:ident, $brief:ident, $tail:literal) => {
        $(#[$doc])*
        const $full: &str = asset_sql!(live $tail);
        $(#[$doc])*
        const $brief: &str = asset_sql!(brief live $tail);
    };
}

copy_queries!(
    /// Every recorded live copy, Missing included, of the given digests in Active
    /// locations: a retired copy is never joined to another (no decision transfers),
    /// and a Trashed copy never joins a live one (LIB-FR-18).
    COPIES_BY_DIGEST,
    BRIEFS_BY_DIGEST,
    "WHERE a.content_sha256 IN (SELECT value FROM json_each(?1)) \
     AND a.session_id IS NOT NULL AND l.lifecycle = 'active' ORDER BY a.location_id, a.id"
);

copy_queries!(
    /// The live copies with the given ids.
    ASSETS_BY_IDS,
    BRIEFS_BY_IDS,
    "WHERE a.id IN (SELECT value FROM json_each(?1))"
);

/// Recorded copy links touching any of the given assets, between live copies of
/// Active locations only.
const LINKS_OF_ASSETS: &str = "SELECT k.left_id, k.right_id FROM copy_links k \
     WHERE k.left_id IN (SELECT value FROM json_each(?1)) AND (SELECT count(*) \
     FROM live_assets r JOIN locations l ON l.id = r.location_id \
     WHERE r.id IN (k.left_id, k.right_id) AND l.lifecycle = 'active') = 2 \
     UNION SELECT k.left_id, k.right_id FROM copy_links k \
     WHERE k.right_id IN (SELECT value FROM json_each(?1)) AND (SELECT count(*) \
     FROM live_assets r JOIN locations l ON l.id = r.location_id \
     WHERE r.id IN (k.left_id, k.right_id) AND l.lifecycle = 'active') = 2";

/// Assets of the request's sessions with a duplicate candidate: an asset in the
/// same session (equal capture key) in another location with equal size and an
/// equal, known capture start that has a time of day, where either side has no
/// content digest and both can still be read. Unknown or date-only starts never
/// match. Copies of retired locations and Trashed copies are never candidates.
const CANDIDATES_IN_SESSIONS: &str = "SELECT DISTINCT a.id FROM live_assets a \
     CROSS JOIN live_assets b ON b.session_id = a.session_id AND b.size_bytes = a.size_bytes \
     AND b.capture_start = a.capture_start \
     AND b.location_id IN (SELECT l.id FROM locations l WHERE l.id <> a.location_id \
     AND l.lifecycle = 'active') \
     WHERE a.session_id IN (SELECT value FROM json_each(?1)) \
     AND a.location_id IN (SELECT l.id FROM locations l WHERE l.lifecycle = 'active') \
     AND instr(a.capture_start, ':') > 0 \
     AND a.availability <> 'missing' AND b.availability <> 'missing' \
     AND (a.content_sha256 IS NULL OR b.content_sha256 IS NULL)";

/// The same matches driven from one location's live assets, hashed or not, with
/// each partner's location; `candidate` marks the duplicate-candidate pairs.
/// Partners in retired locations and Trashed partners never match.
const MATCHES_OF_LOCATION: &str = "SELECT a.id AS id, b.id AS partner, \
     b.location_id AS partner_location, \
     (a.content_sha256 IS NULL OR b.content_sha256 IS NULL) AS candidate \
     FROM live_assets a CROSS JOIN live_assets b ON b.session_id = a.session_id \
     AND b.size_bytes = a.size_bytes AND b.capture_start = a.capture_start \
     AND b.location_id IN (SELECT l.id FROM locations l WHERE l.id <> a.location_id \
     AND l.lifecycle = 'active') \
     WHERE a.location_id = ?1 AND a.session_id IS NOT NULL \
     AND instr(a.capture_start, ':') > 0 \
     AND a.availability <> 'missing' AND b.availability <> 'missing'";

const PENDING_IN_LOCATION: &str = "SELECT EXISTS (SELECT 1 FROM live_assets \
     WHERE location_id = ?1 AND verification_pending = 1)";

/// A hashed asset that is a copy of a logical capture: its digest is recorded on
/// a live copy in another Active location, or a recorded link joins it to one.
const IS_ALIASED_COPY: &str = "SELECT EXISTS (SELECT 1 FROM live_assets d \
     JOIN locations l ON l.id = d.location_id \
     WHERE d.content_sha256 = ?1 AND d.location_id <> ?2 AND l.lifecycle = 'active') \
     OR EXISTS (SELECT 1 FROM copy_links k JOIN live_assets r ON r.id = k.right_id \
     JOIN locations l ON l.id = r.location_id WHERE k.left_id = ?3 AND l.lifecycle = 'active') \
     OR EXISTS (SELECT 1 FROM copy_links k JOIN live_assets r ON r.id = k.left_id \
     JOIN locations l ON l.id = r.location_id WHERE k.right_id = ?3 AND l.lifecycle = 'active')";

/// Record that an asset whose digest is about to change was byte-identical to its
/// copies in other Active locations, so the pair stays one capture once they diverge.
const LINK_IDENTICAL_COPIES: &str = "INSERT OR IGNORE INTO copy_links (left_id, right_id, cause) \
     SELECT min(?1, d.id), max(?1, d.id), 'identical' FROM assets d \
     JOIN locations l ON l.id = d.location_id \
     WHERE d.content_sha256 = ?2 AND d.location_id <> ?3 AND l.lifecycle = 'active'";

fn find_root(parent: &HashMap<Uuid, Uuid>, id: Uuid) -> Uuid {
    let mut root = id;
    while let Some(&next) = parent.get(&root) {
        root = next;
    }
    root
}

fn join_copies(parent: &mut HashMap<Uuid, Uuid>, left: Uuid, right: Uuid) {
    let (left, right) = (find_root(parent, left), find_root(parent, right));
    if left != right {
        parent.insert(left.max(right), left.min(right));
    }
}

/// Group assets into logical captures (D16). Copies are joined only when their
/// digest is recorded in at least two registered locations (Missing copies
/// included) or a recorded link proves the pair: once byte-identical, or an
/// unambiguous duplicate-candidate pair. A size/start match alone never joins. Any
/// other asset, every copy of a retired location and every Trashed copy is its own
/// capture, joined to nothing (LIB-FR-18). Linked
/// copies and their digest copies are followed until the capture is closed, so
/// every entry point sees the same copies.
async fn logical_captures<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    assets: &[T],
) -> Result<(HashMap<Uuid, String>, HashMap<String, Vec<T>>)> {
    count_read("logical_captures");
    let mut nodes: HashMap<Uuid, T> = HashMap::new();
    let mut parent = HashMap::new();
    let mut fresh: Vec<T> = assets.to_vec();
    let mut seen_digests: BTreeSet<String> = BTreeSet::new();
    while !fresh.is_empty() {
        let mut digests = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for asset in fresh.drain(..) {
            let id = asset.id();
            if nodes.contains_key(&id) {
                continue;
            }
            if matches!(asset.availability(), Availability::Retired | Availability::Trashed) {
                nodes.insert(id, asset);
                continue;
            }
            if let Some(digest) = asset.content_sha256() {
                if !seen_digests.contains(digest) {
                    seen_digests.insert(digest.to_owned());
                    digests.insert(digest.to_owned());
                }
            }
            ids.insert(id);
            nodes.insert(id, asset);
        }
        let mut found = copies_by_digest(conn, &digests, &mut parent).await?;
        found.extend(linked_copies(conn, &ids, &nodes, &mut parent).await?);
        fresh = found.into_iter().filter(|copy| !nodes.contains_key(&copy.id())).collect();
    }
    let mut components: HashMap<Uuid, Vec<T>> = HashMap::new();
    for (id, asset) in nodes {
        components.entry(find_root(&parent, id)).or_default().push(asset);
    }
    let mut key_of = HashMap::with_capacity(assets.len());
    let mut copies = HashMap::new();
    for asset in assets {
        let root = find_root(&parent, asset.id());
        let key = root.to_string();
        if !copies.contains_key(&key) {
            // Each root's component is taken once: later members find its key.
            let mut group = components.remove(&root).unwrap_or_default();
            group.sort_by_key(|copy| (copy.location_id(), copy.id()));
            copies.insert(key.clone(), group);
        }
        key_of.insert(asset.id(), key);
    }
    Ok((key_of, copies))
}

/// Every copy of these digests that spans two or more locations, joined.
async fn copies_by_digest<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    digests: &BTreeSet<String>,
    parent: &mut HashMap<Uuid, Uuid>,
) -> Result<Vec<T>> {
    let mut found = Vec::new();
    if digests.is_empty() {
        return Ok(found);
    }
    let rows = sqlx::query(T::BY_DIGEST).bind(to_json(digests)?).fetch_all(&mut *conn).await?;
    let mut by_digest: BTreeMap<String, Vec<T>> = BTreeMap::new();
    for row in &rows {
        let copy = T::from_row(row)?;
        if let Some(digest) = copy.content_sha256() {
            by_digest.entry(digest.to_owned()).or_default().push(copy);
        }
    }
    for group in by_digest.into_values() {
        if group.iter().map(CaptureCopy::location_id).collect::<BTreeSet<_>>().len() > 1 {
            for pair in group.windows(2) {
                join_copies(parent, pair[0].id(), pair[1].id());
            }
            found.extend(group);
        }
    }
    Ok(found)
}

/// The copies recorded links join to these assets, joined; returns those not yet seen.
async fn linked_copies<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
    nodes: &HashMap<Uuid, T>,
    parent: &mut HashMap<Uuid, Uuid>,
) -> Result<Vec<T>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(LINKS_OF_ASSETS).bind(json_ids(ids)?).fetch_all(&mut *conn).await?;
    let mut linked = BTreeSet::new();
    for row in &rows {
        let left = parse_uuid(&row.try_get::<String, _>("left_id")?)?;
        let right = parse_uuid(&row.try_get::<String, _>("right_id")?)?;
        join_copies(parent, left, right);
        linked.extend([left, right].into_iter().filter(|id| !nodes.contains_key(id)));
    }
    if linked.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(T::BY_IDS).bind(json_ids(&linked)?).fetch_all(&mut *conn).await?;
    rows.iter().map(T::from_row).collect()
}

/// Assets of these sessions with a duplicate candidate, in one query.
async fn candidates_in_sessions(
    conn: &mut SqliteConnection,
    sessions: &[Uuid],
) -> Result<BTreeSet<Uuid>> {
    if sessions.is_empty() {
        return Ok(BTreeSet::new());
    }
    count_read("candidates");
    let ids: Vec<String> = sqlx::query_scalar(CANDIDATES_IN_SESSIONS)
        .bind(json_ids(&sessions.iter().copied().collect())?)
        .fetch_all(&mut *conn)
        .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// One known-start match between an asset of the scanned location and a copy in
/// another location.
struct CopyMatch {
    id: Uuid,
    partner: Uuid,
    partner_location: Uuid,
    candidate: bool,
}

async fn matches_of_location(
    conn: &mut SqliteConnection,
    location: Uuid,
) -> Result<Vec<CopyMatch>> {
    let rows =
        sqlx::query(MATCHES_OF_LOCATION).bind(location.to_string()).fetch_all(&mut *conn).await?;
    rows.iter()
        .map(|row| {
            Ok(CopyMatch {
                id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                partner: parse_uuid(&row.try_get::<String, _>("partner")?)?,
                partner_location: parse_uuid(&row.try_get::<String, _>("partner_location")?)?,
                candidate: row.try_get("candidate")?,
            })
        })
        .collect()
}

/// Candidate pairs where each side has exactly one match in the other's location;
/// several same-size frames with one start time are ambiguous and never paired.
fn unambiguous_candidates(matches: &[CopyMatch], location: Uuid) -> Vec<(Uuid, Uuid)> {
    let mut ours: HashMap<(Uuid, Uuid), usize> = HashMap::new();
    let mut theirs: HashMap<Uuid, usize> = HashMap::new();
    for found in matches {
        *ours.entry((found.id, found.partner_location)).or_default() += 1;
        *theirs.entry(found.partner).or_default() += 1;
    }
    matches
        .iter()
        .filter(|found| {
            found.candidate
                && found.partner_location != location
                && ours[&(found.id, found.partner_location)] == 1
                && theirs[&found.partner] == 1
        })
        .map(|found| (found.id.min(found.partner), found.id.max(found.partner)))
        .collect()
}

async fn record_copy_link(
    conn: &mut SqliteConnection,
    left: Uuid,
    right: Uuid,
    cause: &str,
) -> Result<()> {
    let (left, right) = (left.min(right), left.max(right));
    sqlx::query("INSERT OR IGNORE INTO copy_links (left_id, right_id, cause) VALUES (?1, ?2, ?3)")
        .bind(left.to_string())
        .bind(right.to_string())
        .bind(cause)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// A copy of a logical capture (D19): readable rescans rehash it even when its
/// stats match, because its bytes decide what the capture counts as.
async fn aliased_copy(conn: &mut SqliteConnection, asset: &Asset) -> Result<bool> {
    let Some(digest) = asset.fingerprint.content_sha256.as_deref() else {
        return Ok(false);
    };
    Ok(sqlx::query_scalar(IS_ALIASED_COPY)
        .bind(digest)
        .bind(asset.location_id.to_string())
        .bind(asset.id.to_string())
        .fetch_one(&mut *conn)
        .await?)
}

async fn record_progress(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    progress: &ScanProgress,
) -> Result<()> {
    sqlx::query("UPDATE scan_operations SET progress = ?1, revision = revision + 1 WHERE id = ?2")
        .bind(to_json(progress)?)
        .bind(operation_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    static READS: std::cell::RefCell<HashMap<&'static str, usize>> =
        std::cell::RefCell::new(HashMap::new());
}

/// Test-only count of the D16 and provisional reads issued on this thread.
#[cfg(test)]
fn count_read(name: &'static str) {
    READS.with(|reads| *reads.borrow_mut().entry(name).or_default() += 1);
}

#[cfg(not(test))]
const fn count_read(_name: &'static str) {}

/// One logical capture counted toward coverage, on its primary copy.
struct CountedCapture {
    asset: Asset,
    quality: ApplicableQuality,
    /// Oldest last completed verification behind a Usable capture.
    verified_at: Option<String>,
}

/// Recorded times are RFC 3339 with trailing fractional zeros trimmed, so their
/// text order is not their time order: compare the instants.
fn instant(text: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).ok()
}

fn oldest<'a>(times: impl IntoIterator<Item = &'a String>) -> Option<String> {
    times.into_iter().min_by_key(|text| instant(text)).cloned()
}

fn latest<'a>(times: impl IntoIterator<Item = &'a String>) -> Option<String> {
    times.into_iter().max_by_key(|text| instant(text)).cloned()
}

fn contributions_for(
    session_id: Uuid,
    date_basis: Option<&String>,
    entries: &[CountedCapture],
    candidates: &BTreeSet<Uuid>,
) -> Vec<CoverageContribution> {
    let mut groups: BTreeMap<(Uuid, String, Option<String>), CoverageContribution> =
        BTreeMap::new();
    for CountedCapture { asset, quality, verified_at } in entries {
        let quality = *quality;
        let light = asset.effective.is_light();
        if light == Some(false) {
            continue;
        }
        let channel = asset.effective.filter.clone();
        let availability = format!("{:?}", asset.availability);
        let entry = groups
            .entry((asset.location_id, availability, channel.clone()))
            .or_insert_with(|| CoverageContribution {
                session_id,
                location_id: asset.location_id,
                date_basis: date_basis.cloned(),
                channel,
                captured_seconds: 0.0,
                usable_seconds: 0.0,
                unreviewed_seconds: 0.0,
                unknown_exposure_count: 0,
                drifted_decisions: 0,
                verification_pending: 0,
                duplicate_candidates: 0,
                conflicting_decisions: 0,
                conflicting_copies: 0,
                availability: asset.availability,
                last_observed_at: asset.last_observed_at.clone(),
                last_verified_at: None,
            });
        if instant(&asset.last_observed_at) > instant(&entry.last_observed_at) {
            entry.last_observed_at.clone_from(&asset.last_observed_at);
        }
        match quality {
            ApplicableQuality::ChangedContent { .. } => entry.drifted_decisions += 1,
            ApplicableQuality::VerificationPending { .. } => entry.verification_pending += 1,
            ApplicableQuality::Conflicting => entry.conflicting_decisions += 1,
            ApplicableQuality::ConflictingCopies => entry.conflicting_copies += 1,
            _ => {}
        }
        if candidates.contains(&asset.id) {
            entry.duplicate_candidates += 1;
        }
        match (light, asset.effective.exposure_seconds) {
            (Some(true), Some(exposure)) => {
                entry.captured_seconds += exposure;
                match quality {
                    ApplicableQuality::Usable => {
                        entry.usable_seconds += exposure;
                        let behind = entry.last_verified_at.iter().chain(verified_at);
                        entry.last_verified_at = oldest(behind);
                    }
                    ApplicableQuality::Unreviewed => entry.unreviewed_seconds += exposure,
                    ApplicableQuality::Unusable
                    | ApplicableQuality::ChangedContent { .. }
                    | ApplicableQuality::VerificationPending { .. }
                    | ApplicableQuality::Conflicting
                    | ApplicableQuality::ConflictingCopies => {}
                }
            }
            _ => entry.unknown_exposure_count += 1,
        }
    }
    groups.into_values().collect()
}

// ---------------------------------------------------------------------------
// Remap helpers
// ---------------------------------------------------------------------------

fn block(asset_id: Uuid, reason: RemapBlockReason, message: String) -> RemapBlock {
    RemapBlock { asset_id: Some(asset_id), reason, message }
}

/// Registered original root and the proposed candidate root of a remap.
struct RemapRoots {
    original: SourceRoot,
    candidate: SourceRoot,
}

impl RemapRoots {
    fn new(
        location: &Location,
        proposed_root: &NativePath,
        proposed_identity: &FileIdentity,
    ) -> Result<Self> {
        let candidate = Location {
            path: proposed_root.clone(),
            identity: proposed_identity.clone(),
            ..location.clone()
        };
        Ok(Self {
            original: SourceRoot::new(location.clone())?,
            candidate: SourceRoot::new(candidate)?,
        })
    }
}

fn root_block(error: &LibraryError) -> RemapBlock {
    RemapBlock {
        asset_id: None,
        reason: RemapBlockReason::IdentityConflict,
        message: error.to_string(),
    }
}

fn assess_remap<P: SourceProbe>(
    roots: &RemapRoots,
    assets: &[Asset],
    probe: &P,
) -> (Vec<RemapItem>, Vec<RemapBlock>) {
    if let Err(error) = roots.candidate.verify(probe) {
        return (Vec::new(), vec![root_block(&error)]);
    }
    let online = roots.original.verify(probe).is_ok();
    let mut items = Vec::new();
    let mut blocked = Vec::new();
    for asset in assets {
        match assess_asset(roots, online, asset, probe) {
            Ok(item) => items.push(item),
            Err(refusal) => blocked.push(refusal),
        }
    }
    if let Err(error) = roots.candidate.verify(probe) {
        blocked.push(root_block(&error));
    }
    (items, blocked)
}

fn assess_asset<P: SourceProbe>(
    roots: &RemapRoots,
    online: bool,
    asset: &Asset,
    probe: &P,
) -> Result<RemapItem, RemapBlock> {
    let relative = asset
        .relative_path
        .relative_path()
        .map_err(|error| block(asset.id, RemapBlockReason::IdentityConflict, error.to_string()))?;
    let original_digest = original_digest(&roots.original, online, &relative, asset, probe)?;
    let candidate = &roots.candidate;
    let mismatch = |message: String| block(asset.id, RemapBlockReason::Mismatch, message);
    let mut candidate_fingerprint = probe
        .fingerprint(&candidate.path.join(&relative))
        .map_err(|error| mismatch(format!("candidate unavailable: {error}")))?;
    if !same_volume(&candidate_fingerprint.identity.volume, &candidate.location.identity.volume) {
        return Err(block(
            asset.id,
            RemapBlockReason::IdentityConflict,
            "candidate is not on the proposed volume".into(),
        ));
    }
    let candidate_sha256 = hash_contained(
        candidate,
        &relative,
        candidate_fingerprint.size_bytes,
        candidate_fingerprint.modified_ns,
    )
    .map_err(|error| mismatch(format!("candidate could not be hashed: {error}")))?;
    if candidate_sha256 != original_digest.sha256 {
        return Err(mismatch("candidate bytes differ from the original".into()));
    }
    candidate_fingerprint.content_sha256 = Some(candidate_sha256.clone());
    Ok(RemapItem {
        asset_id: asset.id,
        original_digest,
        candidate_path: asset.relative_path.clone(),
        candidate_fingerprint,
        candidate_sha256,
    })
}

/// Rehash a readable original; an unavailable one needs a fingerprint-bound digest.
fn original_digest<P: SourceProbe>(
    root: &SourceRoot,
    online: bool,
    relative: &Path,
    asset: &Asset,
    probe: &P,
) -> Result<DigestEvidence, RemapBlock> {
    if !online || probe.fingerprint(&root.path.join(relative)).is_err() {
        return asset
            .fingerprint
            .content_sha256
            .clone()
            .map(|sha256| DigestEvidence { sha256, fingerprint: asset.fingerprint.clone() })
            .ok_or_else(|| {
                block(
                    asset.id,
                    RemapBlockReason::NoByteProof,
                    "original is unavailable and has no fingerprint-bound digest".into(),
                )
            });
    }
    let sha256 = current_digest(root, relative, &asset.fingerprint, probe)
        .map_err(|error| block(asset.id, RemapBlockReason::Drift, error.to_string()))?;
    let mut fingerprint = asset.fingerprint.clone();
    fingerprint.content_sha256 = Some(sha256.clone());
    Ok(DigestEvidence { sha256, fingerprint })
}

fn verify_remap<P: SourceProbe>(
    roots: &RemapRoots,
    items: &[RemapItem],
    assets: &[Asset],
    probe: &P,
) -> Result<()> {
    roots.candidate.verify(probe)?;
    let online = roots.original.verify(probe).is_ok();
    let by_id: HashMap<Uuid, &Asset> = assets.iter().map(|asset| (asset.id, asset)).collect();
    for item in items {
        let asset = by_id
            .get(&item.asset_id)
            .ok_or_else(|| LibraryError::NotFound(format!("asset {}", item.asset_id)))?;
        let relative = asset.relative_path.relative_path()?;
        let original = original_digest(&roots.original, online, &relative, asset, probe)
            .map_err(|refusal| remap_refusal(&refusal))?;
        if original.sha256 != item.original_digest.sha256 {
            return Err(scoped(
                LibraryError::IdentityConflict("original bytes changed since review".into()),
                asset.relative_path.clone(),
                Some(asset.id),
            ));
        }
        let candidate = &roots.candidate;
        let current = probe.fingerprint(&candidate.path.join(&relative))?;
        if !fingerprint_matches(&item.candidate_fingerprint, &current)
            || hash_contained(candidate, &relative, current.size_bytes, current.modified_ns)?
                != item.candidate_sha256
        {
            return Err(scoped(
                LibraryError::IdentityConflict("candidate changed since review".into()),
                item.candidate_path.clone(),
                Some(asset.id),
            ));
        }
    }
    roots.candidate.verify(probe)
}

fn remap_refusal(refusal: &RemapBlock) -> LibraryError {
    match refusal.reason {
        RemapBlockReason::NoByteProof => LibraryError::NoByteProof(refusal.message.clone()),
        _ => LibraryError::IdentityConflict(refusal.message.clone()),
    }
}

fn blocked_error(review: &RemapReview) -> LibraryError {
    let messages: Vec<&str> = review.blocked.iter().map(|item| item.message.as_str()).collect();
    let message = format!("remap review {} is blocked: {}", review.id, messages.join("; "));
    if review.blocked.iter().any(|item| item.reason == RemapBlockReason::NoByteProof) {
        LibraryError::NoByteProof(message)
    } else {
        LibraryError::IdentityConflict(message)
    }
}

fn require_reviewed(state: &str) -> Result<()> {
    if state == "reviewed" {
        Ok(())
    } else {
        Err(LibraryError::InvalidInput("remap review was already applied".into()))
    }
}

fn require_same_assets(review: &RemapReview, assets: &[Asset]) -> Result<()> {
    let reviewed: BTreeMap<Uuid, &RemapItem> =
        review.items.iter().map(|item| (item.asset_id, item)).collect();
    let unchanged = reviewed.len() == assets.len()
        && assets.iter().all(|asset| {
            reviewed.get(&asset.id).is_some_and(|item| {
                fingerprint_matches(&asset.fingerprint, &item.original_digest.fingerprint)
            })
        });
    if unchanged {
        Ok(())
    } else {
        Err(conflict(review.location_id, review.expected_revision))
    }
}

async fn insert_review(conn: &mut SqliteConnection, review: &RemapReview) -> Result<()> {
    sqlx::query(
        "INSERT INTO remap_reviews (id, location_id, expected_revision, proposed_root, \
         proposed_identity, proposed_volume_kind, items, blocked, state, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'reviewed', ?9)",
    )
    .bind(review.id.to_string())
    .bind(review.location_id.to_string())
    .bind(db_revision(review.expected_revision)?)
    .bind(path_key(&review.proposed_root))
    .bind(to_json(&review.proposed_identity)?)
    .bind(to_text(&review.proposed_volume_kind)?)
    .bind(to_json(&review.items)?)
    .bind(to_json(&review.blocked)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn load_review(conn: &mut SqliteConnection, id: Uuid) -> Result<(RemapReview, String)> {
    let row = sqlx::query("SELECT * FROM remap_reviews WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("remap review {id}")))?;
    let review = RemapReview {
        id,
        location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
        expected_revision: revision(row.try_get("expected_revision")?)?,
        proposed_root: path_from_key(&row.try_get::<Vec<u8>, _>("proposed_root")?)?,
        proposed_identity: from_json(&row.try_get::<String, _>("proposed_identity")?)?,
        proposed_volume_kind: from_text(&row.try_get::<String, _>("proposed_volume_kind")?)?,
        items: from_json(&row.try_get::<String, _>("items")?)?,
        blocked: from_json(&row.try_get::<String, _>("blocked")?)?,
    };
    Ok((review, row.try_get("state")?))
}

async fn apply_remap_rows(
    conn: &mut SqliteConnection,
    review: &RemapReview,
    assets: &[Asset],
    new_root: &SourceRoot,
) -> Result<()> {
    let by_id: HashMap<Uuid, &Asset> = assets.iter().map(|asset| (asset.id, asset)).collect();
    for item in &review.items {
        let relative = item.candidate_path.relative_path()?;
        require_unchanged_contained(new_root, &relative, &item.candidate_fingerprint)?;
    }
    issues::end_availability_issue(conn, review.location_id, Availability::Available).await?;
    sqlx::query(
        "UPDATE locations SET path_key = ?1, identity = ?2, volume_filesystem = ?3, \
         volume_stable_id = ?4, volume_kind = ?5, availability = 'available', \
         unavailable_reason = NULL, unavailable_at = NULL, \
         decision_revision = decision_revision + 1 WHERE id = ?6",
    )
    .bind(path_key(&review.proposed_root))
    .bind(to_json(&review.proposed_identity)?)
    .bind(review.proposed_identity.volume.filesystem.as_str())
    .bind(review.proposed_identity.volume.stable_id.as_deref())
    .bind(to_text(&review.proposed_volume_kind)?)
    .bind(review.location_id.to_string())
    .execute(&mut *conn)
    .await?;
    let mut rebound = HashMap::new();
    // Every asset was rehashed against its reviewed digest just before this commit.
    let verified_at = now()?;
    for item in &review.items {
        let asset = by_id
            .get(&item.asset_id)
            .ok_or_else(|| LibraryError::NotFound(format!("asset {}", item.asset_id)))?;
        let fingerprint = item.candidate_fingerprint.clone();
        let basis = asset.quality_basis.as_ref().map(|basis| {
            if basis.equivalent(&item.original_digest.fingerprint)
                || basis.equivalent(&asset.fingerprint)
            {
                fingerprint.clone()
            } else {
                basis.clone()
            }
        });
        sqlx::query(
            "UPDATE assets SET fingerprint = ?1, size_bytes = ?2, modified_ns = ?3, \
             availability = 'available', quality_basis = ?4, last_verified_at = ?5 WHERE id = ?6",
        )
        .bind(to_json(&fingerprint)?)
        .bind(db_size(fingerprint.size_bytes)?)
        .bind(fingerprint.modified_ns.to_string())
        .bind(basis.as_ref().map(to_json).transpose()?)
        .bind(&verified_at)
        .bind(asset.id.to_string())
        .execute(&mut *conn)
        .await?;
        rebound.insert(asset.id, (asset.fingerprint.clone(), fingerprint));
    }
    rebind_association_bases(conn, &rebound).await?;
    sqlx::query("UPDATE remap_reviews SET state = 'applied', applied_at = ?1 WHERE id = ?2")
        .bind(now()?)
        .bind(review.id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn rebind_association_bases(
    conn: &mut SqliteConnection,
    rebound: &HashMap<Uuid, (ObservationFingerprint, ObservationFingerprint)>,
) -> Result<()> {
    let ids: BTreeSet<Uuid> = rebound.keys().copied().collect();
    let sessions: BTreeSet<Uuid> = current_session_of(conn, &ids).await?.into_values().collect();
    for session in sessions {
        for mut association in load_associations(conn, session).await? {
            let mut touched = false;
            for (asset, basis) in &mut association.observation_basis {
                if let Some((old, new)) = rebound.get(asset) {
                    if fingerprint_matches(old, basis) {
                        *basis = new.clone();
                        touched = true;
                    }
                }
            }
            if touched {
                sqlx::query(
                    "UPDATE associations SET observation_basis = ?1 WHERE session_id = ?2 AND kind = ?3",
                )
                .bind(to_json(&association.observation_basis)?)
                .bind(session.to_string())
                .bind(kind_text(association.kind))
                .execute(&mut *conn)
                .await?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Source hashing (read-only)
// ---------------------------------------------------------------------------

async fn blocking<T, F>(work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| LibraryError::SourceUnavailable(format!("hashing task failed: {error}")))?
}

/// A location root revalidated around every source read.
#[derive(Clone)]
struct SourceRoot {
    location: Location,
    path: PathBuf,
}

impl SourceRoot {
    fn new(location: Location) -> Result<Self> {
        let path = location.path.to_path_buf()?;
        Ok(Self { location, path })
    }

    fn verify<P: SourceProbe>(&self, probe: &P) -> Result<()> {
        let observed = probe.root_identity(&self.location)?;
        if same_root(&self.location.identity, &observed) {
            Ok(())
        } else {
            Err(scoped(
                LibraryError::IdentityConflict(
                    "root volume or folder identity differs from the registered location".into(),
                ),
                self.location.path.clone(),
                Some(self.location.id),
            ))
        }
    }

    fn source(&self, relative: &Path) -> NativePath {
        NativePath::from_path(&self.path.join(relative))
    }
}

/// Revalidate each distinct location root once.
fn verify_roots<'a, P: SourceProbe>(
    roots: impl Iterator<Item = &'a SourceRoot>,
    probe: &P,
) -> Result<()> {
    let mut verified = BTreeSet::new();
    for root in roots {
        if verified.insert(root.location.id) {
            root.verify(probe)?;
        }
    }
    Ok(())
}

/// Probe, hash and re-probe a source that must still match its recorded observation.
fn current_digest<P: SourceProbe>(
    root: &SourceRoot,
    relative: &Path,
    recorded: &ObservationFingerprint,
    probe: &P,
) -> Result<String> {
    let path = root.path.join(relative);
    let changed = || {
        scoped(
            LibraryError::IdentityConflict("source differs from its recorded observation".into()),
            root.source(relative),
            None,
        )
    };
    if !fingerprint_matches(recorded, &probe.fingerprint(&path)?) {
        return Err(changed());
    }
    let sha256 = hash_contained(root, relative, recorded.size_bytes, recorded.modified_ns)?;
    if !fingerprint_matches(recorded, &probe.fingerprint(&path)?) {
        return Err(changed());
    }
    if recorded.content_sha256.as_ref().is_some_and(|prior| *prior != sha256) {
        return Err(changed());
    }
    Ok(sha256)
}

/// SHA-256 of a regular file below `root`, opened without following links at any
/// level, whose size and nanosecond mtime equal the observation before and after
/// reading. The file is opened read-only and never modified.
fn hash_contained(
    root: &SourceRoot,
    relative: &Path,
    size_bytes: u64,
    modified_ns: i128,
) -> Result<String> {
    let (mut file, chain) = open_contained(root, relative)?;
    let path = root.path.join(relative);
    let io = |error: std::io::Error| LibraryError::from_io(&path, &error);
    if !stat_matches(&file.metadata().map_err(io)?, size_bytes, modified_ns) {
        return Err(changed_source(root, relative));
    }
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; HASH_BUFFER];
    loop {
        let read = file.read(&mut buffer).map_err(io)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    if !stat_matches(&file.metadata().map_err(io)?, size_bytes, modified_ns) {
        return Err(changed_source(root, relative));
    }
    chain.verify_unchanged()?;
    Ok(hex::encode(hasher.finalize()))
}

/// SHA-256 of the file a scan observed, read from one handle opened without
/// following links: the handle must carry the observed volume, file id, size and
/// nanosecond mtime before and after the read, and the folders above it must be
/// unchanged. A file swapped in with the same stats between the walk and the open
/// is refused as changed, so its digest is never taken for the observed file.
fn hash_observed(
    root: &SourceRoot,
    relative: &Path,
    observed: &ObservationFingerprint,
) -> Result<String> {
    let (mut file, chain) = open_contained(root, relative)?;
    require_recorded_handle(root, relative, &file, observed)?;
    let mut hasher = Sha256::new();
    std::io::copy(
        &mut HashingReader { inner: &mut file, hasher: &mut hasher },
        &mut std::io::sink(),
    )
    .map_err(|error| LibraryError::from_io(&root.path.join(relative), &error))?;
    require_recorded_handle(root, relative, &file, observed)?;
    chain.verify_unchanged()?;
    Ok(hex::encode(hasher.finalize()))
}

/// SHA-256 of the `recorded` file below `root`, read from one handle opened
/// without following links: the live root must be the registered volume and
/// folder before and after the read, as `read_contained_source` checks it; the
/// handle's fstat must name the recorded volume, file id, size and nanosecond
/// mtime before and after the read, and the folders above it must be
/// unchanged. A file swapped in with equal size and mtime, or read from
/// another drive mounted at the root, is refused, so its digest is never taken
/// for the recorded file.
pub(crate) fn hash_recorded<P: SourceProbe>(
    root: &SourceRoot,
    relative: &Path,
    recorded: &ObservationFingerprint,
    probe: &P,
) -> Result<String> {
    root.verify(probe)?;
    let (mut file, chain) = open_contained(root, relative)?;
    require_recorded_handle(root, relative, &file, recorded)?;
    let mut hasher = Sha256::new();
    std::io::copy(
        &mut HashingReader { inner: &mut file, hasher: &mut hasher },
        &mut std::io::sink(),
    )
    .map_err(|error| LibraryError::from_io(&root.path.join(relative), &error))?;
    require_recorded_handle(root, relative, &file, recorded)?;
    chain.verify_unchanged()?;
    root.verify(probe)?;
    Ok(hex::encode(hasher.finalize()))
}

/// What a consumer read from a contained source: its value, the asset as
/// loaded, the SHA-256 of every byte of the file and the fingerprint observed
/// around the read with that digest.
#[derive(Clone, Debug)]
pub struct ContainedRead<T> {
    pub value: T,
    pub asset: Asset,
    pub sha256: String,
    pub fingerprint: ObservationFingerprint,
    /// The asset's identity epoch after this read: read before the read began,
    /// or the epoch its own bind moved it to. A digest from this read binds
    /// again only while it is current.
    pub epoch: i64,
}

impl Catalog {
    /// Stream one asset's source to `consume` through the no-follow contained
    /// open, hashing every byte it reads and any unread remainder. The read is
    /// of the recorded file (D19): the probe must still observe the asset's
    /// recorded observation, the opened handle must carry its recorded volume,
    /// file id, size and nanosecond mtime before and after the read, and
    /// `require_unchanged_contained` must hold once it ends. Bytes rewritten
    /// in place under equal stats are read and reported by their current
    /// digest; a file swapped in with equal stats is refused. Never calls
    /// `verify_digest`. Its only writes are to the asset's content identity
    /// (PIX-FR-01): a refused changed source invalidates it, and the digest
    /// of a completed read binds by a compare-and-set on the epoch read first.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset; `SourceUnavailable` for a Retired or
    /// Trashed asset or an unreadable source; `IdentityConflict` when the root, a
    /// folder or the file differs from the recorded observation around the read;
    /// `InvalidInput` for a link; any error `consume` returns. No value is
    /// returned on error.
    pub async fn open_contained<P, T, F>(
        &self,
        asset_id: Uuid,
        probe: P,
        consume: F,
    ) -> Result<ContainedRead<T>>
    where
        P: SourceProbe,
        T: Send + 'static,
        F: FnOnce(&mut dyn Read) -> Result<T> + Send + 'static,
    {
        let (asset, location, identity) = {
            let mut conn = self.reader().await?;
            let asset = load_asset(&mut conn, asset_id).await?;
            let location = load_location(&mut conn, asset.location_id).await?;
            let identity = measurements::identity(&mut conn, asset_id).await?;
            (asset, location, identity)
        };
        let mut epoch = identity.epoch;
        let refused = match asset.availability {
            Availability::Retired => Some("the asset's location is retired"),
            Availability::Trashed => Some("the asset is in the Trash"),
            _ => None,
        };
        if let Some(reason) = refused {
            return Err(scoped(
                LibraryError::SourceUnavailable(reason.into()),
                location.path,
                Some(asset_id),
            ));
        }
        let relative = asset.relative_path.relative_path()?;
        let root = SourceRoot::new(location)?;
        let recorded = asset.fingerprint.clone();
        let read = blocking(move || {
            read_contained_source(&root, &relative, &recorded, &probe, consume)
                .map_err(|error| scoped(error, root.source(&relative), Some(asset_id)))
        })
        .await;
        let (value, sha256, fingerprint) = match read {
            // The bytes may have changed: a preview, measuring or diagnostic
            // read that sees it is an observation (PIX-FR-01).
            Err(error) if error.code() == LibraryErrorCode::IdentityConflict => {
                self.invalidate_content(asset_id).await?;
                return Err(error);
            }
            read => read?,
        };
        // A read hashed the current bytes: an observation of them, bound by a
        // compare-and-set so a later invalidation wins (PIX-FR-01).
        if identity.current_digest.as_deref() != Some(sha256.as_str()) {
            if let Some(bound) = self.bind_content(asset_id, epoch, &sha256).await? {
                epoch = bound;
            }
        }
        Ok(ContainedRead { value, asset, sha256, fingerprint, epoch })
    }
}

/// Verify the root and require the probe to observe the `recorded` file, open
/// it without following links, require the handle to be that file, pass a
/// hashing reader to `consume` and hash the remainder. Then require the handle
/// unchanged, the folder chain unchanged, the path still naming the recorded
/// file and the root unchanged.
fn read_contained_source<P, T, F>(
    root: &SourceRoot,
    relative: &Path,
    recorded: &ObservationFingerprint,
    probe: &P,
    consume: F,
) -> Result<(T, String, ObservationFingerprint)>
where
    P: SourceProbe,
    F: FnOnce(&mut dyn Read) -> Result<T>,
{
    root.verify(probe)?;
    let path = root.path.join(relative);
    let mut observed = probe.fingerprint(&path)?;
    if !fingerprint_matches(&observed, recorded) {
        return Err(changed_source(root, relative));
    }
    let (mut file, chain) = open_contained(root, relative)?;
    require_recorded_handle(root, relative, &file, recorded)?;
    let mut hasher = Sha256::new();
    let value = {
        let mut reader = HashingReader { inner: &mut file, hasher: &mut hasher };
        let value = consume(&mut reader)?;
        std::io::copy(&mut reader, &mut std::io::sink())
            .map_err(|error| LibraryError::from_io(&path, &error))?;
        value
    };
    require_recorded_handle(root, relative, &file, recorded)?;
    chain.verify_unchanged()?;
    require_unchanged_contained(root, relative, recorded)?;
    root.verify(probe)?;
    let sha256 = hex::encode(hasher.finalize());
    observed.content_sha256 = Some(sha256.clone());
    Ok((value, sha256, observed))
}

/// Hashes exactly the bytes read through it.
struct HashingReader<'a> {
    inner: &'a mut std::fs::File,
    hasher: &'a mut Sha256,
}

impl Read for HashingReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.hasher.update(&buffer[..read]);
        Ok(read)
    }
}

/// In-transaction recheck that a contained source is still the verified file:
/// on the recorded volume, with the recorded file id on the opened handle and the
/// verified size and nanosecond mtime. A replacement with equal stats is refused.
fn require_unchanged_contained(
    root: &SourceRoot,
    relative: &Path,
    fingerprint: &ObservationFingerprint,
) -> Result<()> {
    let (file, chain) = open_contained(root, relative)?;
    chain.verify_unchanged()?;
    require_recorded_handle(root, relative, &file, fingerprint)
}

/// The opened handle is the recorded file: on the recorded volume, with the
/// recorded file id and the recorded size and nanosecond mtime.
fn require_recorded_handle(
    root: &SourceRoot,
    relative: &Path,
    file: &std::fs::File,
    fingerprint: &ObservationFingerprint,
) -> Result<()> {
    let metadata = file
        .metadata()
        .map_err(|error| LibraryError::from_io(&root.path.join(relative), &error))?;
    if same_volume(&fingerprint.identity.volume, &root.location.identity.volume)
        && handle_matches(file, &metadata, &fingerprint.identity)
        && stat_matches(&metadata, fingerprint.size_bytes, fingerprint.modified_ns)
    {
        Ok(())
    } else {
        Err(changed_source(root, relative))
    }
}

fn changed_source(root: &SourceRoot, relative: &Path) -> LibraryError {
    scoped(
        LibraryError::IdentityConflict("file changed relative to its observation".into()),
        root.source(relative),
        None,
    )
}

/// Folders from the root to the source with their identity stamps at open time.
struct OpenedChain {
    folders: Vec<(PathBuf, Stamp)>,
}

impl OpenedChain {
    fn verify_unchanged(&self) -> Result<()> {
        for (path, stamp) in &self.folders {
            let metadata = real_directory(path)?;
            if stamp_of(&metadata) != *stamp {
                return Err(scoped(
                    LibraryError::IdentityConflict(
                        "a folder above the source changed while it was read".into(),
                    ),
                    NativePath::from_path(path),
                    None,
                ));
            }
        }
        Ok(())
    }
}

/// Open `root/relative` read-only after proving every folder from the root down
/// is a real directory on the root's device and the leaf is a regular file, then
/// prove the opened handle is the inspected leaf and no folder was swapped.
fn open_contained(root: &SourceRoot, relative: &Path) -> Result<(std::fs::File, OpenedChain)> {
    let parts = relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => Ok(name),
            _ => Err(LibraryError::InvalidInput("relative path escapes its location".into())),
        })
        .collect::<Result<Vec<_>>>()?;
    let Some((leaf, folders)) = parts.split_last() else {
        return Err(LibraryError::InvalidInput("source path names the location root".into()));
    };
    let mut current = root.path.clone();
    let root_metadata = real_directory(&current)?;
    if !file_id_matches(&root.location.identity, &current, &root_metadata) {
        return Err(scoped(
            LibraryError::IdentityConflict("root folder is not the registered folder".into()),
            root.location.path.clone(),
            Some(root.location.id),
        ));
    }
    let device = device_of(&root_metadata);
    let mut chain = OpenedChain { folders: vec![(current.clone(), stamp_of(&root_metadata))] };
    for folder in folders {
        current.push(folder);
        let metadata = real_directory(&current)?;
        if device_of(&metadata) != device {
            return Err(scoped(
                LibraryError::IdentityConflict("source lies below a nested volume boundary".into()),
                NativePath::from_path(&current),
                None,
            ));
        }
        chain.folders.push((current.clone(), stamp_of(&metadata)));
    }
    current.push(leaf);
    let leaf_metadata = lstat(&current)?;
    if fs_pathsafe::is_link_or_junction_metadata(&leaf_metadata) || !leaf_metadata.is_file() {
        return Err(scoped(
            LibraryError::SourceUnavailable("source is not a regular file".into()),
            NativePath::from_path(&current),
            None,
        ));
    }
    let file =
        std::fs::File::open(&current).map_err(|error| LibraryError::from_io(&current, &error))?;
    let handle = file.metadata().map_err(|error| LibraryError::from_io(&current, &error))?;
    if stamp_of(&handle) != stamp_of(&leaf_metadata) || device_of(&handle) != device {
        return Err(scoped(
            LibraryError::IdentityConflict("source was replaced while it was opened".into()),
            NativePath::from_path(&current),
            None,
        ));
    }
    chain.verify_unchanged()?;
    Ok((file, chain))
}

fn lstat(path: &Path) -> Result<std::fs::Metadata> {
    std::fs::symlink_metadata(path).map_err(|error| LibraryError::from_io(path, &error))
}

fn real_directory(path: &Path) -> Result<std::fs::Metadata> {
    let metadata = lstat(path)?;
    if fs_pathsafe::is_link_or_junction_metadata(&metadata) || !metadata.is_dir() {
        return Err(scoped(
            LibraryError::IdentityConflict(
                "a folder on the source path is a link or not a directory".into(),
            ),
            NativePath::from_path(path),
            None,
        ));
    }
    Ok(metadata)
}

#[cfg(unix)]
type Stamp = (u64, u64);

#[cfg(unix)]
fn stamp_of(metadata: &std::fs::Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

#[cfg(unix)]
fn device_of(metadata: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.dev()
}

/// Whether `identity` names the entry at `path`, whose no-follow metadata is
/// `metadata`. Unix file ids are the decimal `st_ino` and, on Linux, the
/// kernel file handle, read by path ([`FileIdentity::unix_file_id`]).
#[cfg(unix)]
fn file_id_matches(identity: &FileIdentity, path: &Path, metadata: &std::fs::Metadata) -> bool {
    !identity.volume.file_ids_stable
        || unix_id_matches(identity, metadata, fs_file_handle_linux::of_path(path))
}

/// Whether an opened source handle is the recorded file. Unix compares the
/// handle's `st_ino` and, on Linux, its kernel file handle; `open_contained`
/// already holds it to the root's device.
#[cfg(unix)]
fn handle_matches(
    file: &std::fs::File,
    handle: &std::fs::Metadata,
    identity: &FileIdentity,
) -> bool {
    !identity.volume.file_ids_stable
        || unix_id_matches(identity, handle, fs_file_handle_linux::of_file(file))
}

/// Whether the recorded file id matches the entry with `metadata` and the
/// kernel file handle `kernel` read for it; a handle that can't be read
/// proves nothing.
#[cfg(unix)]
fn unix_id_matches(
    identity: &FileIdentity,
    metadata: &std::fs::Metadata,
    kernel: std::io::Result<Option<String>>,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    kernel.is_ok_and(|kernel| {
        let observed = FileIdentity::unix_file_id(metadata.ino(), kernel.as_deref());
        file_ids_match(identity.file_id.as_deref(), Some(&observed))
    })
}

// Without stable std handle identity, non-unix hosts rely on the probe for the
// root folder's identity; this stamp still detects replaced folders by creation
// time.
#[cfg(not(unix))]
type Stamp = (bool, Option<std::time::SystemTime>);

#[cfg(not(unix))]
fn stamp_of(metadata: &std::fs::Metadata) -> Stamp {
    (metadata.is_dir(), metadata.created().ok())
}

#[cfg(not(unix))]
const fn device_of(_metadata: &std::fs::Metadata) -> u64 {
    0
}

#[cfg(not(unix))]
const fn file_id_matches(
    _identity: &FileIdentity,
    _path: &Path,
    _metadata: &std::fs::Metadata,
) -> bool {
    true
}

/// Windows records the handle's volume serial as the stable volume id and its
/// 64-bit file index, as 16 hex digits, as the file id.
#[cfg(windows)]
fn handle_matches(
    file: &std::fs::File,
    _handle: &std::fs::Metadata,
    identity: &FileIdentity,
) -> bool {
    winapi_util::file::information(file).is_ok_and(|info| {
        identity.volume.stable_id.as_deref()
            == Some(format!("{:08X}", info.volume_serial_number()).as_str())
            && (!identity.volume.file_ids_stable
                || identity.file_id.as_deref()
                    == Some(format!("{:016X}", info.file_index()).as_str()))
    })
}

/// No handle identity query exists here, so no source is proven unchanged.
#[cfg(not(any(unix, windows)))]
const fn handle_matches(
    _file: &std::fs::File,
    _handle: &std::fs::Metadata,
    _identity: &FileIdentity,
) -> bool {
    false
}

fn stat_matches(metadata: &std::fs::Metadata, size_bytes: u64, modified_ns: i128) -> bool {
    metadata.len() == size_bytes && modified_nanos(metadata) == Some(modified_ns)
}

fn modified_nanos(metadata: &std::fs::Metadata) -> Option<i128> {
    let modified = metadata.modified().ok()?;
    match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).ok(),
        Err(before) => i128::try_from(before.duration().as_nanos()).ok().map(|nanos| -nanos),
    }
}

// ---------------------------------------------------------------------------
// Native paths
// ---------------------------------------------------------------------------

/// Lossless storage key: encoding tag byte followed by the native payload.
fn path_key(path: &NativePath) -> Vec<u8> {
    match path {
        NativePath::UnixBytes(bytes) => {
            let mut key = Vec::with_capacity(bytes.len() + 1);
            key.push(0);
            key.extend_from_slice(bytes);
            key
        }
        NativePath::WindowsUtf16(units) => {
            let mut key = Vec::with_capacity(units.len() * 2 + 1);
            key.push(1);
            for unit in units {
                key.extend_from_slice(&unit.to_le_bytes());
            }
            key
        }
    }
}

fn path_from_key(key: &[u8]) -> Result<NativePath> {
    match key.split_first() {
        Some((0, bytes)) => Ok(NativePath::UnixBytes(bytes.to_vec())),
        Some((1, bytes)) if bytes.len() % 2 == 0 => Ok(NativePath::WindowsUtf16(
            bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect(),
        )),
        _ => Err(LibraryError::PersistenceFailure("corrupt native path key".into())),
    }
}

fn is_root(path: &NativePath) -> bool {
    match path {
        NativePath::UnixBytes(bytes) => bytes.is_empty(),
        NativePath::WindowsUtf16(units) => units.is_empty(),
    }
}

const fn root_scope(location_path: &NativePath) -> NativePath {
    match location_path {
        NativePath::UnixBytes(_) => NativePath::UnixBytes(Vec::new()),
        NativePath::WindowsUtf16(_) => NativePath::WindowsUtf16(Vec::new()),
    }
}

fn components(path: &NativePath) -> Vec<NativePath> {
    match path {
        NativePath::UnixBytes(bytes) => bytes
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty() && *part != b".")
            .map(|part| NativePath::UnixBytes(part.to_vec()))
            .collect(),
        NativePath::WindowsUtf16(units) => units
            .split(|unit| *unit == 0x2f || *unit == 0x5c)
            .filter(|part| !part.is_empty() && *part != [0x2e])
            .map(|part| NativePath::WindowsUtf16(part.to_vec()))
            .collect(),
    }
}

/// Exact component containment of scan paths (same scanner encoding).
fn within(path: &NativePath, scope: &NativePath) -> bool {
    let (path, scope) = (components(path), components(scope));
    scope.len() <= path.len() && path.iter().zip(&scope).all(|(left, right)| left == right)
}

/// Same, ancestor or descendant roots using the volume's case/normalization rules.
fn roots_overlap(left: &NativePath, right: &NativePath, volume: &VolumeIdentity) -> bool {
    let (left, right) = (components(left), components(right));
    left.iter().zip(&right).all(|(a, b)| a.same_on(b, volume))
}

// ---------------------------------------------------------------------------
// Codecs
// ---------------------------------------------------------------------------

fn now() -> Result<String> {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))
}

fn parse_uuid(text: &str) -> Result<Uuid> {
    Uuid::parse_str(text).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt identity {text}: {error}"))
    })
}

fn json_ids(ids: &BTreeSet<Uuid>) -> Result<String> {
    to_json(&ids.iter().map(ToString::to_string).collect::<Vec<_>>())
}

fn revision(value: i64) -> Result<Revision> {
    Revision::try_from(value)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt revision {value}")))
}

fn db_revision(value: Revision) -> Result<i64> {
    i64::try_from(value).map_err(|_| LibraryError::InvalidInput("revision out of range".into()))
}

fn db_size(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| LibraryError::InvalidInput("file size out of range".into()))
}

fn to_json<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    serde_json::to_string(value)
        .map_err(|error| LibraryError::PersistenceFailure(format!("encode catalog value: {error}")))
}

/// The one deep merge every Undo-able settings write goes through (063
/// FR-029): `next` is what this build writes, and every key of `old`, the
/// stored value, that `next` lacks is kept, at every depth, so a newer
/// build's fields survive this build's writes. An array element is matched
/// by its stable key ([`ELEMENT_KEYS`], e.g. a choice's `role`), never by
/// position; an element without one is an atomic value, written as it is.
/// A value of another type is replaced whole.
/// shortcut: a key this build leaves out when unset (`skip_serializing_if`)
/// keeps its stored value; write it as `null` before relying on that.
pub fn keep_unknown(old: &serde_json::Value, next: &mut serde_json::Value) {
    use serde_json::Value;
    match (old, next) {
        (Value::Object(old), Value::Object(next)) => {
            for (key, value) in old {
                match next.get_mut(key) {
                    Some(written) => keep_unknown(value, written),
                    None => {
                        next.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (Value::Array(old), Value::Array(next)) => {
            // The n-th element with a key meets the n-th stored one with it.
            let mut used = vec![false; old.len()];
            for written in next {
                let Some(key) = element_key(written) else { continue };
                let stored = old
                    .iter()
                    .enumerate()
                    .find(|(at, stored)| !used[*at] && element_key(stored) == Some(key));
                if let Some((at, stored)) = stored {
                    used[at] = true;
                    keep_unknown(stored, written);
                }
            }
        }
        _ => {}
    }
}

/// The fields that identify an array element across writes.
pub const ELEMENT_KEYS: &[&str] = &["role"];

/// An array element's stable key: its first [`ELEMENT_KEYS`] field.
pub(crate) fn element_key(
    element: &serde_json::Value,
) -> Option<(&'static str, &serde_json::Value)> {
    let element = element.as_object()?;
    ELEMENT_KEYS.iter().find_map(|&name| element.get(name).map(|value| (name, value)))
}

/// The one writer of every stored JSON document (063 FR-029): `value`
/// patched over `stored`, the raw recorded text ([`patch_text`]), after the
/// [`keep_unknown`] merge, so every key and value the edit leaves alone keeps
/// its stored bytes. `retired` top-level keys are dropped. A `stored` that
/// isn't JSON, or none, is replaced with `value`.
///
/// # Errors
/// `PersistenceFailure` when `value` cannot be encoded.
pub fn patch_stored<T: Serialize + ?Sized>(
    stored: Option<&str>,
    value: &T,
    retired: &[&str],
) -> Result<String> {
    let mut next = serde_json::to_value(value).map_err(|error| {
        LibraryError::PersistenceFailure(format!("encode catalog value: {error}"))
    })?;
    let Some((text, Ok(mut old))) =
        stored.map(|text| (text, serde_json::from_str::<serde_json::Value>(text)))
    else {
        return to_json(&next);
    };
    if let serde_json::Value::Object(old) = &mut old {
        for key in retired {
            old.remove(*key);
        }
    }
    keep_unknown(&old, &mut next);
    Ok(patch_text(text, &next))
}

fn from_json<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt catalog record: {error}"))
    })
}

fn to_text<T: Serialize>(value: &T) -> Result<String> {
    match serde_json::to_value(value).map_err(|error| {
        LibraryError::PersistenceFailure(format!("encode catalog value: {error}"))
    })? {
        serde_json::Value::String(text) => Ok(text),
        other => Ok(other.to_string()),
    }
}

fn from_text<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt catalog value {text}: {error}"))
    })
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::task::Poll;

    use super::*;

    /// `rehash_arm` over every combination of its inputs: a frame the restore
    /// predicate holds is never kept, and a settled frame the run verified is.
    /// The walk's revocation of a keep is covered by `tests/content_verify_model.rs`.
    #[test]
    fn rehash_arm_never_keeps_a_held_frame() {
        let states = [
            Availability::Available,
            Availability::Offline,
            Availability::Missing,
            Availability::Unreadable,
            Availability::IdentityConflict,
        ];
        let mut cells = 0;
        for stored in states {
            for bits in 0..8 {
                let (pending, bound, verified) = (bits & 1 == 1, bits & 2 == 2, bits & 4 == 4);
                let armed = rehash_arm(pending, bound, stored, verified);
                let settled = !pending && bound && verified;
                let keepable = matches!(stored, Availability::Available | Availability::Offline);
                let cell = format!("{stored:?} {pending} {bound} {verified}");
                assert_eq!(armed == RehashArm::Kept, settled && keepable, "{cell}");
                cells += 1;
            }
        }
        assert_eq!(cells, 40);
    }

    fn large_target() -> TargetCandidate {
        TargetCandidate {
            id: Uuid::new_v4(),
            designation: "NGC 7000".into(),
            aliases: (0..2000)
                .map(|index| platevault_model::TargetAlias {
                    text: format!("alias {index}"),
                    normalized: format!("alias {index} {}", "x".repeat(400)),
                    kind: "test".into(),
                    provenance: Provenance::User,
                })
                .collect(),
            common_name: None,
            object_type: "nebula".into(),
            coordinates: None,
            provenance: Provenance::User,
            provider_id: None,
            angular_size: None,
            catalogues: Vec::new(),
        }
    }

    /// A disposable `max_page_count` fixture forces `SQLITE_FULL` on the writer.
    #[tokio::test]
    async fn sqlite_full_reports_persistence_failure_and_restart_has_no_saved_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite");
        let catalog = Catalog::open(&path).await.unwrap();
        catalog.limit_writer_pages_for_test().await.unwrap();
        let candidate = large_target();
        let error = catalog.save_target(&candidate, None).await.unwrap_err();
        assert_eq!(error.code().as_str(), "persistence_failure");
        assert!(error.to_string().contains("full"), "{error}");
        assert_eq!(catalog.target(candidate.id).await.unwrap_err().code().as_str(), "not_found");
        catalog.close().await.unwrap();

        let reopened = Catalog::open(&path).await.unwrap();
        assert_eq!(reopened.target(candidate.id).await.unwrap_err().code().as_str(), "not_found");
        assert_eq!(
            reopened.list_targets(0, 10).await.unwrap(),
            [] as [platevault_model::TargetRecord; 0]
        );
        assert!(reopened.save_target(&candidate, None).await.is_ok(), "unlimited writer saves");
    }

    /// `SQLITE_FULL` makes `SQLite` roll the whole transaction back itself, so the
    /// writer's own `ROLLBACK` fails; once space frees up, the same open catalog
    /// must commit again on a durable writer.
    #[tokio::test]
    async fn sqlite_full_rollback_leaves_the_open_writer_durable_and_writable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite");
        let catalog = Catalog::open(&path).await.unwrap();
        catalog.limit_writer_pages_for_test().await.unwrap();
        let candidate = large_target();
        let error = catalog.save_target(&candidate, None).await.unwrap_err();
        assert_eq!(error.code().as_str(), "persistence_failure");
        assert!(error.to_string().contains("full"), "{error}");
        assert_eq!(
            catalog.list_targets(0, 10).await.unwrap(),
            [] as [platevault_model::TargetRecord; 0]
        );

        catalog.lift_writer_page_limit_for_test().await.unwrap();
        let saved = catalog.save_target(&candidate, None).await.unwrap();
        assert_eq!(catalog.target(candidate.id).await.unwrap(), saved);
        let macos = cfg!(target_os = "macos");
        assert_eq!(
            catalog.writer_settings().await.unwrap(),
            WriterSettings {
                journal_mode: "wal".into(),
                synchronous: 2,
                foreign_keys: true,
                fullfsync: macos,
                checkpoint_fullfsync: macos,
            }
        );
        catalog.close().await.unwrap();

        let reopened = Catalog::open(&path).await.unwrap();
        assert_eq!(reopened.target(candidate.id).await.unwrap(), saved);
    }

    /// Poll `write` `polls` times, letting the writer thread finish the command each
    /// poll sent, then drop it the way a cancelled caller does.
    async fn cancel_after<T>(write: impl Future<Output = T>, polls: usize) -> Option<T> {
        let mut write = std::pin::pin!(write);
        for _ in 0..polls {
            let step = std::future::poll_fn(|cx| Poll::Ready(write.as_mut().poll(cx)));
            if let Poll::Ready(output) = step.await {
                return Some(output);
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        None
    }

    /// A write cancelled at each await point, including right after `SQLITE_FULL`
    /// rolled its transaction back, saves nothing and leaves the open writer able
    /// to commit the next write.
    #[tokio::test]
    async fn write_cancelled_under_sqlite_full_saves_nothing_and_the_writer_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let mut committed = BTreeSet::new();
        for polls in 1.. {
            catalog.limit_writer_pages_for_test().await.unwrap();
            let large = large_target();
            let attempt = cancel_after(catalog.save_target(&large, None), polls).await;
            catalog.lift_writer_page_limit_for_test().await.unwrap();
            let next =
                TargetCandidate { id: Uuid::new_v4(), aliases: Vec::new(), ..large_target() };
            let saved = catalog.save_target(&next, None).await;
            let cancelled = attempt.is_none();
            assert!(saved.is_ok(), "after {polls} polls (cancelled: {cancelled}): {saved:?}");
            committed.insert(next.id);
            assert_eq!(catalog.target(large.id).await.unwrap_err().code().as_str(), "not_found");
            if let Some(result) = attempt {
                assert_eq!(result.unwrap_err().code().as_str(), "persistence_failure");
                break;
            }
        }
        let listed = catalog.list_targets(0, MAX_PAGE).await.unwrap();
        assert_eq!(
            listed.iter().map(|record| record.candidate.id).collect::<BTreeSet<_>>(),
            committed
        );
    }

    /// An abort that commits between Activity's reads must not show: the row is
    /// the running scan without its note, or the failed scan with it.
    #[tokio::test]
    async fn activity_page_reads_one_snapshot_across_a_concurrent_abort() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let location = catalog
            .register_location(&LocationRegistration {
                name: "root".into(),
                path: NativePath::from_path(&root),
                role: LocationRole::Captures,
                identity: FileIdentity { volume: plan_volume("vol-skew"), file_id: None },
                volume_kind: VolumeKind::Local,
            })
            .await
            .unwrap();
        let operation = catalog.begin_scan(location.id, None).await.unwrap();
        let mut conn = catalog.reader().await.unwrap();
        let rows = read_activity_page(&mut conn, Some(location.id), 0, 10, || async {
            catalog.abort_scan(operation.id, ScanState::Failed, "volume gone").await.unwrap();
        })
        .await
        .unwrap();
        let row = rows.into_iter().find(|row| row.id == operation.id).unwrap();
        assert!(
            row.reasons.is_empty(),
            "a running scan must not carry its later abort reason: {row:?}"
        );
        drop(conn);
        let after = catalog.activity_operations(Some(location.id), 0, 10).await.unwrap();
        assert_eq!(after[0].reasons, vec!["volume gone".to_string()]);
        catalog.close().await.unwrap();
    }

    /// A location's availability and failure reason must come from one row: an
    /// offline mark that commits between the reads must not show an available
    /// location with the later reason.
    #[tokio::test]
    async fn location_list_reads_availability_and_failure_from_one_state() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let location = catalog
            .register_location(&LocationRegistration {
                name: "root".into(),
                path: NativePath::from_path(&root),
                role: LocationRole::Captures,
                identity: FileIdentity { volume: plan_volume("vol-skew-loc"), file_id: None },
                volume_kind: VolumeKind::Local,
            })
            .await
            .unwrap();
        let mut conn = catalog.reader().await.unwrap();
        let states = read_locations_with_failures(&mut conn, || async {
            catalog
                .mark_location_unavailable(location.id, Availability::Offline, "volume gone")
                .await
                .unwrap();
        })
        .await
        .unwrap();
        let (listed, failure) = &states[0];
        assert!(
            failure.is_none() || listed.availability != Availability::Available,
            "an available location carries a later failure: {listed:?} {failure:?}"
        );
        drop(conn);
        catalog.close().await.unwrap();
    }

    /// A scan's state and issues must come from one snapshot: an abort that
    /// commits between the two reads must not show a Running scan with its note.
    #[tokio::test]
    async fn scan_history_and_status_read_one_snapshot_across_a_concurrent_abort() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let location = catalog
            .register_location(&LocationRegistration {
                name: "root".into(),
                path: NativePath::from_path(&root),
                role: LocationRole::Captures,
                identity: FileIdentity { volume: plan_volume("vol-skew-list"), file_id: None },
                volume_kind: VolumeKind::Local,
            })
            .await
            .unwrap();
        let operation = catalog.begin_scan(location.id, None).await.unwrap();
        let mut conn = catalog.reader().await.unwrap();
        let listed = read_operations(&mut conn, Some(location.id), 0, 10, || async {
            catalog.abort_scan(operation.id, ScanState::Failed, "volume gone").await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(listed[0].state, ScanState::Running);
        assert!(listed[0].issues.is_empty(), "running scan carries a later note: {:?}", listed[0]);
        drop(conn);

        let second = catalog.begin_scan(location.id, None).await.unwrap();
        let mut conn = catalog.reader().await.unwrap();
        let status = read_operation(&mut conn, second.id, || async {
            catalog.abort_scan(second.id, ScanState::Failed, "volume gone").await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(status.state, ScanState::Running);
        assert!(status.issues.is_empty(), "running scan carries a later note: {status:?}");
        drop(conn);
        catalog.close().await.unwrap();
    }

    /// The archive destinations and their Default come from one snapshot: a
    /// Default moved from A to B and A retired between the reads must not
    /// read as no Default at all (J28 S1a).
    #[tokio::test]
    async fn archive_destinations_read_the_default_and_locations_from_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let mut ids = Vec::new();
        for name in ["a", "b"] {
            let root = dir.path().join(name);
            std::fs::create_dir(&root).unwrap();
            let location = catalog
                .register_location(&LocationRegistration {
                    name: name.into(),
                    path: NativePath::from_path(&root),
                    role: LocationRole::Captures,
                    identity: FileIdentity {
                        volume: plan_volume(&format!("vol-archive-{name}")),
                        file_id: None,
                    },
                    volume_kind: VolumeKind::Local,
                })
                .await
                .unwrap();
            ids.push(location.id);
        }
        let (a, b) = (ids[0], ids[1]);
        let (mut settings, revision) = catalog.workflow_settings().await.unwrap();
        settings.storage.default_archive = Some(a);
        let revision = catalog.save_workflow_settings(revision, &settings).await.unwrap();

        let mut conn = catalog.reader().await.unwrap();
        let (default, locations) =
            workflow_settings::read_archive_destinations(&mut conn, || async {
                let mut moved = settings.clone();
                moved.storage.default_archive = Some(b);
                catalog.save_workflow_settings(revision, &moved).await.unwrap();
                sqlx::query("UPDATE locations SET lifecycle = 'retired' WHERE id = ?1")
                    .bind(a.to_string())
                    .execute(&mut *catalog.writer().await.unwrap())
                    .await
                    .unwrap();
            })
            .await
            .unwrap();
        let shown = locations.iter().find(|location| Some(location.id) == default);
        assert!(
            shown.is_some_and(|location| location.lifecycle == LocationLifecycle::Active),
            "the Default {default:?} is not an active listed location: {locations:#?}"
        );
        drop(conn);
        catalog.close().await.unwrap();
    }

    use platevault_model::ImageFormat;

    fn plan_volume(stable_id: &str) -> VolumeIdentity {
        VolumeIdentity {
            filesystem: "apfs".into(),
            stable_id: Some(stable_id.into()),
            file_ids_stable: false,
            case: PathSensitivity::Sensitive,
            normalization: PathSensitivity::Sensitive,
        }
    }

    /// Two locations on their own volumes with `sessions` single-frame sessions each.
    pub async fn indexed_catalog(dir: &Path, sessions: usize) -> Catalog {
        let catalog = Catalog::open(&dir.join("catalog.sqlite")).await.unwrap();
        for index in 0..2 {
            let root = dir.join(format!("root{index}"));
            std::fs::create_dir(&root).unwrap();
            let identity =
                FileIdentity { volume: plan_volume(&format!("vol-{index}")), file_id: None };
            let location = catalog
                .register_location(&LocationRegistration {
                    name: format!("root{index}"),
                    path: NativePath::from_path(&root),
                    role: LocationRole::Captures,
                    identity: identity.clone(),
                    volume_kind: VolumeKind::Local,
                })
                .await
                .unwrap();
            let files = (0..sessions)
                .map(|frame| ScanFile {
                    relative_path: NativePath::from_path(Path::new(&format!("f{frame}.fits"))),
                    fingerprint: ObservationFingerprint {
                        identity: identity.clone(),
                        size_bytes: 2880,
                        modified_ns: 1,
                        content_sha256: None,
                    },
                    format: ImageFormat::Fits,
                    metadata: CaptureMetadata {
                        image_type: Some("LIGHT".into()),
                        filter: Some(format!("F{frame}")),
                        exposure_seconds: Some(60.0),
                        date_obs: Some("2026-09-18T22:00:00".into()),
                        ..CaptureMetadata::default()
                    },
                })
                .collect();
            let operation = catalog.begin_scan(location.id, None).await.unwrap();
            let batch = ScanBatch { files, ..ScanBatch::default() };
            catalog
                .apply_scan_batch(operation.id, &identity, &batch, |assets: &[Asset]| {
                    let mut by_filter: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
                    for asset in assets {
                        let key = format!("{:?}", asset.effective.filter);
                        by_filter.entry(key).or_default().push(asset.id);
                    }
                    GroupingResult {
                        sessions: by_filter
                            .into_iter()
                            .map(|(key, asset_ids)| SessionCandidate {
                                key: CaptureKey(key),
                                asset_ids,
                                provisional: Vec::new(),
                                date_basis: None,
                                framing: None,
                            })
                            .collect(),
                    }
                })
                .await
                .unwrap();
        }
        catalog
    }

    fn reads(name: &'static str) -> usize {
        READS.with(|reads| reads.borrow().get(name).copied().unwrap_or(0))
    }

    /// The D16 and provisional reads of one request do not grow with its sessions.
    #[tokio::test]
    async fn session_reads_compute_d16_and_provisional_state_once_per_request() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 20).await;
        READS.with(|reads| reads.borrow_mut().clear());
        let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
        assert_eq!(sessions.len(), 20, "each filter is one session across both locations");
        assert!(sessions.iter().all(|s| s.provisional && s.asset_count == 2), "unhashed pairs");
        assert_eq!(reads("location_provisional"), 2, "once per location, not per session");
        assert_eq!(reads("candidates"), 1, "one candidate query for the request");
        READS.with(|reads| reads.borrow_mut().clear());
        let detail = catalog.session(sessions[0].session.id).await.unwrap();
        assert!(detail.members.iter().all(|member| member.duplicate_candidate));
        assert_eq!((reads("location_provisional"), reads("candidates")), (2, 1));
    }

    fn snapshot_target(designation: &str) -> TargetCandidate {
        TargetCandidate {
            id: Uuid::new_v4(),
            designation: designation.into(),
            aliases: vec![platevault_model::TargetAlias {
                text: designation.into(),
                normalized: designation.to_lowercase(),
                kind: "designation".into(),
                provenance: Provenance::User,
            }],
            common_name: None,
            object_type: "nebula".into(),
            coordinates: None,
            provenance: Provenance::User,
            provider_id: None,
            angular_size: None,
            catalogues: Vec::new(),
        }
    }

    /// A Target confirmed between a Sessions read's queries must not show: the
    /// listed and detailed session keep the revision and associations it had
    /// when the read began.
    #[tokio::test]
    async fn session_reads_take_one_snapshot_across_a_concurrent_association() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 1).await;
        let target = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
        let before =
            catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
        let expected = || ExpectedSession {
            session_id: before.id,
            grouping_revision: before.grouping_revision,
            decision_revision: before.decision_revision,
        };

        let mut conn = catalog.reader().await.unwrap();
        let listed = read_session_page(&mut conn, &SessionQuery::default(), || async {
            catalog.associate_target(&[expected()], target.candidate.id).await.unwrap();
        })
        .await
        .unwrap();
        drop(conn);
        assert_eq!(
            listed[0].session.decision_revision, before.decision_revision,
            "the page lists a revision committed after its query"
        );

        let current = catalog.session(before.id).await.unwrap().summary.session;
        let mut conn = catalog.reader().await.unwrap();
        let detail = read_session_detail(&mut conn, before.id, || async {
            let again = ExpectedSession {
                session_id: current.id,
                grouping_revision: current.grouping_revision,
                decision_revision: current.decision_revision,
            };
            let other = catalog.save_target(&snapshot_target("M 31"), None).await.unwrap();
            catalog.associate_target(&[again], other.candidate.id).await.unwrap();
        })
        .await
        .unwrap();
        drop(conn);
        assert_eq!(detail.summary.session.decision_revision, current.decision_revision);
        assert_eq!(
            detail.associations.iter().map(|a| a.subject_id).collect::<Vec<_>>(),
            vec![Some(target.candidate.id)],
            "the detail carries an association committed after its row"
        );
        let fresh = catalog.session(before.id).await.unwrap();
        assert_ne!(
            fresh.associations[0].subject_id,
            Some(target.candidate.id),
            "a fresh read sees the replacement"
        );
        catalog.close().await.unwrap();
    }

    /// No pin drifted, so no source is read.
    struct UnusedProbe;
    impl SourceProbe for UnusedProbe {
        fn fingerprint(&self, _: &Path) -> Result<ObservationFingerprint> {
            unreachable!("no pinned source is read")
        }
        fn root_identity(&self, _: &Location) -> Result<FileIdentity> {
            unreachable!("no pinned source is read")
        }
    }

    /// A filtered Sessions id page judges each listed session on the commit
    /// its listing read: a Target confirmed, or calibration declined, after the
    /// listing must not drop the session from its "Needs a Target" or "Needs
    /// calibration" page.
    #[tokio::test]
    async fn filtered_session_ids_take_one_snapshot_across_a_concurrent_commit() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 1).await;
        let target = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
        let session =
            catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
        let needs_target =
            SessionQuery { filter: Some(SessionFilter::NeedsTarget), ..SessionQuery::default() };
        assert_eq!(catalog.list_session_ids(&needs_target).await.unwrap(), vec![session.id]);

        let mut conn = catalog.reader().await.unwrap();
        let ids = read_session_ids(&mut conn, &needs_target, || async {
            let expected = ExpectedSession {
                session_id: session.id,
                grouping_revision: session.grouping_revision,
                decision_revision: session.decision_revision,
            };
            catalog.associate_target(&[expected], target.candidate.id).await.unwrap();
        })
        .await
        .unwrap();
        drop(conn);
        assert_eq!(ids, vec![session.id], "the filter read a Target confirmed after the listing");
        assert_eq!(catalog.list_session_ids(&needs_target).await.unwrap(), Vec::<Uuid>::new());

        let needs_calibration = SessionQuery {
            filter: Some(SessionFilter::NeedsCalibration),
            ..SessionQuery::default()
        };
        assert_eq!(catalog.list_session_ids(&needs_calibration).await.unwrap(), vec![session.id]);
        let mut conn = catalog.reader().await.unwrap();
        let ids = read_session_ids(&mut conn, &needs_calibration, || async {
            for kind in [
                platevault_model::InputKind::Bias,
                platevault_model::InputKind::Dark,
                platevault_model::InputKind::Flat,
            ] {
                let generation = catalog
                    .session_calibration(session.id, UnusedProbe)
                    .await
                    .unwrap()
                    .calibration
                    .generation;
                catalog.decline_calibration(&[(session.id, generation)], kind).await.unwrap();
            }
        })
        .await
        .unwrap();
        drop(conn);
        assert_eq!(ids, vec![session.id], "the filter read calibration declined after the listing");
        assert_eq!(catalog.list_session_ids(&needs_calibration).await.unwrap(), Vec::<Uuid>::new());
        catalog.close().await.unwrap();
    }

    /// Admission read across a Target confirmation and a calibration change
    /// reports the session as it stood when the read began: the intake and the
    /// calibration come from one snapshot, never a mix of two commits.
    #[tokio::test]
    async fn session_admission_reads_one_snapshot_across_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 1).await;
        let target = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
        let session =
            catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
        let before = catalog.session_admission(session.id).await.unwrap();
        assert!(!before.intake.target_confirmed, "no Target yet");
        let as_json = |admission: &platevault_model::SessionAdmission| {
            serde_json::to_value(admission).unwrap()
        };

        let mut conn = catalog.reader().await.unwrap();
        let during = admission::admission_snapshot(&mut conn, session.id, || async {
            let expected = ExpectedSession {
                session_id: session.id,
                grouping_revision: session.grouping_revision,
                decision_revision: session.decision_revision,
            };
            catalog.associate_target(&[expected], target.candidate.id).await.unwrap();
            let generation = catalog
                .session_calibration(session.id, UnusedProbe)
                .await
                .unwrap()
                .calibration
                .generation;
            catalog
                .decline_calibration(&[(session.id, generation)], platevault_model::InputKind::Dark)
                .await
                .unwrap();
        })
        .await
        .unwrap();
        drop(conn);
        assert_eq!(as_json(&during), as_json(&before), "admission mixed commits");
        let after = catalog.session_admission(session.id).await.unwrap();
        assert!(after.intake.target_confirmed, "the writer confirmed the Target");
        assert_ne!(as_json(&after)["calibration"], as_json(&before)["calibration"]);
        catalog.close().await.unwrap();
    }

    /// Coverage read across a session switching Target and a quality change
    /// totals the target as it stood when the read began.
    #[tokio::test]
    async fn target_coverage_reads_one_snapshot_across_a_target_switch() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 1).await;
        let target = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
        let other = catalog.save_target(&snapshot_target("M 31"), None).await.unwrap();
        let session =
            catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
        let expected = ExpectedSession {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        catalog.associate_target(&[expected], target.candidate.id).await.unwrap();
        let before = catalog.target_coverage(target.candidate.id).await.unwrap();
        assert!(!before.contributions.is_empty(), "the session counts toward the target");
        let as_json = |coverage: &TargetCoverage| serde_json::to_value(coverage).unwrap();

        let mut conn = catalog.reader().await.unwrap();
        let during = read_target_coverage(&mut conn, target.candidate.id, || async {
            let current = catalog.session(session.id).await.unwrap().summary.session;
            let again = ExpectedSession {
                session_id: current.id,
                grouping_revision: current.grouping_revision,
                decision_revision: current.decision_revision,
            };
            catalog.associate_target(&[again], other.candidate.id).await.unwrap();
            let mut writer = catalog.writer.lock().await;
            sqlx::query("UPDATE assets SET quality = ?1")
                .bind(to_text(&Quality::Unusable).unwrap())
                .execute(&mut *writer)
                .await
                .unwrap();
            drop(writer);
        })
        .await
        .unwrap();
        drop(conn);
        assert_eq!(as_json(&during), as_json(&before), "coverage mixed commits");
        let switched = catalog.target_coverage(other.candidate.id).await.unwrap();
        assert_ne!(
            as_json(&switched)["contributions"],
            as_json(&before)["contributions"],
            "the writer moved the session and changed its quality"
        );
        assert!(catalog
            .target_coverage(target.candidate.id)
            .await
            .unwrap()
            .contributions
            .is_empty());
        catalog.close().await.unwrap();
    }

    /// A target edited between the Targets page's id query and its record reads
    /// must not show: the page lists each target as it was when the read began.
    #[tokio::test]
    async fn target_page_reads_one_snapshot_across_a_concurrent_edit() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let saved = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
        let mut conn = catalog.reader().await.unwrap();
        let listed = read_target_page(&mut conn, 0, 10, || async {
            let mut edited = saved.candidate.clone();
            edited.designation = "NGC 7000 edited".into();
            edited.aliases.push(platevault_model::TargetAlias {
                text: "North America".into(),
                normalized: "north america".into(),
                kind: "common".into(),
                provenance: Provenance::User,
            });
            catalog.save_target(&edited, Some(saved.decision_revision)).await.unwrap();
        })
        .await
        .unwrap();
        drop(conn);
        assert_eq!(listed, vec![saved], "the page lists a target edited after its query");
        catalog.close().await.unwrap();
    }

    fn observed_asset(location_id: Uuid, last_observed_at: &str) -> Asset {
        Asset {
            id: Uuid::new_v4(),
            location_id,
            relative_path: NativePath::from_path(Path::new("f.fits")),
            fingerprint: ObservationFingerprint {
                identity: FileIdentity { volume: plan_volume("vol"), file_id: None },
                size_bytes: 2880,
                modified_ns: 1,
                content_sha256: None,
            },
            observation_revision: 1,
            decision_revision: 1,
            format: ImageFormat::Fits,
            availability: Availability::Available,
            observed: CaptureMetadata::default(),
            effective: CaptureMetadata {
                image_type: Some("LIGHT".into()),
                filter: Some("Ha".into()),
                exposure_seconds: Some(60.0),
                ..CaptureMetadata::default()
            },
            quality: Quality::Unreviewed,
            quality_basis: None,
            verification_pending: false,
            last_observed_at: last_observed_at.into(),
            last_verified_at: None,
        }
    }

    /// Recorded times trim trailing fractional zeros, so `…00.12Z` sorts after
    /// `…00.123Z` as text: sessions and coverage report the later instant.
    #[tokio::test]
    async fn the_latest_observation_is_the_later_instant_not_the_larger_text() {
        let (earlier, later) = ("2026-09-18T22:00:00.12Z", "2026-09-18T22:00:00.123Z");
        assert!(earlier > later, "text order inverts time order here");
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 1).await;
        let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
        let ids = sessions[0].session.asset_ids.clone();
        assert_eq!(ids.len(), 2, "one session across both locations");
        let mut writer = catalog.writer.lock().await;
        for (id, observed) in ids.iter().zip([later, earlier]) {
            sqlx::query("UPDATE assets SET last_observed_at = ?1 WHERE id = ?2")
                .bind(observed)
                .bind(id.to_string())
                .execute(&mut *writer)
                .await
                .unwrap();
        }
        drop(writer);
        let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
        assert_eq!(sessions[0].last_observed_at.as_deref(), Some(later));

        // Captures of one location and channel form one coverage contribution.
        let location_id = Uuid::new_v4();
        let entries: Vec<CountedCapture> = [later, earlier]
            .into_iter()
            .map(|observed| CountedCapture {
                asset: observed_asset(location_id, observed),
                quality: ApplicableQuality::Unreviewed,
                verified_at: None,
            })
            .collect();
        let contributions = contributions_for(Uuid::new_v4(), None, &entries, &BTreeSet::new());
        assert_eq!(contributions.len(), 1);
        assert_eq!(contributions[0].last_observed_at, later);
    }

    /// Every D16 read is driven by an index; none scans the assets or link tables,
    /// and the copy-pair queries seek the session/size/start index.
    #[tokio::test]
    async fn d16_queries_use_indexes_and_scan_no_asset_table() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 3).await;
        let mut conn = catalog.reader().await.unwrap();
        let ids = r#"["00000000-0000-0000-0000-000000000000"]"#;
        for (sql, binds, pair) in [
            (CANDIDATES_IN_SESSIONS, vec![ids], true),
            (MATCHES_OF_LOCATION, vec!["location"], true),
            (COPIES_BY_DIGEST, vec![r#"["digest"]"#], false),
            (ASSETS_BY_IDS, vec![ids], false),
            (BRIEFS_BY_DIGEST, vec![r#"["digest"]"#], false),
            (BRIEFS_BY_IDS, vec![ids], false),
            (<CopyBrief as CaptureCopy>::RECORDED_BY_IDS, vec![ids], false),
            (LINKS_OF_ASSETS, vec![ids], false),
            (PENDING_IN_LOCATION, vec!["location"], false),
            (IS_ALIASED_COPY, vec!["digest", "location", "asset"], false),
        ] {
            let explain = format!("EXPLAIN QUERY PLAN {sql}");
            let mut query = sqlx::query(sqlx::AssertSqlSafe(explain));
            for bind in binds {
                query = query.bind(bind);
            }
            let plan: Vec<String> = query
                .fetch_all(&mut *conn)
                .await
                .unwrap()
                .iter()
                .map(|row| row.try_get::<String, _>("detail").unwrap())
                .collect();
            let scanned = plan.iter().any(|detail| {
                ["SCAN a", "SCAN b", "SCAN d", "SCAN assets", "SCAN copy_links"]
                    .iter()
                    .any(|scan| detail == scan || detail.starts_with(&format!("{scan} ")))
            });
            assert!(!scanned, "{sql}\n{plan:#?}");
            assert!(plan.iter().any(|detail| detail.contains("USING")), "{plan:#?}");
            if pair {
                let seek = "USING INDEX assets_session_size_start \
                            (session_id=? AND size_bytes=? AND capture_start=? AND location_id=?)";
                assert!(plan.iter().any(|detail| detail.contains(seek)), "{sql}\n{plan:#?}");
            }
        }
    }

    /// The Project operation lookups seek an index: a Project's latest Apply
    /// (Home rule 2), and the Wrap up trash items and archive moves a Project
    /// operation carries.
    #[tokio::test]
    async fn project_operation_lookups_use_indexes() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let mut conn = catalog.reader().await.unwrap();
        for (sql, index) in [
            (
                "SELECT operation_id FROM apply_operations WHERE project_id = ?1 \
                 ORDER BY generation DESC LIMIT 1",
                "apply_operations_project",
            ),
            (
                "SELECT seq FROM wrap_up_trash_items WHERE operation_id = ?1",
                "wrap_up_trash_items_operation",
            ),
            (
                "SELECT seq FROM archive_moves WHERE project_operation_id = ?1",
                "archive_moves_project_operation",
            ),
        ] {
            let plan: Vec<String> =
                sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                    .bind("id")
                    .fetch_all(&mut *conn)
                    .await
                    .unwrap()
                    .iter()
                    .map(|row| row.try_get::<String, _>("detail").unwrap())
                    .collect();
            assert!(
                plan.iter().any(|detail| detail.contains(&format!("INDEX {index} "))),
                "{sql}\n{plan:#?}"
            );
        }
    }

    /// New-capture discovery's read of a location's recorded paths seeks both
    /// tables: its assets by location, and only the unsettled archive moves
    /// out of it, through their partial index. Neither table is scanned, so
    /// the kept rows of settled archives cost nothing.
    #[tokio::test]
    async fn recorded_paths_seek_assets_and_in_flight_archive_moves() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let mut conn = catalog.reader().await.unwrap();
        let plan: Vec<String> =
            sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {RECORDED_PATHS}")))
                .bind("location")
                .fetch_all(&mut *conn)
                .await
                .unwrap()
                .iter()
                .map(|row| row.try_get::<String, _>("detail").unwrap())
                .collect();
        let seek = "INDEX archive_moves_in_flight (from_location_id=?)";
        assert!(plan.iter().any(|detail| detail.contains(seek)), "{plan:#?}");
        assert!(!plan.iter().any(|detail| detail.starts_with("SCAN")), "{plan:#?}");
    }

    /// An older catalog is refused with the documented error before any DDL of
    /// this version runs against it, and the file is left as it was.
    #[tokio::test]
    async fn an_older_catalog_is_refused_as_an_unsupported_schema_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite");
        let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
        let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
        // The v2 shape: version 2 recorded, assets without the derived digest column.
        sqlx::raw_sql(
            "CREATE TABLE catalog_meta (key TEXT PRIMARY KEY NOT NULL, value INTEGER NOT NULL) \
             STRICT; INSERT INTO catalog_meta VALUES ('schema_version', 2); \
             CREATE TABLE assets (id TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL) STRICT;",
        )
        .execute(&mut conn)
        .await
        .unwrap();
        conn.close().await.unwrap();
        let error = Catalog::open(&path).await.err().expect("an older catalog is refused");
        assert_eq!(error.code().as_str(), "invalid_input", "{error}");
        assert_eq!(error.to_string(), "invalid input: unsupported catalog schema version 2");
        let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
        let tables: Vec<String> =
            sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
                .fetch_all(&mut conn)
                .await
                .unwrap();
        assert_eq!(tables, ["assets", "catalog_meta"], "no DDL of this version was applied");
    }

    /// Without folder identity (non-Unix hosts) roots compare by canonical path only.
    #[test]
    fn roots_without_folder_identity_overlap_only_by_canonical_path() {
        let volume = plan_volume("vol");
        let root = |path: &str| CanonicalRoot {
            path: NativePath::from_path(Path::new(path)),
            ancestry: None,
        };
        assert!(!root("/D/Backup/2024").overlaps(&root("/D/Astro/2024"), &volume));
        assert!(root("/D/Astro").overlaps(&root("/D/Astro/2024"), &volume));
        assert!(root("/D/Astro/2024").overlaps(&root("/D/Astro"), &volume));
        let unix = CanonicalRoot {
            path: NativePath::from_path(Path::new("/D/x")),
            ancestry: Some(vec![(1, 2)]),
        };
        assert!(!unix.overlaps(&root("/D/y"), &volume), "identity needs it on both sides");
        let recorded = FileIdentity {
            volume: VolumeIdentity { file_ids_stable: true, ..volume },
            file_id: Some("2".into()),
        };
        assert!(!root("/D/x").descends_from(&recorded), "no ancestry, no identity claim");
        assert!(unix.descends_from(&recorded));
        let with_handle = FileIdentity { file_id: Some("2:1-0a0b".into()), ..recorded };
        assert!(unix.descends_from(&with_handle), "the inode number of a Linux file id");
    }

    /// A real folder registered on a volume with remount-stable folder ids.
    #[cfg(unix)]
    fn stable_registration(path: &Path) -> LocationRegistration {
        use std::os::unix::fs::MetadataExt;
        let inode = std::fs::symlink_metadata(path).unwrap().ino();
        let handle = fs_file_handle_linux::of_path(path).unwrap();
        LocationRegistration {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: NativePath::from_path(path),
            role: LocationRole::Captures,
            identity: FileIdentity {
                volume: VolumeIdentity { file_ids_stable: true, ..plan_volume("search-vol") },
                file_id: Some(FileIdentity::unix_file_id(inode, handle.as_deref())),
            },
            volume_kind: VolumeKind::Local,
        }
    }

    #[cfg(unix)]
    fn digest_of(path: &Path) -> String {
        hex::encode(Sha256::digest(std::fs::read(path).unwrap()))
    }

    /// The stale-root search runs off the writer lock: while it is held, a target save
    /// commits, and the registration commits once the search finishes.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_stale_root_search_never_blocks_catalog_writes() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Arc::new(Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap());
        let (test, flats) = (dir.path().join("Test"), dir.path().join("Flats"));
        std::fs::create_dir_all(&test).unwrap();
        std::fs::create_dir_all(&flats).unwrap();
        std::fs::write(flats.join("Flat_001.fits"), b"flat frame bytes").unwrap();
        let original = digest_of(&flats.join("Flat_001.fits"));
        catalog.register_location(&stable_registration(&test)).await.unwrap();
        std::fs::remove_dir_all(&test).unwrap();

        // The search signals that it started, then waits until it is released.
        let (started, searching) = tokio::sync::oneshot::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let mut started = Some(started);
        catalog
            .set_stale_search_hook(move || {
                if let Some(started) = started.take() {
                    let _ = started.send(());
                }
                let _ = released.recv();
            })
            .await;
        let registering = tokio::spawn({
            let catalog = Arc::clone(&catalog);
            let registration = stable_registration(&flats);
            async move { catalog.register_location(&registration).await }
        });
        tokio::time::timeout(Duration::from_secs(20), searching).await.unwrap().unwrap();

        let target = TargetCandidate { aliases: Vec::new(), ..large_target() };
        let saved =
            tokio::time::timeout(Duration::from_secs(5), catalog.save_target(&target, None)).await;
        assert!(saved.is_ok(), "a target save waited for the stale-root search");
        saved.unwrap().unwrap();
        release.send(()).unwrap();
        let registered = tokio::time::timeout(Duration::from_secs(20), registering)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(registered.path, NativePath::from_path(&flats));
        assert_eq!(catalog.list_locations().await.unwrap().len(), 2);
        assert_eq!(digest_of(&flats.join("Flat_001.fits")), original, "originals unchanged");
    }

    /// Install a hook that runs `change` on the `n`th stale-root search (from 0) and
    /// counts the searches.
    #[cfg(unix)]
    async fn change_during_searches(
        catalog: &Catalog,
        mut change: impl FnMut(usize) + Send + 'static,
    ) -> Arc<std::sync::atomic::AtomicUsize> {
        let searches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&searches);
        catalog.set_stale_search_hook(move || change(counted.fetch_add(1, Ordering::SeqCst))).await;
        searches
    }

    /// Roots that change while the candidate is searched are searched again before the
    /// change commits: a root moved into the candidate during the first search is found
    /// by the second, and stale roots that keep changing end in a retryable conflict.
    #[cfg(unix)]
    #[tokio::test]
    async fn roots_that_change_during_the_search_are_searched_again_before_commit() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let folder = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        let (test, darks, archive) = (folder("Test"), folder("Darks"), folder("Archive"));
        std::fs::write(darks.join("Dark_001.fits"), b"dark frame bytes").unwrap();
        let original = digest_of(&darks.join("Dark_001.fits"));
        catalog.register_location(&stable_registration(&test)).await.unwrap();
        catalog.register_location(&stable_registration(&darks)).await.unwrap();
        // The deleted folder stays open so ext4/XFS cannot hand its inode to a folder
        // made later (R1 below); that reuse is a documented residual not covered here.
        let _held = std::fs::File::open(&test).unwrap();
        std::fs::remove_dir_all(&test).unwrap();

        // Darks moves into the candidate while the first search runs.
        let moved = archive.join("Darks");
        let searches = change_during_searches(&catalog, {
            let (darks, moved) = (darks.clone(), moved.clone());
            move |search| {
                if search == 0 {
                    std::fs::rename(&darks, &moved).unwrap();
                }
            }
        })
        .await;
        let error = catalog.register_location(&stable_registration(&archive)).await.unwrap_err();
        assert_eq!(searches.load(Ordering::SeqCst), 2, "searched again for the moved root");
        assert_eq!(error.code().as_str(), "identity_conflict");
        let found = std::fs::canonicalize(&moved).unwrap().display().to_string();
        let message = error.to_string();
        assert!(message.contains("\"Darks\"") && message.contains(&found), "{message}");
        assert_eq!(catalog.list_locations().await.unwrap().len(), 2, "refusals write nothing");

        // Each search, one more registered root stops resolving: after the bounded
        // searches the change is refused as a conflict on the last of them.
        let mut others = Vec::new();
        for name in ["R1", "R2", "R3"] {
            others.push(
                catalog.register_location(&stable_registration(&folder(name))).await.unwrap(),
            );
        }
        let gone: Vec<PathBuf> =
            others.iter().map(|other| other.path.to_path_buf().unwrap()).collect();
        let searches = change_during_searches(&catalog, move |search| {
            if let Some(path) = gone.get(search) {
                std::fs::remove_dir(path).unwrap();
            }
        })
        .await;
        let flats = folder("Flats");
        let error = catalog.register_location(&stable_registration(&flats)).await.unwrap_err();
        assert_eq!(searches.load(Ordering::SeqCst), STALE_ROOT_SEARCH_ATTEMPTS);
        let response = error.response(None, None);
        assert_eq!((response.code.as_str(), response.identity), ("conflict", Some(others[2].id)));
        assert_eq!(catalog.list_locations().await.unwrap().len(), 5, "refusals write nothing");
        assert_eq!(digest_of(&moved.join("Dark_001.fits")), original, "originals unchanged");
    }

    /// A search stops at its folder or time bound and is then incomplete, never
    /// absent. A search stopped by the time bound says it can be retried.
    #[cfg(unix)]
    #[test]
    fn the_stale_root_search_is_bounded_by_folders_and_time() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["a/b", "c"] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        let wanted = [(0, 0)];
        let bounds =
            |folders, seconds| SearchBounds { folders, time: Duration::from_secs(seconds) };
        let search = |bounds| search_folders(dir.path(), &wanted, bounds);
        assert!(matches!(search(STALE_ROOT_SEARCH), FolderSearch::Absent));
        let FolderSearch::Incomplete(reason) = search(bounds(2, 10)) else {
            panic!("the folder bound was not applied");
        };
        assert!(reason.contains("more than 2 folders"), "{reason}");
        let FolderSearch::Incomplete(reason) = search(bounds(100, 0)) else {
            panic!("the time bound was not applied");
        };
        assert!(
            reason.contains("longer than 0 s") && reason.contains("can be retried"),
            "{reason}"
        );
    }
}
