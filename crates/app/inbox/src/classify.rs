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

/// The revision of a source group's children: one text that changes with
/// every child write (id, key, signature, count, state and scan time).
async fn group_revision_conn(
    conn: &mut SqliteConnection,
    source_group_id: &str,
) -> persistence_core::DbResult<String> {
    let rows = repo::list_inbox_sub_items_conn(conn, source_group_id).await?;
    Ok(revision_of(rows.iter()))
}

/// The revision text of `children`: one text that changes with every child
/// write (id, key, signature, count, state and scan time), in id order.
fn revision_of<'a>(
    children: impl Iterator<Item = &'a persistence_inbox::repositories::inbox::InboxItemRow>,
) -> String {
    let mut rows: Vec<_> = children.collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    rows.iter()
        .map(|r| {
            format!(
                "{}|{}|{}|{}|{}|{}",
                r.id,
                r.group_key,
                r.content_signature.as_deref().unwrap_or(""),
                r.file_count,
                r.state,
                r.last_scanned_at
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// [`group_revision_conn`] on a connection of its own, read before a scan.
pub(crate) async fn group_revision(
    pool: &SqlitePool,
    source_group_id: &str,
) -> Result<String, ContractError> {
    let mut conn =
        pool.acquire().await.map_err(|e| db_internal_ctx(e, "classify: acquire connection"))?;
    group_revision_conn(&mut conn, source_group_id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read group revision"))
}

/// The write transaction's fence for a rescan of `source_group_id`, from
/// one read of the group's items and their plan links. Refuse with
/// `ClassificationStale` when the children changed since `before` was read
/// (another classify wrote the group during this scan), then with
/// `InboxHasOpenPlan` when a plan links any item of the group: a rescan could
/// regroup a file into or out of that item, so the whole group waits until
/// the plan is done. Call it in the write transaction, before any write.
///
/// Returns the children (group key not `''`) as read, ordered by group key,
/// so the caller does not read them again before its first write.
pub(crate) async fn fence_group(
    conn: &mut SqliteConnection,
    source_group_id: &str,
    before: &str,
    key: &str,
) -> Result<Vec<persistence_inbox::repositories::inbox::InboxItemRow>, ContractError> {
    Ok(fence_group_items(conn, source_group_id, before, key).await?.children)
}

/// The items of a source group as [`fence_group_items`] read them.
struct GroupItems {
    /// The keyed children, ordered by group key.
    children: Vec<persistence_inbox::repositories::inbox::InboxItemRow>,
    /// The folder's own legacy rows (group key `''`, not a master).
    legacy: Vec<persistence_inbox::repositories::inbox::InboxItemRow>,
    /// The stored text of every master item under the group's folder, for
    /// [`drop_stored_masters`].
    masters: Vec<String>,
}

impl GroupItems {
    /// The rows whose saved frame types decide the next split: the
    /// children, or the legacy rows of a group not split yet.
    fn manual_sources(&self) -> &[persistence_inbox::repositories::inbox::InboxItemRow] {
        if self.children.is_empty() {
            &self.legacy
        } else {
            &self.children
        }
    }
}

/// [`fence_group`], also returning the group's legacy rows.
async fn fence_group_items(
    conn: &mut SqliteConnection,
    source_group_id: &str,
    before: &str,
    key: &str,
) -> Result<GroupItems, ContractError> {
    let read = repo::list_group_items_with_plan_links_conn(conn, source_group_id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: re-read group revision"))?;
    let mut masters = read.folder_masters;
    let items = read.items;
    let linked = items.iter().filter(|(_, l)| *l).map(|(r, _)| r.id.clone()).min();
    let (children, legacy): (Vec<_>, Vec<_>) =
        items.into_iter().map(|(r, _)| r).partition(|r| !r.group_key.is_empty());
    if revision_of(children.iter()) != before {
        return Err(stale_classification(key));
    }
    if let Some(id) = linked {
        return Err(has_open_plan(&id));
    }
    let (master_rows, legacy): (Vec<_>, Vec<_>) =
        legacy.into_iter().partition(|r| r.is_master_item != 0);
    masters.extend(master_rows.into_iter().map(|r| r.relative_path));
    Ok(GroupItems { children, legacy, masters })
}

/// The refusal for a rescan that would change a child an open plan uses.
fn has_open_plan(id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::InboxHasOpenPlan,
        format!("Inbox item {id} has an open plan; its source group cannot be rescanned"),
        ErrorSeverity::Blocking,
        false,
    )
}

/// The refusal for a classify whose folder or item changed while it ran.
fn stale_classification(id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::ClassificationStale,
        format!("Files changed while classifying {id}; classify it again"),
        ErrorSeverity::Blocking,
        true,
    )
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

// ── Helpers ───────────────────────────────────────────────────────────────────

fn parse_f64(s: Option<&String>) -> Option<f64> {
    s.and_then(|v| v.trim().parse::<f64>().ok())
}
fn parse_i64(s: Option<&String>) -> Option<i64> {
    s.and_then(|v| {
        let t = v.trim();
        t.parse::<i64>().ok().or_else(|| t.strip_suffix(".0").and_then(|i| i.parse::<i64>().ok()))
    })
}
fn parse_i32(s: Option<&String>) -> Option<i32> {
    s.and_then(|v| {
        let t = v.trim();
        t.parse::<i32>().ok().or_else(|| t.strip_suffix(".0").and_then(|i| i.parse::<i32>().ok()))
    })
}

/// A file as the grouping reads it: wire text, frame type and header.
type FileRecord =
    (String, Option<FrameType>, Option<std::sync::Arc<metadata_core::RawFileMetadata>>);

/// The source group a classify writes: its children and its overrides.
struct GroupTarget<'a> {
    source_group_id: &'a str,
    root_id: &'a str,
    relative_path: &'a str,
    /// The `inbox_items` lane the children carry (`fits` / `video`).
    lane: &'a str,
    /// The stored text of the master items under the folder, which never
    /// become children ([`drop_stored_masters`]).
    masters: &'a [String],
}

/// The overrides of one source group, read in a classify's write transaction.
struct GroupOverrides {
    rows: Vec<persistence_inbox::repositories::inbox::FileOverrideRow>,
    /// `rows[i]`'s current file text, or its stored text when it names no
    /// file the scan read.
    paths: Vec<String>,
    /// The children's manual frame types, keyed by current file text. Read
    /// only when the classify replaces the children.
    child_manual: HashMap<String, repo::ManualOverrideRow>,
}

impl GroupOverrides {
    /// Whether `rel` has a saved correction here: a child's manual type or
    /// any group-keyed value. A master file with one stays on its child
    /// ([`drop_stored_masters`]): the values belong to this folder's group,
    /// so its own master item would not read them.
    fn keeps_file(&self, rel: &str) -> bool {
        self.child_manual.get(rel).is_some_and(|r| r.manual_override.is_some())
            || self.paths.iter().any(|p| p == rel)
    }
}

/// Read the group's durable overrides and, when given its `children` (as
/// [`fence_group`] read them), their manual frame types, keyed by the files
/// the scan read ([`file_for_stored_text`]).
///
/// # Errors
/// Any read error: the caller aborts rather than plan without an override.
async fn read_group_overrides_conn(
    conn: &mut SqliteConnection,
    source_group_id: &str,
    current: &[(String, &Path)],
    children: Option<&[persistence_inbox::repositories::inbox::InboxItemRow]>,
) -> persistence_core::DbResult<GroupOverrides> {
    let rows = repo::list_file_overrides_for_group_conn(conn, source_group_id).await?;
    let paths = rows
        .iter()
        .map(|o| {
            file_for_stored_text(&o.relative_file_path, current)
                .map_or_else(|| o.relative_file_path.clone(), |(text, _)| text.clone())
        })
        .collect();
    let child_manual = match children {
        Some(children) => {
            let files: Vec<&str> = current.iter().map(|(text, _)| text.as_str()).collect();
            read_child_manual_overrides_conn(conn, children, &files).await?
        }
        None => HashMap::new(),
    };
    Ok(GroupOverrides { rows, paths, child_manual })
}

/// The `inbox_file_overrides` keys that change a file's grouping values.
const VALUE_KEYS: [&str; 7] =
    ["exposureS", "filter", "gain", "target", "binning", "temperatureC", "offset"];

/// The grouping records of `file_work` with the user's overrides layered on,
/// BEFORE any tally or split reads them (#854 CI race + the
/// rescan-reverts-overrides bug): without this, every classify reverted a
/// reclassified file to its raw-header state.
///
/// Frame type: a child's manual type, then the item's own evidence override
/// (`item_manual`), then the durable group-keyed `frameType`, then the
/// header. Values: the group-keyed override, then the header. No I/O.
fn effective_records(
    file_work: &[FileWork],
    group: Option<&GroupOverrides>,
    item_manual: &[OverrideSnapshot],
) -> Vec<FileRecord> {
    let overrides_index: HashMap<(&str, &str), &str> = group
        .map(|g| {
            g.rows
                .iter()
                .zip(&g.paths)
                .map(|(o, path)| ((path.as_str(), o.property_key.as_str()), o.value.as_str()))
                .collect()
        })
        .unwrap_or_default();
    let item_manual: HashMap<&str, &str> = item_manual
        .iter()
        .filter_map(|e| e.manual_override.as_deref().map(|m| (e.relative_file_path.as_str(), m)))
        .collect();

    let mut records: Vec<FileRecord> = file_work
        .iter()
        .map(|w| (w.fc.relative_path.clone(), w.fc.frame_type, w.fc.raw_meta.clone()))
        .collect();
    for (rel, ft_opt, raw_opt) in &mut records {
        let fp = rel.as_str();
        let eff_ft_str = group
            .and_then(|g| g.child_manual.get(fp))
            .and_then(|row| row.manual_override.as_deref())
            .or_else(|| item_manual.get(fp).copied())
            .or_else(|| overrides_index.get(&(fp, "frameType")).copied());
        if let Some(ft) = eff_ft_str.and_then(FrameType::from_str_ci) {
            *ft_opt = Some(ft);
        }

        // Value overrides feed the T070 mandatory gate and the grouping dims.
        if !VALUE_KEYS.iter().any(|k| overrides_index.contains_key(&(fp, *k))) {
            continue;
        }
        // Arc::make_mut clones only when the refcount > 1 (the extract cache
        // still holds a handle).
        let raw =
            std::sync::Arc::make_mut(raw_opt.get_or_insert_with(|| {
                std::sync::Arc::new(metadata_core::RawFileMetadata::default())
            }));
        if let Some(v) = overrides_index.get(&(fp, "exposureS")) {
            raw.exposure = Some((*v).to_owned());
        }
        if let Some(v) = overrides_index.get(&(fp, "filter")) {
            raw.filter = Some((*v).to_owned());
        }
        if let Some(v) = overrides_index.get(&(fp, "gain")) {
            raw.gain = Some((*v).to_owned());
        }
        if let Some(v) = overrides_index.get(&(fp, "target")) {
            raw.object = Some((*v).to_owned());
        }
        if let Some(v) = overrides_index.get(&(fp, "binning")) {
            if let Some((bx, by)) = v.split_once('x') {
                raw.x_binning = Some(bx.trim().to_owned());
                raw.y_binning = Some(by.trim().to_owned());
            }
        }
        if let Some(v) = overrides_index.get(&(fp, "temperatureC")) {
            raw.set_temp_c = v.trim().parse::<f64>().ok().or(raw.set_temp_c);
        }
        if let Some(v) = overrides_index.get(&(fp, "offset")) {
            raw.offset = v.trim().parse::<i64>().ok().or(raw.offset);
        }
    }
    records
}

/// The source group's writes of a classify, in its transaction: move the
/// overrides stored under a file's old backslash text to the file's own text
/// (bd astro-plan-3pvvc), mark stale the durable overrides whose file changed
/// (spec 041 FR-046 / R-4), and replace the children from `plan` when given.
/// Returns the children as written when `plan` is given.
///
/// # Errors
/// Any write error: the caller rolls the classify back.
async fn write_group_conn(
    conn: &mut SqliteConnection,
    group: &GroupTarget<'_>,
    overrides: &GroupOverrides,
    current: &[(String, &Path)],
    identity_by_path: &HashMap<&Path, &FileIdentity>,
    plan: Option<&SubItemPlan>,
) -> Result<Option<Vec<persistence_inbox::repositories::inbox::InboxItemRow>>, ContractError> {
    let sg_id = group.source_group_id;
    rekey_old_text_file_overrides(conn, sg_id, &overrides.rows, current)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: move file overrides stored under old text"))?;
    let stale =
        stale_generic_override_paths(&overrides.rows, &overrides.paths, current, identity_by_path);
    for path in &stale {
        repo::mark_file_override_stale_conn(conn, sg_id, path)
            .await
            .map_err(|e| db_internal_ctx(e, "classify: mark file override stale"))?;
    }
    let Some(plan) = plan else { return Ok(None) };
    materialize_sub_items_tx(
        conn,
        sg_id,
        group.root_id,
        group.relative_path,
        group.lane,
        plan,
        &overrides.child_manual,
    )
    .await
    .map(Some)
    .map_err(|e| db_internal_ctx(e, "classify: materialize sub-items"))
}

/// The folder pipeline for a source group, in the caller's write
/// transaction: read the overrides as they are now, layer them on the
/// scanned files, plan the children from that and write them. Returns the
/// children's rows as written.
///
/// # Errors
/// Any read or write error: the caller rolls back.
async fn classify_group_conn(
    conn: &mut SqliteConnection,
    group: &GroupTarget<'_>,
    children: &[persistence_inbox::repositories::inbox::InboxItemRow],
    file_work: &[FileWork],
    current: &[(String, &Path)],
    identity_by_path: &HashMap<&Path, &FileIdentity>,
    preview_ctx: &PreviewContext,
) -> Result<Vec<persistence_inbox::repositories::inbox::InboxItemRow>, ContractError> {
    let overrides = read_group_overrides_conn(conn, group.source_group_id, current, Some(children))
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read file overrides"))?;
    let file_work = drop_stored_masters(file_work, group.masters, |rel| overrides.keeps_file(rel));
    let records = effective_records(&file_work, Some(&overrides), &[]);
    let identities: Vec<FileIdentity> = file_work.iter().map(|w| w.identity.clone()).collect();
    let plan = plan_sub_items(&identities, &records).with_previews(preview_ctx);
    Ok(write_group_conn(conn, group, &overrides, current, identity_by_path, Some(&plan))
        .await?
        .unwrap_or_default())
}

/// Classify a materialized child: run the folder pipeline for its group
/// ([`classify_group_conn`]), then answer with the child that holds the
/// child's group key, read back from what was just written. A surviving
/// child keeps its id and its own counts.
///
/// When the rescan moved every file out of the child's group (a manual type
/// or a header now groups them elsewhere), its row is retired with the old
/// key and the files live in other children; the rescan is kept and the
/// caller learns the item is gone.
///
/// # Errors
/// `InboxItemNotFound` when no child holds the key after the rescan; a read
/// or write error otherwise.
async fn classify_child_conn(
    conn: &mut SqliteConnection,
    group: &GroupTarget<'_>,
    children: &[persistence_inbox::repositories::inbox::InboxItemRow],
    item: &persistence_inbox::repositories::inbox::InboxItemRow,
    file_work: &[FileWork],
    current: &[(String, &Path)],
    identity_by_path: &HashMap<&Path, &FileIdentity>,
    preview_ctx: &PreviewContext,
) -> Result<Result<ClassifyResponse, ContractError>, ContractError> {
    let children = classify_group_conn(
        conn,
        group,
        children,
        file_work,
        current,
        identity_by_path,
        preview_ctx,
    )
    .await?;
    let Some(child) = children.into_iter().find(|c| c.group_key == item.group_key) else {
        return Ok(Err(ContractError::new(
            ErrorCode::InboxItemNotFound,
            format!(
                "Inbox item {} was regrouped by this rescan; its files are now in other items",
                item.id
            ),
            ErrorSeverity::Blocking,
            false,
        )));
    };
    let cached = repo::get_classification_conn(conn, &child.id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read child classification"))?
        .ok_or_else(|| {
            ContractError::internal(format!("classify: child {} has no classification", child.id))
        })?;
    let evidence = repo::list_evidence_conn(conn, &child.id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read child evidence"))?;
    let breakdown = repo::list_breakdown_conn(conn, &child.id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read child breakdown"))?;
    Ok(Ok(build_response_from_cache(&child, &cached, &evidence, breakdown)))
}

/// Re-apply the evidence overrides read in this transaction to the
/// freshly-inserted evidence rows, then mark stale the subset whose file
/// identity changed (spec 041 R-4 / T025).
///
/// Only the evidence row is written: the manual frame type, its source and
/// the stale flag. The filter, exposure and binning values live in
/// `inbox_file_overrides`, which a classify never rewrites, so a value the
/// user saved meanwhile is never put back to an older one.
///
/// Runs inside classify's write transaction, after the evidence re-insert, so
/// a failure rolls the whole replacement back instead of dropping the user's
/// decision.
async fn restore_overrides_conn(
    conn: &mut SqliteConnection,
    inbox_item_id: &str,
    override_snapshot: &[OverrideSnapshot],
) -> persistence_core::DbResult<()> {
    for entry in override_snapshot {
        repo::set_overrides_conn(
            conn,
            inbox_item_id,
            &entry.relative_file_path,
            entry.manual_override.as_deref(),
            None,
            None,
            None,
        )
        .await?;
        if entry.stale {
            repo::mark_override_stale_conn(conn, inbox_item_id, &entry.relative_file_path).await?;
        }
    }
    Ok(())
}

/// The `inbox_file_overrides` paths whose recorded file identity differs from
/// what this classify's scan read (spec 041 FR-046 / R-4) — the
/// generic-property counterpart to the snapshot's `stale` flag.
///
/// `override_paths[i]` is the current wire text of `group_overrides[i]`'s
/// file. A file outside the scan, or one the scan could not stat, is left as
/// it is. Property rows share one identity, so each path appears once. No I/O.
fn stale_generic_override_paths(
    group_overrides: &[persistence_inbox::repositories::inbox::FileOverrideRow],
    override_paths: &[String],
    current: &[(String, &Path)],
    identity_by_path: &HashMap<&Path, &FileIdentity>,
) -> Vec<String> {
    let mut checked: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut stale = Vec::new();
    for (ov, path) in group_overrides.iter().zip(override_paths) {
        let (Some(stored_size), Some(stored_mtime)) =
            (ov.file_size_bytes, ov.file_mtime.as_deref())
        else {
            continue; // no recorded identity yet — nothing to compare against
        };
        if !checked.insert(path.as_str()) {
            continue;
        }
        let Some((_, abs)) = current.iter().find(|(text, _)| text == path) else { continue };
        let Some(cur) = identity_by_path.get(abs) else { continue };
        if cur.size_bytes.is_none() && cur.mtime.is_none() {
            continue;
        }
        if cur.size_bytes != Some(stored_size) || cur.mtime.as_deref() != Some(stored_mtime) {
            stale.push(path.clone());
        }
    }
    stale
}

/// What a file's own scanned header and name say about it, before any
/// override: the one rule for item classify, the group command and every
/// rebuild of a child's evidence, so an edit elsewhere never rewrites a
/// file's recorded header (raw `IMAGETYP` and its source).
struct HeaderEvidence {
    frame_type: Option<FrameType>,
    evidence_source: EvidenceSource,
    raw_value: Option<String>,
    is_unclassified: bool,
    is_master: bool,
    master_detector: Option<&'static str>,
}

/// Master detection first (spec 040 FR-004), then the `IMAGETYP`
/// normalization table (T014/T016), from the scanned header `raw` of the
/// file at wire text `rel`. No I/O.
fn header_evidence(
    rel: &str,
    raw: Option<&metadata_core::RawFileMetadata>,
    norm_table: &ImageTypNormalizationTable,
) -> HeaderEvidence {
    let image_typ_raw = raw.and_then(|m| m.image_typ.as_deref());
    let stack_count = raw.and_then(|m| m.stack_count);
    let file_name = rel.rsplit('/').next().unwrap_or(rel);
    let header_source = if rel.to_ascii_lowercase().ends_with(".xisf") {
        EvidenceSource::XisfProperty
    } else {
        EvidenceSource::ImagetypHeader
    };
    let detect_input =
        DetectInput { imagetyp: image_typ_raw, stack_count, file_name, rel_path: rel };
    let raw_value = image_typ_raw.map(str::to_owned);
    if let Some(det) = detect_master(&detect_input) {
        return HeaderEvidence {
            frame_type: Some(det.frame_type),
            evidence_source: header_source,
            raw_value,
            is_unclassified: false,
            is_master: det.is_master,
            master_detector: Some(det.detector),
        };
    }
    let frame_type = image_typ_raw.and_then(|r| norm_table.normalize(r));
    HeaderEvidence {
        frame_type,
        evidence_source: if frame_type.is_some() { header_source } else { EvidenceSource::None },
        raw_value,
        is_unclassified: frame_type.is_none(),
        is_master: false,
        master_detector: None,
    }
}

/// Per-file classification outcome, shared by `classify()`'s item-keyed
/// evidence-persist loop and `classify_source_group` (spec 058 T012), which
/// has no `inbox_item_id` to persist evidence against and keeps only
/// `relative_path`/`frame_type`/`raw_meta`. Carries every field `classify()`
/// needs for `InsertEvidence`.
#[derive(Clone)]
pub(crate) struct FileClassification {
    pub relative_path: String,
    pub frame_type: Option<FrameType>,
    pub raw_meta: Option<std::sync::Arc<metadata_core::RawFileMetadata>>,
    pub evidence_source: EvidenceSource,
    pub raw_value: Option<String>,
    pub is_unclassified: bool,
    pub is_master: bool,
    pub master_detector: Option<&'static str>,
}

/// Classify one file: master detection first (spec 040 FR-004), then
/// IMAGETYP normalization fallback (T014/T016). Pure — no DB writes; callers
/// persist evidence themselves (only `classify()` has an item id to persist
/// it against).
pub(crate) fn classify_one_file(
    abs_path: &Path,
    root_absolute_path: &Path,
    norm_table: &ImageTypNormalizationTable,
) -> FileClassification {
    // Lossless path → wire-string conversion (camino). `abs_path` descends
    // from a UTF-8 root supplied by the contract, so `Utf8Path::from_path`
    // succeeds; the `to_string_lossy` arms are defensive fallbacks only and
    // replace the previous always-lossy conversions.
    let rel = match abs_path.strip_prefix(root_absolute_path) {
        Ok(p) => fs_pathsafe::wire_path(p),
        Err(_) => Utf8Path::from_path(abs_path)
            .map_or_else(|| abs_path.display().to_string(), |u| u.as_str().to_owned()),
    };

    // Extract raw metadata (F0 cached-extract: memoized by path/mtime/size).
    let raw_meta = cached_extract(abs_path).ok();
    let h = header_evidence(&rel, raw_meta.as_deref(), norm_table);
    FileClassification {
        relative_path: rel,
        frame_type: h.frame_type,
        raw_meta,
        evidence_source: h.evidence_source,
        raw_value: h.raw_value,
        is_unclassified: h.is_unclassified,
        is_master: h.is_master,
        master_detector: h.master_detector,
    }
}

/// Map extracted `RawFileMetadata` → an `inbox_file_metadata` upsert and write
/// it (spec 041 US2/T016).
///
/// Numeric header fields arrive as `Option<String>` from the extractor; we
/// parse them to `i64`/`f64` here. `gain` is intentionally left as a string.
/// `file_size_bytes`/`file_mtime` are the cheap per-file identity used for
/// override staleness (R-4); a failed `stat` simply leaves them `None`.
/// Build a [`UpsertFileMetadata`] from already-collected file identity and raw
/// metadata — no DB write, no stat (caller supplies `file_size_bytes` /
/// `file_mtime` collected outside any transaction).
///
/// Extracted from the old `persist_file_metadata` body so the classify hot
/// path can build the full batch without opening a DB connection per file.
fn build_file_metadata_upsert<'a>(
    inbox_item_id: &'a str,
    raw_meta: Option<&'a metadata_core::RawFileMetadata>,
    rel: &'a str,
    file_size_bytes: Option<i64>,
    file_mtime: Option<&'a str>,
) -> UpsertFileMetadata<'a> {
    if let Some(meta) = raw_meta {
        UpsertFileMetadata {
            inbox_item_id,
            relative_file_path: rel,
            filter: meta.filter.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            exposure_s: parse_f64(meta.exposure.as_ref()),
            gain: meta.gain.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            binning_x: parse_i64(meta.x_binning.as_ref()),
            binning_y: parse_i64(meta.y_binning.as_ref()),
            // SET-TEMP is the default dark-grouping temperature source (R-18);
            // CCD-TEMP is deviation-only and not persisted to this single column.
            temperature_c: meta.set_temp_c,
            object: meta.object.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            date_obs: meta.date_obs.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            instrume: meta.instrume.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            telescop: meta.telescop.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            naxis1: parse_i64(meta.naxis1.as_ref()),
            naxis2: parse_i64(meta.naxis2.as_ref()),
            stack_count: meta.stack_count.map(i64::from),
            file_size_bytes,
            file_mtime,
            // spec 041 T072/FR-044: persist the T062 extended fields so
            // `inbox.item.metadata` (display) and `inbox.target_recommendations`
            // (T074) read real values instead of permanently-NULL columns.
            offset: meta.offset,
            set_temp_c: meta.set_temp_c,
            ccd_temp_c: meta.ccd_temp_c,
            ra_deg: meta.ra_deg,
            dec_deg: meta.dec_deg,
            rotator_angle_deg: meta.rotator_angle_deg,
            readout_mode: meta.readout_mode.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            focal_length_mm: meta.focal_length_mm,
            date_loc: meta.date_loc.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            // spec 052 P3: pixel_size_um/sky_rotation_deg columns predate this
            // spec (migration 0049) but were never wired here — without them
            // `inbox.target_recommendations` (R-17) and cone-search silently
            // always fell back to the fixed/axis-aligned case for real files.
            pixel_size_um: meta.pixel_size_um,
            sky_rotation_deg: meta.sky_rotation_deg,
            wcs_ra_deg: meta.wcs_ra_deg,
            wcs_dec_deg: meta.wcs_dec_deg,
            wcs_rotation_deg: meta.wcs_rotation_deg,
        }
    } else {
        // No header metadata — still record identity for staleness tracking.
        UpsertFileMetadata {
            inbox_item_id,
            relative_file_path: rel,
            file_size_bytes,
            file_mtime,
            ..Default::default()
        }
    }
}

/// Collect relative file paths that need to be marked as stale after the
/// rescan evidence/metadata wipe (spec 041 R-4).
///
/// A file is stale when ALL of:
/// - it has at least one override column set (manual_override / filter /
///   exposure_s / binning), AND
/// - its current on-disk size or mtime differs from what was stored in
///   `inbox_file_metadata` at the previous classify.
///
/// Called BEFORE `delete_evidence_for_item` / `delete_file_metadata_for_item`
/// because both tables are wiped in the rescan. The returned paths are then
/// used to call `mark_override_stale` on the freshly-inserted evidence rows.
///
/// Failures are silently ignored — the classify result is unaffected.
/// Snapshot of a single evidence row's override values, captured before the
/// evidence table is wiped on a rescan (spec 041 R-4 / T025).
struct OverrideSnapshot {
    relative_file_path: String,
    manual_override: Option<String>,
    /// True when the file's current on-disk identity (size/mtime) differs from
    /// the stored `inbox_file_metadata` row, meaning the file changed since the
    /// override was recorded.
    stale: bool,
}

/// Inside classify's write transaction, before the evidence/metadata wipe,
/// read every evidence row of the item that carries an override, paired with
/// a staleness flag (spec 041 R-4 / T025).
///
/// For each such row that names a file in `current` (see
/// [`file_for_stored_text`]):
/// - key it by that file's current wire text, so an override stored under
///   the old backslash text follows the file it was set on;
/// - compare stored file identity (size/mtime in `inbox_file_metadata`, under
///   the row's stored text) against the identity the scan read; set
///   `stale = true` when they differ.
///
/// # Errors
/// Any read error: the caller aborts rather than drop an override it could
/// not read.
async fn read_evidence_overrides_conn(
    conn: &mut SqliteConnection,
    inbox_item_id: &str,
    current: &[(String, &Path)],
    identity_by_path: &HashMap<&Path, &FileIdentity>,
) -> persistence_core::DbResult<Vec<OverrideSnapshot>> {
    let mut snapshots = Vec::new();
    for ev in repo::list_evidence_conn(conn, inbox_item_id).await? {
        let has_override = ev.manual_override.is_some()
            || ev.override_filter.is_some()
            || ev.override_exposure_s.is_some()
            || ev.override_binning.is_some();
        if !has_override {
            continue;
        }
        // Only re-apply for files that appear in the current scan.
        let Some((current_path, abs)) = file_for_stored_text(&ev.relative_file_path, current)
        else {
            continue;
        };
        let prior =
            repo::get_file_metadata_conn(conn, inbox_item_id, &ev.relative_file_path).await?;
        // A stale warning stays until the user saves or confirms the file: a
        // rescan can raise it, never clear it.
        let stale = ev.override_stale != 0
            || prior.is_some_and(|prior| {
                identity_by_path.get(abs).is_some_and(|cur| {
                    identity_changed(prior.file_size_bytes, prior.file_mtime.as_deref(), cur)
                })
            });
        snapshots.push(OverrideSnapshot {
            relative_file_path: current_path.clone(),
            manual_override: ev.manual_override,
            stale,
        });
    }
    Ok(snapshots)
}

/// Whether the identity a scan read differs from a stored one. A scan that
/// could not stat the file is "not changed".
fn identity_changed(
    stored_size: Option<i64>,
    stored_mtime: Option<&str>,
    cur: &FileIdentity,
) -> bool {
    if cur.size_bytes.is_none() && cur.mtime.is_none() {
        return false;
    }
    stored_size != cur.size_bytes || stored_mtime != cur.mtime.as_deref()
}

/// The wire text and absolute path of each of `file_paths`, the files this
/// classify reads under `root_absolute_path`.
fn current_files<'a>(
    file_paths: &'a [PathBuf],
    root_absolute_path: &Path,
) -> Vec<(String, &'a Path)> {
    file_paths
        .iter()
        .filter_map(|p| {
            let relative = p.strip_prefix(root_absolute_path).ok()?;
            Some((fs_pathsafe::wire_path(relative), p.as_path()))
        })
        .collect()
}

/// The file in `current` (wire text, absolute path) that a row stored under
/// `stored` names: an evidence row, or an `inbox_file_overrides` row.
///
/// That is the file whose wire text is `stored`. Failing that, it is the file
/// whose text the old `wire_path` stored as `stored`
/// ([`crate::legacy_rows::old_text`]): before bd astro-plan-3pvvc a macOS or
/// Linux name such as `a\b.fits` was stored as `a/b.fits`. Such a row is only
/// carried over when exactly one file maps to it. When several do, the row
/// could have been any of theirs, so none is chosen and its overrides are
/// dropped, as for a file that left the scan. Classify lists one folder
/// level, and a name contains no `/`, so there the old text of different
/// files always differs; the check guards the rule, not a case classify
/// reaches.
fn file_for_stored_text<'a>(
    stored: &str,
    current: &'a [(String, &'a Path)],
) -> Option<&'a (String, &'a Path)> {
    match_stored_key(stored, current, |(text, _)| text.as_str())
}

