// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `inbox.classify` use case (spec 005, T014/T016/T020).
//!
//! Reads cached classification when `content_signature` matches; falls back
//! to metadata adapters on miss or `force_rescan`. Normalizes IMAGETYP via
//! `ImageTypNormalizationTable`. Marks files `unclassified = true` when
//! IMAGETYP is absent or unmapped.
//!
//! This module is pure orchestration: DB reads/writes via
//! `persistence_inbox::repositories::inbox`; metadata reads via
//! `metadata_fits::FitsExtractor` / `metadata_xisf::XisfExtractor`.
//!
//! # Write-failure policy (issue #1101)
//!
//! Writes here split into two classes and are handled differently:
//!
//! - **Load-bearing** — the classification result itself (the stale-row wipe
//!   that the fresh rows assume, the evidence rows, the classification cache
//!   row, the item's scan columns and its `state = 'classified'`). A failure
//!   propagates: returning `Ok` would report a classification the database
//!   does not hold, and the `state` write in particular would leave a false
//!   statement in the DB (#711 badge disagreement).
//! - **Best-effort** — rows that are re-derivable from the next classify run
//!   (per-file metadata seeded for materialized sub-items, override
//!   restoration and staleness flags, breakdown cache rows, orphan sub-item
//!   cleanup, denormalized child counts). These keep going, but every failure
//!   is logged with the item id and path so a partial classify is diagnosable
//!   after the fact instead of surfacing as a data bug months later.
#![allow(clippy::doc_markdown)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use app_core_errors::db_internal_ctx;
use app_core_targets::metadata_cache::cached_extract;
use calibration_master_detect::{detect_master, DetectInput};
use camino::Utf8Path;
use metadata_core::{
    v1_normalization_table, EvidenceSource, FrameType, ImageTypNormalizationTable,
};

use super::grouping::{group_file, FrameMetadata, GroupingConfig};
use super::signature::folder_signature;
use crate::confirm;
use persistence_inbox::repositories::inbox::{
    self as repo, InsertEvidence, UpsertClassification, UpsertFileMetadata, UpsertInboxSubItem,
};
use persistence_inbox::repositories::q_inbox;
use sqlx::{SqliteConnection, SqlitePool};
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use contracts_core::error_code::ErrorCode;
use contracts_core::ContractError;
use contracts_core::ErrorSeverity;

// ── Response types ────────────────────────────────────────────────────────────

/// Per-frame-type breakdown entry.
#[derive(Clone, Debug, serde::Serialize)]
pub struct BreakdownEntry {
    pub kind: String,
    pub count: usize,
    pub destination_preview: Option<String>,
    pub sample_files: Vec<String>,
}

/// Response from the classify use case.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ClassifyResponse {
    pub inbox_item_id: String,
    /// API vocabulary (stable for frontend): "single_type" | "unclassified".
    /// Note: the DB stores "classified" / "unclassified" (migration 0049 CHECK);
    /// the API vocabulary is mapped from the DB value so the frontend contract
    /// stays unchanged until T071/T072 update the contracts.
    pub classification_type: String,
    /// Present when type == "single_type"
    pub frame_type: Option<String>,
    pub content_signature: String,
    pub breakdown: Vec<BreakdownEntry>,
    pub unclassified_files: Vec<String>,
    pub sample_files: Vec<String>,
    pub computed_at: String,
}

// ── Request ───────────────────────────────────────────────────────────────────

pub struct ClassifyRequest {
    pub inbox_item_id: String,
    /// Path to the root of the inbox root (needed to compute absolute file paths).
    pub root_absolute_path: PathBuf,
    pub force_rescan: bool,
}

// ── classify ──────────────────────────────────────────────────────────────────

/// Per-file intermediate state for the classify hot path: classification result
/// plus pre-collected file identity (stat done outside any DB transaction).
#[derive(Clone)]
struct FileWork {
    fc: FileClassification,
    /// Read in the same blocking batch as `fc`, so it describes this file.
    identity: FileIdentity,
}

/// One file as the blocking scan read it: its content signature and the
/// size/mtime identity used for override staleness (spec 041 R-4). Every
/// field is `None` when the file could not be read or stat'd.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    pub signature: Option<[u8; 32]>,
    pub size_bytes: Option<i64>,
    pub mtime: Option<String>,
}

/// Size and RFC 3339 mtime of `path`; `(None, None)` when it cannot be stat'd.
fn stat_identity(path: &Path) -> (Option<i64>, Option<String>) {
    match std::fs::metadata(path) {
        Ok(md) => {
            let size = i64::try_from(md.len()).ok();
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| time::OffsetDateTime::from(t).format(&Rfc3339).ok());
            (size, mtime)
        }
        Err(_) => (None, None),
    }
}

