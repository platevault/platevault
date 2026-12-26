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
    TargetCone, TargetRecord, VolumeIdentity, VolumeKind, NETWORK_ADDRESS_REFUSED,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePool, SqliteRow,
    SqliteSynchronous,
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
/// `catalog_meta` row. `PlateVault` is pre-release, so the catalog has exactly
/// one version, 1, and a schema change edits `schema.sql` and the module
/// scripts in place: there are no migrations and no upgrade steps. A catalog
/// recording any other version is refused before any module's DDL runs, and
/// its developer deletes the file. This rule ends at the first release, which
/// freezes version 1 (`docs/development/database-baseline-and-migrations.md`).
pub const SCHEMA_VERSION: i64 = 1;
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

mod codec;
mod connection;
mod guards;
mod reader_pool;
use codec::{
    db_revision, db_size, element_key, from_json, from_text, json_ids, now, parse_uuid, revision,
    to_json, to_text,
};
pub use codec::{keep_unknown, patch_stored, ELEMENT_KEYS};
use connection::{connect_writer, durable, install_schema, read_settings, recover_interrupted};
use guards::{
    conflict, require_absolute, require_active, require_revision, require_root_identity,
    root_proven, same_root, same_volume, scoped, valid_name, valid_reason,
};
mod capture_view;
mod read_pages;
mod session_rows;
use capture_view::{
    capture_quality, load_asset, load_assets, load_copies, location_assets, CaptureCopy,
    CaptureView, CopyBrief,
};
#[cfg(test)]
use read_pages::operation_ids;
use read_pages::{
    load_issue_paths, read_operation, read_operations, read_session_detail, read_session_ids,
    read_session_page, read_target_page, scan_activity_rows,
};
use session_rows::{
    attach_members, current_member_assets, current_members, current_session_of,
    current_sessions_with_key, insert_lineage, insert_session, lineage_successors,
    load_session_row, load_sessions, require_available_session, scoped_members,
    session_availability, session_lineage, successors_of, summarize_rows,
};
mod naming;
mod native_path;
use native_path::{
    components, is_root, path_from_key, path_key, root_scope, roots_overlap, within,
};
mod planning;
mod rehash;
mod remap;
mod scan;
mod source_read;
use rehash::{
    arm_verification, end_rehash_run, held_for_read, rehash_kept, rehash_run, rehash_started_at,
    restore_needs_read, unchanged_observation,
};
use remap::rebind_association_bases;
use scan::{
    add_issue, downgrade, finalize_operation, find_asset, finish_unverified, finish_verified,
    insert_operation, mark_scope_incomplete, observe_batch, push_unique, require_running,
    running_operation, uncount_departed, verify_root, walked_progress, AssetMatch, FinishInput,
    Pending,
};
pub use source_read::ContainedRead;
use source_read::{
    blocking, current_digest, device_of, file_id_matches, hash_contained, hash_observed,
    hash_recorded, lstat, open_contained, real_directory, require_unchanged_contained, stamp_of,
    stat_matches, verify_roots, OpenedChain, SourceRoot, Stamp,
};
mod copy_links;
mod corrections;
mod coverage;
use copy_links::{
    aliased_copy, candidates_in_sessions, logical_captures, matches_of_location, record_copy_link,
    unambiguous_candidates, LINK_IDENTICAL_COPIES, PENDING_IN_LOCATION,
};
#[cfg(test)]
use copy_links::{CANDIDATES_IN_SESSIONS, IS_ALIASED_COPY, LINKS_OF_ASSETS, MATCHES_OF_LOCATION};
#[cfg(test)]
use coverage::read_target_coverage;
#[cfg(test)]
use platevault_model::TargetCoverage;
mod location_rows;
mod locations;
#[cfg(test)]
use locations::read_locations_with_failures;
mod operation_rows;
mod row_decoders;
use location_rows::{
    insert_location, load_location, location_provisional, mark_location_observed,
    recorded_incomplete, set_location_unavailable,
};
mod stale_roots;
mod verification;
use operation_rows::{load_operation, load_operation_issues, load_operation_row};
use row_decoders::{
    asset_from_row, association_from_row, location_failure_from_row, location_from_row,
    read_availability, scan_asset_from_row, LEGACY_RESULTS_ROLE,
};
#[cfg(test)]
use stale_roots::CanonicalRoot;
use stale_roots::{plan_overlap, recheck_overlap, search_again, StaleRoots};
#[cfg(all(test, unix))]
use stale_roots::{
    search_folders, FolderSearch, SearchBounds, STALE_ROOT_SEARCH, STALE_ROOT_SEARCH_ATTEMPTS,
};
mod association_rows;
use association_rows::{
    associations_of, check_expected_sessions, confirm_one, kind_text, load_association,
    load_associations, member_basis, next_revision, record_suggestion, require_subject,
    upsert_association,
};
mod correction_flow;
use correction_flow::{
    changed_project, check_expected_assets, correct_in_txn, decide_quality, effective_metadata,
    fingerprint_matches, invalidate_inferences, load_preview, project_revisions, require_decidable,
    require_unique_assets, same_expectations, validate_correction_request,
};
mod regroup;
pub use regroup::Grouping;
use regroup::{
    regroup, regroup_sessions, user_owned, GroupContext, Regrouped, ASSESSMENT_CONFLICT_RULE,
};
mod retire;
mod retire_location;
mod scan_run;
use retire::{
    canonical_references, insert_retire_review, load_retire_review, retire_assets,
    retire_block_message, retire_blocks, retire_projects, retire_sessions, retire_statement,
};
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
pub use projects::{pixel_scale_arcsec, ProgressBasis};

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
mod quality_decisions;
mod session_filters;
mod session_quality;
mod sessions_browse;
mod targets_associations;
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
mod session_types;
pub use session_reviews::SessionReviewBasis;
pub use session_types::{
    CorrectionOutcome, CorrectionPreview, SessionDetail, SessionFilter, SessionMember,
    SessionQuery, SessionSummary, SuggestedAssociation,
};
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
pub use plan_criteria::LIBRARY_CRITERIA_ID;
mod moon_settings;
pub use moon_settings::LIBRARY_MOON_SETTINGS_ID;
mod targets_equipment;
use targets_equipment::{
    load_all_equipment, load_equipment, load_target, targets_in_cone, upsert_equipment,
    upsert_target, validate_equipment, validate_target,
};
mod undo;
pub use undo::{Preimage, Undo};
mod workflow_settings;
pub use workflow_settings::{absent_document, ABSENT_KEY, WORKFLOW_SETTINGS_ID};
// First-run setup: not started, finished or deferred (setup.sql).
mod setup;
// Wrap up's catalog side: step records, Clean up removals, Trash and archive
// journals, Close with its snapshot, and kept-View repoints
// (project_wrap_up.sql).
mod copy_queries;
mod coverage_counts;
mod scan_work;
use copy_queries::{ASSETS_BY_IDS, BRIEFS_BY_DIGEST, BRIEFS_BY_IDS, COPIES_BY_DIGEST};
use coverage_counts::{contributions_for, instant, latest, oldest, CountedCapture};
use scan_work::record_progress;
mod session_listing;
use session_listing::{listed_sessions, session_page, session_quality_states, Members};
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
        let readers = reader_pool::connect(base).await?;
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

async fn next_counter(conn: &mut SqliteConnection, key: &'static str) -> Result<Revision> {
    let value: i64 = sqlx::query_scalar(
        "UPDATE catalog_meta SET value = value + 1 WHERE key = ?1 RETURNING value",
    )
    .bind(key)
    .fetch_one(&mut *conn)
    .await?;
    revision(value)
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

#[cfg(test)]
mod tests;