/// The key every comparison of a stored evidence or override path with a
/// scanned one goes through: the text the old `wire_path` produced, `\`
/// written as `/` (bd astro-plan-3pvvc). The current scanner writes a macOS
/// or Linux name such as `a\b.fits` as itself, and the old one wrote it as
/// `a/b.fits`; both give the key `a/b.fits`. On Windows wire text holds no
/// `\`, so the key is the text itself.
fn stored_key(text: &str) -> std::borrow::Cow<'_, str> {
    crate::legacy_rows::old_text(text).map_or(std::borrow::Cow::Borrowed(text), Into::into)
}

/// The one of `items` whose text (`text_of`) a row stored under `stored`
/// names: the item with exactly that text, else the only item whose
/// [`stored_key`] equals the [`stored_key`] of `stored`. When several share
/// the key, the row could belong to any of them, so none is chosen.
fn match_stored_key<'a, T>(
    stored: &str,
    items: &'a [T],
    text_of: impl Fn(&T) -> &str,
) -> Option<&'a T> {
    if let Some(item) = items.iter().find(|i| text_of(i) == stored) {
        return Some(item);
    }
    let key = stored_key(stored);
    let mut mapped = items.iter().filter(|i| stored_key(text_of(i)) == key);
    let item = mapped.next()?;
    if mapped.next().is_some() {
        tracing::warn!(
            stored,
            "classify: several files map to a row stored under old text; \
             its overrides are not carried over"
        );
        return None;
    }
    Some(item)
}

/// Move the overrides in `source_group_id` that a classify before bd
/// astro-plan-3pvvc stored under a file's old text (`a/b.fits` for
/// `a\b.fits`) to the file's own text, so they apply to it again: target,
/// gain, offset, temperature, the durable frame type and every other property
/// key. A path moves only when [`file_for_stored_text`] names a file for it;
/// otherwise its rows stay where they are and apply to no file, as for a
/// file that left the scan.
///
/// `rows` are the group's overrides as read in this transaction, in path
/// order ([`read_group_overrides_conn`]); nothing has written them since.
async fn rekey_old_text_file_overrides(
    conn: &mut SqliteConnection,
    source_group_id: &str,
    rows: &[persistence_inbox::repositories::inbox::FileOverrideRow],
    current: &[(String, &Path)],
) -> persistence_core::DbResult<()> {
    let mut stored_paths: Vec<&str> = rows.iter().map(|o| o.relative_file_path.as_str()).collect();
    stored_paths.dedup();
    for stored in stored_paths {
        if let Some((text, _)) = file_for_stored_text(stored, current) {
            if text.as_str() != stored {
                repo::rekey_file_overrides_conn(conn, source_group_id, stored, text).await?;
            }
        }
    }
    Ok(())
}

/// Classification identity for a file whose frame type could not be determined
/// at all (spec 058 FR-028, T007).
///
/// This is an identity *value* ("type undetermined"), not a needs-review flag:
/// the review verdict lives in `inbox_items.needs_review`. No code branches on
/// this string. `FrameType::as_str` never yields `"unknown"`, so it cannot
/// collide with a real classification key.
pub const GROUP_KEY_TYPE_UNKNOWN: &str = "type=unknown";

// ── Mandatory-attribute gate (T070 / FR-047 / R-14) ──────────────────────────

/// Derive the **mandatory attribute set** for a frame type (R-14).
///
/// Returns the registry key names (camelCase, matching `property_registry()`)
/// that **must** be present for a file of this type to form a valid single-type
/// destination.  The set is derived from the `GroupingConfig` default dimensions
/// (enabled grouping dims whose absence is meaningful) plus hard per-type keys
/// that are always mandatory regardless of pattern tokens:
///
/// | frame_type | Hard mandatory keys                   |
/// |------------|---------------------------------------|
/// | light      | `frameType`, `target`, `filter`, `exposureS` |
/// | dark       | `frameType`, `exposureS`, `gain`      |
/// | bias       | `frameType`, `gain`                   |
/// | flat       | `frameType`, `filter`                 |
///
/// `target` for lights is a special hard key: it is satisfied by coordinate
/// auto-resolution (R-17) **or** an explicit user pick, but if neither has
/// produced a value the file routes to needs-review (FR-047 note).
///
/// The returned list is deduplicated and stable.
#[must_use]
pub fn mandatory_set_for(ft: FrameType) -> Vec<&'static str> {
    // Hard mandatory keys per R-14 table.
    let hard: &[&str] = match ft {
        FrameType::Light => &["frameType", "target", "filter", "exposureS"],
        FrameType::Dark | FrameType::DarkFlat => &["frameType", "exposureS", "gain"],
        FrameType::Bias => &["frameType", "gain"],
        FrameType::Flat => &["frameType", "filter"],
    };
    // Deduplicate (preserving order) — grouping dims may overlap with hard keys.
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for &k in hard {
        if seen.insert(k) {
            out.push(k);
        }
    }
    out
}

/// Whether the `target` hard-mandatory key (R-14) counts as absent.
///
/// Single shared formula for the `target` arm of both mandatory-attribute
/// gates — [`check_mandatory_missing`] here and
/// `crate::metadata::compute_missing_mandatory` — so the two consumers
/// agree on "target missing" **by construction**, not because every caller
/// happens to pass the same `target_resolved` constant (issue #1132).
///
/// Satisfied by an explicit target resolution (`target_resolved`: coordinate
/// auto-resolution or a user pick, R-17) **or** a non-empty (trimmed) `OBJECT`
/// header/override. Every current call site pins `target_resolved` to
/// `false` — R-17's coordinate resolver (`target_recommendations`,
/// `cone_search`) is implemented and reachable from the UI, but nothing yet
/// threads a resolved-target signal back into this gate; that wiring is the
/// open product decision tracked in #1132.
#[must_use]
pub fn target_missing(object: Option<&str>, target_resolved: bool) -> bool {
    !target_resolved && object.map_or("", str::trim).is_empty()
}

/// Check which mandatory attributes are absent for a classified file.
///
/// `raw_meta` is `None` when FITS extraction failed entirely (→ all mandatory
/// attributes except `frameType` are considered missing).  `target_resolved`
/// indicates whether a target has been resolved by coordinate lookup or user
/// pick for light frames.
///
/// Returns the sorted list of registry key names that are missing.
#[must_use]
pub fn check_mandatory_missing(
    ft: FrameType,
    raw_meta: Option<&metadata_core::RawFileMetadata>,
    target_resolved: bool,
) -> Vec<String> {
    let mandatory = mandatory_set_for(ft);
    let mut missing = Vec::new();

    for key in mandatory {
        let absent = match key {
            "target" => target_missing(raw_meta.and_then(|m| m.object.as_deref()), target_resolved),
            "filter" => raw_meta.and_then(|m| m.filter.as_deref()).map_or("", str::trim).is_empty(),
            "exposureS" => !raw_meta
                .and_then(|m| m.exposure.as_deref())
                .is_some_and(|s| s.trim().parse::<f64>().is_ok_and(|v| v > 0.0)),
            "gain" => raw_meta.and_then(|m| m.gain.as_deref()).map_or("", str::trim).is_empty(),
            // "frameType" is always present when ft is known; unknown keys never absent.
            _ => false,
        };
        if absent {
            missing.push(key.to_owned());
        }
    }
    missing
}

/// Mandatory attributes absent for one file record, as the needs-review bucket
/// judges it (T070 / FR-047 / R-14).
///
/// An unresolved frame type reports `["frameType"]`: the frame type is itself
/// the first mandatory attribute, and until it is known no per-type set can be
/// derived. Empty means the file can leave the needs-review bucket.
///
/// `target_resolved` is pinned to `false` here because coordinate resolution
/// (FR-052) needs the sub-group's persisted pointing rows, which this pass is
/// still producing — so at classify time the OBJECT header remains the proxy.
/// A light with pointing but no OBJECT therefore starts in needs-review and
/// leaves it on the next reclassify, where
/// [`crate::target_recommendations::auto_resolve_target`] can run against the
/// stored pointing.
#[must_use]
pub(crate) fn missing_mandatory_for_file(
    frame_type: Option<FrameType>,
    raw_meta: Option<&metadata_core::RawFileMetadata>,
) -> Vec<String> {
    match frame_type {
        Some(ft) => check_mandatory_missing(ft, raw_meta, false),
        None => vec!["frameType".to_owned()],
    }
}

/// Build a [`FrameMetadata`] from a [`metadata_core::RawFileMetadata`] for use
/// with the grouping engine (T066). All extended fields (set_temp, pointing,
/// rotation, optic-train, observing-night) are sourced from the core
/// extractor's T062 extraction (spec 041 T081); a field is `None` only when
/// the source FITS header was absent, in which case that grouping dimension
/// gracefully falls back to the [`crate::grouping::SENTINEL_MISSING`] bucket
/// (R-9 best-effort).
pub(crate) fn build_frame_metadata(
    frame_type: FrameType,
    raw: &metadata_core::RawFileMetadata,
) -> FrameMetadata {
    FrameMetadata {
        frame_type,
        filter: raw.filter.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
        exposure_s: parse_f64(raw.exposure.as_ref()),
        gain: raw.gain.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
        offset: raw.offset,
        binning_x: parse_i32(raw.x_binning.as_ref()),
        binning_y: parse_i32(raw.y_binning.as_ref()),
        set_temp_c: raw.set_temp_c,
        ccd_temp_c: raw.ccd_temp_c,
        ra_deg: raw.ra_deg,
        dec_deg: raw.dec_deg,
        rotator_angle_deg: raw.rotator_angle_deg,
        readout_mode: raw
            .readout_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        telescop: raw
            .telescop
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        instrume: raw
            .instrume
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        focal_length_mm: raw.focal_length_mm,
        date_loc: raw
            .date_loc
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        date_obs: raw
            .date_obs
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    }
}

/// Materialize one single-type `inbox_items` sub-item per homogeneous group
/// within a source group (spec 041 T066/T070, R-9/R-10/R-11/R-12/R-14).
///
/// # Algorithm
/// 1. Build a [`FrameMetadata`] for each file from its extracted raw metadata.
/// 2. Call [`group_file`] with [`GroupingConfig::default_for`] the file's frame
///    type to get a deterministic `(group_key, group_label)`.
/// 3. Files missing a mandatory attribute (T070 / FR-047/FR-048) keep their
///    classification identity and are flagged `needs_review`; files with no
///    frame type at all key on [`GROUP_KEY_TYPE_UNKNOWN`] (spec 058 FR-028).
/// 4. Per group: compute a per-sub-group `content_signature` =
///    `folder_signature(sorted per-file sigs of files in that group)`, then
///    upsert an `inbox_items` row with identity `(root_id, relative_path,
///    group_key)` — stable across rescans of unchanged content (FR-042).
/// 5. Update the source group's `child_count`.
///
/// `revision_before` is the group's [`group_revision`], read before the
/// caller read the records: the write transaction checks it, so a group
/// another classify wrote meanwhile is `ClassificationStale`. A group with a
/// plan-linked child is `InboxHasOpenPlan`. Both refuse before any write.
/// `staged` are the caller's override edits: they are written in the same
/// transaction, after both checks and before the children, so a refusal
/// leaves them unsaved.
///
/// Every write error propagates: the caller's transaction then rolls back,
/// keeping the previous children.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn materialize_sub_items(
    pool: &sqlx::SqlitePool,
    revision_before: &str,
    source_group_id: &str,
    root_id: &str,
    relative_path: &str,
    lane: &str,
    file_paths: &[PathBuf],
    file_records: &[(
        String,
        Option<FrameType>,
        Option<std::sync::Arc<metadata_core::RawFileMetadata>>,
    )],
    staged: &[crate::reclassify::StagedOverride],
) -> Result<(), ContractError> {
    // Read every file before touching the database, off the runtime thread.
    let paths = file_paths.to_vec();
    #[cfg(test)]
    let hook_key = source_group_id.to_owned();
    let identities = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        test_hooks::fire(test_hooks::Point::ReadWorker, &hook_key);
        paths.iter().map(|p| read_file_identity(p)).collect::<Vec<_>>()
    })
    .await
    .map_err(|e| worker_failed("classify: read file identities", &e))?;
    let preview_ctx = load_preview_context(pool).await;
    let plan = plan_sub_items(&identities, file_records).with_previews(&preview_ctx);
    write_sub_items(
        pool,
        revision_before,
        source_group_id,
        root_id,
        relative_path,
        lane,
        &plan,
        staged,
    )
    .await
}

/// Apply `staged`, then `plan`, in one transaction of its own.
#[allow(clippy::too_many_arguments)]
async fn write_sub_items(
    pool: &sqlx::SqlitePool,
    revision_before: &str,
    source_group_id: &str,
    root_id: &str,
    relative_path: &str,
    lane: &str,
    plan: &SubItemPlan,
    staged: &[crate::reclassify::StagedOverride],
) -> Result<(), ContractError> {
    let mut tx =
        pool.begin().await.map_err(|e| db_internal_ctx(e, "classify: begin sub-item write"))?;
    let children = fence_group(&mut tx, source_group_id, revision_before, source_group_id).await?;
    // The staged writes touch overrides and evidence, never `inbox_items`, so
    // `children` is still the group's children.
    crate::reclassify::write_staged_overrides(&mut tx, source_group_id, staged).await?;
    let files: Vec<&str> = plan.file_texts().collect();
    let manual_by_path = read_child_manual_overrides_conn(&mut tx, &children, &files)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read child manual overrides"))?;
    materialize_sub_items_tx(
        &mut tx,
        source_group_id,
        root_id,
        relative_path,
        lane,
        plan,
        &manual_by_path,
    )
    .await
    .map_err(|e| db_internal_ctx(e, "classify: materialize sub-items"))?;
    tx.commit().await.map_err(|e| db_internal_ctx(e, "classify: commit sub-item write"))
}

/// The manual frame types on the current children of `source_group_id`,
/// read through the caller's transaction and keyed by the one of `files`
/// each names ([`match_stored_key`]), so an override stored under a file's
/// old text follows the file. A row that names none of `files` is left out.
/// The first row read for a file wins.
///
/// # Errors
/// Any read error: the caller aborts rather than drop a manual type.
async fn read_child_manual_overrides_conn(
    conn: &mut SqliteConnection,
    children: &[persistence_inbox::repositories::inbox::InboxItemRow],
    files: &[&str],
) -> persistence_core::DbResult<HashMap<String, repo::ManualOverrideRow>> {
    let ids: Vec<&str> = children.iter().map(|r| r.id.as_str()).collect();
    let mut by_file: HashMap<String, repo::ManualOverrideRow> = HashMap::new();
    for row in repo::list_manual_overrides_for_items_conn(conn, &ids).await? {
        if let Some(file) = match_stored_key(&row.relative_file_path, files, |f| f) {
            // A row with a manual type beats a stale-only row for the file.
            match by_file.entry((*file).to_owned()) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(row);
                }
                std::collections::hash_map::Entry::Occupied(mut o) => {
                    if o.get().manual_override.is_none() && row.manual_override.is_some() {
                        o.insert(row);
                    }
                }
            }
        }
    }
    Ok(by_file)
}

/// The frame type a group key names (`type=light·…` → `light`), if any.
fn key_frame_type(group_key: &str) -> Option<&str> {
    group_key
        .strip_prefix("type=")
        .and_then(|rest| rest.split('·').next())
        .filter(|s| !s.is_empty() && *s != "unknown")
}

impl PlannedGroup {
    /// The frame type of the group's files, from its key: known even when
    /// the group needs review, which clears the row's own type.
    fn file_frame_type(&self) -> Option<&str> {
        key_frame_type(&self.group_key)
    }
}

/// One planned sub-item: its group, review flag, frame type, signature and
/// files, all computed before any write.
#[allow(clippy::type_complexity)]
struct PlannedGroup {
    group_key: String,
    group_label: String,
    is_needs_review: bool,
    frame_type_str: Option<String>,
    sub_sig: String,
    files: Vec<(String, FileIdentity, Option<std::sync::Arc<metadata_core::RawFileMetadata>>)>,
    /// Where the active pattern puts the group's first file; `None` until
    /// [`SubItemPlan::with_previews`] resolves it.
    destination_preview: Option<String>,
}

/// The sub-items a source group splits into, in group-key order.
pub(crate) struct SubItemPlan {
    groups: Vec<PlannedGroup>,
}

impl SubItemPlan {
    /// The wire text of every planned file.
    fn file_texts(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().flat_map(|g| g.files.iter().map(|(rel, _, _)| rel.as_str()))
    }

    /// Resolve each classified child's destination preview from its first
    /// file's scanned header and the active pattern (spec 041 FR-024), the
    /// way [`plan_breakdown`] does for a folder. No I/O.
    fn with_previews(mut self, ctx: &PreviewContext) -> Self {
        for g in &mut self.groups {
            if g.is_needs_review {
                continue;
            }
            let Some(kind) = g.frame_type_str.as_deref() else { continue };
            let raw = g.files.first().and_then(|(_, _, raw)| raw.as_deref());
            g.destination_preview = ctx.pattern.as_ref().and_then(|pattern| {
                let bundle =
                    super::confirm::build_metadata_bundle_from_meta(raw, kind, &ctx.cameras);
                patterns::resolve_v1(pattern, &bundle).ok().map(|r| r.relative_path)
            });
        }
        self
    }
}

/// Partition files into sub-item groups and compute each group's signature
/// (steps 1-4 above). Pure: no I/O, no DB.
///
/// `file_identities[i]` is what the caller read for `file_records[i]`. A
/// missing entry is a file with no signature and no size/mtime.
pub(crate) fn plan_sub_items(
    file_identities: &[FileIdentity],
    file_records: &[(
        String,
        Option<FrameType>,
        Option<std::sync::Arc<metadata_core::RawFileMetadata>>,
    )],
) -> SubItemPlan {
    // Step 1 + 2 + T070 gate: partition files by group_key.
    #[allow(clippy::type_complexity)]
    let mut groups: std::collections::BTreeMap<
        String,
        (
            String,
            bool,
            Vec<(String, FileIdentity, Option<std::sync::Arc<metadata_core::RawFileMetadata>>)>,
        ),
    > = std::collections::BTreeMap::new();

    for (i, (rel, frame_type_opt, raw_meta_opt)) in file_records.iter().enumerate() {
        let identity = file_identities.get(i).cloned().unwrap_or_default();
        let missing = missing_mandatory_for_file(*frame_type_opt, raw_meta_opt.as_deref());
        let needs_review = !missing.is_empty();
        let (group_key, group_label) = if let Some(ft) = *frame_type_opt {
            let meta = raw_meta_opt.as_ref().map_or_else(
                || FrameMetadata { frame_type: ft, ..Default::default() },
                |r| build_frame_metadata(ft, r),
            );
            let config = GroupingConfig::default_for(ft);
            let result = group_file(&meta, &config);
            (result.key.0, result.label.0)
        } else {
            (GROUP_KEY_TYPE_UNKNOWN.to_owned(), "(root) · needs review".to_owned())
        };
        let entry =
            groups.entry(group_key).or_insert_with(|| (group_label, needs_review, Vec::new()));
        entry.1 |= needs_review;
        entry.2.push((rel.clone(), identity, raw_meta_opt.clone()));
    }

    // Step 4 signatures, in deterministic key order.
    let groups = groups
        .into_iter()
        .map(|(group_key, (group_label, is_needs_review, files))| {
            let file_sigs: Vec<[u8; 32]> =
                files.iter().filter_map(|(_, id, _)| id.signature).collect();
            let sub_sig = folder_signature(file_sigs);
            let frame_type_str =
                if is_needs_review { None } else { key_frame_type(&group_key).map(str::to_owned) };
            PlannedGroup {
                group_key,
                group_label,
                is_needs_review,
                frame_type_str,
                sub_sig,
                files,
                destination_preview: None,
            }
        })
        .collect();
    SubItemPlan { groups }
}

/// Per-group seed context built during sub-item materialization.
struct SubItemSeed<'p> {
    persisted_id: String,
    group: &'p PlannedGroup,
}

/// Write `plan` through `conn`, part of the caller's transaction: upsert the
/// sub-items, replace their evidence, metadata, classification and breakdown,
/// put back `manual_by_path` (the children's manual frame types read in this
/// transaction before planning, keyed by planned file), delete orphaned
/// groups and update the source group's `child_count` (step 5 above).
///
/// Each child is upserted by its group key, so a surviving child keeps its id
/// and gets only its own files and counts; a child whose key changed is a new
/// row, and the old one is deleted when no plan links it.
///
/// No filesystem I/O and no hashing: [`plan_sub_items`] did both. Every write
/// error propagates, so the caller's rollback keeps the previous children.
// CCN justified: 6 sequential pipeline stages (upsert → delete-stale →
// evidence → metadata → breakdown+classification → orphans), each mandatory
// and order-dependent.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(crate) async fn materialize_sub_items_tx(
    conn: &mut SqliteConnection,
    source_group_id: &str,
    root_id: &str,
    relative_path: &str,
    lane: &str,
    plan: &SubItemPlan,
    manual_by_path: &HashMap<String, repo::ManualOverrideRow>,
) -> persistence_core::DbResult<Vec<persistence_inbox::repositories::inbox::InboxItemRow>> {
    let child_count = i64::try_from(plan.groups.len()).unwrap_or(i64::MAX);

    // ── Step 1: upsert sub-items; collect persisted ids ───────────────────────
    //
    // Each upsert returns the id that ACTUALLY persisted (ON CONFLICT keeps the
    // pre-existing row's id). All subsequent batch writes key on persisted_id,
    // not on the freshly-generated candidate id (issue #854).
    // Callers refuse a group with a plan-linked child before this runs
    // (`fence_group`).
    let mut seeds: Vec<SubItemSeed<'_>> = Vec::with_capacity(plan.groups.len());
    for group in &plan.groups {
        let file_count = i64::try_from(group.files.len()).unwrap_or(i64::MAX);
        let sub_id = Uuid::new_v4().to_string();
        let sub_item = UpsertInboxSubItem {
            id: &sub_id,
            root_id,
            relative_path,
            source_group_id,
            group_key: &group.group_key,
            group_label: &group.group_label,
            frame_type: group.frame_type_str.as_deref(),
            content_signature: &group.sub_sig,
            file_count,
            lane,
            needs_review: group.is_needs_review,
        };
        let persisted_id = repo::upsert_inbox_sub_item_conn(conn, &sub_item).await?;
        seeds.push(SubItemSeed { persisted_id, group });
    }

    if !seeds.is_empty() {
        write_child_rows(conn, &seeds, manual_by_path).await?;
    }

    // ── Step 6: orphan cleanup, also when no group is left ────────────────────
    let current_keys: std::collections::HashSet<&str> =
        plan.groups.iter().map(|g| g.group_key.as_str()).collect();
    // The children left after the cleanup are returned as written: nothing
    // below writes `inbox_items`.
    let mut children = repo::list_inbox_sub_items_conn(conn, source_group_id).await?;
    let mut deleted = std::collections::HashSet::new();
    for row in &children {
        if !current_keys.contains(row.group_key.as_str())
            && repo::delete_sub_item_if_unlinked_conn(conn, &row.id).await?
        {
            deleted.insert(row.id.clone());
        }
    }
    children.retain(|r| !deleted.contains(&r.id));

    repo::update_source_group_child_count_conn(conn, source_group_id, child_count).await?;
    Ok(children)
}

