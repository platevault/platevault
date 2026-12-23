// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Sub-item planning and materialization.

#[allow(clippy::wildcard_imports)]
use super::*;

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
pub(super) async fn write_sub_items(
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
pub(super) async fn read_child_manual_overrides_conn(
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
pub(super) fn key_frame_type(group_key: &str) -> Option<&str> {
    group_key
        .strip_prefix("type=")
        .and_then(|rest| rest.split('·').next())
        .filter(|s| !s.is_empty() && *s != "unknown")
}

impl PlannedGroup {
    /// The frame type of the group's files, from its key: known even when
    /// the group needs review, which clears the row's own type.
    pub(super) fn file_frame_type(&self) -> Option<&str> {
        key_frame_type(&self.group_key)
    }
}

/// One planned sub-item: its group, review flag, frame type, signature and
/// files, all computed before any write.
#[allow(clippy::type_complexity)]
pub(super) struct PlannedGroup {
    pub(super) group_key: String,
    pub(super) group_label: String,
    pub(super) is_needs_review: bool,
    pub(super) frame_type_str: Option<String>,
    pub(super) sub_sig: String,
    pub(super) files:
        Vec<(String, FileIdentity, Option<std::sync::Arc<metadata_core::RawFileMetadata>>)>,
    /// Where the active pattern puts the group's first file; `None` until
    /// [`SubItemPlan::with_previews`] resolves it.
    pub(super) destination_preview: Option<String>,
}

/// The sub-items a source group splits into, in group-key order.
pub(crate) struct SubItemPlan {
    groups: Vec<PlannedGroup>,
}

impl SubItemPlan {
    /// The wire text of every planned file.
    pub(super) fn file_texts(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().flat_map(|g| g.files.iter().map(|(rel, _, _)| rel.as_str()))
    }

    /// Resolve each classified child's destination preview from its first
    /// file's scanned header and the active pattern (spec 041 FR-024), the
    /// way [`plan_breakdown`] does for a folder. No I/O.
    pub(super) fn with_previews(mut self, ctx: &PreviewContext) -> Self {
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
pub(super) struct SubItemSeed<'p> {
    pub(super) persisted_id: String,
    pub(super) group: &'p PlannedGroup,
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
pub(super) async fn write_child_rows(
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
pub(super) async fn restore_child_manual_overrides(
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
