// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Source-group classify helpers: overrides, evidence and stored-text keys.

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Helpers ───────────────────────────────────────────────────────────────────

pub(super) fn parse_f64(s: Option<&String>) -> Option<f64> {
    s.and_then(|v| v.trim().parse::<f64>().ok())
}
pub(super) fn parse_i64(s: Option<&String>) -> Option<i64> {
    s.and_then(|v| {
        let t = v.trim();
        t.parse::<i64>().ok().or_else(|| t.strip_suffix(".0").and_then(|i| i.parse::<i64>().ok()))
    })
}
pub(super) fn parse_i32(s: Option<&String>) -> Option<i32> {
    s.and_then(|v| {
        let t = v.trim();
        t.parse::<i32>().ok().or_else(|| t.strip_suffix(".0").and_then(|i| i.parse::<i32>().ok()))
    })
}

/// A file as the grouping reads it: wire text, frame type and header.
pub(super) type FileRecord =
    (String, Option<FrameType>, Option<std::sync::Arc<metadata_core::RawFileMetadata>>);

/// The source group a classify writes: its children and its overrides.
pub(super) struct GroupTarget<'a> {
    pub(super) source_group_id: &'a str,
    pub(super) root_id: &'a str,
    pub(super) relative_path: &'a str,
    /// The `inbox_items` lane the children carry (`fits` / `video`).
    pub(super) lane: &'a str,
    /// The stored text of the master items under the folder, which never
    /// become children ([`drop_stored_masters`]).
    pub(super) masters: &'a [String],
}

/// The overrides of one source group, read in a classify's write transaction.
pub(super) struct GroupOverrides {
    pub(super) rows: Vec<persistence_inbox::repositories::inbox::FileOverrideRow>,
    /// `rows[i]`'s current file text, or its stored text when it names no
    /// file the scan read.
    pub(super) paths: Vec<String>,
    /// The children's manual frame types, keyed by current file text. Read
    /// only when the classify replaces the children.
    pub(super) child_manual: HashMap<String, repo::ManualOverrideRow>,
}

impl GroupOverrides {
    /// Whether `rel` has a saved correction here: a child's manual type or
    /// any group-keyed value. A master file with one stays on its child
    /// ([`drop_stored_masters`]): the values belong to this folder's group,
    /// so its own master item would not read them.
    pub(super) fn keeps_file(&self, rel: &str) -> bool {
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
pub(super) async fn read_group_overrides_conn(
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
pub(super) const VALUE_KEYS: [&str; 7] =
    ["exposureS", "filter", "gain", "target", "binning", "temperatureC", "offset"];

/// The grouping records of `file_work` with the user's overrides layered on,
/// BEFORE any tally or split reads them (#854 CI race + the
/// rescan-reverts-overrides bug): without this, every classify reverted a
/// reclassified file to its raw-header state.
///
/// Frame type: a child's manual type, then the item's own evidence override
/// (`item_manual`), then the durable group-keyed `frameType`, then the
/// header. Values: the group-keyed override, then the header. No I/O.
pub(super) fn effective_records(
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
pub(super) async fn write_group_conn(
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
pub(super) async fn classify_group_conn(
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
pub(super) async fn classify_child_conn(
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
pub(super) async fn restore_overrides_conn(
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
pub(super) fn stale_generic_override_paths(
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
pub(super) struct HeaderEvidence {
    pub(super) frame_type: Option<FrameType>,
    pub(super) evidence_source: EvidenceSource,
    pub(super) raw_value: Option<String>,
    pub(super) is_unclassified: bool,
    pub(super) is_master: bool,
    pub(super) master_detector: Option<&'static str>,
}

/// Master detection first (spec 040 FR-004), then the `IMAGETYP`
/// normalization table (T014/T016), from the scanned header `raw` of the
/// file at wire text `rel`. No I/O.
pub(super) fn header_evidence(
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
pub(super) fn build_file_metadata_upsert<'a>(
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
pub(super) struct OverrideSnapshot {
    pub(super) relative_file_path: String,
    pub(super) manual_override: Option<String>,
    /// True when the file's current on-disk identity (size/mtime) differs from
    /// the stored `inbox_file_metadata` row, meaning the file changed since the
    /// override was recorded.
    pub(super) stale: bool,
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
pub(super) async fn read_evidence_overrides_conn(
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
pub(super) fn identity_changed(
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
pub(super) fn current_files<'a>(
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
pub(super) fn file_for_stored_text<'a>(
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
pub(super) fn stored_key(text: &str) -> std::borrow::Cow<'_, str> {
    crate::legacy_rows::old_text(text).map_or(std::borrow::Cow::Borrowed(text), Into::into)
}

/// The one of `items` whose text (`text_of`) a row stored under `stored`
/// names: the item with exactly that text, else the only item whose
/// [`stored_key`] equals the [`stored_key`] of `stored`. When several share
/// the key, the row could belong to any of them, so none is chosen.
pub(super) fn match_stored_key<'a, T>(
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
pub(super) async fn rekey_old_text_file_overrides(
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