/// Steps 2-5 of [`materialize_sub_items_tx`]: replace the evidence, metadata,
/// classification and breakdown of every seeded child, then put back the
/// manual overrides read before the replacement (`manual_by_path`) on the
/// files that still carry them.
async fn write_child_rows(
    conn: &mut SqliteConnection,
    seeds: &[SubItemSeed<'_>],
    manual_by_path: &HashMap<String, repo::ManualOverrideRow>,
) -> persistence_core::DbResult<()> {
    // ── Step 2: batch-delete stale cache rows for all persisted ids ───────────
    let id_refs: Vec<&str> = seeds.iter().map(|s| s.persisted_id.as_str()).collect();
    repo::delete_evidence_for_items(conn, &id_refs).await?;
    repo::delete_breakdown_for_items(conn, &id_refs).await?;
    repo::delete_file_metadata_for_items(conn, &id_refs).await?;

    // ── Step 3: batch-insert evidence across all groups ───────────────────────
    let ev_ids: Vec<Vec<String>> = seeds
        .iter()
        .map(|s| s.group.files.iter().map(|_| Uuid::new_v4().to_string()).collect())
        .collect();
    let norm_table = v1_normalization_table();
    let ev_batch: Vec<repo::InsertEvidence<'_>> = seeds
        .iter()
        .zip(&ev_ids)
        .flat_map(|(s, ids)| {
            let g = s.group;
            // Each file's scanned evidence, whatever the group's review flag:
            // a review asks for a missing value, not for the frame type.
            let norm_table = &norm_table;
            g.files.iter().zip(ids).map(move |((rel, _, raw), id)| {
                // The raw header and its source as the scan read them; the
                // records carry the scanned `IMAGETYP`, never an edit.
                let raw_value = raw.as_ref().and_then(|m| m.image_typ.as_deref());
                let source = header_evidence(rel, raw.as_deref(), norm_table).evidence_source;
                repo::InsertEvidence {
                    id: id.as_str(),
                    inbox_item_id: s.persisted_id.as_str(),
                    relative_file_path: rel.as_str(),
                    frame_type: g.file_frame_type(),
                    evidence_source: source.as_str(),
                    raw_value,
                    unclassified: g.file_frame_type().is_none(),
                    manual_override: None,
                    is_master: false,
                    master_detector: None,
                }
            })
        })
        .collect();
    repo::insert_evidence_batch(conn, &ev_batch).await?;

    // ── Step 4: batch-insert metadata across all groups ───────────────────────
    let meta_batch: Vec<repo::UpsertFileMetadata<'_>> = seeds
        .iter()
        .flat_map(|s| {
            s.group.files.iter().map(move |(rel, id, raw_meta_opt)| {
                build_file_metadata_upsert(
                    s.persisted_id.as_str(),
                    raw_meta_opt.as_deref(),
                    rel.as_str(),
                    id.size_bytes,
                    id.mtime.as_deref(),
                )
            })
        })
        .collect();
    repo::upsert_inbox_file_metadata_batch(conn, &meta_batch).await?;

    // ── Step 5: batch-upsert breakdown and classification for all groups ──────
    let classification_batch: Vec<repo::UpsertClassificationRow<'_>> = seeds
        .iter()
        .map(|s| {
            let g = s.group;
            let (db_result, unclassified_count) = if g.is_needs_review {
                ("unclassified", i64::try_from(g.files.len()).unwrap_or(i64::MAX))
            } else {
                ("classified", 0)
            };
            repo::UpsertClassificationRow {
                inbox_item_id: s.persisted_id.as_str(),
                result: db_result,
                frame_type: if g.is_needs_review { None } else { g.frame_type_str.as_deref() },
                content_signature: g.sub_sig.as_str(),
                unclassified_file_count: unclassified_count,
            }
        })
        .collect();
    repo::upsert_classification_batch(conn, &classification_batch).await?;

    // Breakdown rows (one per group, only for classified groups).
    for seed in seeds {
        let g = seed.group;
        if g.is_needs_review {
            continue;
        }
        let samples: Vec<&str> = g.files.iter().take(10).map(|(r, _, _)| r.as_str()).collect();
        let sample_json = serde_json::to_string(&samples).unwrap_or_else(|_| "[]".to_owned());
        repo::upsert_breakdown_row_conn(
            conn,
            &Uuid::new_v4().to_string(),
            &seed.persisted_id,
            g.frame_type_str.as_deref().unwrap_or("unknown"),
            i64::try_from(g.files.len()).unwrap_or(i64::MAX),
            g.destination_preview.as_deref(),
            &sample_json,
        )
        .await?;
    }

    restore_child_manual_overrides(conn, seeds, manual_by_path).await
}

/// Rebuilt evidence never drops a manual override: put each one in
/// `manual_by_path` back on the file's new child row, stale when it already
/// was or the file changed since it was set.
async fn restore_child_manual_overrides(
    conn: &mut SqliteConnection,
    seeds: &[SubItemSeed<'_>],
    manual_by_path: &HashMap<String, repo::ManualOverrideRow>,
) -> persistence_core::DbResult<()> {
    for seed in seeds {
        for (rel, identity, _) in &seed.group.files {
            let Some(ov) = manual_by_path.get(rel) else { continue };
            // A stale-only row (say a filter override) has no type to put back.
            let Some(manual) = ov.manual_override.as_deref() else {
                if ov.override_stale != 0 {
                    repo::mark_override_stale_conn(conn, &seed.persisted_id, rel).await?;
                }
                continue;
            };
            repo::set_overrides_conn(conn, &seed.persisted_id, rel, Some(manual), None, None, None)
                .await?;
            let changed = (ov.file_size_bytes.is_some() || ov.file_mtime.is_some())
                && identity_changed(ov.file_size_bytes, ov.file_mtime.as_deref(), identity);
            if ov.override_stale != 0 || changed {
                repo::mark_override_stale_conn(conn, &seed.persisted_id, rel).await?;
            }
        }
    }
    Ok(())
}

/// Enumerate FITS/XISF files directly inside a folder (non-recursive).
///
/// Skips symlinks and Windows junctions. `folder` is user-supplied, and
/// `is_file()` resolves links, so without this gate a link planted in an
/// inbox folder would pull an out-of-root file into classification — the
/// do-not-follow-links rule the scanner already enforces (issue #1233,
/// constitution product constraints).
fn enumerate_fits_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(read_dir) = std::fs::read_dir(folder) else {
        return files;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if fs_pathsafe::is_link_or_junction(&path) {
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "fits" | "fit" | "fts" | "xisf") {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// The settings destination previews resolve against: the active Naming &
/// Structure pattern and the camera registry.
struct PreviewContext {
    pattern: Option<Vec<patterns::PatternPart>>,
    cameras: Vec<contracts_core::equipment::Camera>,
}

/// Load the [`PreviewContext`]. An unset or invalid pattern makes every
/// preview `None` (the surface shows a dash).
async fn load_preview_context(pool: &SqlitePool) -> PreviewContext {
    PreviewContext {
        pattern: super::confirm::load_active_pattern(pool).await.ok(),
        // The same registry confirm resolves against, so a preview shows the
        // directory a confirm would actually produce.
        cameras: app_core_calibration::equipment::list_cameras(pool).await.unwrap_or_default(),
    }
}

/// Build the breakdown entries, with no read, no write and no file I/O.
///
/// spec 041 US3/T018: each frame-type group gets a `destination_preview` —
/// the directory the active Naming & Structure pattern resolves to for that
/// group's first file. It reuses confirm's resolve path: `load_active_pattern`,
/// the metadata bundle and `resolve_v1`, so the inbox previews where a confirm
/// would move the files, but builds the bundle from `raw_by_rel`, the headers
/// classify's scan already read: a file changed since then cannot supply the
/// preview. When the pattern is unset/invalid or resolution fails, the
/// preview is `None` (the surface shows a dash).
fn plan_breakdown(
    ctx: &PreviewContext,
    frame_type_files: &HashMap<FrameType, Vec<String>>,
    raw_by_rel: &HashMap<&str, Option<&metadata_core::RawFileMetadata>>,
) -> Vec<BreakdownEntry> {
    let active_pattern = ctx.pattern.as_ref();
    let cameras = &ctx.cameras;

    let mut entries: Vec<BreakdownEntry> = frame_type_files
        .iter()
        .map(|(ft, files)| {
            let kind = ft.as_str();
            let destination_preview = active_pattern.and_then(|pattern| {
                let first_rel = files.first()?;
                let raw = raw_by_rel.get(first_rel.as_str()).copied().flatten();
                let bundle = super::confirm::build_metadata_bundle_from_meta(raw, kind, cameras);
                patterns::resolve_v1(pattern, &bundle).ok().map(|r| r.relative_path)
            });
            BreakdownEntry {
                kind: kind.to_owned(),
                count: files.len(),
                destination_preview,
                sample_files: files.iter().take(10).cloned().collect(),
            }
        })
        .collect();
    entries.sort_by(|a, b| a.kind.cmp(&b.kind));
    entries
}

/// Whether every cached evidence row names a file this item classifies: the
/// master file itself, or a file directly inside the item's folder, because
/// classify enumerates one folder level.
///
/// Before bd astro-plan-3pvvc, `wire_path` turned a `\` inside a macOS or
/// Linux name into `/`, so the file `a\b.fits` was stored as `a/b.fits`: one
/// level deeper than its folder, and the name of a different file. A cached
/// classification holding such a row is recomputed rather than reused, so its
/// evidence, metadata and confirm paths name the file that was classified.
///
/// The check compares text. Both sides come from `wire_path`, which writes
/// `/` as the only separator on every platform, so a name is exactly the text
/// between two `/`. A `Path` comparison would skip the empty and `.`
/// components in old text such as `p//b.fits` (from `\b.fits`) and
/// `p/./b.fits` (from `.\b.fits`), and accept both.
fn evidence_names_item_files(
    item: &persistence_inbox::repositories::inbox::InboxItemRow,
    evidence: &[persistence_inbox::repositories::inbox::InboxEvidenceRow],
) -> bool {
    let item_path = item.relative_path.as_str();
    evidence.iter().all(|ev| {
        let file = ev.relative_file_path.as_str();
        if item.is_master_item != 0 {
            return file == item_path;
        }
        let name = if item_path.is_empty() {
            Some(file)
        } else {
            file.strip_prefix(item_path).and_then(|rest| rest.strip_prefix('/'))
        };
        name.is_some_and(|name| !name.is_empty() && !name.contains('/'))
    })
}

/// Build a ClassifyResponse from cached DB rows.
fn build_response_from_cache(
    item: &persistence_inbox::repositories::inbox::InboxItemRow,
    cached: &persistence_inbox::repositories::inbox::InboxClassificationRow,
    evidence_rows: &[persistence_inbox::repositories::inbox::InboxEvidenceRow],
    breakdown_rows: Vec<persistence_inbox::repositories::inbox::InboxBreakdownRow>,
) -> ClassifyResponse {
    let breakdown: Vec<BreakdownEntry> = breakdown_rows
        .into_iter()
        .map(|row| {
            let samples: Vec<String> = serde_json::from_str(&row.sample_files).unwrap_or_default();
            BreakdownEntry {
                kind: row.kind,
                count: usize::try_from(row.count).unwrap_or(0),
                destination_preview: row.destination_preview,
                sample_files: samples,
            }
        })
        .collect();

    let unclassified_files: Vec<String> = evidence_rows
        .iter()
        .filter(|ev| ev.unclassified != 0 && ev.manual_override.is_none())
        .map(|ev| ev.relative_file_path.clone())
        .collect();

    let sample_files: Vec<String> = evidence_rows
        .iter()
        .filter(|ev| ev.frame_type.is_some())
        .take(10)
        .map(|ev| ev.relative_file_path.clone())
        .collect();

    let computed_at = cached.computed_at.clone();

    // `inbox_classifications.result` stores the DB vocabulary introduced by
    // migration 0049 ('classified' / 'unclassified'), but
    // `ClassifyResponse.classification_type` is contractually the stable API
    // vocabulary ('single_type' / 'mixed' / 'unclassified') — see step 7 of
    // `classify`. Returning `cached.result` verbatim leaked 'classified' to
    // the frontend on every cache hit (re-selecting an item, or the classify
    // refetch after `inbox.reclassify`), where `canConfirm` requires exactly
    // 'single_type' — permanently disabling Confirm for already-classified
    // items (caught by the spec 037 Layer-2 Inbox journeys, PR #457). Map DB
    // → API here: 'classified' is single-type by the 0049 CHECK's definition,
    // and everything else is 'unclassified'.
    //
    // Spec 058 T035: this used to distinguish a 'mixed' case by counting
    // distinct effective frame types across the evidence rows. That count could
    // only reach two on a pre-materialization placeholder, which T012 no longer
    // creates, so the branch reported a state the app can no longer be in. The
    // cached path now mirrors the compute path above.
    let classification_type = match cached.result.as_str() {
        "classified" => "single_type".to_owned(),
        "unclassified" => "unclassified".to_owned(),
        // Pre-0049 rows can still carry the API vocabulary — pass through.
        other => other.to_owned(),
    };

    ClassifyResponse {
        inbox_item_id: item.id.clone(),
        classification_type,
        frame_type: cached.frame_type.clone(),
        content_signature: cached.content_signature.clone(),
        breakdown,
        unclassified_files,
        sample_files,
        computed_at,
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use persistence_core::Database;
    use persistence_inbox::repositories::inbox as inbox_repo;
    use persistence_inbox::repositories::inbox::InsertInboxItem;
    use std::io::Write;

    async fn test_db() -> persistence_core::Database {
        persistence_core::test_support::setup_db().await
    }

    fn write_fits_with_imagetyp(dir: &Path, name: &str, imagetyp: &str) {
        let path = dir.join(name);
        // Write minimal valid FITS-like content with an IMAGETYP card
        // (not a real FITS file but sufficient for the header extractor to try)
        let mut data = vec![b' '; 2880];
        let card = format!("IMAGETYP= '{imagetyp:<8}'");
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        data[0..len].copy_from_slice(&bytes[..len]);
        // END card
        data[80..83].copy_from_slice(b"END");
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(&data).unwrap();
    }

    /// Run the real scan over `root` and store a master item for every master
    /// it extracts, as the scan's persist does; returns their paths. A file
    /// the scan could not read gets no row.
    async fn store_scanned_masters(db: &Database, root_id: &str, root: &Path) -> Vec<String> {
        sqlx::query(
            "INSERT INTO registered_sources \
             (id, path, kind, scan_depth, created_at, created_via) \
             VALUES (?, ?, 'inbox', 'recursive', '2026-01-01T00:00:00Z', 'first_run') \
             ON CONFLICT DO NOTHING",
        )
        .bind(root_id)
        .bind(format!("/test/masters/{root_id}"))
        .execute(db.pool())
        .await
        .unwrap();
        let items = crate::scan::scan_root(root, &crate::scan::ScanOptions::default()).unwrap();
        let mut paths = Vec::new();
        for m in items.items.iter().flat_map(|i| &i.masters) {
            persistence_targets::repositories::q_desktop::insert_inbox_master_item(
                db.pool(),
                &format!("master-{root_id}-{}", m.relative_path),
                root_id,
                &m.relative_path,
                "fits",
                "fits",
                m.detection.frame_type.as_str(),
                m.filter.as_deref(),
                m.exposure_s,
            )
            .await
            .unwrap();
            paths.push(m.relative_path.clone());
        }
        let stored: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM inbox_items WHERE root_id = ? AND is_master_item = 1",
        )
        .bind(root_id)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(usize::try_from(stored).unwrap(), paths.len(), "every master row stored");
        paths
    }

    #[tokio::test]
    async fn classify_missing_item_is_not_found() {
        let db = test_db().await;
        let tmp = tempfile::tempdir().unwrap();
        let req = ClassifyRequest {
            inbox_item_id: "no-such-item".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        };
        let err = classify(db.pool(), req).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::InboxItemNotFound);
    }

    #[tokio::test]
    async fn classify_db_read_failure_is_not_reported_as_not_found() {
        let db = test_db().await;
        let tmp = tempfile::tempdir().unwrap();
        db.pool().close().await;
        let req = ClassifyRequest {
            inbox_item_id: "item-x".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        };
        let err = classify(db.pool(), req).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::InternalDatabase);
    }

    #[test]
    fn scan_folder_blocking_multi_file_and_empty() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "a.fits", "Light Frame");
        write_fits_with_imagetyp(tmp.path(), "b.fits", "Light Frame");
        std::fs::write(tmp.path().join("note.txt"), b"x").unwrap();
        let scan = scan_folder_blocking(tmp.path(), tmp.path(), false).unwrap();
        assert_eq!(scan.file_paths.len(), 2);
        assert_eq!(scan.file_work.len(), 2);
        assert!(scan.file_work.iter().all(|w| w.identity.size_bytes == Some(2880)));
        assert_ne!(scan.content_signature, "");

        let empty = tempfile::tempdir().unwrap();
        let err = scan_folder_blocking(empty.path(), empty.path(), false).err().unwrap();
        assert_eq!(err.code, ErrorCode::MetadataUnreadable);
    }

    #[tokio::test]
    async fn classify_single_type_light_folder() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");
        write_fits_with_imagetyp(tmp.path(), "light_002.fits", "Light Frame");

        let db = test_db().await;

        // Insert the item
        let item_id = "item-classify-1";
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        let req = ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        };

        let resp = classify(db.pool(), req).await.unwrap();
        assert_eq!(resp.classification_type, "single_type");
        assert_eq!(resp.frame_type, Some("light".to_owned()));
        assert_ne!(resp.content_signature, "");
    }

    /// Build the standard one-light-frame fixture used by the #1101 regression
    /// tests: a temp dir holding one classifiable FITS file plus its inbox row.
    async fn single_light_fixture(db: &Database, item_id: &str) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();
        tmp
    }

    /// Regression (#1101, headline site): when the `state = 'classified'` write
    /// fails, classify MUST NOT return `Ok`. Previously the result was dropped
    /// with `.await.ok()`, so the caller was told the item was classified while
    /// the row still said otherwise — a false statement in the DB and the root
    /// of the #711 badge disagreement.
    ///
    /// The failure is injected with a trigger scoped to exactly that write, so
    /// every earlier write in the run still succeeds and only the state
    /// transition breaks.
    #[tokio::test]
    async fn classify_surfaces_failed_item_state_write() {
        let db = test_db().await;
        let item_id = "item-1101-state";
        let tmp = single_light_fixture(&db, item_id).await;

        // Spec 058 SC-003: `classify` only writes `state = 'classified'` for a
        // row that carries its OWN frame type — a folder row does not, and
        // marking it classified is the #711 badge defect. This test is about
        // error PROPAGATION, not about which state value is chosen, so give the
        // row a frame type: that is the case where the write this trigger
        // blocks is legitimately attempted.
        sqlx::query("UPDATE inbox_items SET frame_type = 'light' WHERE id = ?")
            .bind(item_id)
            .execute(db.pool())
            .await
            .unwrap();

        sqlx::query(
            "CREATE TRIGGER block_classified BEFORE UPDATE ON inbox_items \
             WHEN NEW.state = 'classified' \
             BEGIN SELECT RAISE(ABORT, 'injected: state write failed'); END",
        )
        .execute(db.pool())
        .await
        .unwrap();

        let err = classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .expect_err("classify must not report success when the state write fails");

        assert_eq!(err.code, ErrorCode::InternalDatabase);
        assert!(
            err.message.contains("mark item classified"),
            "error must name the failed operation, got: {}",
            err.message
        );

        // The DB must not claim the item is classified either.
        let state: String = sqlx::query_scalar("SELECT state FROM inbox_items WHERE id = ?")
            .bind(item_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_ne!(state, "classified");
    }

    /// Regression (#1101): evidence rows ARE the classification result, so a
    /// failed evidence write must surface rather than yielding a response
    /// describing rows that were never persisted.
    #[tokio::test]
    async fn classify_surfaces_failed_evidence_write() {
        let db = test_db().await;
        let item_id = "item-1101-evidence";
        let tmp = single_light_fixture(&db, item_id).await;

        sqlx::query("DROP TABLE inbox_classification_evidence").execute(db.pool()).await.unwrap();

        let err = classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .expect_err("classify must not report success when the evidence write fails");

        assert_eq!(err.code, ErrorCode::InternalDatabase);
    }

    /// Regression (PR #457 Layer-2 Inbox journeys): a SECOND classify of an
    /// unchanged item hits `build_response_from_cache`, which must translate
    /// the persisted DB vocabulary ('classified', migration 0049) back to the
    /// API vocabulary ('single_type'). Leaking 'classified' permanently
    /// disabled the frontend's Confirm gate (`canConfirm` requires exactly
    /// 'single_type') for any already-classified item.
    #[tokio::test]
    async fn classify_cache_hit_keeps_api_vocabulary() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

        let db = test_db().await;
        let item_id = "item-classify-cache-vocab";
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        let req = || ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        };

        let first = classify(db.pool(), req()).await.unwrap();
        assert_eq!(first.classification_type, "single_type");

        // Unchanged content → this is the cache path.
        let second = classify(db.pool(), req()).await.unwrap();
        assert_eq!(
            second.classification_type, "single_type",
            "cache-hit classify must return the API vocabulary, not the DB 'classified' value"
        );
        assert_eq!(second.frame_type, Some("light".to_owned()));
        assert_eq!(second.content_signature, first.content_signature);
    }

    /// Spec 058 T035: a folder spanning two frame types reports `unclassified`,
    /// not `mixed`.
    ///
    /// The vocabulary is retired, not the behaviour. The breakdown still
    /// carries both types — that is what the UI needs to explain why the folder
    /// cannot be confirmed as one thing — and the DB result is unchanged, since
    /// it stored `unclassified` for this case all along. Only the API label
    /// collapses, because `mixed` could only ever be observed on a
    /// pre-materialization placeholder and T012 stopped creating those.
    #[tokio::test]
    async fn classify_multi_type_folder_reports_unclassified() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "light.fits", "Light Frame");
        write_fits_with_imagetyp(tmp.path(), "dark.fits", "Dark Frame");

        let db = test_db().await;
        let item_id = "item-classify-mixed";
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        let req = ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        };

        let resp = classify(db.pool(), req).await.unwrap();
        assert_eq!(resp.classification_type, "unclassified");
        assert!(resp.frame_type.is_none());
        assert_eq!(resp.breakdown.len(), 2);
    }

    /// Regression (#549): a detected calibration master is extracted into its
    /// own `inbox_items` row at scan time, but the file itself is never moved
    /// off disk. Classifying the folder PLACEHOLDER (this item, is_master_item
    /// = 0) must not re-tally that master into the breakdown or file_count —
    /// the placeholder represents only the un-extracted remainder. Before the
    /// fix `classify` walked every FITS/XISF file still in the folder, so a
    /// folder of 2 un-extracted lights + 1 already-extracted master dark
    /// reported "mixed"/3 files instead of "single_type light"/2 files.
    #[tokio::test]
    async fn classify_excludes_already_extracted_master_from_placeholder_tally() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");
        write_fits_with_imagetyp(tmp.path(), "light_002.fits", "Light Frame");
        write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");

        let db = test_db().await;
        let item_id = "item-classify-placeholder-with-master";
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        assert_eq!(store_scanned_masters(&db, "root-1", tmp.path()).await, ["master_dark.fits"]);
        let req = ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        };

        let resp = classify(db.pool(), req).await.unwrap();

        assert_eq!(
            resp.classification_type, "single_type",
            "the master must not turn this into a mixed folder: {:?}",
            resp.breakdown
        );
        assert_eq!(resp.breakdown.len(), 1);
        assert_eq!(resp.breakdown[0].kind, "light");
        assert_eq!(
            resp.breakdown[0].count, 2,
            "breakdown must not double-count the already-extracted master (#549)"
        );

        let item = repo::get_inbox_item(db.pool(), item_id).await.unwrap();
        assert_eq!(
            item.file_count, 2,
            "placeholder file_count must be the un-extracted remainder (#549), not the full folder"
        );
    }

    #[tokio::test]
    async fn classify_no_imagetyp_returns_unclassified() {
        let tmp = tempfile::tempdir().unwrap();
        // Write a file with no IMAGETYP card
        let path = tmp.path().join("mystery.fits");
        let mut data = vec![b' '; 2880];
        data[0..3].copy_from_slice(b"END");
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(&data).unwrap();

        let db = test_db().await;
        let item_id = "item-unclassified";
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        let req = ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        };

        let resp = classify(db.pool(), req).await.unwrap();
        assert_eq!(resp.classification_type, "unclassified");
        assert_eq!(resp.unclassified_files.len(), 1);
    }

    /// spec 041 US2/T016: per-file metadata rows are persisted during classify
    /// and carry the parsed header fields (here: OBJECT/FILTER/DATE-OBS).
    #[tokio::test]
    async fn classify_persists_per_file_metadata() {
        use persistence_inbox::repositories::inbox as inbox_repo;

        let tmp = tempfile::tempdir().unwrap();
        // Reuse the richer FITS writer from the confirm tests to embed headers.
        let path = tmp.path().join("light_001.fits");
        let mut block = vec![b' '; 2880];
        let mut idx = 0usize;
        let mut write_card = |block: &mut Vec<u8>, card: &str| {
            let bytes = card.as_bytes();
            let len = bytes.len().min(80);
            block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
            idx += 1;
        };
        write_card(&mut block, &format!("{:<80}", "IMAGETYP= 'Light Frame'"));
        write_card(&mut block, &format!("{:<80}", "OBJECT  = 'M42'"));
        write_card(&mut block, &format!("{:<80}", "FILTER  = 'Ha'"));
        write_card(&mut block, &format!("{:<80}", "DATE-OBS= '2025-10-10T22:00:00'"));
        block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
        std::fs::File::create(&path).unwrap().write_all(&block).unwrap();

        let db = test_db().await;
        let item_id = "item-meta-persist";
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let rows = inbox_repo::list_inbox_file_metadata(db.pool(), item_id).await.unwrap();
        assert_eq!(rows.len(), 1, "one metadata row per classified file");
        assert_eq!(rows[0].relative_file_path, "light_001.fits");
        assert_eq!(rows[0].object.as_deref(), Some("M42"));
        assert_eq!(rows[0].filter.as_deref(), Some("Ha"));
        assert_eq!(rows[0].date_obs.as_deref(), Some("2025-10-10T22:00:00"));
        // File identity is recorded for override-staleness tracking (R-4).
        assert!(rows[0].file_size_bytes.is_some());

        // Re-classify (force) must REPLACE rows, not duplicate them.
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: true,
            },
        )
        .await
        .unwrap();
        let rows2 = inbox_repo::list_inbox_file_metadata(db.pool(), item_id).await.unwrap();
        assert_eq!(rows2.len(), 1, "re-classify replaces, does not duplicate");
    }

    /// spec 041 US3/T018: the breakdown resolves a `destination_preview` for the
    /// light group via the default Naming & Structure pattern.
    #[tokio::test]
    async fn classify_breakdown_has_destination_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("light_001.fits");
        let mut block = vec![b' '; 2880];
        let mut idx = 0usize;
        let mut write_card = |block: &mut Vec<u8>, card: &str| {
            let bytes = card.as_bytes();
            let len = bytes.len().min(80);
            block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
            idx += 1;
        };
        write_card(&mut block, &format!("{:<80}", "IMAGETYP= 'Light Frame'"));
        write_card(&mut block, &format!("{:<80}", "OBJECT  = 'M42'"));
        write_card(&mut block, &format!("{:<80}", "FILTER  = 'Ha'"));
        write_card(&mut block, &format!("{:<80}", "DATE-OBS= '2025-10-10T22:00:00'"));
        block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
        std::fs::File::create(&path).unwrap().write_all(&block).unwrap();

        let db = test_db().await;
        let item_id = "item-dest-preview";
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        let resp = classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let light = resp.breakdown.iter().find(|b| b.kind == "light").expect("light group");
        let preview = light.destination_preview.as_deref().expect("destination preview resolved");
        assert!(!preview.is_empty(), "preview path is non-empty: {preview}");
    }

    /// spec 041 R-4: when a file's size changes between two classify runs AND
    /// it had an override set, the second classify must mark override_stale = 1
    /// on the freshly-inserted evidence row.
    #[tokio::test]
    async fn classify_rescan_marks_override_stale_on_changed_file() {
        use persistence_inbox::repositories::inbox as inbox_repo;
        use std::io::Write;

        let tmp = tempfile::tempdir().unwrap();
        let file_path = tmp.path().join("light_001.fits");

        // Write initial file content.
        write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

        let db = test_db().await;
        let item_id = "item-r4-stale";

        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        // First classify: no overrides yet.
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        // Apply a non-type override.
        inbox_repo::set_overrides(
            db.pool(),
            item_id,
            "light_001.fits",
            None,
            Some("Ha"),
            Some(300.0),
            Some("2x2"),
        )
        .await
        .unwrap();

        // Verify not stale yet.
        let ev_before = inbox_repo::list_evidence(db.pool(), item_id).await.unwrap();
        let ev0 = ev_before.iter().find(|e| e.relative_file_path == "light_001.fits").unwrap();
        assert_eq!(ev0.override_stale, 0, "override freshly set, not yet stale");

        // Mutate the file so its size changes.
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&file_path).unwrap();
            f.write_all(b"extra bytes that change size").unwrap();
        }

        // Second classify (force rescan): should detect size change and mark stale.
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: true,
            },
        )
        .await
        .unwrap();

        // After rescan, override_stale should be 1 AND the override VALUE must survive.
        let ev_after = inbox_repo::list_evidence(db.pool(), item_id).await.unwrap();
        let ev1 = ev_after.iter().find(|e| e.relative_file_path == "light_001.fits").unwrap();
        assert_eq!(ev1.override_stale, 1, "override_stale must be 1 after file size changed");
        // The override values must survive the rescan even when marked stale.
        assert_eq!(
            ev1.override_filter.as_deref(),
            Some("Ha"),
            "override_filter must survive rescan"
        );
        assert_eq!(ev1.override_exposure_s, Some(300.0), "override_exposure_s must survive rescan");
        assert_eq!(
            ev1.override_binning.as_deref(),
            Some("2x2"),
            "override_binning must survive rescan"
        );
    }

    /// R-4 negative guard: a force rescan that observes the SAME size/mtime must
    /// NOT mark an override stale. Protects against the size/mtime identity being
    /// stored and compared in mismatched formats (which would make every rescan
    /// falsely report staleness).
    #[tokio::test]
    async fn classify_rescan_keeps_override_fresh_when_file_unchanged() {
        use persistence_inbox::repositories::inbox as inbox_repo;

        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

        let db = test_db().await;
        let item_id = "item-r4-fresh";

        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        inbox_repo::set_overrides(
            db.pool(),
            item_id,
            "light_001.fits",
            None,
            Some("Ha"),
            Some(300.0),
            Some("2x2"),
        )
        .await
        .unwrap();

        // Force rescan WITHOUT touching the file.
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: true,
            },
        )
        .await
        .unwrap();

        let ev = inbox_repo::list_evidence(db.pool(), item_id).await.unwrap();
        let row = ev.iter().find(|e| e.relative_file_path == "light_001.fits").unwrap();
        assert_eq!(
            row.override_stale, 0,
            "unchanged file must not mark the override stale on rescan"
        );
        // The override values must also survive the rescan.
        assert_eq!(row.override_filter.as_deref(), Some("Ha"));
    }

    /// On macOS and Linux a file named `a\b.fits` sits beside the folder `a`
    /// holding `b.fits`. Classification must key each by its own wire path and
    /// read the identity of the file it classified (bd astro-plan-3pvvc).
    /// Both used to read `a/b.fits`, so a rescan of the root item statted the
    /// nested file and marked the untouched file's override stale.
    #[cfg(unix)]
    #[tokio::test]
    async fn backslash_name_is_classified_apart_from_the_nested_path() {
        use persistence_inbox::repositories::inbox as inbox_repo;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let nested_dir = root.join("a");
        std::fs::create_dir_all(&nested_dir).unwrap();
        write_fits_with_imagetyp(root, "a\\b.fits", "Light Frame");
        write_fits_with_imagetyp(&nested_dir, "b.fits", "Dark Frame");
        // A different size, so reading the nested file's identity for the
        // root-level one shows up as a changed file.
        std::fs::OpenOptions::new()
            .append(true)
            .open(nested_dir.join("b.fits"))
            .unwrap()
            .write_all(b"a longer file")
            .unwrap();

        let db = test_db().await;
        let classify_item = |id: &'static str, force_rescan: bool| {
            let req = ClassifyRequest {
                inbox_item_id: id.to_owned(),
                root_absolute_path: root.to_owned(),
                force_rescan,
            };
            classify(db.pool(), req)
        };
        let evidence = |id: &'static str| inbox_repo::list_evidence(db.pool(), id);
        for (id, relative_path) in [("item-root", ""), ("item-nested", "a")] {
            repo::insert_inbox_item(
                db.pool(),
                &InsertInboxItem {
                    id,
                    root_id: "root-1",
                    relative_path,
                    file_count: 0,
                    content_signature: None,
                    lane: "fits",
                },
            )
            .await
            .unwrap();
            classify_item(id, false).await.unwrap();
        }

        let paths_and_types = |rows: Vec<inbox_repo::InboxEvidenceRow>| {
            rows.into_iter().map(|e| (e.relative_file_path, e.frame_type)).collect::<Vec<_>>()
        };
        assert_eq!(
            paths_and_types(evidence("item-root").await.unwrap()),
            [("a\\b.fits".to_owned(), Some("light".to_owned()))]
        );
        assert_eq!(
            paths_and_types(evidence("item-nested").await.unwrap()),
            [("a/b.fits".to_owned(), Some("dark".to_owned()))]
        );

        inbox_repo::set_overrides(
            db.pool(),
            "item-root",
            "a\\b.fits",
            None,
            Some("Ha"),
            None,
            None,
        )
        .await
        .unwrap();
        classify_item("item-root", true).await.unwrap();

        let rows = evidence("item-root").await.unwrap();
        let [row] = rows.as_slice() else { panic!("one evidence row, got {rows:?}") };
        assert_eq!(row.relative_file_path, "a\\b.fits");
        assert_eq!(row.override_filter.as_deref(), Some("Ha"), "the override survives the rescan");
        assert_eq!(row.override_stale, 0, "the file the override names did not change");
    }

    /// A classification cached before bd astro-plan-3pvvc stored a macOS or
    /// Linux name containing `\` with that `\` turned into `/`. The content
    /// signature hashes only each file's name, size, mtime and header bytes,
    /// so it still matches after the upgrade, and the cache must not hand such
    /// a row back: classify recomputes it under the file's own path. Old text
    /// that a component-wise `Path` comparison would accept is covered too:
    /// `\b.fits` in folder `p` was stored as `p//b.fits`, and `.\b.fits` in
    /// folder `q` as `q/./b.fits`. A cached classification whose evidence
    /// names its own files is served from the cache: a folder at the root, a
    /// subfolder and a master, before and after a recompute. Recomputing
    /// writes new evidence row ids, so unchanged ids prove the cache was used.
    #[cfg(unix)]
    #[tokio::test]
    async fn cached_evidence_from_the_old_backslash_text_is_recomputed() {
        use persistence_inbox::repositories::inbox as inbox_repo;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        // (item, item path, folder, file name, current text, old text)
        let legacy = [
            ("item-root", "", "", "a\\b.fits", "a\\b.fits", "a/b.fits"),
            ("item-slash", "p", "p", "\\b.fits", "p/\\b.fits", "p//b.fits"),
            ("item-dot", "q", "q", ".\\b.fits", "q/.\\b.fits", "q/./b.fits"),
        ];
        for (_, _, folder, name, _, _) in legacy {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            write_fits_with_imagetyp(&root.join(folder), name, "Light Frame");
        }
        std::fs::create_dir_all(root.join("plain")).unwrap();
        write_fits_with_imagetyp(&root.join("plain"), "x.fits", "Light Frame");
        std::fs::create_dir_all(root.join("masters")).unwrap();
        write_fits_with_imagetyp(&root.join("masters"), "master_dark.fits", "Dark Frame");

        let db = test_db().await;
        let pool = db.pool();
        let classify_item = |id: &'static str| {
            let req = ClassifyRequest {
                inbox_item_id: id.to_owned(),
                root_absolute_path: root.to_owned(),
                force_rescan: false,
            };
            classify(pool, req)
        };
        let evidence = |id: &'static str| async move {
            let rows = inbox_repo::list_evidence(pool, id).await.unwrap();
            rows.into_iter().map(|e| (e.id, e.relative_file_path)).collect::<Vec<_>>()
        };
        let paths = |rows: Vec<(String, String)>| -> Vec<String> {
            rows.into_iter().map(|(_, path)| path).collect()
        };

        let legacy_ids = legacy.map(|(id, ..)| id);
        let reused = ["item-plain", "item-master"];
        let items = legacy
            .map(|(id, path, ..)| (id, path))
            .into_iter()
            .chain([("item-plain", "plain"), ("item-master", "masters/master_dark.fits")]);
        for (id, relative_path) in items {
            repo::insert_inbox_item(
                pool,
                &InsertInboxItem {
                    id,
                    root_id: "root-1",
                    relative_path,
                    file_count: 0,
                    content_signature: None,
                    lane: "fits",
                },
            )
            .await
            .unwrap();
        }
        sqlx::query("UPDATE inbox_items SET is_master_item = 1 WHERE id = 'item-master'")
            .execute(pool)
            .await
            .unwrap();

        for id in legacy_ids.into_iter().chain(reused) {
            classify_item(id).await.unwrap();
        }
        assert_eq!(paths(evidence("item-plain").await), ["plain/x.fits"]);
        assert_eq!(paths(evidence("item-master").await), ["masters/master_dark.fits"]);

        // Rewrite each legacy row the way the old producer stored it.
        for (id, _, _, _, current, old) in legacy {
            assert_eq!(paths(evidence(id).await), [current], "{id}: current text");
            sqlx::query(
                "UPDATE inbox_classification_evidence SET relative_file_path = ? \
                 WHERE inbox_item_id = ?",
            )
            .bind(old)
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        }
        let mut before = Vec::new();
        for id in reused {
            before.push(evidence(id).await);
        }

        for id in legacy_ids.into_iter().chain(reused) {
            classify_item(id).await.unwrap();
        }
        let mut recomputed = Vec::new();
        for (id, _, _, _, current, old) in legacy {
            let rows = evidence(id).await;
            assert_eq!(paths(rows.clone()), [current], "{id}: {old} is recomputed");
            recomputed.push(rows);
        }
        for (id, rows) in reused.into_iter().zip(before) {
            assert_eq!(evidence(id).await, rows, "{id}: its own files are served from the cache");
        }

        for id in legacy_ids {
            classify_item(id).await.unwrap();
        }
        for (id, rows) in legacy_ids.into_iter().zip(recomputed) {
            assert_eq!(evidence(id).await, rows, "{id}: recomputed text is served from the cache");
        }
    }

    /// The source group `set_overrides` creates for `item-root` below.
    #[cfg(unix)]
    const LEGACY_GROUP: &str = "sg-auto-item-root";

    /// A classification cached before bd astro-plan-3pvvc stored the file
    /// `a\b.fits` as `a/b.fits`, and the user set overrides on that row: the
    /// evidence-row ones (frame type, filter, exposure, binning) and the
    /// property ones in `inbox_file_overrides` (target, gain, offset,
    /// temperature, durable frame type), with the file's identity. The nested
    /// `a/b.fits` has a different size, so reading its identity for a
    /// staleness check would mark the untouched file's overrides stale.
    /// Returns the database after the next classify, which recomputes the
    /// root item.
    #[cfg(unix)]
    async fn reclassify_overrides_stored_under_old_text(root: &Path) -> Database {
        use persistence_inbox::repositories::inbox as inbox_repo;

        let nested_dir = root.join("a");
        std::fs::create_dir_all(&nested_dir).unwrap();
        write_fits_with_imagetyp(root, "a\\b.fits", "Light Frame");
        write_fits_with_imagetyp(&nested_dir, "b.fits", "Dark Frame");
        std::fs::OpenOptions::new()
            .append(true)
            .open(nested_dir.join("b.fits"))
            .unwrap()
            .write_all(b"a longer file")
            .unwrap();

        let db = test_db().await;
        let pool = db.pool();
        repo::insert_inbox_item(
            pool,
            &InsertInboxItem {
                id: "item-root",
                root_id: "root-1",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();
        let classify_root = || {
            classify(
                pool,
                ClassifyRequest {
                    inbox_item_id: "item-root".to_owned(),
                    root_absolute_path: root.to_owned(),
                    force_rescan: false,
                },
            )
        };
        classify_root().await.unwrap();

        // Store the evidence and metadata rows the way the old producer did,
        // then set overrides on the old row.
        for table in ["inbox_classification_evidence", "inbox_file_metadata"] {
            // AssertSqlSafe: `table` comes from the fixed list above.
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET relative_file_path = 'a/b.fits' \
                 WHERE inbox_item_id = 'item-root'"
            )))
            .execute(pool)
            .await
            .unwrap();
        }
        inbox_repo::set_overrides(
            pool,
            "item-root",
            "a/b.fits",
            Some("dark"),
            Some("Ha"),
            Some(120.0),
            Some("2x2"),
        )
        .await
        .unwrap();
        let real = std::fs::metadata(root.join("a\\b.fits")).unwrap();
        let size = i64::try_from(real.len()).ok();
        let mtime = time::OffsetDateTime::from(real.modified().unwrap()).format(&Rfc3339).unwrap();
        for (key, value) in [
            ("target", "M 42"),
            ("gain", "100"),
            ("offset", "50"),
            ("temperatureC", "-10"),
            ("frameType", "dark"),
        ] {
            inbox_repo::set_file_override(
                pool,
                LEGACY_GROUP,
                "a/b.fits",
                key,
                value,
                size,
                Some(&mtime),
            )
            .await
            .unwrap();
        }

        classify_root().await.unwrap();
        db
    }

    /// The recompute keys the evidence by the file's own text, and the
    /// evidence-row overrides must follow it there instead of being dropped
    /// with the old row.
    #[cfg(unix)]
    #[tokio::test]
    async fn overrides_on_a_row_stored_under_the_old_backslash_text_follow_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let db = reclassify_overrides_stored_under_old_text(tmp.path()).await;

        let rows = inbox_repo::list_evidence(db.pool(), "item-root").await.unwrap();
        let [row] = rows.as_slice() else { panic!("one evidence row, got {rows:?}") };
        assert_eq!(row.relative_file_path, "a\\b.fits");
        assert_eq!(
            (
                row.manual_override.as_deref(),
                row.override_filter.as_deref(),
                row.override_exposure_s,
                row.override_binning.as_deref()
            ),
            (Some("dark"), Some("Ha"), Some(120.0), Some("2x2")),
            "the overrides follow the file they were set on"
        );
        assert_eq!(row.override_stale, 0, "the file the overrides name did not change");
    }

    /// Every property override in `inbox_file_overrides` stored under the old
    /// text moves to the file's own text, and the untouched file's overrides
    /// stay fresh.
    #[cfg(unix)]
    #[tokio::test]
    async fn property_overrides_stored_under_the_old_backslash_text_follow_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let db = reclassify_overrides_stored_under_old_text(tmp.path()).await;

        let file_overrides: Vec<(String, String, String, i64)> =
            inbox_repo::list_file_overrides_for_group(db.pool(), LEGACY_GROUP)
                .await
                .unwrap()
                .into_iter()
                .map(|o| (o.relative_file_path, o.property_key, o.value, o.override_stale))
                .collect();
        let moved =
            |key: &str, value: &str| ("a\\b.fits".to_owned(), key.to_owned(), value.to_owned(), 0);
        assert_eq!(
            file_overrides,
            [
                moved("binning", "2x2"),
                moved("exposureS", "120"),
                moved("filter", "Ha"),
                moved("frameType", "dark"),
                moved("gain", "100"),
                moved("offset", "50"),
                moved("target", "M 42"),
                moved("temperatureC", "-10"),
            ],
            "every property override moves to the file's own text and stays fresh"
        );
    }

    /// `file_for_stored_text` names the file whose wire text is the stored text,
    /// or else the one file whose old text it is. When several files have
    /// that old text, it names none.
    #[test]
    fn file_for_stored_text_maps_old_text_to_exactly_one_file() {
        let files = [
            ("p/x.fits".to_owned(), Path::new("/r/p/x.fits")),
            ("p/a\\b.fits".to_owned(), Path::new("/r/p/a\\b.fits")),
            ("q\\r/s.fits".to_owned(), Path::new("/r/q\\r/s.fits")),
            ("q/r\\s.fits".to_owned(), Path::new("/r/q/r\\s.fits")),
        ];
        let text =
            |stored: &str| file_for_stored_text(stored, &files).map(|(text, _)| text.as_str());
        assert_eq!(text("p/x.fits"), Some("p/x.fits"));
        assert_eq!(text("p/a\\b.fits"), Some("p/a\\b.fits"));
        assert_eq!(text("p/a/b.fits"), Some("p/a\\b.fits"));
        assert_eq!(text("q/r/s.fits"), None, "two files have this old text");
        assert_eq!(text("p/y.fits"), None);
    }

    /// spec 041 FR-046: a generic `inbox_file_overrides` entry (set via
    /// `set_file_override`, the reclassify_v2/cone_search path — not the
    /// legacy `set_overrides` evidence columns exercised above) must be
    /// flagged `override_stale` once classify observes the file's on-disk
    /// identity has drifted from what was recorded when the override was set.
    #[tokio::test]
    async fn classify_marks_generic_file_override_stale_on_changed_file() {
        use persistence_inbox::repositories::inbox as inbox_repo;
        use std::io::Write;

        let tmp = tempfile::tempdir().unwrap();
        let file_path = tmp.path().join("light_001.fits");
        write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-fovr-stale", "item-fovr-stale", "root-fovr", "")
            .await;

        // First classify records the file's identity in inbox_file_metadata.
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-fovr-stale".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let identity =
            inbox_repo::list_inbox_file_metadata(db.pool(), "item-fovr-stale").await.unwrap();
        let (size, mtime) = identity
            .iter()
            .find(|m| m.relative_file_path == "light_001.fits")
            .map(|m| (m.file_size_bytes, m.file_mtime.clone()))
            .expect("identity recorded by first classify");

        // Set a generic override carrying that identity (mirrors what
        // reclassify_v2/cone_search now do).
        inbox_repo::set_file_override(
            db.pool(),
            "sg-fovr-stale",
            "light_001.fits",
            "gain",
            "100",
            size,
            mtime.as_deref(),
        )
        .await
        .unwrap();

        let before =
            inbox_repo::list_file_overrides_for_group(db.pool(), "sg-fovr-stale").await.unwrap();
        assert_eq!(before[0].override_stale, 0, "override freshly set, not yet stale");

        // Mutate the file so its size changes.
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&file_path).unwrap();
            f.write_all(b"extra bytes that change size").unwrap();
        }

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-fovr-stale".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: true,
            },
        )
        .await
        .unwrap();

        let after =
            inbox_repo::list_file_overrides_for_group(db.pool(), "sg-fovr-stale").await.unwrap();
        let ov = after.iter().find(|o| o.relative_file_path == "light_001.fits").unwrap();
        assert_eq!(ov.override_stale, 1, "override_stale must be 1 after file size changed");
        assert_eq!(ov.value, "100", "override value must survive being marked stale");
    }

    // ── T066: sub-item materialization tests ─────────────────────────────────

    /// Insert a source group + inbox item with source_group_id set.
    /// Returns (source_group_id, inbox_item_id).
    async fn insert_source_group_with_item(
        db: &Database,
        sg_id: &str,
        item_id: &str,
        root_id: &str,
        relative_path: &str,
    ) {
        let pool = db.pool();
        // Insert registered_sources row (FK required by inbox_source_groups).
        //
        // This INSERT must succeed: any query under test that JOINs
        // `registered_sources` measures an empty table otherwise, and
        // assertions of *absence* ("no rows", "item hidden") then pass
        // vacuously — for the wrong reason, and they would keep passing if the
        // production query broke (#1252).
        //
        // The old statement violated the 0006 schema four ways at once
        // (missing NOT NULL `created_at` and `created_via`, `scan_depth` given
        // `1` against `CHECK (IN ('recursive','single'))`, and a non-existent
        // `organization_state` column), so it had never once inserted a row.
        //
        // What HID that was `INSERT OR IGNORE`, not the `.ok()` it was paired
        // with: `OR IGNORE` makes SQLite swallow the constraint violation
        // itself, so no error ever reaches sqlx and an `.expect()` here would
        // have been equally silent. Verified both ways — `OR IGNORE` with
        // `.expect()` still passes; the form below panics with
        // `NOT NULL constraint failed: registered_sources.created_at`.
        //
        // So idempotency is expressed as a bare `ON CONFLICT DO NOTHING`,
        // which suppresses only genuine uniqueness conflicts (the PK and
        // `UNIQUE(kind, path)`, both expected when this helper runs more than
        // once per test) while letting NOT NULL and CHECK violations surface.
        // That, not the `.expect()`, is what keeps this from drifting again.
        sqlx::query(
            "INSERT INTO registered_sources \
             (id, path, kind, scan_depth, created_at, created_via) \
             VALUES (?, '/test/root', 'inbox', 'recursive', \
             '2026-01-01T00:00:00Z', 'first_run') \
             ON CONFLICT DO NOTHING",
        )
        .bind(root_id)
        .execute(pool)
        .await
        .expect("test fixture: registered_sources INSERT must succeed");

        // Insert source group.
        sqlx::query(
            "INSERT INTO inbox_source_groups \
             (id, root_id, relative_path, discovered_at, last_scanned_at, child_count) \
             VALUES (?, ?, ?, '2025-10-10T20:00:00Z', '2025-10-10T20:00:00Z', 0)",
        )
        .bind(sg_id)
        .bind(root_id)
        .bind(relative_path)
        .execute(pool)
        .await
        .unwrap();

        // Insert inbox_item with source_group_id.
        sqlx::query(
            "INSERT INTO inbox_items \
             (id, root_id, relative_path, source_group_id, group_key, \
              discovered_at, last_scanned_at, state, lane) \
             VALUES (?, ?, ?, ?, '', \
                     '2025-10-10T20:00:00Z', '2025-10-10T20:00:00Z', \
                     'pending_classification', 'fits')",
        )
        .bind(item_id)
        .bind(root_id)
        .bind(relative_path)
        .bind(sg_id)
        .execute(pool)
        .await
        .unwrap();
    }

    /// #1252: guard the fixture's own precondition.
    ///
    /// `insert_source_group_with_item` seeds `registered_sources` because
    /// queries under test JOIN it. That INSERT silently inserted nothing for
    /// its whole existence, so every such JOIN was measuring an empty table
    /// and any assertion of absence passed vacuously.
    ///
    /// Asserting the row is present — rather than merely that the statement
    /// did not error — is the part that survives future schema drift, since
    /// a conflict-suppressing INSERT can succeed while writing nothing.
    #[tokio::test]
    async fn fixture_actually_seeds_registered_sources_1252() {
        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-fixture", "item-fixture", "root-fixture", "a/b")
            .await;

        let (count, path): (i64, String) = sqlx::query_as(
            "SELECT COUNT(*), COALESCE(MAX(path), '') FROM registered_sources WHERE id = ?",
        )
        .bind("root-fixture")
        .fetch_one(db.pool())
        .await
        .unwrap();

        assert_eq!(count, 1, "the fixture must actually create its registered_sources row");
        assert_eq!(path, "/test/root", "and it must be the row the helper claims to insert");
    }

    #[tokio::test]
    async fn t066_single_type_folder_produces_one_sub_item() {
        // A folder with only light frames → one single-type sub-item.
        // T070: lights need OBJECT+FILTER+EXPTIME to pass the mandatory-attr gate.
        let tmp = tempfile::tempdir().unwrap();
        write_fits_full(
            tmp.path(),
            "light_001.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        write_fits_full(
            tmp.path(),
            "light_002.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-t066-single", "item-t066-single", "root-sg1", "")
            .await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t066-single".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        // Exactly one classified sub-item in the source group.
        let sub_items =
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-single").await.unwrap();
        assert_eq!(sub_items.len(), 1, "single-type folder must produce exactly one sub-item");
        let si = &sub_items[0];
        assert_eq!(si.frame_type.as_deref(), Some("light"), "sub-item frame_type must be 'light'");
        assert!(si.group_key.starts_with("type=light"), "group_key must start with type=light");
        assert!(si.content_signature.is_some(), "sub-item must have a content_signature");
        assert_eq!(si.file_count, 2, "sub-item file_count must match files in the group");

        // Source group child_count updated.
        let sg =
            q_inbox::get_source_group_by_id(db.pool(), "sg-t066-single").await.unwrap().unwrap();
        assert_eq!(sg.child_count, 1, "source group child_count must be 1");
    }

    /// Spec 058 T031 / FR-003 / SC-002: a folder with N distinct groups yields
    /// exactly N items **and no aggregate**.
    ///
    /// The existing `t066_*` tests pin the N half, but they were written while
    /// the folder placeholder still existed — they counted sub-items beside an
    /// aggregate rather than instead of one. This asserts both halves together,
    /// through the post-FR-015 entry point: a bare source group with no item
    /// row, classified via `classify_source_group`.
    ///
    /// The no-aggregate half is asserted by comparing the UNFILTERED item count
    /// for the group against the sub-item count. `list_inbox_sub_items` filters
    /// `group_key != ''` in SQL, so asserting "no returned row has an empty
    /// group_key" against it would be vacuous — it cannot return one. Only the
    /// unfiltered `list_item_ids_for_source_group` can observe a resurrected
    /// parent, so the two counts must agree.
    #[tokio::test]
    async fn t031_two_frame_types_yield_two_items_and_no_aggregate() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "light.fits", "Light Frame");
        write_fits_with_imagetyp(tmp.path(), "dark.fits", "Dark Frame");

        let db = test_db().await;
        inbox_repo::upsert_inbox_source_group(
            db.pool(),
            &inbox_repo::UpsertSourceGroup {
                id: "sg-t031",
                root_id: "root-t031",
                relative_path: "",
                content_signature: Some("sig-t031"),
                format: Some("fits"),
                lane: Some("move"),
                file_count: 2,
            },
        )
        .await
        .unwrap();

        // No inbox_items row exists — the post-FR-015 shape scan now produces.
        let resp = classify_source_group(db.pool(), "sg-t031", tmp.path()).await.unwrap();
        assert_eq!(
            resp.materialized_sub_item_count, 2,
            "a folder holding lights and darks must materialize exactly two items"
        );

        let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t031").await.unwrap();
        assert_eq!(sub_items.len(), 2, "expected exactly two sub-items for this source group");

        let all_items =
            inbox_repo::list_item_ids_for_source_group(db.pool(), "sg-t031").await.unwrap();
        assert_eq!(
            all_items.len(),
            sub_items.len(),
            "every inbox_items row for this group must BE one of its sub-items; \
             a surplus row is an aggregate (group_key = ''), which FR-003 forbids"
        );
    }

    #[tokio::test]
    async fn t066_mixed_folder_produces_n_sub_items() {
        // A folder with lights + darks → two single-type sub-items.
        // T070: lights need OBJECT+FILTER+EXPTIME; darks need EXPTIME+GAIN.
        let tmp = tempfile::tempdir().unwrap();
        write_fits_full(
            tmp.path(),
            "light_ha.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        write_fits_full(
            tmp.path(),
            "dark_1.fits",
            "Dark Frame",
            None,
            None,
            Some(300.0),
            Some("100"),
        );
        write_fits_full(
            tmp.path(),
            "dark_2.fits",
            "Dark Frame",
            None,
            None,
            Some(300.0),
            Some("100"),
        );

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-t066-mixed", "item-t066-mixed", "root-sg2", "")
            .await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t066-mixed".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-mixed").await.unwrap();
        assert_eq!(sub_items.len(), 2, "mixed folder must produce one sub-item per frame type");

        let types: Vec<_> = sub_items.iter().filter_map(|s| s.frame_type.as_deref()).collect();
        assert!(types.contains(&"light"), "must have a light sub-item");
        assert!(types.contains(&"dark"), "must have a dark sub-item");

        // Each sub-item has its own group_key and content_signature.
        let keys: std::collections::HashSet<_> =
            sub_items.iter().map(|s| s.group_key.as_str()).collect();
        assert_eq!(keys.len(), 2, "each sub-item must have a distinct group_key");

        for si in &sub_items {
            assert!(si.content_signature.is_some(), "each sub-item must have a content_signature");
            // file_count per group (1 light, 2 darks).
            if si.frame_type.as_deref() == Some("light") {
                assert_eq!(si.file_count, 1);
            } else {
                assert_eq!(si.file_count, 2);
            }
        }

        // Source group child_count updated.
        let sg =
            q_inbox::get_source_group_by_id(db.pool(), "sg-t066-mixed").await.unwrap().unwrap();
        assert_eq!(sg.child_count, 2, "source group child_count must be 2");
    }

    #[tokio::test]
    async fn t066_rescan_determinism() {
        // Classifying unchanged content twice must produce identical group keys
        // and no duplicated sub-items (FR-042).
        // T070: lights need OBJECT+FILTER+EXPTIME; darks need EXPTIME+GAIN.
        let tmp = tempfile::tempdir().unwrap();
        write_fits_full(
            tmp.path(),
            "light_001.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        write_fits_full(
            tmp.path(),
            "dark_001.fits",
            "Dark Frame",
            None,
            None,
            Some(300.0),
            Some("100"),
        );

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-t066-determ", "item-t066-determ", "root-sg3", "")
            .await;

        // First classify.
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t066-determ".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let items_first =
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-determ").await.unwrap();
        let keys_first: Vec<String> = items_first.iter().map(|i| i.group_key.clone()).collect();
        let sigs_first: Vec<Option<String>> =
            items_first.iter().map(|i| i.content_signature.clone()).collect();

        // Second classify (force_rescan = true on unchanged content).
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t066-determ".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: true,
            },
        )
        .await
        .unwrap();

        let items_second =
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-determ").await.unwrap();
        let keys_second: Vec<String> = items_second.iter().map(|i| i.group_key.clone()).collect();
        let sigs_second: Vec<Option<String>> =
            items_second.iter().map(|i| i.content_signature.clone()).collect();

        // Same group_keys.
        assert_eq!(
            keys_first, keys_second,
            "rescan of unchanged content must produce identical group_keys (FR-042)"
        );
        // Same signatures.
        assert_eq!(
            sigs_first, sigs_second,
            "rescan of unchanged content must produce identical content_signatures (FR-042)"
        );
        // No duplicates — still exactly 2 sub-items.
        assert_eq!(items_second.len(), 2, "rescan must not create duplicate sub-items");
    }

    #[tokio::test]
    async fn t066_unclassifiable_file_goes_to_sentinel_bucket() {
        // A file with no IMAGETYP → one needs-review sub-item (spec 058 FR-028).
        let tmp = tempfile::tempdir().unwrap();
        // No IMAGETYP card.
        let path = tmp.path().join("mystery.fits");
        let mut data = vec![b' '; 2880];
        data[0..3].copy_from_slice(b"END");
        std::fs::write(&path, &data).unwrap();

        let db = test_db().await;
        insert_source_group_with_item(
            &db,
            "sg-t066-sentinel",
            "item-t066-sentinel",
            "root-sg4",
            "",
        )
        .await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t066-sentinel".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items =
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-sentinel").await.unwrap();
        assert_eq!(
            sub_items.len(),
            1,
            "unclassifiable file must produce one needs-review sub-item"
        );
        let si = &sub_items[0];
        assert_eq!(si.needs_review, 1, "unclassifiable file must be flagged needs_review");
        assert_eq!(
            si.group_key, GROUP_KEY_TYPE_UNKNOWN,
            "a file with no determinable frame type keys on the undetermined-type identity"
        );
        assert!(si.frame_type.is_none(), "needs-review sub-item must have no frame_type");
    }

    // ── T067: composite identity + signature stability (FR-042) ──────────────

    /// Write a minimal FITS file whose IMAGETYP + FILTER headers are embedded,
    /// allowing the grouping engine to distinguish the filter dimension.
    ///
    /// Unlike `write_fits_with_imagetyp`, this also embeds a FILTER card so that
    /// two files written with different filter values end up in different sub-groups.
    fn write_fits_with_filter(dir: &std::path::Path, name: &str, imagetyp: &str, filter: &str) {
        use std::io::Write as _;

        let path = dir.join(name);
        let mut data = vec![b' '; 2880];
        let mut idx = 0usize;

        let mut write_card = |card: &str| {
            let bytes = card.as_bytes();
            let len = bytes.len().min(80);
            data[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
            idx += 1;
        };

        write_card(&format!("{:<80}", format!("IMAGETYP= '{imagetyp:<8}'")));
        write_card(&format!("{:<80}", format!("FILTER  = '{filter:<8}'")));
        data[idx * 80..idx * 80 + 3].copy_from_slice(b"END");

        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(&data).unwrap();
    }

    /// T067-1 — Composite identity uniqueness.
    ///
    /// Two flat files that differ ONLY in the `FILTER` header (a grouping
    /// dimension) must materialise as **two distinct sub-items** with distinct
    /// `group_key`s. The identity triple `(root_id, relative_path, group_key)`
    /// must be unique across the pair (R-11).
    #[tokio::test]
    async fn t067_composite_identity_differs_by_grouping_dimension() {
        let tmp = tempfile::tempdir().unwrap();
        // Two flat files — same folder, same type, but different filters.
        // The flat recipe includes Filter as a dimension, so they split.
        write_fits_with_filter(tmp.path(), "flat_ha.fits", "Flat Frame", "Ha");
        write_fits_with_filter(tmp.path(), "flat_oiii.fits", "Flat Frame", "OIII");

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-t067-id", "item-t067-id", "root-t067a", "").await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t067-id".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-id").await.unwrap();

        // Two files in different filter groups → two sub-items.
        assert_eq!(
            sub_items.len(),
            2,
            "flat files differing only in FILTER must produce two distinct sub-items; got {sub_items:?}"
        );

        let keys: std::collections::HashSet<_> =
            sub_items.iter().map(|s| s.group_key.as_str()).collect();
        assert_eq!(
            keys.len(),
            2,
            "group_key must differ between the two filter groups — identity is not unique: {sub_items:?}"
        );

        // Both sub-items share the same (root_id, relative_path) — only group_key differs.
        for si in &sub_items {
            assert_eq!(si.root_id, "root-t067a");
            assert_eq!(si.relative_path, "");
            assert!(
                si.group_key.contains("filter="),
                "group_key must embed the filter dimension: {}",
                si.group_key
            );
        }

        // The two group_keys contain different filter values.
        let filter_values: Vec<_> = sub_items
            .iter()
            .map(|s| {
                s.group_key
                    .split('·')
                    .find(|seg| seg.starts_with("filter="))
                    .unwrap_or("filter=<missing>")
                    .to_owned()
            })
            .collect();
        assert_ne!(
            filter_values[0], filter_values[1],
            "the two group_keys must embed different filter tokens; both read: {}",
            filter_values[0]
        );
    }

    /// T067-2 — Per-sub-group signature correctness.
    ///
    /// Each sub-item's `content_signature` must equal
    /// `folder_signature(sorted(per-file sigs of only the files in that group))`
    /// (R-11). Two sub-groups in the same folder must therefore have **different**
    /// signatures because they cover different file sets.
    #[tokio::test]
    async fn t067_per_subgroup_signatures_differ_and_match_formula() {
        let tmp = tempfile::tempdir().unwrap();
        // One Ha flat and one OIII flat → two distinct groups.
        write_fits_with_filter(tmp.path(), "flat_ha.fits", "Flat Frame", "Ha");
        write_fits_with_filter(tmp.path(), "flat_oiii.fits", "Flat Frame", "OIII");

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-t067-sig", "item-t067-sig", "root-t067b", "").await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t067-sig".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-sig").await.unwrap();
        assert_eq!(sub_items.len(), 2, "expected two sub-items");

        // Both must have a non-empty content_signature.
        for si in &sub_items {
            assert!(
                si.content_signature.as_deref().is_some_and(|s| !s.is_empty()),
                "sub-item {} must have a non-empty content_signature",
                si.group_key
            );
        }

        // The two sub-groups share the same folder but different file sets →
        // their per-sub-group signatures must be distinct.
        let sig_a = sub_items[0].content_signature.as_deref().unwrap_or("");
        let sig_b = sub_items[1].content_signature.as_deref().unwrap_or("");
        assert_ne!(
            sig_a, sig_b,
            "two sub-groups covering different files must have distinct content_signatures"
        );

        // Verify each signature matches the formula: folder_signature(sorted per-file sigs).
        // We can do this by computing the expected signature for each group ourselves
        // and comparing — we know which file belongs to which group from the group_key.
        let ha_abs = tmp.path().join("flat_ha.fits");
        let oiii_abs = tmp.path().join("flat_oiii.fits");

        // Access signature primitives through the crate root (sibling module of classify).
        let ha_file_sig =
            crate::signature::file_signature(&ha_abs).expect("flat_ha.fits must be stat-able");
        let oiii_file_sig =
            crate::signature::file_signature(&oiii_abs).expect("flat_oiii.fits must be stat-able");

        let expected_ha_sig = crate::signature::folder_signature(vec![ha_file_sig]);
        let expected_oiii_sig = crate::signature::folder_signature(vec![oiii_file_sig]);

        // Locate which sub-item corresponds to which filter.
        let ha_item = sub_items
            .iter()
            .find(|s| s.group_key.contains("filter=ha"))
            .expect("must find Ha sub-item by group_key");
        let oiii_item = sub_items
            .iter()
            .find(|s| s.group_key.contains("filter=oiii"))
            .expect("must find OIII sub-item by group_key");

        assert_eq!(
            ha_item.content_signature.as_deref().unwrap_or(""),
            expected_ha_sig,
            "Ha sub-item signature must equal folder_signature(sorted per-file sigs of Ha group)"
        );
        assert_eq!(
            oiii_item.content_signature.as_deref().unwrap_or(""),
            expected_oiii_sig,
            "OIII sub-item signature must equal folder_signature(sorted per-file sigs of OIII group)"
        );
    }

    /// astro_plan-2xe8i review: an extracted master that sorts BEFORE a child
    /// file is skipped, and the child must keep its OWN signature and size.
    /// Before the fix `materialize_sub_items_tx` indexed the unfiltered path
    /// list by record position, so the flat got the master's identity.
    #[tokio::test]
    async fn skipped_master_does_not_shift_child_signature_or_size() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "a_master_dark.fits", "Master Dark");
        write_fits_with_filter(tmp.path(), "b_flat.fits", "Flat Frame", "Ha");
        // Give the two files different sizes.
        {
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(tmp.path().join("b_flat.fits"))
                .unwrap();
            f.write_all(&vec![b' '; 2880]).unwrap();
        }
        let flat_abs = tmp.path().join("b_flat.fits");
        let master_abs = tmp.path().join("a_master_dark.fits");
        let flat_size = i64::try_from(std::fs::metadata(&flat_abs).unwrap().len()).unwrap();
        let master_size = i64::try_from(std::fs::metadata(&master_abs).unwrap().len()).unwrap();
        assert_ne!(flat_size, master_size);

        // Item classify, then the group command: each skips the stored master
        // and gives the flat its own identity.
        for (sg, by_group) in [("sg-skip-master", false), ("sg-skip-master-g", true)] {
            let db = test_db().await;
            insert_source_group_with_item(&db, sg, "item-skip-master", "root-sm", "").await;
            assert_eq!(
                store_scanned_masters(&db, "root-sm", tmp.path()).await,
                ["a_master_dark.fits"]
            );
            if by_group {
                classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            } else {
                classify(
                    db.pool(),
                    ClassifyRequest {
                        inbox_item_id: "item-skip-master".to_owned(),
                        root_absolute_path: tmp.path().to_owned(),
                        force_rescan: false,
                    },
                )
                .await
                .unwrap();
            }

            let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
            assert_eq!(sub_items.len(), 1, "{sg}: only the flat becomes a child");
            let child = &sub_items[0];

            let flat_sig = crate::signature::file_signature(&flat_abs).unwrap();
            assert_eq!(
                child.content_signature.as_deref(),
                Some(crate::signature::folder_signature(vec![flat_sig]).as_str()),
                "{sg}: the child signature must be the flat's, not the master's"
            );
            let meta = inbox_repo::get_file_metadata_conn(
                db.pool().acquire().await.unwrap().as_mut(),
                &child.id,
                "b_flat.fits",
            )
            .await
            .unwrap()
            .expect("child metadata row for b_flat.fits");
            assert_eq!(meta.file_size_bytes, Some(flat_size), "{sg}: the child size is the flat's");
        }
    }

    /// astro_plan-2xe8i review: the child-row writer does no filesystem I/O.
    /// It stores the identity the caller read before the transaction, even
    /// when the file is gone by the time the rows are written.
    #[tokio::test]
    async fn materialize_sub_items_tx_uses_caller_identity_not_disk() {
        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-no-io", "item-no-io", "root-no-io", "").await;
        let sig = [7u8; 32];
        let identity = FileIdentity {
            signature: Some(sig),
            size_bytes: Some(12_345),
            mtime: Some("2026-01-01T00:00:00Z".to_owned()),
        };
        let records = vec![("gone.fits".to_owned(), Some(FrameType::Dark), None)];

        let mut tx = db.pool().begin().await.unwrap();
        let plan = plan_sub_items(std::slice::from_ref(&identity), &records);
        materialize_sub_items_tx(
            &mut tx,
            "sg-no-io",
            "root-no-io",
            "",
            "fits",
            &plan,
            &HashMap::new(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-no-io").await.unwrap();
        assert_eq!(sub_items.len(), 1);
        assert_eq!(
            sub_items[0].content_signature.as_deref(),
            Some(crate::signature::folder_signature(vec![sig]).as_str())
        );
        let meta = inbox_repo::get_file_metadata_conn(
            db.pool().acquire().await.unwrap().as_mut(),
            &sub_items[0].id,
            "gone.fits",
        )
        .await
        .unwrap()
        .expect("child metadata row");
        assert_eq!(meta.file_size_bytes, Some(12_345));
        assert_eq!(meta.file_mtime.as_deref(), Some("2026-01-01T00:00:00Z"));
    }

    /// The phase 2 recheck refuses a scan the folder no longer matches: a
    /// changed size, an added file and a removed file.
    #[test]
    fn folder_unchanged_detects_changed_added_and_removed_files() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "a.fits", "Light Frame");
        let path = tmp.path().join("a.fits");
        let files = vec![(path.clone(), read_file_identity(&path))];
        assert!(folder_unchanged(tmp.path(), false, &files));

        write_fits_with_imagetyp(tmp.path(), "b.fits", "Light Frame");
        assert!(!folder_unchanged(tmp.path(), false, &files), "an added file must be detected");
        std::fs::remove_file(tmp.path().join("b.fits")).unwrap();
        assert!(folder_unchanged(tmp.path(), false, &files));

        std::fs::write(&path, b"shorter").unwrap();
        assert!(!folder_unchanged(tmp.path(), false, &files), "a size change must be detected");
        std::fs::remove_file(&path).unwrap();
        assert!(!folder_unchanged(tmp.path(), false, &files), "a removed file must be detected");
    }

    /// T067-3 — Rescan determinism (the key FR-042 property).
    ///
    /// Classifying identical content twice must yield:
    /// - identical `group_key` for every sub-item,
    /// - identical `content_signature` for every sub-item, and
    /// - **no new rows** (the UNIQUE constraint absorbs the upsert).
    ///
    /// This extends the existing `t066_rescan_determinism` test with an explicit
    /// filter-split scenario (two sub-items) and asserts the count stays at two.
    #[tokio::test]
    async fn t067_rescan_determinism_no_item_churn() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_filter(tmp.path(), "flat_ha.fits", "Flat Frame", "Ha");
        write_fits_with_filter(tmp.path(), "flat_oiii.fits", "Flat Frame", "OIII");

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-t067-redet", "item-t067-redet", "root-t067c", "")
            .await;

        // First classify.
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t067-redet".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let first = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-redet").await.unwrap();
        let first_keys: Vec<_> = first.iter().map(|s| s.group_key.clone()).collect();
        let first_sigs: Vec<_> = first.iter().map(|s| s.content_signature.clone()).collect();

        // Second classify — force rescan, same files on disk.
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t067-redet".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: true,
            },
        )
        .await
        .unwrap();

        let second = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-redet").await.unwrap();
        let second_keys: Vec<_> = second.iter().map(|s| s.group_key.clone()).collect();
        let second_sigs: Vec<_> = second.iter().map(|s| s.content_signature.clone()).collect();

        // Count must not grow.
        assert_eq!(
            second.len(),
            2,
            "rescan must not create duplicate sub-items; expected 2, got {}",
            second.len()
        );

        // Keys and signatures must be bitwise identical.
        assert_eq!(
            first_keys, second_keys,
            "rescan of unchanged content must produce identical group_keys (FR-042)"
        );
        assert_eq!(
            first_sigs, second_sigs,
            "rescan of unchanged content must produce identical content_signatures (FR-042)"
        );
    }

    /// T067-4 — Correct churn on change.
    ///
    /// When a file's metadata moves it to a different sub-group (here: we replace
    /// a file on disk with a different FILTER header so the extractor sees a new
    /// value), the affected sub-group signatures must change after the next
    /// classify.  Specifically:
    ///
    /// - The old sub-group (Ha) now has zero files → it must be absent from the
    ///   live sub-item list (not left as a stale row).
    /// - The new sub-group (SII) appears with the moved file.
    /// - The untouched group (OIII, flat_b) has a stable signature.
    ///
    /// This models the "file whose metadata/override moves it to a different group
    /// changes both its old and new sub-group signatures" requirement (R-11).
    ///
    /// # KNOWN BUG (production code)
    ///
    /// `materialize_sub_items` (classify.rs) uses `upsert_inbox_sub_item` which
    /// runs `ON CONFLICT … DO UPDATE` for groups that still exist after the rescan,
    /// but **never deletes rows for groups that have become empty**.  After flat_a
    /// moves from Ha→SII, the Ha row persists in `inbox_items` with its old
    /// `file_count = 1` — it is never cleaned up.
    ///
    /// Expected result: 2 sub-items (OIII + SII) after the rescan.
    /// Actual result:   3 sub-items (Ha stale + OIII + SII) — the Ha row survives.
    ///
    /// The failing assertion below (`ha_after.is_none()`) documents this bug.
    /// Fix required: after upserting the current groups, delete `inbox_items` rows
    /// belonging to this `source_group_id` whose `group_key` is NOT in the current
    /// set (i.e. `DELETE … WHERE source_group_id = ? AND group_key NOT IN (…)`).
    #[tokio::test]
    async fn t067_churn_on_metadata_change_updates_group_signatures() {
        let tmp = tempfile::tempdir().unwrap();
        // Initial state: Ha flat + OIII flat → two sub-items.
        write_fits_with_filter(tmp.path(), "flat_a.fits", "Flat Frame", "Ha");
        write_fits_with_filter(tmp.path(), "flat_b.fits", "Flat Frame", "OIII");

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-t067-churn", "item-t067-churn", "root-t067d", "")
            .await;

        // First classify: Ha group (flat_a) + OIII group (flat_b).
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t067-churn".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let first = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-churn").await.unwrap();
        assert_eq!(first.len(), 2, "initial classify: two filter groups");

        let ha_sig_before = first
            .iter()
            .find(|s| s.group_key.contains("filter=ha"))
            .expect("Ha sub-item must exist after first classify")
            .content_signature
            .clone();

        // Change flat_a on disk: overwrite with SII filter header so it moves groups.
        write_fits_with_filter(tmp.path(), "flat_a.fits", "Flat Frame", "SII");
        // app_core_targets::metadata_cache::cached_extract keys on (path, mtime,
        // size); this rewrite keeps flat_a.fits at the same fixed 2880-byte
        // length, so mtime is the only thing that can bust the cache. Its key
        // truncates mtime to whole seconds (metadata_cache.rs's documented,
        // accepted same-second/same-size collision risk), and a fast test can
        // complete both writes within one wall-clock second on some CI
        // runners — a real re-scan is never this fast, so explicitly advance
        // the mtime to model realistic elapsed time and make the assertion
        // deterministic across platforms rather than racing the clock.
        // A read-only handle (`File::open`) is enough for `set_modified` on
        // POSIX, but Windows requires FILE_WRITE_ATTRIBUTES access, which
        // only a writable handle carries — `write(true)` opens for write
        // without truncating (the file's freshly-written SII content is left
        // intact) and gives a handle valid on all platforms.
        let flat_a_path = tmp.path().join("flat_a.fits");
        std::fs::OpenOptions::new()
            .write(true)
            .open(&flat_a_path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))
            .unwrap();

        // Second classify: now Ha is gone, OIII remains, SII appears.
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t067-churn".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: true,
            },
        )
        .await
        .unwrap();

        let second = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-churn").await.unwrap();

        // SII sub-item must now exist (new group from the moved file).
        let sii_after = second.iter().find(|s| s.group_key.contains("filter=sii"));
        assert!(
            sii_after.is_some(),
            "SII sub-item must appear after flat_a was rewritten with FILTER=SII; \
             got sub-items: {second:?}"
        );

        // OIII sub-item must still exist and its signature must be unchanged
        // (flat_b was not touched).
        let oiii_before = first
            .iter()
            .find(|s| s.group_key.contains("filter=oiii"))
            .expect("OIII sub-item must exist after first classify");
        let oiii_after = second
            .iter()
            .find(|s| s.group_key.contains("filter=oiii"))
            .expect("OIII sub-item must still exist after second classify");
        assert_eq!(
            oiii_before.content_signature, oiii_after.content_signature,
            "OIII sub-item signature must be stable when its files are unchanged"
        );

        // The new SII sub-item's signature must differ from the old Ha signature
        // because the file was rewritten on disk (different content → different file sig).
        let sii_sig = sii_after.unwrap().content_signature.as_deref().unwrap_or("");
        assert_ne!(
            ha_sig_before.as_deref().unwrap_or(""),
            sii_sig,
            "SII sub-item signature must differ from the old Ha signature after the file changed"
        );

        // ── BUG ASSERTION (will fail until production code is fixed) ───────────
        //
        // After flat_a moved from Ha→SII, the Ha row must be purged.
        // Currently `materialize_sub_items` never deletes stale group rows, so
        // the Ha row survives.  Expected: 2 sub-items.  Actual (buggy): 3.
        let ha_after = second.iter().find(|s| s.group_key.contains("filter=ha"));
        assert!(
            ha_after.is_none(),
            "BUG: Ha sub-item must be absent after flat_a moved to SII (R-11 correct churn). \
             materialize_sub_items must delete inbox_items rows for groups no longer in \
             the current scan. Got stale row: {ha_after:?}. \
             All sub-items after rescan: {second:?}"
        );
    }

    #[tokio::test]
    async fn t066_no_source_group_does_not_create_sub_items() {
        // Items without a source_group_id (legacy or pre-T065 scan) must not
        // have sub-items created — the materialization is skipped gracefully.
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

        let db = test_db().await;
        // Insert WITHOUT a source_group_id (legacy path via insert_inbox_item).
        let item_id = "item-t066-legacy";
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id: item_id,
                root_id: "root-legacy",
                relative_path: "",
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: item_id.to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        // No source group → no sub-items (can't list, so just verify classify
        // returned normally without error; no assertion on sub-items needed).
        // The classify response should still show single_type.
        let cached = repo::get_classification(db.pool(), item_id).await.unwrap();
        assert!(cached.is_some(), "classification must be persisted");
    }

    // ── T070 tests — mandatory-attribute gate ────────────────────────────────

    /// Write a FITS file with optional header cards (imagetyp, object, filter,
    /// exptime, gain).  Used for the T070 mandatory-attribute gate tests.
    fn write_fits_full(
        dir: &Path,
        name: &str,
        imagetyp: &str,
        object: Option<&str>,
        filter: Option<&str>,
        exptime: Option<f64>,
        gain: Option<&str>,
    ) {
        use std::io::Write as _;

        let path = dir.join(name);
        let mut block = vec![b' '; 2880];
        let mut idx = 0usize;
        let mut write_card = |card: String| {
            let bytes = card.as_bytes();
            let len = bytes.len().min(80);
            block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
            idx += 1;
        };
        write_card(format!("{:<80}", format!("IMAGETYP= '{imagetyp:<8}'")));
        if let Some(v) = object {
            write_card(format!("{:<80}", format!("OBJECT  = '{v}'")));
        }
        if let Some(v) = filter {
            write_card(format!("{:<80}", format!("FILTER  = '{v}'")));
        }
        if let Some(v) = exptime {
            write_card(format!("{:<80}", format!("EXPTIME = {v}")));
        }
        if let Some(v) = gain {
            write_card(format!("{:<80}", format!("GAIN    = {v}")));
        }
        block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(&block).unwrap();
    }

    /// T070/FR-047/FR-048: a light frame missing `target` (no OBJECT header)
    /// must be flagged needs_review.
    #[tokio::test]
    async fn t070_light_missing_target_goes_to_sentinel() {
        let tmp = tempfile::tempdir().unwrap();
        // Light with filter + exptime but NO OBJECT → target is missing.
        write_fits_full(
            tmp.path(),
            "light_no_target.fits",
            "Light Frame",
            None, // no OBJECT
            Some("Ha"),
            Some(300.0),
            Some("100"),
        );

        let db = test_db().await;
        insert_source_group_with_item(
            &db,
            "sg-t070-light-no-target",
            "item-t070-light-no-target",
            "root-t070a",
            "",
        )
        .await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t070-light-no-target".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items =
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t070-light-no-target").await.unwrap();
        assert_eq!(
            sub_items.len(),
            1,
            "light missing target must produce one needs-review sub-item"
        );
        assert_eq!(
            sub_items[0].needs_review, 1,
            "light missing target must be flagged needs_review"
        );
        assert!(
            sub_items[0].group_key.starts_with("type=light"),
            "needs-review does not erase classification identity: {}",
            sub_items[0].group_key
        );
        assert!(sub_items[0].frame_type.is_none(), "needs-review sub-item must have no frame_type");
    }

    /// FR-047/FR-049: `target` is mandatory for lights but is NOT a grouping
    /// dimension (`Dimension` has no Target variant), so a light with OBJECT
    /// and one without collapse into a single `group_key`. The group's verdict
    /// must therefore be the OR across its files, not whichever file the
    /// scanner enumerated first — otherwise a file missing a mandatory
    /// attribute rides a resolved sibling's row past the confirm gate.
    ///
    /// Asserted in both enumeration orders because the defect this pins was
    /// filename-order-dependent.
    ///
    /// The cardinality is asserted deliberately. On `main` the sentinel
    /// `__needs_review__` key made this folder TWO sub-items — the resolved
    /// sibling stayed independently confirmable, and only the offender was
    /// gated. Folding onto the shared natural key makes it ONE, which gates
    /// the resolved frames too and drops the folder out of
    /// `exclude_split_placeholder!`'s `COUNT(DISTINCT group_key) > 1` bound.
    /// That is a real behaviour change, accepted because the sentinel's
    /// uniqueness-discriminator role is what let a file missing a mandatory
    /// attribute become confirmable on filename order alone. Separating the two
    /// again needs a grouping dimension for the missing attribute, which is a
    /// spec decision (CHK003), not a local fix — so pin the number here and
    /// make any future change to it deliberate.
    #[tokio::test]
    async fn light_missing_target_keeps_needs_review_beside_a_resolved_sibling() {
        for (ok_name, bad_name) in
            [("a_ok.fits", "b_no_object.fits"), ("z_ok.fits", "a_no_object.fits")]
        {
            let tmp = tempfile::tempdir().unwrap();
            // Identical on every grouping dimension; differ only in OBJECT.
            write_fits_full(
                tmp.path(),
                ok_name,
                "Light Frame",
                Some("M31"),
                Some("Ha"),
                Some(300.0),
                Some("100"),
            );
            write_fits_full(
                tmp.path(),
                bad_name,
                "Light Frame",
                None,
                Some("Ha"),
                Some(300.0),
                Some("100"),
            );

            let db = test_db().await;
            insert_source_group_with_item(
                &db,
                "sg-mixed-obj",
                "item-mixed-obj",
                "root-mixed-obj",
                "",
            )
            .await;

            classify(
                db.pool(),
                ClassifyRequest {
                    inbox_item_id: "item-mixed-obj".to_owned(),
                    root_absolute_path: tmp.path().to_owned(),
                    force_rescan: false,
                },
            )
            .await
            .unwrap();

            let sub_items =
                inbox_repo::list_inbox_sub_items(db.pool(), "sg-mixed-obj").await.unwrap();
            assert!(
                sub_items.iter().any(|s| s.needs_review == 1),
                "a light missing its mandatory OBJECT must stay flagged when a resolved sibling \
                 shares its group_key (order: {ok_name} / {bad_name}); got {:?}",
                sub_items.iter().map(|s| (&s.group_key, s.needs_review)).collect::<Vec<_>>()
            );
            assert_eq!(
                sub_items.len(),
                1,
                "the two files share one classification identity, so they are ONE sub-item — \
                 changing this changes whether the folder counts as split (order: {ok_name} / \
                 {bad_name}); got {:?}",
                sub_items.iter().map(|s| (&s.group_key, s.needs_review)).collect::<Vec<_>>()
            );
        }
    }

    /// T070/FR-047/FR-048: a dark frame missing `exposureS` must route to the
    /// needs-review sub-item.
    #[tokio::test]
    async fn t070_dark_missing_exposure_goes_to_sentinel() {
        let tmp = tempfile::tempdir().unwrap();
        // Dark with gain but NO EXPTIME → exposureS is missing.
        write_fits_full(
            tmp.path(),
            "dark_no_exp.fits",
            "Dark Frame",
            None,
            None,
            None, // no EXPTIME
            Some("100"),
        );

        let db = test_db().await;
        insert_source_group_with_item(
            &db,
            "sg-t070-dark-no-exp",
            "item-t070-dark-no-exp",
            "root-t070b",
            "",
        )
        .await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t070-dark-no-exp".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items =
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t070-dark-no-exp").await.unwrap();
        assert_eq!(
            sub_items.len(),
            1,
            "dark missing exposure must produce one needs-review sub-item"
        );
        assert_eq!(
            sub_items[0].needs_review, 1,
            "dark missing exposure must be flagged needs_review"
        );
    }

    /// T070: check_mandatory_missing for various frame types.
    #[test]
    fn t070_mandatory_set_for_frame_types() {
        use metadata_core::FrameType;

        // light: frameType + target + filter + exposureS
        let set = mandatory_set_for(FrameType::Light);
        assert!(set.contains(&"target"), "light must require target");
        assert!(set.contains(&"filter"), "light must require filter");
        assert!(set.contains(&"exposureS"), "light must require exposureS");
        assert!(set.contains(&"frameType"), "light must require frameType");

        // dark: frameType + exposureS + gain (no target/filter)
        let set = mandatory_set_for(FrameType::Dark);
        assert!(set.contains(&"exposureS"), "dark must require exposureS");
        assert!(set.contains(&"gain"), "dark must require gain");
        assert!(!set.contains(&"target"), "dark must NOT require target");
        assert!(!set.contains(&"filter"), "dark must NOT require filter");

        // bias: frameType + gain (no exposure/filter/target)
        let set = mandatory_set_for(FrameType::Bias);
        assert!(set.contains(&"gain"), "bias must require gain");
        assert!(!set.contains(&"exposureS"), "bias must NOT require exposureS");

        // flat: frameType + filter
        let set = mandatory_set_for(FrameType::Flat);
        assert!(set.contains(&"filter"), "flat must require filter");
        assert!(!set.contains(&"gain"), "flat must NOT require gain by default");
    }

    /// Issue #1132: `target_missing` is the single formula both mandatory
    /// gates share for the `target` key (R-14/R-17). Pins the semantics:
    /// resolution (coordinate or user pick) OR a non-empty, trimmed OBJECT
    /// satisfies the requirement; neither does not.
    #[test]
    fn target_missing_r17_semantics() {
        assert!(target_missing(None, false), "unresolved + no OBJECT is missing");
        assert!(target_missing(Some(""), false), "unresolved + empty OBJECT is missing");
        assert!(
            target_missing(Some("   "), false),
            "unresolved + whitespace-only OBJECT is missing"
        );
        assert!(
            !target_missing(Some("M 42"), false),
            "unresolved + non-empty OBJECT is not missing"
        );
        // R-17: coordinate/user resolution alone satisfies the requirement, even
        // with no OBJECT header at all — the case #1131's equivalence test
        // cannot exercise and #1132 flags as currently unreachable in production.
        assert!(!target_missing(None, true), "resolved + no OBJECT is not missing");
        assert!(!target_missing(Some(""), true), "resolved + empty OBJECT is not missing");
    }

    /// T070: check_mandatory_missing correctly flags absent attributes.
    #[test]
    fn t070_check_mandatory_missing_light() {
        use metadata_core::{FrameType, RawFileMetadata};

        // Light with no OBJECT, no filter, no exposure → target+filter+exposureS missing.
        let raw = RawFileMetadata::default();
        let missing = check_mandatory_missing(FrameType::Light, Some(&raw), false);
        assert!(missing.contains(&"target".to_owned()), "target must be missing: {missing:?}");
        assert!(missing.contains(&"filter".to_owned()), "filter must be missing: {missing:?}");
        assert!(
            missing.contains(&"exposureS".to_owned()),
            "exposureS must be missing: {missing:?}"
        );
        assert!(!missing.contains(&"frameType".to_owned()), "frameType must not be missing");

        // Light with all mandatory attrs present.
        let raw_full = RawFileMetadata {
            object: Some("M42".to_owned()),
            filter: Some("Ha".to_owned()),
            exposure: Some("300".to_owned()),
            ..Default::default()
        };
        let missing_full = check_mandatory_missing(FrameType::Light, Some(&raw_full), false);
        assert!(
            missing_full.is_empty(),
            "fully-attributed light must have no missing attrs: {missing_full:?}"
        );
    }

    /// Write a dark-frame fixture with mandatory (EXPTIME/GAIN) plus a
    /// `SET-TEMP` card (spec 041 T081/T062 — sensor set-temperature).
    fn write_fits_dark_with_temp(
        dir: &Path,
        name: &str,
        exptime: f64,
        gain: &str,
        set_temp_c: f64,
    ) {
        let path = dir.join(name);
        let mut block = vec![b' '; 2880];
        let mut idx = 0usize;
        let mut write_card = |card: String| {
            let bytes = card.as_bytes();
            let len = bytes.len().min(80);
            block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
            idx += 1;
        };
        write_card(format!("{:<80}", "IMAGETYP= 'Dark Frame'"));
        write_card(format!("{:<80}", format!("EXPTIME = {exptime}")));
        write_card(format!("{:<80}", format!("GAIN    = {gain}")));
        write_card(format!("{:<80}", format!("SET-TEMP= {set_temp_c}")));
        block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
        let mut f = std::fs::File::create(path).unwrap();
        std::io::Write::write_all(&mut f, &block).unwrap();
    }

    /// Write a light-frame fixture with mandatory (OBJECT/FILTER/EXPTIME) plus
    /// decimal `RA`/`DEC` cards (spec 041 T081/T062 — pointing).
    fn write_fits_light_with_pointing(
        dir: &Path,
        name: &str,
        object: &str,
        filter: &str,
        exptime: f64,
        ra_deg: f64,
        dec_deg: f64,
    ) {
        let path = dir.join(name);
        let mut block = vec![b' '; 2880];
        let mut idx = 0usize;
        let mut write_card = |card: String| {
            let bytes = card.as_bytes();
            let len = bytes.len().min(80);
            block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
            idx += 1;
        };
        write_card(format!("{:<80}", "IMAGETYP= 'Light Frame'"));
        write_card(format!("{:<80}", format!("OBJECT  = '{object}'")));
        write_card(format!("{:<80}", format!("FILTER  = '{filter}'")));
        write_card(format!("{:<80}", format!("EXPTIME = {exptime}")));
        write_card(format!("{:<80}", format!("RA      = {ra_deg}")));
        write_card(format!("{:<80}", format!("DEC     = {dec_deg}")));
        block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
        let mut f = std::fs::File::create(path).unwrap();
        std::io::Write::write_all(&mut f, &block).unwrap();
    }

    /// T081 (spec 041 FR-035–FR-040): darks that differ only by `SET-TEMP`
    /// must split into distinct grouping sub-items. Before T081,
    /// `build_frame_metadata` hardcoded `set_temp_c: None`, so the `SetTemp`
    /// grouping dimension always collapsed to the same sentinel bucket and
    /// these two darks would have merged into one sub-item.
    #[tokio::test]
    async fn t081_darks_differing_by_set_temp_produce_two_sub_items() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_dark_with_temp(tmp.path(), "dark_cold.fits", 300.0, "100", -10.0);
        write_fits_dark_with_temp(tmp.path(), "dark_warm.fits", 300.0, "100", -20.0);

        let db = test_db().await;
        insert_source_group_with_item(
            &db,
            "sg-t081-dark-temp",
            "item-t081-dark-temp",
            "root-t081a",
            "",
        )
        .await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t081-dark-temp".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items =
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t081-dark-temp").await.unwrap();
        assert_eq!(
            sub_items.len(),
            2,
            "darks at two SET-TEMP values must produce two distinct sub-items; got {sub_items:?}"
        );
        let keys: std::collections::HashSet<_> =
            sub_items.iter().map(|s| s.group_key.as_str()).collect();
        assert_eq!(keys.len(), 2, "group_key must differ between the two SET-TEMP groups");
        for si in &sub_items {
            assert_eq!(si.needs_review, 0, "darks must classify, not need review");
            assert!(
                si.group_key.contains("set_temp="),
                "group_key must embed the set_temp dimension: {}",
                si.group_key
            );
        }
    }

    /// T081 (spec 041 FR-035–FR-040): lights that differ only by pointing
    /// (RA/DEC) must split into distinct grouping sub-items. Before T081,
    /// `build_frame_metadata` hardcoded `ra_deg`/`dec_deg: None`, so the
    /// `Pointing` grouping dimension always collapsed to the same sentinel
    /// bucket and these two lights would have merged into one sub-item.
    #[tokio::test]
    async fn t081_lights_differing_by_pointing_produce_two_sub_items() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_light_with_pointing(tmp.path(), "light_a.fits", "M42", "Ha", 300.0, 10.0, 5.0);
        write_fits_light_with_pointing(tmp.path(), "light_b.fits", "M42", "Ha", 300.0, 50.0, -5.0);

        let db = test_db().await;
        insert_source_group_with_item(
            &db,
            "sg-t081-light-ptg",
            "item-t081-light-ptg",
            "root-t081b",
            "",
        )
        .await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t081-light-ptg".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items =
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t081-light-ptg").await.unwrap();
        assert_eq!(
            sub_items.len(),
            2,
            "lights at two pointings must produce two distinct sub-items; got {sub_items:?}"
        );
        let keys: std::collections::HashSet<_> =
            sub_items.iter().map(|s| s.group_key.as_str()).collect();
        assert_eq!(keys.len(), 2, "group_key must differ between the two pointing groups");
        for si in &sub_items {
            assert_eq!(si.needs_review, 0, "lights must classify, not need review");
            assert!(
                si.group_key.contains("pointing="),
                "group_key must embed the pointing dimension: {}",
                si.group_key
            );
        }
    }

    // ── T077 / FR-054: plan_open legacy items are not re-split ─────────────────

    /// A legacy item (already carrying a migration-assigned `source_group_id`,
    /// as migration 0049 gives every pre-existing row — see
    /// `InboxItemRow::source_group_id`) that is currently `plan_open` must NOT
    /// be split into single-type sub-items when classify runs again. This
    /// protects the plan's 1:1 link to the single legacy sub-item (FR-054):
    /// splitting mid-plan would leave the open plan pointing at a folder-level
    /// item while new sibling sub-items appeared underneath it.
    #[tokio::test]
    async fn t077_plan_open_legacy_item_is_not_split_while_plan_open() {
        let tmp = tempfile::tempdir().unwrap();
        // A mixed folder (light + dark) so a real split would be observable
        // (two sub-items) if the guard were missing.
        write_fits_full(
            tmp.path(),
            "light_001.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        write_fits_full(
            tmp.path(),
            "dark_001.fits",
            "Dark Frame",
            None,
            None,
            Some(300.0),
            Some("100"),
        );

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-t077-open", "item-t077-open", "root-t077-open", "")
            .await;

        // Simulate the migration 0049 legacy state: item already carries a
        // source_group_id (set above) but is currently plan_open.
        inbox_repo::update_inbox_item_state(db.pool(), "item-t077-open", "plan_open")
            .await
            .unwrap();

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t077-open".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t077-open").await.unwrap();
        assert!(
            sub_items.is_empty(),
            "plan_open legacy item must not be split into sub-items while its plan is open; \
             got {sub_items:?}"
        );

        // The parent item itself must still exist and stay in whatever state
        // classify leaves non-split items in (it is not force-kept at
        // plan_open by classify — the plan_listener owns that transition —
        // but no sub-items must exist underneath it).
        let item = inbox_repo::get_inbox_item(db.pool(), "item-t077-open").await.unwrap();
        assert_eq!(item.source_group_id.as_deref(), Some("sg-t077-open"));
    }

    /// Once a plan_open item's plan resolves or is discarded (simulated here by
    /// directly flipping the state the way `plan_listener::transition_via_plan_id`
    /// does), the next classify call must re-derive it into proper single-type
    /// sub-items — filesystem-free in the sense that no fresh disk scan or
    /// migration re-run is required beyond the item's own already-persisted
    /// `source_group_id` link; classify reads the same on-disk files it always
    /// does, it just now applies the T066 split it skipped while plan_open.
    #[tokio::test]
    async fn t077_plan_open_item_re_derives_into_sub_items_after_plan_closes() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_full(
            tmp.path(),
            "light_001.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        write_fits_full(
            tmp.path(),
            "dark_001.fits",
            "Dark Frame",
            None,
            None,
            Some(300.0),
            Some("100"),
        );

        let db = test_db().await;
        insert_source_group_with_item(
            &db,
            "sg-t077-closed",
            "item-t077-closed",
            "root-t077-closed",
            "",
        )
        .await;

        inbox_repo::update_inbox_item_state(db.pool(), "item-t077-closed", "plan_open")
            .await
            .unwrap();

        // First classify while plan_open: must not split (guard under test).
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t077-closed".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();
        assert!(
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t077-closed").await.unwrap().is_empty(),
            "must not split while plan_open"
        );

        // Simulate the plan closing (discard or non-applied terminal state):
        // plan_listener::transition_via_plan_id flips the item back to
        // "classified" and deletes the inbox_plan_links row.
        inbox_repo::update_inbox_item_state(db.pool(), "item-t077-closed", "classified")
            .await
            .unwrap();

        // Next classify (force_rescan to bypass the content_signature cache,
        // which would otherwise short-circuit before reaching the T066 split
        // step since the folder contents did not change).
        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-t077-closed".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: true,
            },
        )
        .await
        .unwrap();

        let sub_items =
            inbox_repo::list_inbox_sub_items(db.pool(), "sg-t077-closed").await.unwrap();
        assert_eq!(
            sub_items.len(),
            2,
            "once the plan closes, the next classify must re-derive the legacy item into \
             single-type sub-items (light + dark); got {sub_items:?}"
        );
        let frame_types: std::collections::HashSet<_> =
            sub_items.iter().filter_map(|s| s.frame_type.as_deref()).collect();
        assert_eq!(
            frame_types,
            std::collections::HashSet::from(["light", "dark"]),
            "re-derived sub-items must cover both frame types present in the folder"
        );
    }

    /// Baseline for the two link tests below: a real FITS file in the folder
    /// IS enumerated, so a later assertion of "not enumerated" is evidence of
    /// the link gate rather than of a broken walker.
    #[test]
    fn real_fits_file_is_enumerated() {
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "real.fits", "LIGHT");

        let found = enumerate_fits_files(tmp.path());
        assert_eq!(found.len(), 1, "a real FITS file in the folder must be enumerated");
    }

    /// Issue #1233: a symlink to a FITS file outside the inbox folder must not
    /// be pulled into classification. `is_file()` resolves the link, so the
    /// explicit link gate is what refuses it.
    #[cfg(unix)]
    #[test]
    fn symlinked_fits_file_is_not_enumerated() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        write_fits_with_imagetyp(&outside, "elsewhere.fits", "LIGHT");

        let folder = tmp.path().join("inbox_folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(outside.join("elsewhere.fits"), folder.join("linked.fits"))
            .unwrap();

        let found = enumerate_fits_files(&folder);
        assert!(found.is_empty(), "a symlinked FITS file must not be enumerated: {found:?}");
    }

    /// Windows counterpart: files reached through a junction must not be
    /// enumerated either. Junctions are directory-only, so the link sits on
    /// the folder the walker would descend into.
    #[cfg(windows)]
    #[test]
    fn fits_file_behind_junction_is_not_enumerated() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        write_fits_with_imagetyp(&outside, "elsewhere.fits", "LIGHT");

        let folder = tmp.path().join("inbox_folder");
        std::fs::create_dir_all(&folder).unwrap();
        let junction = folder.join("junction_to_outside");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", junction.to_str().unwrap(), outside.to_str().unwrap()])
            .status()
            .expect("mklink invocation failed");
        assert!(status.success(), "mklink /J failed to create the test junction");

        // The walker is non-recursive, so the junction itself is the entry it
        // must refuse; enumerating it as a directory would be a regression.
        let found = enumerate_fits_files(&folder);
        assert!(found.is_empty(), "nothing behind a junction may be enumerated: {found:?}");
    }

    // ── astro_plan-2xe8i round 3: the three-phase scan ─────────────────────────

    /// Every row a classify of `item_id` in `sg_id` reads or replaces, as text,
    /// so a test can compare the whole state before and after a run.
    async fn classify_state(db: &Database, sg_id: &str) -> Vec<String> {
        let pool = db.pool();
        let mut out = Vec::new();
        let items: Vec<(String, String, Option<String>, String, i64)> = sqlx::query_as(
            "SELECT id, group_key, content_signature, state, file_count FROM inbox_items \
             WHERE source_group_id = ? ORDER BY id",
        )
        .bind(sg_id)
        .fetch_all(pool)
        .await
        .unwrap();
        out.extend(items.iter().map(|r| format!("item {r:?}")));
        let evidence: Vec<(String, String, Option<String>, Option<String>, i64)> = sqlx::query_as(
            "SELECT e.inbox_item_id, e.relative_file_path, e.frame_type, e.manual_override, \
                        e.override_stale \
                 FROM inbox_classification_evidence e JOIN inbox_items i ON i.id = e.inbox_item_id \
                 WHERE i.source_group_id = ? ORDER BY 1, 2",
        )
        .bind(sg_id)
        .fetch_all(pool)
        .await
        .unwrap();
        out.extend(evidence.iter().map(|r| format!("evidence {r:?}")));
        let meta: Vec<(String, String, Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT m.inbox_item_id, m.relative_file_path, m.object, m.file_size_bytes \
             FROM inbox_file_metadata m JOIN inbox_items i ON i.id = m.inbox_item_id \
             WHERE i.source_group_id = ? ORDER BY 1, 2",
        )
        .bind(sg_id)
        .fetch_all(pool)
        .await
        .unwrap();
        out.extend(meta.iter().map(|r| format!("metadata {r:?}")));
        let classifications: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT c.inbox_item_id, c.result, c.content_signature \
             FROM inbox_classifications c JOIN inbox_items i ON i.id = c.inbox_item_id \
             WHERE i.source_group_id = ? ORDER BY 1",
        )
        .bind(sg_id)
        .fetch_all(pool)
        .await
        .unwrap();
        out.extend(classifications.iter().map(|r| format!("classification {r:?}")));
        let breakdown: Vec<(String, String, i64, Option<String>)> = sqlx::query_as(
            "SELECT b.inbox_item_id, b.kind, b.count, b.destination_preview \
             FROM inbox_classification_breakdown b JOIN inbox_items i ON i.id = b.inbox_item_id \
             WHERE i.source_group_id = ? ORDER BY 1, 2",
        )
        .bind(sg_id)
        .fetch_all(pool)
        .await
        .unwrap();
        out.extend(breakdown.iter().map(|r| format!("breakdown {r:?}")));
        let overrides: Vec<(String, String, String, i64)> = sqlx::query_as(
            "SELECT relative_file_path, property_key, value, override_stale \
             FROM inbox_file_overrides WHERE source_group_id = ? ORDER BY 1, 2",
        )
        .bind(sg_id)
        .fetch_all(pool)
        .await
        .unwrap();
        out.extend(overrides.iter().map(|r| format!("override {r:?}")));
        let child_count: i64 =
            sqlx::query_scalar("SELECT child_count FROM inbox_source_groups WHERE id = ?")
                .bind(sg_id)
                .fetch_one(pool)
                .await
                .unwrap();
        out.push(format!("child_count {child_count}"));
        out
    }

    /// A classified folder of two M42 lights with a filter override on one of
    /// them, ready for a rescan.
    async fn classified_folder_with_override(
        db: &Database,
        sg_id: &str,
        item_id: &str,
    ) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["light_a.fits", "light_b.fits"] {
            write_fits_full(
                tmp.path(),
                name,
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
        }
        insert_source_group_with_item(db, sg_id, item_id, &format!("root-{sg_id}"), "").await;
        classify(db.pool(), rescan_request(item_id, tmp.path())).await.unwrap();
        repo::set_overrides(db.pool(), item_id, "light_a.fits", None, Some("OIII"), None, None)
            .await
            .unwrap();
        tmp
    }

    fn rescan_request(item_id: &str, root: &Path) -> ClassifyRequest {
        ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: root.to_owned(),
            force_rescan: true,
        }
    }

    /// Blocker 1: a failure on the LAST write of a rescan leaves every row the
    /// previous classify wrote — evidence, overrides, children, breakdown and
    /// signature — as it was.
    #[tokio::test]
    async fn rescan_failing_on_its_last_write_keeps_the_previous_state() {
        let db = test_db().await;
        let (sg, item) = ("sg-late-fail", "item-late-fail");
        let tmp = classified_folder_with_override(&db, sg, item).await;
        // The rescan would change the result: a new dark frame joins the folder.
        write_fits_full(tmp.path(), "dark_c.fits", "Dark Frame", None, None, Some(300.0), None);
        let before = classify_state(&db, sg).await;
        assert!(
            before.iter().any(|r| r.starts_with("breakdown") && r.contains(item)),
            "the first classify must have written the item's breakdown: {before:#?}"
        );

        // The item's own breakdown rows are the last write of phase 3.
        sqlx::query(
            "CREATE TRIGGER fail_last_write BEFORE INSERT ON inbox_classification_breakdown \
             WHEN NEW.inbox_item_id = 'item-late-fail' \
             BEGIN SELECT RAISE(ABORT, 'injected: late write failed'); END",
        )
        .execute(db.pool())
        .await
        .unwrap();

        let err = classify(db.pool(), rescan_request(item, tmp.path()))
            .await
            .expect_err("a failed write must fail the classify");
        assert_eq!(err.code, ErrorCode::InternalDatabase);
        assert_eq!(classify_state(&db, sg).await, before, "no part of the rescan may persist");
    }

    /// Blocker 2: a file added after phase 1 read the folder makes the run
    /// stale, and nothing is written.
    #[tokio::test]
    async fn file_added_during_classify_is_stale_and_writes_nothing() {
        let db = test_db().await;
        let (sg, item) = ("sg-added", "item-added");
        let tmp = classified_folder_with_override(&db, sg, item).await;
        let before = classify_state(&db, sg).await;

        let folder = tmp.path().to_owned();
        test_hooks::set(test_hooks::Point::BeforeRecheck, item, move || {
            write_fits_full(
                &folder,
                "light_new.fits",
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
        });
        let err = classify(db.pool(), rescan_request(item, tmp.path()))
            .await
            .expect_err("an added file must make the classify stale");
        assert_eq!(err.code, ErrorCode::ClassificationStale);
        assert_eq!(classify_state(&db, sg).await, before, "a stale classify writes nothing");
    }

    /// Blocker 3: the stored destination preview comes from the headers
    /// phase 1 read. A header that changes after the recheck never reaches it.
    #[tokio::test]
    async fn header_change_after_the_scan_never_reaches_the_preview() {
        let db = test_db().await;
        let (sg, item) = ("sg-preview", "item-preview");
        let tmp = tempfile::tempdir().unwrap();
        write_fits_full(
            tmp.path(),
            "light_a.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        insert_source_group_with_item(&db, sg, item, "root-preview", "").await;

        // Same size, other target: written once phase 2 has passed.
        let folder = tmp.path().to_owned();
        // The mtime moves a minute on, so a later header read cannot be
        // served the scanned header from the second-resolution extract cache.
        test_hooks::set(test_hooks::Point::AfterRecheck, item, move || {
            let path = folder.join("light_a.fits");
            write_fits_full(
                &folder,
                "light_a.fits",
                "Light Frame",
                Some("M31"),
                Some("Ha"),
                Some(300.0),
                None,
            );
            let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        });
        let resp = classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();

        let stored: Vec<Option<String>> = sqlx::query_scalar(
            "SELECT destination_preview FROM inbox_classification_breakdown WHERE inbox_item_id = ?",
        )
        .bind(item)
        .fetch_all(db.pool())
        .await
        .unwrap();
        assert_eq!(stored.len(), 1, "one light breakdown row");
        let preview = stored[0].as_deref().expect("the default pattern resolves a preview");
        assert!(preview.contains("M42"), "the preview must describe the scanned file: {preview}");
        assert!(!preview.contains("M31"), "a later header must not reach the preview: {preview}");
        assert_eq!(resp.breakdown[0].destination_preview.as_deref(), Some(preview));
    }

    /// Blocker 4: a panicking read worker is an error, never success with an
    /// old count — in `classify_source_group` and in the pool wrapper that
    /// `reclassify` calls.
    #[tokio::test]
    async fn panicking_read_worker_is_an_error() {
        let db = test_db().await;
        let tmp = tempfile::tempdir().unwrap();
        write_fits_full(
            tmp.path(),
            "light_a.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        insert_source_group_with_item(&db, "sg-panic", "item-panic", "root-panic", "").await;

        test_hooks::set(test_hooks::Point::ReadWorker, "sg-panic", || {
            panic!("injected worker panic")
        });
        let err = classify_source_group(db.pool(), "sg-panic", tmp.path())
            .await
            .expect_err("a panicked worker must fail classify_source_group");
        assert_eq!(err.code, ErrorCode::InternalError);

        let fc = classify_one_file(
            &tmp.path().join("light_a.fits"),
            tmp.path(),
            &v1_normalization_table(),
        );
        let records = vec![(fc.relative_path, fc.frame_type, fc.raw_meta)];
        test_hooks::set(test_hooks::Point::ReadWorker, "sg-panic", || {
            panic!("injected worker panic")
        });
        let revision = group_revision(db.pool(), "sg-panic").await.unwrap();
        let err = materialize_sub_items(
            db.pool(),
            &revision,
            "sg-panic",
            "root-panic",
            "",
            "fits",
            &[tmp.path().join("light_a.fits")],
            &records,
            &[],
        )
        .await
        .expect_err("a panicked worker must fail materialize_sub_items");
        assert_eq!(err.code, ErrorCode::InternalError);
        let children = inbox_repo::list_inbox_sub_items(db.pool(), "sg-panic").await.unwrap();
        assert!(children.is_empty(), "no child may be written after a failed read: {children:?}");
    }

    /// Run a database future from a synchronous test hook. Needs the
    /// multi-threaded runtime.
    fn block_on_db<F: std::future::Future>(f: F) -> F::Output {
        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
    }

    async fn stored_filter(db: &Database, sg_id: &str, path: &str) -> Option<String> {
        sqlx::query_scalar(
            "SELECT value FROM inbox_file_overrides \
             WHERE source_group_id = ? AND relative_file_path = ? AND property_key = 'filter'",
        )
        .bind(sg_id)
        .bind(path)
        .fetch_optional(db.pool())
        .await
        .unwrap()
    }

    /// Review 3, blocker 1 (rule W1): a filter the user saves while a rescan
    /// runs is the one stored afterwards. The rescan reads overrides inside
    /// its write transaction and never writes them back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn filter_saved_during_a_rescan_survives() {
        let db = test_db().await;
        let (sg, item) = ("sg-save-during", "item-save-during");
        let tmp = classified_folder_with_override(&db, sg, item).await;
        repo::set_overrides(db.pool(), item, "light_a.fits", None, Some("Ha"), None, None)
            .await
            .unwrap();

        let pool = db.pool().clone();
        test_hooks::set(test_hooks::Point::AfterRecheck, item, move || {
            block_on_db(repo::set_overrides(
                &pool,
                "item-save-during",
                "light_a.fits",
                None,
                Some("OIII"),
                None,
                None,
            ))
            .unwrap();
        });
        classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
        assert_eq!(stored_filter(&db, sg, "light_a.fits").await.as_deref(), Some("OIII"));
    }

    /// Review 3, blocker 2 (rule W1): an override read that fails aborts the
    /// rescan; it is never read as "no overrides", so the manual type stays.
    #[tokio::test]
    async fn failed_override_read_aborts_and_keeps_the_manual_type() {
        let db = test_db().await;
        let (sg, item) = ("sg-read-fail", "item-read-fail");
        let tmp = classified_folder_with_override(&db, sg, item).await;
        repo::set_overrides(db.pool(), item, "light_a.fits", Some("dark"), None, None, None)
            .await
            .unwrap();
        // A value the evidence row type cannot decode: the override read fails.
        sqlx::query(
            "UPDATE inbox_classification_evidence SET raw_value = X'00FF' \
             WHERE inbox_item_id = ? AND relative_file_path = 'light_b.fits'",
        )
        .bind(item)
        .execute(db.pool())
        .await
        .unwrap();
        let before = classify_state(&db, sg).await;
        assert!(
            before.iter().any(|r| r.contains("light_a.fits") && r.contains("Some(\"dark\")")),
            "the manual type is set: {before:#?}"
        );

        let err = classify(db.pool(), rescan_request(item, tmp.path()))
            .await
            .expect_err("a failed override read must fail the classify");
        assert_eq!(err.code, ErrorCode::InternalDatabase);
        assert_eq!(classify_state(&db, sg).await, before, "nothing may change");
    }

    /// A folder of two M42 lights classified through its folder item, with
    /// the child it produced.
    async fn folder_with_one_child(db: &Database, sg: &str, item: &str) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["light_a.fits", "light_b.fits"] {
            write_fits_full(
                tmp.path(),
                name,
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
        }
        insert_source_group_with_item(db, sg, item, &format!("root-{sg}"), "").await;
        classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
        tmp
    }

    /// Review 3, blocker 3 (rule W1): a forced rescan of a real child keeps
    /// the manual type on its evidence; the child writer does not drop it.
    #[tokio::test]
    async fn child_rescan_keeps_an_evidence_only_manual_type() {
        let db = test_db().await;
        let (sg, item) = ("sg-child-rescan", "item-child-rescan");
        let tmp = folder_with_one_child(&db, sg, item).await;
        let children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
        assert_eq!(children.len(), 1, "one light child");
        let child = children[0].id.clone();
        repo::set_overrides(db.pool(), &child, "light_a.fits", Some("light"), None, None, None)
            .await
            .unwrap();

        classify(db.pool(), rescan_request(&child, tmp.path())).await.unwrap();

        let children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
        assert_eq!(children.len(), 1, "still one light child");
        assert_eq!(children[0].id, child, "the same child row");
        let evidence = inbox_repo::list_evidence(db.pool(), &child).await.unwrap();
        let a = evidence.iter().find(|e| e.relative_file_path == "light_a.fits").unwrap();
        assert_eq!(a.manual_override.as_deref(), Some("light"), "{evidence:#?}");
    }

    /// Review 3, blocker 4 (rule W2): a folder that loses its last non-master
    /// file loses its children too, and its child count is 0.
    #[tokio::test]
    async fn empty_child_plan_removes_the_old_children() {
        let db = test_db().await;
        let (sg, item) = ("sg-empty-plan", "item-empty-plan");
        let tmp = tempfile::tempdir().unwrap();
        write_fits_with_imagetyp(tmp.path(), "a_master_dark.fits", "Master Dark");
        write_fits_with_filter(tmp.path(), "b_flat.fits", "Flat Frame", "Ha");
        insert_source_group_with_item(&db, sg, item, "root-empty-plan", "").await;
        store_scanned_masters(&db, "root-empty-plan", tmp.path()).await;
        classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
        assert_eq!(inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap().len(), 1);

        std::fs::remove_file(tmp.path().join("b_flat.fits")).unwrap();
        classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();

        let children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
        assert!(children.is_empty(), "the flat child must go: {children:?}");
        assert!(classify_state(&db, sg).await.contains(&"child_count 0".to_owned()));
    }

    /// Review 3, blocker 5 (rule W3): the source-group command rechecks the
    /// listing like classify does; a file added after the read is stale.
    #[tokio::test]
    async fn source_group_command_refuses_a_changed_listing() {
        let db = test_db().await;
        let tmp = tempfile::tempdir().unwrap();
        write_fits_full(
            tmp.path(),
            "light_a.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        insert_source_group_with_item(&db, "sg-sg-stale", "item-sg-stale", "root-sg-stale", "")
            .await;
        let folder = tmp.path().to_owned();
        test_hooks::set(test_hooks::Point::BeforeRecheck, "sg-sg-stale", move || {
            write_fits_full(
                &folder,
                "light_new.fits",
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
        });
        let err = classify_source_group(db.pool(), "sg-sg-stale", tmp.path())
            .await
            .expect_err("an added file must make the command stale");
        assert_eq!(err.code, ErrorCode::ClassificationStale);
        let children = inbox_repo::list_inbox_sub_items(db.pool(), "sg-sg-stale").await.unwrap();
        assert!(children.is_empty(), "a stale command writes no child: {children:?}");
    }

    /// Review 3, blocker 6 (rule W4): a cache hit reads classification,
    /// evidence and breakdown in one read transaction. A scan committed
    /// between those reads does not reach the response.
    ///
    /// A file-backed database: the shared-cache in-memory one locks tables
    /// instead of giving the reader a snapshot.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cache_hit_describes_one_committed_scan() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}?mode=rwc", dir.path().join("cache.db").display());
        let db = Database::connect(&url).await.unwrap();
        db.migrate().await.unwrap();
        let item = "item-cache-snap";
        let tmp = single_light_fixture(&db, item).await;
        let request = |force_rescan| ClassifyRequest {
            inbox_item_id: item.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan,
        };
        let first = classify(db.pool(), request(true)).await.unwrap();
        assert_eq!(first.breakdown.len(), 1);

        let pool = db.pool().clone();
        test_hooks::set(test_hooks::Point::CacheRead, item, move || {
            block_on_db(
                sqlx::query(
                    "UPDATE inbox_classification_breakdown SET count = 99 \
                     WHERE inbox_item_id = 'item-cache-snap'",
                )
                .execute(&pool),
            )
            .unwrap();
        });
        let cached = classify(db.pool(), request(false)).await.unwrap();
        assert_eq!(cached.breakdown[0].count, first.breakdown[0].count, "one scan only");
        let now: i64 = sqlx::query_scalar(
            "SELECT count FROM inbox_classification_breakdown WHERE inbox_item_id = ?",
        )
        .bind(item)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(now, 99, "the concurrent commit did land");
    }

    // ── astro_plan-2xe8i review 4: one folder pipeline for every caller ───────

    /// `names` as M42 Ha lights, the source group `sg` with its folder item,
    /// and the children the source-group command writes for them.
    async fn grouped_lights(db: &Database, sg: &str, names: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for name in names {
            write_fits_full(
                tmp.path(),
                name,
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
        }
        insert_source_group_with_item(db, sg, &format!("item-{sg}"), &format!("root-{sg}"), "")
            .await;
        classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
        tmp
    }

    async fn only_child(
        db: &Database,
        sg: &str,
    ) -> persistence_inbox::repositories::inbox::InboxItemRow {
        let mut children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
        assert_eq!(children.len(), 1, "one child: {children:?}");
        children.remove(0)
    }

    /// C2 (review 4, blocker 1): an evidence key is matched through the one
    /// shared key. A child's manual type stored under the old text of the
    /// Unix name `a\b.fits` (`a/b.fits`) is kept by the source-group command.
    #[cfg(unix)]
    #[tokio::test]
    async fn source_group_command_keeps_a_manual_type_under_old_text() {
        let db = test_db().await;
        let sg = "sg-old-key";
        let tmp = grouped_lights(&db, sg, &["a\\b.fits"]).await;
        let child = only_child(&db, sg).await;
        // The row a scan before bd astro-plan-3pvvc left: old text, dark.
        for table in ["inbox_classification_evidence", "inbox_file_metadata"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET relative_file_path = 'a/b.fits' WHERE inbox_item_id = ?"
            )))
            .bind(&child.id)
            .execute(db.pool())
            .await
            .unwrap();
        }
        sqlx::query(
            "UPDATE inbox_classification_evidence SET manual_override = 'dark' \
             WHERE inbox_item_id = ?",
        )
        .bind(&child.id)
        .execute(db.pool())
        .await
        .unwrap();

        classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

        let child = only_child(&db, sg).await;
        assert!(child.group_key.starts_with("type=dark"), "{child:?}");
        let evidence = inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap();
        assert_eq!(evidence.len(), 1, "{evidence:#?}");
        assert_eq!(evidence[0].relative_file_path, "a\\b.fits");
        assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"));
    }

    /// C1 (review 4, blocker 2): the source-group command reads the manual
    /// type before it plans, so a light header the user marked dark makes a
    /// dark child whose key, classification and evidence agree.
    #[tokio::test]
    async fn source_group_command_groups_by_the_manual_type() {
        let db = test_db().await;
        let sg = "sg-manual-first";
        let tmp = grouped_lights(&db, sg, &["light_a.fits"]).await;
        let light = only_child(&db, sg).await;
        repo::set_overrides(db.pool(), &light.id, "light_a.fits", Some("dark"), None, None, None)
            .await
            .unwrap();

        classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

        let child = only_child(&db, sg).await;
        assert!(child.group_key.starts_with("type=dark"), "{child:?}");
        let evidence = inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap();
        assert_eq!(evidence.len(), 1, "{evidence:#?}");
        assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"));
        let breakdown =
            inbox_repo::list_breakdown_conn(&mut db.pool().acquire().await.unwrap(), &child.id)
                .await
                .unwrap();
        assert!(breakdown.iter().all(|b| b.kind != "light"), "no light entry: {breakdown:#?}");
    }

    /// C1 (review 4, blocker 3): a forced rescan of a child whose files the
    /// manual type moves to another group writes the new child, retires the
    /// old one and says so; it never writes against the retired id.
    #[tokio::test]
    async fn child_rescan_that_regroups_the_child_keeps_the_new_child() {
        let db = test_db().await;
        let sg = "sg-regroup";
        let tmp = grouped_lights(&db, sg, &["light_a.fits"]).await;
        let light = only_child(&db, sg).await;
        repo::set_overrides(db.pool(), &light.id, "light_a.fits", Some("dark"), None, None, None)
            .await
            .unwrap();

        let err = classify(db.pool(), rescan_request(&light.id, tmp.path()))
            .await
            .expect_err("the light child no longer exists");
        assert_eq!(err.code, ErrorCode::InboxItemNotFound, "{err:?}");

        let child = only_child(&db, sg).await;
        assert_ne!(child.id, light.id, "a changed key is a new row");
        assert!(child.group_key.starts_with("type=dark"), "{child:?}");
        let evidence = inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap();
        assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"), "{evidence:#?}");
    }

    /// C1 (review 4, blocker 4): a forced rescan of one of two children
    /// answers with that child's own counts and writes no folder totals into
    /// it; the cached answer is the same.
    #[tokio::test]
    async fn child_rescan_keeps_the_child_session_own_counts() {
        let db = test_db().await;
        let sg = "sg-own-counts";
        let tmp = tempfile::tempdir().unwrap();
        write_fits_full(
            tmp.path(),
            "light_a.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        write_fits_full(tmp.path(), "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
        insert_source_group_with_item(&db, sg, "item-own-counts", "root-own-counts", "").await;
        classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
        let children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
        assert_eq!(children.len(), 2, "{children:?}");
        let light =
            children.iter().find(|c| c.group_key.starts_with("type=light")).unwrap().clone();

        let fresh = classify(db.pool(), rescan_request(&light.id, tmp.path())).await.unwrap();
        let cached = classify(
            db.pool(),
            ClassifyRequest { force_rescan: false, ..rescan_request(&light.id, tmp.path()) },
        )
        .await
        .unwrap();

        for resp in [&fresh, &cached] {
            assert_eq!(resp.inbox_item_id, light.id);
            let kinds: Vec<(&str, usize)> =
                resp.breakdown.iter().map(|b| (b.kind.as_str(), b.count)).collect();
            assert_eq!(kinds, vec![("light", 1)], "{resp:#?}");
            assert_eq!(resp.sample_files, vec!["light_a.fits".to_owned()]);
        }
        let row = inbox_repo::get_inbox_item(db.pool(), &light.id).await.unwrap();
        assert_eq!(row.file_count, 1, "{row:?}");
        let evidence = inbox_repo::list_evidence(db.pool(), &light.id).await.unwrap();
        assert_eq!(evidence.len(), 1, "{evidence:#?}");
    }

    async fn evidence_stale(db: &Database, item: &str, path: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT override_stale FROM inbox_classification_evidence \
             WHERE inbox_item_id = ? AND relative_file_path = ?",
        )
        .bind(item)
        .bind(path)
        .fetch_one(db.pool())
        .await
        .unwrap()
    }

    /// C3 (review 4, blocker 5): a rescan carries a stale warning forward;
    /// only the user's save clears it.
    #[tokio::test]
    async fn second_rescan_keeps_the_stale_warning() {
        let db = test_db().await;
        let (sg, item) = ("sg-stale-twice", "item-stale-twice");
        let tmp = classified_folder_with_override(&db, sg, item).await;
        repo::set_overrides(db.pool(), item, "light_a.fits", Some("dark"), None, None, None)
            .await
            .unwrap();
        // The file changes size after the override was set.
        std::fs::OpenOptions::new()
            .append(true)
            .open(tmp.path().join("light_a.fits"))
            .unwrap()
            .write_all(&[b' '; 2880])
            .unwrap();

        classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
        assert_eq!(evidence_stale(&db, item, "light_a.fits").await, 1, "the first rescan warns");
        classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
        assert_eq!(evidence_stale(&db, item, "light_a.fits").await, 1, "a rescan never clears it");

        repo::set_overrides(db.pool(), item, "light_a.fits", Some("dark"), None, None, None)
            .await
            .unwrap();
        assert_eq!(evidence_stale(&db, item, "light_a.fits").await, 0, "the user's save clears it");
    }

    // ── astro_plan-2xe8i review 5: group fence, plan links, stale, preview ────

    mod review5 {
        use super::*;

        fn force(item: &str, root: &Path) -> ClassifyRequest {
            ClassifyRequest {
                inbox_item_id: item.to_owned(),
                root_absolute_path: root.to_owned(),
                force_rescan: true,
            }
        }

        /// A complete light: type, target, filter, exposure and date.
        fn write_complete_light(dir: &Path, name: &str) {
            write_complete_frame(dir, name, "Light Frame");
        }

        /// A light's header cards with `imagetyp` as its frame type.
        fn write_complete_frame(dir: &Path, name: &str, imagetyp: &str) {
            let mut block = vec![b' '; 2880];
            let typ = format!("IMAGETYP= '{imagetyp}'");
            let cards = [
                typ.as_str(),
                "OBJECT  = 'M42'",
                "FILTER  = 'Ha'",
                "EXPTIME = 300.0",
                "DATE-OBS= '2025-10-10T22:00:00'",
            ];
            for (i, card) in cards.iter().enumerate() {
                let line = format!("{card:<80}");
                block[i * 80..i * 80 + 80].copy_from_slice(line.as_bytes());
            }
            block[cards.len() * 80..cards.len() * 80 + 3].copy_from_slice(b"END");
            std::fs::write(dir.join(name), &block).unwrap();
        }

        async fn children(
            db: &Database,
            sg: &str,
        ) -> Vec<persistence_inbox::repositories::inbox::InboxItemRow> {
            inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap()
        }

        fn child_of<'a>(
            rows: &'a [persistence_inbox::repositories::inbox::InboxItemRow],
            prefix: &str,
        ) -> &'a persistence_inbox::repositories::inbox::InboxItemRow {
            rows.iter().find(|c| c.group_key.starts_with(prefix)).unwrap()
        }

        /// Finding 1: a group scan that read the folder before another scan
        /// committed is stale; it never deletes the newer child or its edit.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn older_group_scan_keeps_the_newer_child_and_its_edit() {
            let db = test_db().await;
            let sg = "sg-r5-fence";
            let tmp = tempfile::tempdir().unwrap();
            write_complete_light(tmp.path(), "light_a.fits");
            insert_source_group_with_item(&db, sg, "item-r5-fence", "root-r5-fence", "").await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

            let (pool, folder) = (db.pool().clone(), tmp.path().to_owned());
            test_hooks::set(test_hooks::Point::AfterRecheck, sg, move || {
                write_fits_full(
                    &folder,
                    "dark_b.fits",
                    "Dark Frame",
                    None,
                    None,
                    Some(300.0),
                    None,
                );
                block_on_db(classify_source_group(&pool, "sg-r5-fence", &folder)).unwrap();
                let rows =
                    block_on_db(inbox_repo::list_inbox_sub_items(&pool, "sg-r5-fence")).unwrap();
                let dark = child_of(&rows, "type=dark").id.clone();
                block_on_db(repo::set_overrides(
                    &pool,
                    &dark,
                    "dark_b.fits",
                    Some("dark"),
                    None,
                    None,
                    None,
                ))
                .unwrap();
            });
            let err = classify_source_group(db.pool(), sg, tmp.path())
                .await
                .expect_err("the older scan must be stale");
            assert_eq!(err.code, ErrorCode::ClassificationStale, "{err:?}");

            let rows = children(&db, sg).await;
            assert_eq!(rows.len(), 2, "{rows:?}");
            let dark = child_of(&rows, "type=dark");
            let evidence = inbox_repo::list_evidence(db.pool(), &dark.id).await.unwrap();
            assert_eq!(evidence.len(), 1, "{evidence:#?}");
            assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"));
        }

        /// A light and a dark child, with a plan linking the light; then a
        /// second light joins the folder, so any rescan of the light would
        /// change its count.
        async fn linked_light(db: &Database, sg: &str) -> (tempfile::TempDir, String) {
            use persistence_plans::repositories::plans;
            let tmp = tempfile::tempdir().unwrap();
            write_complete_light(tmp.path(), "light_a.fits");
            write_fits_full(tmp.path(), "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
            insert_source_group_with_item(db, sg, &format!("item-{sg}"), &format!("root-{sg}"), "")
                .await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            let light = child_of(&children(db, sg).await, "type=light").id.clone();
            let plan_id = format!("plan-{sg}");
            plans::insert_plan(
                db.pool(),
                &plans::InsertPlan {
                    id: &plan_id,
                    title: "Test plan",
                    origin: "inbox",
                    origin_path: None,
                    plan_type: "split",
                    destructive_destination: "archive",
                    parent_plan_id: None,
                    total_bytes_required: 0,
                },
            )
            .await
            .unwrap();
            inbox_repo::insert_plan_link_conn(
                db.pool().acquire().await.unwrap().as_mut(),
                &light,
                &plan_id,
            )
            .await
            .unwrap();
            inbox_repo::update_inbox_item_state(db.pool(), &light, "plan_open").await.unwrap();
            write_complete_light(tmp.path(), "light_c.fits");
            (tmp, light)
        }

        async fn linked_snapshot(db: &Database, id: &str) -> String {
            let row = inbox_repo::get_inbox_item(db.pool(), id).await.unwrap();
            let evidence = inbox_repo::list_evidence(db.pool(), id).await.unwrap();
            let files: Vec<&str> = evidence.iter().map(|e| e.relative_file_path.as_str()).collect();
            format!(
                "{} {} {} {:?} {:?}",
                row.state, row.file_count, row.group_key, row.content_signature, files
            )
        }

        /// Finding 2: a direct rescan of a plan-linked child is refused and
        /// changes nothing.
        #[tokio::test]
        async fn direct_rescan_of_a_linked_child_is_refused() {
            let db = test_db().await;
            let sg = "sg-r5-link-direct";
            let (tmp, light) = linked_light(&db, sg).await;
            let before = linked_snapshot(&db, &light).await;
            let err = classify(db.pool(), force(&light, tmp.path()))
                .await
                .expect_err("a linked child must not be rescanned");
            assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "{err:?}");
            assert_eq!(linked_snapshot(&db, &light).await, before);
            assert!(before.starts_with("plan_open 1 "), "{before}");
        }

        /// Every child of the group, with its files and manual types.
        async fn group_snapshot(db: &Database, sg: &str) -> String {
            let mut out = Vec::new();
            for row in children(db, sg).await {
                out.push(linked_snapshot(db, &row.id).await);
                let evidence = inbox_repo::list_evidence(db.pool(), &row.id).await.unwrap();
                let manual: Vec<_> = evidence
                    .iter()
                    .map(|e| (e.relative_file_path.clone(), e.manual_override.clone()))
                    .collect();
                out.push(format!("{} {manual:?}", row.id));
            }
            out.sort();
            out.join("\n")
        }

        /// Finding 2 (review 5) and the review-6 ruling: rescanning the
        /// linked child's sibling is refused and changes no row.
        #[tokio::test]
        async fn sibling_rescan_of_a_linked_group_is_refused() {
            let db = test_db().await;
            let sg = "sg-r5-link-sibling";
            let (tmp, light) = linked_light(&db, sg).await;
            let before = group_snapshot(&db, sg).await;
            let dark = child_of(&children(&db, sg).await, "type=dark").id.clone();
            let err = classify(db.pool(), force(&dark, tmp.path()))
                .await
                .expect_err("a group with a linked child must not be rescanned");
            assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "{err:?}");
            assert_eq!(group_snapshot(&db, sg).await, before);
            assert!(linked_snapshot(&db, &light).await.starts_with("plan_open 1 "));
        }

        /// Finding 2 (review 5) and the review-6 ruling: the source-group
        /// command is refused and changes no row.
        #[tokio::test]
        async fn group_rescan_of_a_linked_group_is_refused() {
            let db = test_db().await;
            let sg = "sg-r5-link-group";
            let (tmp, _light) = linked_light(&db, sg).await;
            let before = group_snapshot(&db, sg).await;
            let err = classify_source_group(db.pool(), sg, tmp.path())
                .await
                .expect_err("a group with a linked child must not be rescanned");
            assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "{err:?}");
            assert_eq!(group_snapshot(&db, sg).await, before);
        }

        /// Review 6 blocker 1: the dark sibling's file is saved as `light`
        /// with light grouping metadata, so a rescan would move it into the
        /// linked light child and delete the sibling. Every entry refuses
        /// before any write; both children and the saved type survive.
        #[tokio::test]
        async fn regroup_into_a_linked_child_is_refused() {
            let db = test_db().await;
            let sg = "sg-r6-into-linked";
            let (tmp, _light) = linked_light(&db, sg).await;
            std::fs::remove_file(tmp.path().join("light_c.fits")).unwrap();
            write_complete_frame(tmp.path(), "dark_b.fits", "Dark Frame");
            let dark = child_of(&children(&db, sg).await, "type=dark").id.clone();
            repo::set_overrides(db.pool(), &dark, "dark_b.fits", Some("light"), None, None, None)
                .await
                .unwrap();
            let before = group_snapshot(&db, sg).await;
            assert!(before.contains("Some(\"light\")"), "{before}");

            let err = classify_source_group(db.pool(), sg, tmp.path()).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "group: {err:?}");
            let err = classify(db.pool(), force(&dark, tmp.path())).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "sibling: {err:?}");
            assert_eq!(group_snapshot(&db, sg).await, before);
            assert_eq!(children(&db, sg).await.len(), 2);
        }

        /// Review 6 blocker 2: the linked light's own file now reads as a
        /// dark of another size, so a rescan would list it in a second
        /// child. The rescan refuses; the path keeps exactly one owner.
        #[tokio::test]
        async fn regroup_out_of_a_linked_child_is_refused() {
            let db = test_db().await;
            let sg = "sg-r6-out-of-linked";
            let (tmp, light) = linked_light(&db, sg).await;
            std::fs::remove_file(tmp.path().join("light_c.fits")).unwrap();
            write_fits_full(
                tmp.path(),
                "light_a.fits",
                "Dark Frame",
                None,
                None,
                Some(300.0),
                None,
            );
            let before = group_snapshot(&db, sg).await;

            let err = classify_source_group(db.pool(), sg, tmp.path()).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "group: {err:?}");
            let err = classify(db.pool(), force(&light, tmp.path())).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "child: {err:?}");
            assert_eq!(group_snapshot(&db, sg).await, before);
            let mut owners = 0;
            for row in children(&db, sg).await {
                let evidence = inbox_repo::list_evidence(db.pool(), &row.id).await.unwrap();
                owners +=
                    evidence.iter().filter(|e| e.relative_file_path == "light_a.fits").count();
            }
            assert_eq!(owners, 1, "light_a.fits must have one owner");
        }

        /// Review 6 blocker 3: a `reclassify_v2` that collected its records
        /// before a group scan committed a new child is stale; it never
        /// deletes the newer child or its saved type.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn older_reclassify_keeps_the_newer_child_and_its_edit() {
            use contracts_core::inbox::InboxReclassifyV2Request;
            let db = test_db().await;
            let sg = "sg-r6-reclassify";
            let tmp = tempfile::tempdir().unwrap();
            write_complete_light(tmp.path(), "light_a.fits");
            insert_source_group_with_item(&db, sg, "item-r6-recl", "root-r6-recl", "").await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

            let (pool, folder) = (db.pool().clone(), tmp.path().to_owned());
            test_hooks::set(test_hooks::Point::ReadWorker, sg, move || {
                write_fits_full(
                    &folder,
                    "dark_b.fits",
                    "Dark Frame",
                    None,
                    None,
                    Some(300.0),
                    None,
                );
                block_on_db(classify_source_group(&pool, "sg-r6-reclassify", &folder)).unwrap();
                let rows = block_on_db(inbox_repo::list_inbox_sub_items(&pool, "sg-r6-reclassify"))
                    .unwrap();
                let dark = child_of(&rows, "type=dark").id.clone();
                block_on_db(repo::set_overrides(
                    &pool,
                    &dark,
                    "dark_b.fits",
                    Some("dark"),
                    None,
                    None,
                    None,
                ))
                .unwrap();
            });
            let err = crate::reclassify::reclassify_v2(
                db.pool(),
                InboxReclassifyV2Request {
                    root_absolute_path: tmp.path().to_string_lossy().into_owned(),
                    source_group_id: Some(sg.to_owned()),
                    inbox_item_id: None,
                    overrides: vec![],
                    bulk: vec![],
                },
            )
            .await
            .expect_err("the older reclassify must be stale");
            assert_eq!(err.code, ErrorCode::ClassificationStale, "{err:?}");

            let rows = children(&db, sg).await;
            assert_eq!(rows.len(), 2, "{rows:?}");
            let dark = child_of(&rows, "type=dark");
            let evidence = inbox_repo::list_evidence(db.pool(), &dark.id).await.unwrap();
            assert_eq!(evidence.len(), 1, "{evidence:#?}");
            assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"));
        }

        /// Review 7 blocker: a plan opens on another connection after
        /// `reclassify_v2` passed its first plan check but before its edit
        /// is written. The call is refused and the saved frame type, on the
        /// evidence row and in the durable override table, stays `dark`.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn refused_reclassify_keeps_the_saved_frame_type() {
            use contracts_core::inbox::{InboxReclassifyFileOverride, InboxReclassifyV2Request};
            use persistence_plans::repositories::plans;
            let sg = "sg-r7-staged";
            let db_dir = tempfile::tempdir().unwrap();
            let url = format!("sqlite://{}?mode=rwc", db_dir.path().join("r7.db").display());
            let db = Database::connect(&url).await.unwrap();
            db.migrate().await.unwrap();
            let tmp = tempfile::tempdir().unwrap();
            write_complete_light(tmp.path(), "light_a.fits");
            write_fits_full(tmp.path(), "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
            insert_source_group_with_item(&db, sg, "item-r7", "root-r7", "").await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

            let request = |frame_type: &str| {
                let mut props = std::collections::HashMap::new();
                props.insert("frameType".to_owned(), serde_json::json!(frame_type).into());
                InboxReclassifyV2Request {
                    root_absolute_path: tmp.path().to_string_lossy().into_owned(),
                    source_group_id: Some(sg.to_owned()),
                    inbox_item_id: None,
                    overrides: vec![InboxReclassifyFileOverride {
                        file_path: "dark_b.fits".to_owned(),
                        properties: props,
                    }],
                    bulk: vec![],
                }
            };
            crate::reclassify::reclassify_v2(db.pool(), request("dark")).await.unwrap();

            let pool = db.pool().clone();
            test_hooks::set(test_hooks::Point::ReadWorker, sg, move || {
                let rows =
                    block_on_db(inbox_repo::list_inbox_sub_items(&pool, "sg-r7-staged")).unwrap();
                let light = child_of(&rows, "type=light").id.clone();
                block_on_db(plans::insert_plan(
                    &pool,
                    &plans::InsertPlan {
                        id: "plan-r7",
                        title: "Test plan",
                        origin: "inbox",
                        origin_path: None,
                        plan_type: "split",
                        destructive_destination: "archive",
                        parent_plan_id: None,
                        total_bytes_required: 0,
                    },
                ))
                .unwrap();
                let mut conn = block_on_db(pool.acquire()).unwrap();
                block_on_db(inbox_repo::insert_plan_link_conn(conn.as_mut(), &light, "plan-r7"))
                    .unwrap();
                drop(conn);
                block_on_db(inbox_repo::update_inbox_item_state(&pool, &light, "plan_open"))
                    .unwrap();
            });
            let err = crate::reclassify::reclassify_v2(db.pool(), request("light"))
                .await
                .expect_err("a plan opened meanwhile must refuse the edit");
            assert!(
                matches!(err.code, ErrorCode::InboxHasOpenPlan | ErrorCode::ClassificationStale),
                "{err:?}"
            );

            let rows = children(&db, sg).await;
            let dark = child_of(&rows, "type=dark");
            let evidence = inbox_repo::list_evidence(db.pool(), &dark.id).await.unwrap();
            let saved = evidence.iter().find(|e| e.relative_file_path == "dark_b.fits").unwrap();
            assert_eq!(saved.manual_override.as_deref(), Some("dark"), "{evidence:#?}");
            let durable: Option<String> = sqlx::query_scalar(
                "SELECT value FROM inbox_file_overrides \
                 WHERE source_group_id = ? AND relative_file_path = 'dark_b.fits' \
                 AND property_key = 'frameType'",
            )
            .bind(sg)
            .fetch_optional(db.pool())
            .await
            .unwrap();
            assert_eq!(durable.as_deref(), Some("dark"));
        }

        /// Finding 4: a filter-only override keeps its stale warning across
        /// child and group rescans; only a save clears it.
        #[tokio::test]
        async fn rescan_keeps_a_filter_only_stale_warning() {
            let db = test_db().await;
            let sg = "sg-r5-filter-stale";
            let tmp = tempfile::tempdir().unwrap();
            write_complete_light(tmp.path(), "light_a.fits");
            insert_source_group_with_item(&db, sg, "item-r5-fs", "root-r5-fs", "").await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            let light = children(&db, sg).await.remove(0);
            repo::set_overrides(db.pool(), &light.id, "light_a.fits", None, Some("Ha"), None, None)
                .await
                .unwrap();
            sqlx::query(
                "UPDATE inbox_classification_evidence SET override_stale = 1 \
                 WHERE inbox_item_id = ?",
            )
            .bind(&light.id)
            .execute(db.pool())
            .await
            .unwrap();
            let stale = |id: String| {
                let pool = db.pool().clone();
                async move {
                    let v: i64 = sqlx::query_scalar(
                        "SELECT override_stale FROM inbox_classification_evidence \
                         WHERE inbox_item_id = ? AND relative_file_path = 'light_a.fits'",
                    )
                    .bind(id)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
                    v
                }
            };

            classify(db.pool(), force(&light.id, tmp.path())).await.unwrap();
            assert_eq!(stale(light.id.clone()).await, 1, "a child rescan keeps the warning");
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            assert_eq!(stale(light.id.clone()).await, 1, "a group rescan keeps the warning");
            repo::set_overrides(db.pool(), &light.id, "light_a.fits", None, Some("Ha"), None, None)
                .await
                .unwrap();
            assert_eq!(stale(light.id.clone()).await, 0, "a save clears it");
        }

        /// Finding 7: a forced child classify returns the destination
        /// preview, and the cached answer returns the same path.
        #[tokio::test]
        async fn child_classify_returns_the_destination_preview() {
            let db = test_db().await;
            let sg = "sg-r5-preview";
            let tmp = tempfile::tempdir().unwrap();
            write_complete_light(tmp.path(), "light_a.fits");
            insert_source_group_with_item(&db, sg, "item-r5-pv", "root-r5-pv", "").await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            let light = children(&db, sg).await.remove(0);

            let fresh = classify(db.pool(), force(&light.id, tmp.path())).await.unwrap();
            let cached = classify(
                db.pool(),
                ClassifyRequest { force_rescan: false, ..force(&light.id, tmp.path()) },
            )
            .await
            .unwrap();
            for resp in [&fresh, &cached] {
                assert_eq!(resp.breakdown.len(), 1, "{resp:#?}");
                // The light's own header: OBJECT, FILTER, DATE-OBS, type.
                let preview = resp.breakdown[0].destination_preview.as_deref();
                assert_eq!(preview, Some("M42/Ha/2025-10-10/light/"), "{resp:#?}");
            }
            assert_eq!(
                fresh.breakdown[0].destination_preview,
                cached.breakdown[0].destination_preview
            );
        }
    }

    // ── Inbox classify fixes, w2r3 (5xe6z, opp4w, yiq2w, cdth7, bqtq3, sew65) ─

    mod inbox6 {
        use super::*;

        /// A database in a file, so a second connection reads what is committed.
        async fn file_db(dir: &Path) -> Database {
            let url = format!("sqlite://{}?mode=rwc", dir.join("inbox6.db").display());
            let db = Database::connect(&url).await.unwrap();
            db.migrate().await.unwrap();
            db
        }

        async fn insert_legacy_item(db: &Database, id: &str) {
            repo::insert_inbox_item(
                db.pool(),
                &InsertInboxItem {
                    id,
                    root_id: "root-legacy",
                    relative_path: "",
                    file_count: 0,
                    content_signature: None,
                    lane: "fits",
                },
            )
            .await
            .unwrap();
        }

        fn force(item: &str, root: &Path) -> ClassifyRequest {
            ClassifyRequest {
                inbox_item_id: item.to_owned(),
                root_absolute_path: root.to_owned(),
                force_rescan: true,
            }
        }

        /// astro_plan-opp4w: a failed restore of a manual frame type fails the
        /// rescan, and a fresh connection still reads the saved type.
        #[tokio::test]
        async fn failed_restore_keeps_the_manual_type() {
            let dir = tempfile::tempdir().unwrap();
            let db = file_db(dir.path()).await;
            let tmp = tempfile::tempdir().unwrap();
            write_fits_with_imagetyp(tmp.path(), "light_a.fits", "Light Frame");
            insert_legacy_item(&db, "item-opp4w").await;
            classify(db.pool(), force("item-opp4w", tmp.path())).await.unwrap();
            repo::set_overrides(
                db.pool(),
                "item-opp4w",
                "light_a.fits",
                Some("dark"),
                None,
                None,
                None,
            )
            .await
            .unwrap();
            sqlx::query(
                "CREATE TRIGGER fail_restore BEFORE UPDATE ON inbox_classification_evidence \
                 WHEN NEW.manual_override IS NOT NULL \
                 BEGIN SELECT RAISE(ABORT, 'injected: restore failed'); END",
            )
            .execute(db.pool())
            .await
            .unwrap();

            let err = classify(db.pool(), force("item-opp4w", tmp.path()))
                .await
                .expect_err("a failed restore must fail the rescan");
            assert_eq!(err.code, ErrorCode::InternalDatabase, "{err:?}");

            let fresh = file_db(dir.path()).await;
            let saved: Option<String> = sqlx::query_scalar(
                "SELECT manual_override FROM inbox_classification_evidence \
                 WHERE inbox_item_id = 'item-opp4w' AND relative_file_path = 'light_a.fits'",
            )
            .fetch_one(fresh.pool())
            .await
            .unwrap();
            assert_eq!(saved.as_deref(), Some("dark"));
        }

        /// astro_plan-yiq2w: a rejected child insert fails the group command,
        /// and the old children and count stay.
        #[tokio::test]
        async fn rejected_child_insert_fails_the_group_command() {
            let db = test_db().await;
            let sg = "sg-yiq2w";
            let tmp = tempfile::tempdir().unwrap();
            write_fits_full(
                tmp.path(),
                "light_a.fits",
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
            insert_source_group_with_item(&db, sg, "item-yiq2w", "root-yiq2w", "").await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            write_fits_full(tmp.path(), "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
            let before = classify_state(&db, sg).await;
            sqlx::query(
                "CREATE TRIGGER fail_child BEFORE INSERT ON inbox_items \
                 BEGIN SELECT RAISE(ABORT, 'injected: child insert failed'); END",
            )
            .execute(db.pool())
            .await
            .unwrap();

            let err = classify_source_group(db.pool(), sg, tmp.path())
                .await
                .expect_err("a rejected child insert must fail the command");
            assert_eq!(err.code, ErrorCode::InternalDatabase, "{err:?}");
            assert_eq!(classify_state(&db, sg).await, before, "no child or count change");
        }

        fn keys(rows: &[persistence_inbox::repositories::inbox::InboxItemRow]) -> Vec<String> {
            let mut k: Vec<String> = rows.iter().map(|r| r.group_key.clone()).collect();
            k.sort();
            k
        }

        /// astro_plan-cdth7: the group command and a child classify skip the
        /// same masters, so group, child, group on an unchanged folder gives
        /// the same children each time.
        #[tokio::test]
        async fn master_membership_is_the_same_from_every_entry() {
            let db = test_db().await;
            let sg = "sg-cdth7";
            let tmp = tempfile::tempdir().unwrap();
            write_fits_full(
                tmp.path(),
                "light_a.fits",
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
            write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");
            insert_source_group_with_item(&db, sg, "item-cdth7", "root-cdth7", "").await;
            store_scanned_masters(&db, "root-cdth7", tmp.path()).await;

            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            let first = keys(&inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap());
            // The master is its own inbox item (the scan stores it), never a child.
            assert_eq!(first.len(), 1, "{first:?}");
            assert!(first[0].starts_with("type=light"), "{first:?}");
            let rows = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
            let light = rows.iter().find(|r| r.group_key.starts_with("type=light")).unwrap();

            classify(db.pool(), force(&light.id, tmp.path())).await.unwrap();
            let after_child = keys(&inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap());
            assert_eq!(after_child, first, "a child classify keeps the same children");

            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            let again = keys(&inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap());
            assert_eq!(again, first);
        }

        /// astro_plan-bqtq3: the first split of a group reads the frame type
        /// saved on its legacy item, groups with it and seeds the child.
        #[tokio::test]
        async fn first_split_uses_the_legacy_items_saved_type() {
            let db = test_db().await;
            let (sg, item) = ("sg-bqtq3", "item-bqtq3");
            let tmp = tempfile::tempdir().unwrap();
            write_fits_full(
                tmp.path(),
                "light_a.fits",
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
            insert_source_group_with_item(&db, sg, item, "root-bqtq3", "").await;
            inbox_repo::update_inbox_item_state(db.pool(), item, "plan_open").await.unwrap();
            classify(db.pool(), force(item, tmp.path())).await.unwrap();
            repo::set_overrides(db.pool(), item, "light_a.fits", Some("bias"), None, None, None)
                .await
                .unwrap();

            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

            let rows = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert!(rows[0].group_key.starts_with("type=bias"), "{}", rows[0].group_key);
            let evidence = inbox_repo::list_evidence(db.pool(), &rows[0].id).await.unwrap();
            assert_eq!(evidence[0].manual_override.as_deref(), Some("bias"), "{evidence:#?}");
        }

        /// astro_plan-sew65: after a child rescan a light with no FILTER keeps
        /// its header type and asks for the filter, not the frame type.
        #[tokio::test]
        async fn child_rescan_keeps_the_header_type_of_a_review_file() {
            let db = test_db().await;
            let sg = "sg-sew65";
            let tmp = tempfile::tempdir().unwrap();
            write_fits_full(
                tmp.path(),
                "light_a.fits",
                "Light Frame",
                Some("M42"),
                None,
                Some(300.0),
                None,
            );
            insert_source_group_with_item(&db, sg, "item-sew65", "root-sew65", "").await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            let child = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap().remove(0);

            classify(db.pool(), force(&child.id, tmp.path())).await.unwrap();

            let child = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap().remove(0);
            let files =
                crate::metadata::get_inbox_item_metadata(db.pool(), &child.id).await.unwrap();
            assert_eq!(files[0].image_typ.as_deref(), Some("Light Frame"));
            assert_eq!(files[0].frame_type_effective.as_deref(), Some("light"));
            assert!(files[0].missing_mandatory.iter().any(|k| k == "filter"), "{files:#?}");
            assert!(!files[0].missing_mandatory.iter().any(|k| k == "frameType"), "{files:#?}");
        }

        /// The group's evidence rows, by file: (item, raw, source, manual).
        async fn group_evidence(
            db: &Database,
            sg: &str,
        ) -> Vec<(String, Option<String>, String, Option<String>)> {
            let mut out = Vec::new();
            for child in inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap() {
                for ev in inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap() {
                    out.push((
                        ev.relative_file_path,
                        ev.raw_value,
                        ev.evidence_source,
                        ev.manual_override,
                    ));
                }
            }
            out.sort();
            out
        }

        /// Review 2115-1, blocker 1: a master-named file whose header the scan
        /// could not read has no master row, so it stays a child of its
        /// folder from both entry points instead of vanishing.
        #[tokio::test]
        async fn unread_master_named_file_stays_a_child() {
            let tmp = tempfile::tempdir().unwrap();
            write_fits_with_imagetyp(tmp.path(), "light_a.fits", "Light Frame");
            std::fs::write(tmp.path().join("masterDark.fits"), b"not a fits header").unwrap();

            for (sg, by_group) in [("sg-unread-g", true), ("sg-unread-i", false)] {
                let db = test_db().await;
                insert_source_group_with_item(&db, sg, "item-unread", "root-unread", "").await;
                assert!(
                    store_scanned_masters(&db, "root-unread", tmp.path()).await.is_empty(),
                    "the scan extracts no master from an unreadable header"
                );
                if by_group {
                    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
                } else {
                    classify(db.pool(), force("item-unread", tmp.path())).await.unwrap();
                }
                let files: Vec<String> =
                    group_evidence(&db, sg).await.into_iter().map(|e| e.0).collect();
                assert_eq!(files, ["light_a.fits", "masterDark.fits"], "{sg}: no file is hidden");
            }
        }

        /// Review 2115-1, blocker 1: a valid master added since the last scan
        /// has no row of its own yet, so it stays a child until a scan stores it.
        #[tokio::test]
        async fn master_added_since_the_scan_stays_a_child() {
            let db = test_db().await;
            let sg = "sg-new-master";
            let tmp = tempfile::tempdir().unwrap();
            write_fits_with_imagetyp(tmp.path(), "light_a.fits", "Light Frame");
            insert_source_group_with_item(&db, sg, "item-new-master", "root-new-master", "").await;
            store_scanned_masters(&db, "root-new-master", tmp.path()).await;
            write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");

            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            let files: Vec<String> =
                group_evidence(&db, sg).await.into_iter().map(|e| e.0).collect();
            assert_eq!(files, ["light_a.fits", "master_dark.fits"]);

            // Once a scan stores it, the master leaves the children.
            store_scanned_masters(&db, "root-new-master", tmp.path()).await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            let files: Vec<String> =
                group_evidence(&db, sg).await.into_iter().map(|e| e.0).collect();
            assert_eq!(files, ["light_a.fits"]);
        }

        /// Review 2115-1, blocker 2: before masters left the children, a
        /// master could be a child with a saved correction. The rescan after
        /// the upgrade keeps that child and its correction, from both entries.
        #[tokio::test]
        async fn upgrade_keeps_a_correction_on_an_old_master_child() {
            let tmp = tempfile::tempdir().unwrap();
            write_fits_full(
                tmp.path(),
                "light_a.fits",
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
            write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");

            for (sg, by_group) in [("sg-upg-g", true), ("sg-upg-i", false)] {
                let db = test_db().await;
                let root = "root-upg";
                insert_source_group_with_item(&db, sg, "item-upg", root, "").await;
                // The pre-upgrade rows: the master as a child of the folder,
                // with an evidence-only correction.
                let old = format!("{sg}-old-dark");
                inbox_repo::upsert_inbox_sub_item(
                    db.pool(),
                    &inbox_repo::UpsertInboxSubItem {
                        id: &old,
                        root_id: root,
                        relative_path: "",
                        source_group_id: sg,
                        group_key: "type=dark",
                        group_label: "(root) · dark",
                        frame_type: Some("dark"),
                        content_signature: "old",
                        file_count: 1,
                        lane: "fits",
                        needs_review: false,
                    },
                )
                .await
                .unwrap();
                let mut conn = db.pool().acquire().await.unwrap();
                repo::insert_evidence_batch(
                    &mut conn,
                    &[repo::InsertEvidence {
                        id: &format!("{sg}-ev"),
                        inbox_item_id: &old,
                        relative_file_path: "master_dark.fits",
                        frame_type: Some("dark"),
                        evidence_source: "imagetyp_header",
                        raw_value: Some("Master Dark"),
                        unclassified: false,
                        manual_override: None,
                        is_master: true,
                        master_detector: None,
                    }],
                )
                .await
                .unwrap();
                drop(conn);
                repo::set_overrides(
                    db.pool(),
                    &old,
                    "master_dark.fits",
                    Some("bias"),
                    None,
                    None,
                    None,
                )
                .await
                .unwrap();
                store_scanned_masters(&db, root, tmp.path()).await;

                if by_group {
                    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
                } else {
                    let rows = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
                    // The correction regroups the file as bias, so the old dark
                    // child is retired and the classify says so.
                    let err = classify(db.pool(), force(&rows[0].id, tmp.path()))
                        .await
                        .expect_err("the old dark child is regrouped");
                    assert_eq!(err.code, ErrorCode::InboxItemNotFound, "{err:?}");
                    let saved: Vec<_> =
                        group_evidence(&db, sg).await.into_iter().filter_map(|e| e.3).collect();
                    assert_eq!(saved, ["bias"], "{sg}: the child classify kept the correction");
                    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
                }

                let saved: Vec<_> = group_evidence(&db, sg)
                    .await
                    .into_iter()
                    .filter(|e| e.3.is_some())
                    .map(|e| (e.0, e.3))
                    .collect();
                assert_eq!(
                    saved,
                    [("master_dark.fits".to_owned(), Some("bias".to_owned()))],
                    "{sg}: the correction is never dropped"
                );
            }
        }

        /// astro_plan-bqtq3: a legacy item's saved frame type survives a
        /// first split started by the item command, and the next group
        /// command keeps both the child's key and its saved correction.
        #[tokio::test]
        async fn item_split_keeps_the_legacy_items_saved_type() {
            let db = test_db().await;
            let (sg, item) = ("sg-bqtq3-i", "item-bqtq3-i");
            let tmp = tempfile::tempdir().unwrap();
            write_fits_full(
                tmp.path(),
                "light_a.fits",
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
            insert_source_group_with_item(&db, sg, item, "root-bqtq3-i", "").await;
            // A legacy row with evidence and a saved type, not split yet.
            inbox_repo::update_inbox_item_state(db.pool(), item, "plan_open").await.unwrap();
            classify(db.pool(), force(item, tmp.path())).await.unwrap();
            repo::set_overrides(db.pool(), item, "light_a.fits", Some("bias"), None, None, None)
                .await
                .unwrap();
            inbox_repo::update_inbox_item_state(db.pool(), item, "pending_classification")
                .await
                .unwrap();

            classify(db.pool(), force(item, tmp.path())).await.unwrap();
            let after_item = group_evidence_with_keys(&db, sg).await;
            assert_eq!(after_item.len(), 1, "{after_item:?}");
            assert!(after_item[0].0.starts_with("type=bias"), "{after_item:?}");
            assert_eq!(after_item[0].1.as_deref(), Some("bias"), "item: correction saved");

            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
            let after_group = group_evidence_with_keys(&db, sg).await;
            assert_eq!(after_group.len(), 1, "{after_group:?}");
            assert!(after_group[0].0.starts_with("type=bias"), "{after_group:?}");
            assert_eq!(after_group[0].1.as_deref(), Some("bias"), "group: correction saved");
        }

        /// (child group key, manual type) of every evidence row of the group.
        async fn group_evidence_with_keys(
            db: &Database,
            sg: &str,
        ) -> Vec<(String, Option<String>)> {
            let mut out = Vec::new();
            for child in inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap() {
                for ev in inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap() {
                    out.push((child.group_key.clone(), ev.manual_override));
                }
            }
            out
        }

        /// Review 2115-2, finding 2: a filter-only or exposure-only edit on
        /// an old master child keeps the file on its child, from both entry
        /// points, and the child still reads the saved value.
        #[tokio::test]
        async fn upgrade_keeps_a_value_edit_on_an_old_master_child() {
            let tmp = tempfile::tempdir().unwrap();
            write_fits_full(
                tmp.path(),
                "light_a.fits",
                "Light Frame",
                Some("M42"),
                Some("Ha"),
                Some(300.0),
                None,
            );
            write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");

            for (sg, by_group, filter, exposure) in [
                ("sg-val-gf", true, Some("Ha"), None),
                ("sg-val-if", false, Some("Ha"), None),
                ("sg-val-ge", true, None, Some(30.0)),
                ("sg-val-ie", false, None, Some(30.0)),
            ] {
                let db = test_db().await;
                let root = "root-val";
                insert_source_group_with_item(&db, sg, "item-val", root, "").await;
                let old = format!("{sg}-old-dark");
                inbox_repo::upsert_inbox_sub_item(
                    db.pool(),
                    &inbox_repo::UpsertInboxSubItem {
                        id: &old,
                        root_id: root,
                        relative_path: "",
                        source_group_id: sg,
                        group_key: "type=dark",
                        group_label: "(root) · dark",
                        frame_type: Some("dark"),
                        content_signature: "old",
                        file_count: 1,
                        lane: "fits",
                        needs_review: false,
                    },
                )
                .await
                .unwrap();
                let mut conn = db.pool().acquire().await.unwrap();
                repo::insert_evidence_batch(
                    &mut conn,
                    &[repo::InsertEvidence {
                        id: &format!("{sg}-ev"),
                        inbox_item_id: &old,
                        relative_file_path: "master_dark.fits",
                        frame_type: Some("dark"),
                        evidence_source: "imagetyp_header",
                        raw_value: Some("Master Dark"),
                        unclassified: false,
                        manual_override: None,
                        is_master: true,
                        master_detector: None,
                    }],
                )
                .await
                .unwrap();
                drop(conn);
                repo::set_overrides(
                    db.pool(),
                    &old,
                    "master_dark.fits",
                    None,
                    filter,
                    exposure,
                    None,
                )
                .await
                .unwrap();
                store_scanned_masters(&db, root, tmp.path()).await;

                if by_group {
                    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
                } else if let Err(err) = classify(db.pool(), force(&old, tmp.path())).await {
                    // The value can regroup the file under a new key; the old
                    // child is then retired, which is the only error allowed.
                    assert_eq!(err.code, ErrorCode::InboxItemNotFound, "{sg}: {err:?}");
                }

                let mut owner = None;
                for child in inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap() {
                    for ev in inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap() {
                        if ev.relative_file_path == "master_dark.fits" {
                            owner = Some(ev);
                        }
                    }
                }
                let ev = owner.unwrap_or_else(|| panic!("{sg}: a child still owns the file"));
                assert_eq!(ev.override_filter.as_deref(), filter, "{sg}");
                assert_eq!(ev.override_exposure_s, exposure, "{sg}");
            }
        }

        /// Review 2115-1, blocker 3: an edit never rewrites a file's recorded
        /// header. The edited light keeps its raw `Light Frame`, an untouched
        /// sibling keeps its raw `mystery`, and a file with no assigned type
        /// has no header source, from the group command and after the edit.
        #[tokio::test]
        async fn an_edit_keeps_every_files_scanned_header() {
            use contracts_core::inbox::{InboxReclassifyFileOverride, InboxReclassifyV2Request};
            let db = test_db().await;
            let sg = "sg-raw-header";
            let tmp = tempfile::tempdir().unwrap();
            write_fits_with_imagetyp(tmp.path(), "light_a.fits", "Light Frame");
            write_fits_with_imagetyp(tmp.path(), "odd_b.fits", "mystery");
            insert_source_group_with_item(&db, sg, "item-raw", "root-raw", "").await;
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

            let expect_odd =
                ("odd_b.fits".to_owned(), Some("mystery".to_owned()), "none".to_owned(), None);
            let after_group = group_evidence(&db, sg).await;
            assert_eq!(after_group[1], expect_odd, "no type, no header source: {after_group:#?}");

            let mut props = std::collections::HashMap::new();
            props.insert("frameType".to_owned(), serde_json::json!("bias").into());
            crate::reclassify::reclassify_v2(
                db.pool(),
                InboxReclassifyV2Request {
                    root_absolute_path: tmp.path().to_string_lossy().into_owned(),
                    source_group_id: Some(sg.to_owned()),
                    inbox_item_id: None,
                    overrides: vec![InboxReclassifyFileOverride {
                        file_path: "light_a.fits".to_owned(),
                        properties: props,
                    }],
                    bulk: vec![],
                },
            )
            .await
            .unwrap();

            let after_edit = group_evidence(&db, sg).await;
            assert_eq!(
                after_edit,
                [
                    (
                        "light_a.fits".to_owned(),
                        Some("Light Frame".to_owned()),
                        "manual_override".to_owned(),
                        Some("bias".to_owned())
                    ),
                    expect_odd,
                ],
                "{after_edit:#?}"
            );
        }
    }
}