/// Read `path`'s signature and identity. Blocking: call it off the runtime
/// thread and outside any DB transaction.
pub(crate) fn read_file_identity(path: &Path) -> FileIdentity {
    let (size_bytes, mtime) = stat_identity(path);
    FileIdentity { signature: super::signature::file_signature(path), size_bytes, mtime }
}

/// The files a classify of this item reads: the master file itself, or the
/// FITS/XISF files directly inside the folder. Master items are one file, not
/// a directory (otherwise masters stay "Loading classification" forever).
/// Blocking.
fn enumerate_item_files(folder_abs: &Path, is_master_item: bool) -> Vec<PathBuf> {
    if is_master_item {
        if folder_abs.is_file() {
            vec![folder_abs.to_path_buf()]
        } else {
            Vec::new()
        }
    } else {
        enumerate_fits_files(folder_abs)
    }
}

/// Phase 2 of a classify: repeat the scan's enumeration and compare it with
/// what phase 1 read. True only when the same files are present, in the same
/// order, each with the size and mtime phase 1 recorded; an added or removed
/// file counts as a change. Blocking.
fn folder_unchanged(
    folder_abs: &Path,
    is_master_item: bool,
    files: &[(PathBuf, FileIdentity)],
) -> bool {
    let now = enumerate_item_files(folder_abs, is_master_item);
    now.len() == files.len()
        && now.iter().zip(files).all(|(path, (scanned, id))| {
            let (size, mtime) = stat_identity(path);
            path == scanned && size == id.size_bytes && mtime == id.mtime
        })
}

/// A failed blocking worker: a panic or a cancelled task. Always an error,
/// never a silent success.
fn worker_failed(what: &str, e: &tokio::task::JoinError) -> ContractError {
    ContractError::new(
        ErrorCode::InternalError,
        format!("{what} failed: {e}"),
        ErrorSeverity::Blocking,
        true,
    )
}

/// Test seams between the phases of a classify, keyed by item or source-group
/// id so parallel tests do not see each other's hooks.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum Point {
        /// After phase 1 (read), before phase 2 (recheck).
        BeforeRecheck,
        /// After phase 2 (recheck), before phase 3 (write).
        AfterRecheck,
        /// Inside a blocking read worker.
        ReadWorker,
        /// Inside the cache read transaction, after the classification row
        /// and before the evidence and breakdown rows.
        CacheRead,
    }

    type Hook = Box<dyn FnOnce() + Send>;
    static HOOKS: Mutex<Option<HashMap<(Point, String), Hook>>> = Mutex::new(None);

    pub fn set(point: Point, key: &str, hook: impl FnOnce() + Send + 'static) {
        let mut guard = HOOKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.get_or_insert_with(HashMap::new).insert((point, key.to_owned()), Box::new(hook));
    }

    pub fn fire(point: Point, key: &str) {
        let hook = {
            let mut guard = HOOKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.as_mut().and_then(|m| m.remove(&(point, key.to_owned())))
        };
        if let Some(hook) = hook {
            hook();
        }
    }
}

/// Result of the blocking filesystem phase of [`classify`].
struct FolderScan {
    file_paths: Vec<PathBuf>,
    /// Every enumerated file with its identity, extracted masters included.
    identities: Vec<(PathBuf, FileIdentity)>,
    content_signature: String,
    file_work: Vec<FileWork>,
}

/// Synchronous filesystem half of [`classify`]: enumerate the FITS/XISF files,
/// compute the folder signature, then extract + stat each file. Run it inside
/// `spawn_blocking`; it touches no database.
///
/// Master items are one file, not a directory, so they are enumerated as the
/// file itself (otherwise masters stay "Loading classification" forever).
fn scan_folder_blocking(
    folder_abs: &Path,
    root_absolute_path: &Path,
    is_master_item: bool,
) -> Result<FolderScan, ContractError> {
    let file_paths = enumerate_item_files(folder_abs, is_master_item);
    if file_paths.is_empty() {
        return Err(ContractError::new(
            ErrorCode::MetadataUnreadable,
            format!("No FITS/XISF files found for item: {}", folder_abs.display()),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // Read each file's signature and identity once; the folder signature, the
    // child rows and the staleness checks all use these values.
    let identities: Vec<(PathBuf, FileIdentity)> =
        file_paths.iter().map(|p| (p.clone(), read_file_identity(p))).collect();
    let content_signature = super::signature::folder_signature(
        identities.iter().filter_map(|(_, id)| id.signature).collect(),
    );

    let norm_table = v1_normalization_table();
    // Every file, detected masters included: whether a master is left out of
    // the children depends on the master rows the scan stored, which only the
    // write transaction reads ([`drop_stored_masters`]).
    let file_work: Vec<FileWork> = identities
        .iter()
        .map(|(abs_path, identity)| FileWork {
            fc: classify_one_file(abs_path, root_absolute_path, &norm_table),
            identity: identity.clone(),
        })
        .collect();
    Ok(FolderScan { file_paths, identities, content_signature, file_work })
}

/// `file_work` without the detected masters the scan stored as items of
/// their own (`stored_masters`, their stored text): #549/#1286, a master is
/// its own inbox item, never one of the folder's children.
///
/// A master-named file stays a child when the scan did not store it (its
/// header could not be read, or it was added since the scan), so no file is
/// hidden (astro_plan-cdth7). It also stays when `keep` holds for its text:
/// a saved correction on it from before masters left the children is kept on
/// its child rather than dropped with that child. The item of a master
/// itself keeps its file. No I/O.
fn drop_stored_masters(
    file_work: &[FileWork],
    stored_masters: &[String],
    keep: impl Fn(&str) -> bool,
) -> Vec<FileWork> {
    let stored: std::collections::HashSet<&str> =
        stored_masters.iter().map(String::as_str).collect();
    file_work
        .iter()
        .filter(|w| {
            let rel = w.fc.relative_path.as_str();
            !(w.fc.is_master && stored.contains(rel) && !keep(rel))
        })
        .cloned()
        .collect()
}

/// Phases 1 and 2, shared by [`classify`] and [`classify_source_group`]:
/// read the folder in one blocking batch, then repeat its enumeration and
/// refuse with `ClassificationStale` when a file was added, removed or
/// changed since the read. No database access.
async fn read_and_recheck(
    folder_abs: PathBuf,
    root_absolute_path: PathBuf,
    is_master_item: bool,
    key: &str,
) -> Result<FolderScan, ContractError> {
    #[cfg(test)]
    let hook_key = key.to_owned();
    let scan_folder = folder_abs.clone();
    let scan = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        test_hooks::fire(test_hooks::Point::ReadWorker, &hook_key);
        scan_folder_blocking(&scan_folder, &root_absolute_path, is_master_item)
    })
    .await
    .map_err(|e| worker_failed("classify scan task", &e))??;

    #[cfg(test)]
    test_hooks::fire(test_hooks::Point::BeforeRecheck, key);
    let recheck = scan.identities.clone();
    let unchanged = tokio::task::spawn_blocking(move || {
        folder_unchanged(&folder_abs, is_master_item, &recheck)
    })
    .await
    .map_err(|e| worker_failed("classify recheck task", &e))?;
    if !unchanged {
        return Err(stale_classification(key));
    }
    #[cfg(test)]
    test_hooks::fire(test_hooks::Point::AfterRecheck, key);
    Ok(scan)
}

/// What [`read_item_or_cache`] found.
enum CacheLookup {
    /// The cached classification still describes the item.
    Hit(Box<ClassifyResponse>),
    /// No usable cache: the item as read, for a fresh classify.
    Miss(Box<persistence_inbox::repositories::inbox::InboxItemRow>),
}

/// Read the item and, unless `force_rescan`, its cached classification,
/// evidence and breakdown in ONE read transaction, so a cache hit describes
/// one committed scan. Every read error propagates.
async fn read_item_or_cache(
    pool: &SqlitePool,
    req: &ClassifyRequest,
) -> Result<CacheLookup, ContractError> {
    let mut tx =
        pool.begin().await.map_err(|e| db_internal_ctx(e, "classify: begin cache read"))?;
    let conn: &mut SqliteConnection = &mut tx;
    let item = repo::get_inbox_item_conn(conn, &req.inbox_item_id).await.map_err(|e| match e {
        persistence_core::DbError::NotFound(_) => ContractError::new(
            ErrorCode::InboxItemNotFound,
            format!("InboxItem not found: {}", req.inbox_item_id),
            ErrorSeverity::Blocking,
            false,
        ),
        other => db_internal_ctx(other, "classify: read inbox item"),
    })?;
    if req.force_rescan {
        return Ok(CacheLookup::Miss(Box::new(item)));
    }
    let Some(cached) = repo::get_classification_conn(conn, &item.id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read cached classification"))?
    else {
        return Ok(CacheLookup::Miss(Box::new(item)));
    };
    #[cfg(test)]
    test_hooks::fire(test_hooks::Point::CacheRead, &item.id);
    if item.content_signature.as_deref() != Some(&cached.content_signature) {
        return Ok(CacheLookup::Miss(Box::new(item)));
    }
    let evidence = repo::list_evidence_conn(conn, &item.id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read cached evidence"))?;
    // Reuse the cache only while its evidence still names this item's files.
    if !evidence_names_item_files(&item, &evidence) {
        return Ok(CacheLookup::Miss(Box::new(item)));
    }
    let breakdown = repo::list_breakdown_conn(conn, &item.id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read cached breakdown"))?;
    Ok(CacheLookup::Hit(Box::new(build_response_from_cache(&item, &cached, &evidence, breakdown))))
}

/// Run or retrieve a classification for an inbox item.
///
/// # Errors
/// Returns a `ContractError` with appropriate error codes.
#[allow(clippy::too_many_lines)]
#[expect(
    clippy::cognitive_complexity,
    reason = "spec-transcribed classification rules over lane, kind, and evidence inputs"
)]
pub async fn classify(
    pool: &SqlitePool,
    req: ClassifyRequest,
) -> Result<ClassifyResponse, ContractError> {
    // 1-2. The item, and its cache unless force_rescan, in one read.
    let item = match read_item_or_cache(pool, &req).await? {
        CacheLookup::Hit(resp) => return Ok(*resp),
        CacheLookup::Miss(item) => *item,
    };

    // 3. Build absolute path for this item.  Sub-frame groups are folders; a
    //    detected calibration master (spec 040) is a single file.
    let folder_abs = req.root_absolute_path.join(&item.relative_path);

    // Settings the destination previews resolve against; no override data.
    let preview_ctx = load_preview_context(pool).await;

    // ── PHASES 1 + 2: read, then recheck ─────────────────────────────────────
    //
    // All synchronous filesystem work for the folder (enumerate, content
    // signature, per-file extract + stat) runs as ONE blocking batch off the
    // runtime thread, before any DB write (constitution §II). The same
    // enumeration then runs again; a folder that changed since the read makes
    // the run stale. Every later step works from this data.
    let is_master_item = item.is_master_item != 0;
    // The group's revision before the scan: a group written meanwhile makes
    // this classify stale in its write transaction.
    let revision_before = match item.source_group_id.as_deref() {
        Some(sg_id) => Some(group_revision(pool, sg_id).await?),
        None => None,
    };
    let scan = read_and_recheck(
        folder_abs,
        req.root_absolute_path.clone(),
        is_master_item,
        &req.inbox_item_id,
    )
    .await?;
    let FolderScan { file_paths, identities, content_signature, file_work } = scan;
    let identity_by_path: HashMap<&Path, &FileIdentity> =
        identities.iter().map(|(p, id)| (p.as_path(), id)).collect();
    let current = current_files(&file_paths, &req.root_absolute_path);

    // ── PHASE 3: write ───────────────────────────────────────────────────────
    //
    // ONE transaction reads the user's overrides as they are NOW, plans from
    // them, and applies the whole replacement, so a failure anywhere leaves
    // the previous evidence, overrides, children, breakdown and signature as
    // they were, and an override saved during the scan is the one kept. No
    // file is read and nothing is hashed here.
    let mut tx =
        pool.begin().await.map_err(|e| db_internal_ctx(e, "classify: begin transaction"))?;
    let conn: &mut SqliteConnection = &mut tx;

    // The item must still be the row this classify read: another classify or
    // a plan may have changed it meanwhile.
    let now_item = repo::get_inbox_item_conn(conn, &req.inbox_item_id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: re-read inbox item"))?;
    if now_item.content_signature != item.content_signature
        || now_item.state != item.state
        || now_item.last_scanned_at != item.last_scanned_at
        || now_item.source_group_id != item.source_group_id
    {
        return Err(stale_classification(&req.inbox_item_id));
    }
    // The group's children as the fence read them; no write comes before
    // their reuse below.
    // The master items the scan stored under the folder, read in the same
    // statement as the group fence when there is a group.
    let mut children = None;
    let mut masters = Vec::new();
    if let (Some(sg_id), Some(before)) = (item.source_group_id.as_deref(), &revision_before) {
        // A group with a plan-linked child is never rescanned, from any entry.
        let read = fence_group_items(conn, sg_id, before, &req.inbox_item_id).await?;
        // A group not split yet takes the frame types saved on its legacy
        // row, as the group command does.
        children = Some(read.manual_sources().to_vec());
        masters = read.masters;
        if !item.group_key.is_empty() && !is_master_item && item.state == "plan_open" {
            return Err(has_open_plan(&item.id));
        }
    } else if !is_master_item {
        masters = repo::list_folder_master_paths_conn(conn, &item.root_id, &item.relative_path)
            .await
            .map_err(|e| db_internal_ctx(e, "classify: read folder masters"))?;
    }

    // A materialized child is not an aggregate: it gets the folder pipeline's
    // own result for its group, never folder totals (see
    // `classify_child_conn`). A legacy row (no source group or an open plan),
    // a master and the folder placeholder (group key `''`) keep their own row.
    let sg_id_for_split = item.source_group_id.as_deref().filter(|_| item.state != "plan_open");
    if let Some(sg_id) = sg_id_for_split.filter(|_| !item.group_key.is_empty() && !is_master_item) {
        let group = GroupTarget {
            source_group_id: sg_id,
            root_id: &item.root_id,
            relative_path: &item.relative_path,
            lane: &item.lane,
            masters: &masters,
        };
        let resp = classify_child_conn(
            conn,
            &group,
            children.as_deref().unwrap_or_default(),
            &item,
            &file_work,
            &current,
            &identity_by_path,
            &preview_ctx,
        )
        .await?;
        tx.commit().await.map_err(|e| db_internal_ctx(e, "classify: commit transaction"))?;
        return resp;
    }

    // spec 041 R-4 / T025: the current per-path evidence overrides, with which
    // files changed identity (size/mtime). They are re-applied to the fresh
    // evidence below; a read error aborts the classify.
    let override_snapshot =
        read_evidence_overrides_conn(conn, &req.inbox_item_id, &current, &identity_by_path)
            .await
            .map_err(|e| db_internal_ctx(e, "classify: read evidence overrides"))?;

    // The group's overrides as they are now, read in this transaction.
    let group_overrides = match item.source_group_id.as_deref() {
        Some(sg_id) => Some(
            read_group_overrides_conn(
                conn,
                sg_id,
                &current,
                children.as_deref().filter(|_| sg_id_for_split.is_some()),
            )
            .await
            .map_err(|e| db_internal_ctx(e, "classify: read file overrides"))?,
        ),
        None => None,
    };
    // A master the scan stored is its own item; a saved correction on it
    // keeps it here rather than lose the correction.
    let file_work = if is_master_item {
        file_work
    } else {
        drop_stored_masters(&file_work, &masters, |rel| {
            override_snapshot
                .iter()
                .any(|o| o.relative_file_path == rel && o.manual_override.is_some())
                || group_overrides.as_ref().is_some_and(|g| g.keeps_file(rel))
        })
    };
    // Owned storage for the batch payloads built below.
    let ev_ids: Vec<String> = file_work.iter().map(|_| Uuid::new_v4().to_string()).collect();
    let file_records = effective_records(&file_work, group_overrides.as_ref(), &override_snapshot);

    // Identity per record, positionally aligned with `file_records` (both come
    // from `file_work`, so a skipped master never shifts a child's identity).
    let record_identities: Vec<FileIdentity> =
        file_work.iter().map(|w| w.identity.clone()).collect();

    // Folder tallies keyed by FrameType (Copy enum) to avoid one String alloc
    // per file.
    let mut frame_type_files: HashMap<FrameType, Vec<String>> = HashMap::new();
    let mut unclassified_files: Vec<String> = Vec::new();
    for (rel, ft_opt, _) in &file_records {
        match ft_opt {
            Some(ft) => {
                frame_type_files.entry(*ft).or_default().push(rel.clone());
            }
            None => unclassified_files.push(rel.clone()),
        }
    }

    // 7. Determine folder-level classification result.
    //
    // Two distinct string spaces are used:
    //   db_result    — stored in inbox_classifications.result; must match the
    //                  CHECK constraint introduced in migration 0049:
    //                  ('classified', 'unclassified').  'single_type' and
    //                  'mixed' no longer exist at the DB level. A folder with
    //                  a single frame type → 'classified'; a folder with
    //                  multiple frame types → 'unclassified' (the mixed case
    //                  will be re-split into single-type sub-items in T066).
    //   api_result   — returned in ClassifyResponse.classification_type, on the
    //                  pre-0049 vocabulary ('single_type' / 'unclassified').
    //
    // Spec 058 T035 retires 'mixed'. FR-031 required it "for as long as
    // placeholder rows exist" and named this feature as the change that ends
    // that condition: 'mixed' was reachable ONLY on a pre-materialization
    // placeholder whose files spanned two or more frame types, and T012 stopped
    // creating those rows. The multi-type arm stays for exhaustiveness and
    // reports 'unclassified' — the value its DB result already carried — rather
    // than becoming `unreachable!()`, because a panic is a poor way to discover
    // that an assumption was wrong in a release build.
    let distinct_types: Vec<&str> = frame_type_files.keys().map(|ft| ft.as_str()).collect();
    let (db_result, api_result, single_frame_type) = match distinct_types.len() {
        1 => ("classified", "single_type", Some(distinct_types[0].to_owned())),
        // Zero readable frame types and two-or-more both mean "not one thing",
        // and with `mixed` retired they are the same answer. Keeping them as
        // separate arms with identical bodies would imply a distinction the
        // vocabulary no longer draws.
        _ => ("unclassified", "unclassified", None),
    };

    let unclassified_count = i64::try_from(unclassified_files.len()).unwrap_or(i64::MAX);

    // T066: Materialize single-type sub-items (R-9/R-11).
    //
    // For each file we build a FrameMetadata from extracted raw_meta, then call
    // group_file with the per-type GroupingConfig::default_for to get its
    // deterministic group_key. Files are partitioned by group_key; the T070 gate
    // sets `needs_review` on the resulting item without touching its identity.
    // For each group we upsert one inbox_items row with identity
    // (root_id, relative_path, group_key) and a per-sub-group content_signature.
    //
    // Only runs when the item has a source_group_id (i.e. was discovered via
    // T065 scan → source group). Legacy items without a source group are
    // skipped here (they continue to function as single folder-level items
    // until they are rescanned after T065 is in place).
    //
    // spec 041 T077/FR-054: a legacy item with an open plan (`state ==
    // "plan_open"`, read from the item fetched in step 1, before step 9 below
    // overwrites it) is NOT re-split even though it already carries a
    // `source_group_id` — migration 0049 assigns every pre-existing row a
    // `sg-migrate-*` source group unconditionally (see the doc comment on
    // `InboxItemRow::source_group_id`), so this state check is what keeps the
    // plan's 1:1 link to a single legacy sub-item intact until the plan
    // resolves or is discarded (`plan_listener::transition_via_plan_id`).
    // Re-derivation into proper single-type sub-items happens naturally the
    // next time classify runs on the item once it is no longer `plan_open`.
    // spec 041 T077/FR-054: a legacy item with an open plan is not re-split
    // (see the T066 notes above `materialize_sub_items_tx`). Child signatures
    // and groups are computed here, before any write.
    let sub_plan = sg_id_for_split
        .map(|_| plan_sub_items(&record_identities, &file_records).with_previews(&preview_ctx));

    // spec 041 US3/T018: destination previews from the headers phase 1 read.
    let raw_by_rel: HashMap<&str, Option<&metadata_core::RawFileMetadata>> =
        file_work.iter().map(|w| (w.fc.relative_path.as_str(), w.fc.raw_meta.as_deref())).collect();
    let breakdown = plan_breakdown(&preview_ctx, &frame_type_files, &raw_by_rel);

    let ev_batch: Vec<InsertEvidence<'_>> = file_work
        .iter()
        .zip(ev_ids.iter())
        .map(|(w, id)| InsertEvidence {
            id: id.as_str(),
            inbox_item_id: &req.inbox_item_id,
            relative_file_path: &w.fc.relative_path,
            frame_type: w.fc.frame_type.map(FrameType::as_str),
            evidence_source: w.fc.evidence_source.as_str(),
            raw_value: w.fc.raw_value.as_deref(),
            unclassified: w.fc.is_unclassified,
            manual_override: None,
            is_master: w.fc.is_master,
            master_detector: w.fc.master_detector,
        })
        .collect();
    let meta_batch: Vec<UpsertFileMetadata<'_>> = file_work
        .iter()
        .map(|w| {
            build_file_metadata_upsert(
                &req.inbox_item_id,
                w.fc.raw_meta.as_deref(),
                &w.fc.relative_path,
                w.identity.size_bytes,
                w.identity.mtime.as_deref(),
            )
        })
        .collect();

    // Delete stale evidence, breakdown, and per-file metadata.
    repo::delete_evidence_for_item_conn(conn, &req.inbox_item_id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: delete stale evidence"))?;
    repo::delete_breakdown_for_item_conn(conn, &req.inbox_item_id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: delete stale breakdown"))?;
    // spec 041 US2/T016: clear stale per-file metadata so removed files do not
    // leave orphaned rows behind after a re-scan.
    repo::delete_file_metadata_for_item_conn(conn, &req.inbox_item_id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: delete stale file metadata"))?;
    repo::insert_evidence_batch(conn, &ev_batch)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: insert classification evidence"))?;
    repo::upsert_inbox_file_metadata_batch(conn, &meta_batch)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: persist per-file metadata"))?;

    // spec 041 R-4 / T025: re-apply the current evidence overrides to the
    // fresh evidence rows, then mark stale the subset whose identity changed.
    // The durable `inbox_file_overrides` rows are never rewritten here.
    restore_overrides_conn(conn, &req.inbox_item_id, &override_snapshot)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: restore overrides"))?;

    // The group's own writes: old-text overrides moved, stale ones marked and,
    // unless a plan is open, the children replaced from `sub_plan`.
    if let (Some(sg_id), Some(overrides)) = (item.source_group_id.as_deref(), &group_overrides) {
        let group = GroupTarget {
            source_group_id: sg_id,
            root_id: &item.root_id,
            relative_path: &item.relative_path,
            lane: &item.lane,
            masters: &masters,
        };
        write_group_conn(conn, &group, overrides, &current, &identity_by_path, sub_plan.as_ref())
            .await?;
    }

    // 8. Persist classification (use db_result which satisfies migration 0049 CHECK).
    let classification = UpsertClassification {
        inbox_item_id: &req.inbox_item_id,
        result: db_result,
        frame_type: single_frame_type.as_deref(),
        content_signature: &content_signature,
        unclassified_file_count: unclassified_count,
    };
    repo::upsert_classification_conn(conn, &classification)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: upsert classification"))?;

    // 9. Update item state and signature.
    // #549: `file_records.len()` (not `file_paths.len()`) — extracted-master
    // files were filtered out of `file_records` above, so this is the
    // un-extracted remainder the placeholder is meant to represent, matching
    // the count `persist_folder_placeholder` (inbox.rs) writes at scan time.
    repo::update_inbox_item_scan_conn(
        conn,
        &req.inbox_item_id,
        &content_signature,
        i64::try_from(file_records.len()).unwrap_or(i64::MAX),
    )
    .await
    .map_err(|e| db_internal_ctx(e, "classify: update item scan columns"))?;

    // spec 058 FR-007/SC-003: only a row that carries its own frame type may
    // report `classified`. A folder aggregate never gets one, so flipping it
    // unconditionally was the #711 "Classified badge on a row that knows no
    // frame type" defect.
    //
    // Keyed on `item.frame_type` — the row's OWN type — deliberately, not on
    // the freshly computed `single_frame_type`: `classify` writes that type
    // onto the materialized sub-items, never onto this row (caught by
    // `no_item_reports_classified_without_a_frame_type_sc003`).
    let next_state =
        if item.frame_type.is_some() { "classified" } else { "pending_classification" };
    repo::update_inbox_item_state_conn(conn, &req.inbox_item_id, next_state)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: mark item classified"))?;

    // 10. Breakdown rows with the destination previews planned above.
    for entry in &breakdown {
        let sample_json =
            serde_json::to_string(&entry.sample_files).unwrap_or_else(|_| "[]".to_owned());
        repo::upsert_breakdown_row_conn(
            conn,
            &Uuid::new_v4().to_string(),
            &req.inbox_item_id,
            &entry.kind,
            i64::try_from(entry.count).unwrap_or(i64::MAX),
            entry.destination_preview.as_deref(),
            &sample_json,
        )
        .await
        .map_err(|e| db_internal_ctx(e, "classify: persist breakdown"))?;
    }

    tx.commit().await.map_err(|e| db_internal_ctx(e, "classify: commit transaction"))?;

    // 11. Sample files for top-level response
    let all_classified: Vec<String> =
        frame_type_files.values().flatten().take(10).cloned().collect();

    let computed_at = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned());

    Ok(ClassifyResponse {
        inbox_item_id: req.inbox_item_id,
        // api_result retains the pre-0049 vocabulary for frontend stability.
        classification_type: api_result.to_owned(),
        frame_type: single_frame_type,
        content_signature,
        breakdown,
        unclassified_files,
        sample_files: all_classified,
        computed_at,
    })
}

// ── classify_source_group ────────────────────────────────────────────────────

/// Response from the group-scoped classify entry point (spec 058 T012).
#[derive(Clone, Debug, serde::Serialize)]
pub struct ClassifySourceGroupResponse {
    pub source_group_id: String,
    pub materialized_sub_item_count: usize,
}

/// Classify a bare `inbox_source_groups` row directly — keyed on the group,
/// not an `inbox_items` row (spec 058 T012).
///
/// Spec 058 removes the scan-time folder placeholder item (T020), which until
/// now was the ONLY route to `materialize_sub_items`: `classify()` requires
/// an `inbox_item_id`, and `reclassify_v2` rebuilds its `file_records` from
/// `inbox_classification_evidence`/`inbox_file_metadata` rows that are
/// themselves only ever written against an item id. A bare source group has
/// none of that — no evidence, no overrides, no cache row — so this entry
/// point deliberately SKIPS every item-keyed step `classify()` performs:
/// `snapshot_overrides` (nothing to snapshot), the `delete_*_for_item` wipes
/// (nothing to delete), the `get_classification` cache-hit check, and the
/// classification cache write (all keyed on an item id that does not exist).
/// It goes straight from the source group's own file list to
/// `materialize_sub_items`, which is already fully group-keyed.
///
/// An empty folder returns `MetadataUnreadable`, mirroring `classify()`'s own
/// behaviour for the same condition — no caller needs a typed "empty" result
/// yet (YAGNI).
///
/// # Errors
/// Returns `ContractError` when the source group row is missing or the
/// folder has no FITS/XISF files, and when a read worker or a write fails.
pub async fn classify_source_group(
    pool: &SqlitePool,
    source_group_id: &str,
    root_absolute_path: &Path,
) -> Result<ClassifySourceGroupResponse, ContractError> {
    let sg = q_inbox::get_source_group_by_id(pool, source_group_id)
        .await
        .map_err(|e| ContractError::internal(e.to_string()))?
        .ok_or_else(|| {
            ContractError::new(
                ErrorCode::InboxItemNotFound,
                format!("Source group not found: {source_group_id}"),
                ErrorSeverity::Blocking,
                false,
            )
        })?;

    // The group's revision before the scan, checked again in the write
    // transaction: a group another classify wrote meanwhile is stale.
    let revision_before = group_revision(pool, &sg.id).await?;
    let preview_ctx = load_preview_context(pool).await;

    // The same read and recheck as `classify`: one blocking batch, then the
    // enumeration again; a changed listing is `ClassificationStale`.
    let scan = read_and_recheck(
        root_absolute_path.join(&sg.relative_path),
        root_absolute_path.to_path_buf(),
        false,
        &sg.id,
    )
    .await?;
    // `inbox_source_groups.lane` is the move-vs-catalogue lane, NOT the
    // fits/video lane `inbox_items` requires (CHECK(lane IN ('fits',
    // 'video'))) — see `reclassify_v2`'s identical derivation and its #854
    // fix comment. Deriving from `format` mirrors scan's own assignment
    // (video-only folders → 'video', everything else → 'fits'); passing
    // `sg.lane` straight through would fail that CHECK for any 'move'/
    // 'catalogue'-lane group and silently drop every materialized sub-item.
    let lane = match sg.format.as_deref() {
        Some("video") => "video",
        _ => "fits",
    };

    // The same folder pipeline as `classify` on a child: the overrides are
    // read in the write transaction and decide the groups before the plan.
    let identity_by_path: HashMap<&Path, &FileIdentity> =
        scan.identities.iter().map(|(p, id)| (p.as_path(), id)).collect();
    let current = current_files(&scan.file_paths, root_absolute_path);
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_internal_ctx(e, "classify source group: begin transaction"))?;
    // A group not split yet takes the frame types saved on its legacy row.
    let before = fence_group_items(&mut tx, &sg.id, &revision_before, &sg.id).await?;
    let group = GroupTarget {
        source_group_id: &sg.id,
        root_id: &sg.root_id,
        relative_path: &sg.relative_path,
        lane,
        masters: &before.masters,
    };
    let children = classify_group_conn(
        &mut tx,
        &group,
        before.manual_sources(),
        &scan.file_work,
        &current,
        &identity_by_path,
        &preview_ctx,
    )
    .await?;
    tx.commit().await.map_err(|e| db_internal_ctx(e, "classify source group: commit"))?;
    let materialized_sub_item_count = children.len();

    Ok(ClassifySourceGroupResponse { source_group_id: sg.id, materialized_sub_item_count })
}

#[allow(clippy::redundant_pub_crate)]
mod fence;
#[allow(clippy::wildcard_imports)]
pub(crate) use fence::*;
#[allow(clippy::redundant_pub_crate)]
mod group_ops;
#[allow(clippy::wildcard_imports)]
pub(crate) use group_ops::*;
#[allow(clippy::redundant_pub_crate)]
mod mandatory;
#[allow(clippy::wildcard_imports)]
pub use mandatory::*;
#[allow(clippy::redundant_pub_crate)]
mod sub_items;
#[allow(clippy::wildcard_imports)]
pub(crate) use sub_items::*;
mod preview;
#[allow(clippy::wildcard_imports)]
use preview::*;

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests;
