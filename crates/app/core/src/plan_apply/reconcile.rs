// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Boot reconciliation of filesystem-mutation intents (constitution v1.1.0 §V).
//!
//! Runs once at startup, after [`super::sweep_crashed_applying_plans`] has
//! flipped crashed `applying` plans to `paused`. For every non-terminal item of
//! those plans it resolves the source/destination paths (the same resolution
//! the executor uses), probes filesystem reality via [`fs_executor::classify`],
//! and persists the verdict:
//!
//! - **Completed** — the mutation is visible on disk; heal the record to
//!   `succeeded` (unambiguous, re-derivable — auto-heal per constitution).
//! - **NotStarted** — no effect on disk; record that this crash's check found
//!   it not started, and leave the item for the user-approved resume path. A
//!   later check during the same crash skips it, so only the executor judges
//!   it after that (astro-plan-2k9bh).
//! - **Unreadable** — a probe failed (such as permission denied); record
//!   nothing, so the next boot or resume checks again.
//! - **Ambiguous** — inconsistent or unresolvable; mark `failed` with a
//!   `reconcile.ambiguous` reason so the unclean-shutdown prompt surfaces it for
//!   an explicit user resume/repair decision.
//!
//! No new write-ahead journal is introduced: the intent is the existing plan
//! `applying` state + `plan_apply_runs` row, and the outcome is the existing
//! per-item `plan_items.item_state`. This pass only reads those and reconciles.

use std::collections::HashMap;

use camino::Utf8PathBuf;
use domain_core::ids::{new_id, Timestamp};
use sqlx::SqlitePool;

use super::{apply_repo, try_build_root_map};
use fs_executor::{classify, MutationShape, ReconcileVerdict};
use fs_pathsafe::contain::normalize_utf8;

/// Outcome of the boot reconciliation pass, consumed by the unclean-shutdown
/// recovery prompt (kyo7.48).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Items healed to `succeeded` because the filesystem showed the mutation
    /// completed.
    pub healed: usize,
    /// Items left `pending`/`applying` for the user-approved resume path.
    pub left_for_resume: usize,
    /// Items whose filesystem state could not be read; left unrecorded so a
    /// later boot or resume checks them again.
    pub unreadable: usize,
    /// Ids of plans holding at least one item that needs an explicit user
    /// resume/repair decision (ambiguous filesystem state).
    pub ambiguous_plan_ids: Vec<String>,
}

impl ReconcileReport {
    /// Whether any item requires the user's explicit resume/repair decision.
    #[must_use]
    pub fn needs_user_review(&self) -> bool {
        !self.ambiguous_plan_ids.is_empty()
    }
}

/// Map the persistence-layer action string to the executor's filesystem-effect
/// shape. `mkdir` creates a directory, `link` the recorded materialization of
/// its source, `write_manifest` a file only the executor can render; `move`/
/// `archive` relocate; `delete`/`trash` remove; `catalogue`/unknown have no
/// filesystem effect to probe.
fn shape_for(item: &apply_repo::UnreconciledItem) -> MutationShape {
    match item.action.as_str() {
        "move" | "archive" => MutationShape::Relocate,
        "delete" | "trash" => MutationShape::Remove,
        "mkdir" => MutationShape::CreateDir,
        "link" => MutationShape::CreateLink(super::paths::materialization_from_provenance_json(
            item.provenance.as_deref(),
        )),
        "write_manifest" => MutationShape::WriteFile,
        _ => MutationShape::None,
    }
}

/// Reconcile the intents of crashed plans against the filesystem.
///
/// `plan_ids` is the list returned by [`super::sweep_crashed_applying_plans`].
/// Plans paused by an earlier crash are reconciled too, so a boot whose
/// reconciliation failed is retried on the next boot (astro-plan-2k9bh).
/// Only plans whose CURRENT run is paused for a crash are touched, checked
/// again in each write: a plan started or resumed after the sweep is live, and
/// its items belong to its executor.
/// Reconciliation is idempotent: healed items are no longer pending, and an
/// item with no effect on disk stays pending, recorded as checked for this
/// crash so no later check reclassifies it from disk.
/// Returns a [`ReconcileReport`] summarising the classification.
///
/// # Errors
///
/// Returns [`persistence_core::DbError`] on connection failure, including a
/// failed root lookup. A root with no row is not fatal — its items classify
/// as ambiguous.
pub async fn reconcile_crashed_plans(
    pool: &SqlitePool,
    plan_ids: &[String],
) -> Result<ReconcileReport, persistence_core::DbError> {
    let mut ids: std::collections::BTreeSet<String> = plan_ids.iter().cloned().collect();
    ids.extend(apply_repo::list_crash_paused_plans(pool).await?);
    let ids: Vec<String> = ids.into_iter().collect();
    reconcile_plans(pool, &ids).await
}

/// Reconcile exactly `plan_ids`. Crash resume calls this for its own plan and
/// refuses to resume when it fails, so a completed move is healed before the
/// executor could replay it (astro-plan-2k9bh).
///
/// # Errors
///
/// As [`reconcile_crashed_plans`].
pub(super) async fn reconcile_plans(
    pool: &SqlitePool,
    plan_ids: &[String],
) -> Result<ReconcileReport, persistence_core::DbError> {
    let items = apply_repo::list_unreconciled_items(pool, plan_ids).await?;
    if items.is_empty() {
        return Ok(ReconcileReport::default());
    }

    // Resolve each referenced root once. A root with no row leaves its items'
    // paths as None, which the classifier treats as ambiguous. A lookup ERROR
    // is returned before any item is classified (astro-plan-2k9bh): an
    // unread source must never be recorded as a failed item.
    let root_ids: Vec<&str> = items
        .iter()
        .flat_map(|i| [i.from_root_id.as_deref(), i.to_root_id.as_deref()])
        .flatten()
        .collect();
    let root_map = try_build_root_map(pool, &root_ids).await?;

    let mut report = ReconcileReport::default();
    let mut ambiguous: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    for item in &items {
        let shape = shape_for(item);
        let source = resolve(&root_map, item.from_root_id.as_deref(), &item.from_relative_path);
        // Archive stores its destination in `archive_path` (root-relative when a
        // from_root is set, else absolute); other relocates/creates use
        // `to_relative_path` against the destination root.
        let destination = if item.action == "archive" {
            resolve_archive(&root_map, item)
        } else {
            resolve(&root_map, item.to_root_id.as_deref(), &item.to_relative_path)
        };

        let verdict = classify(shape, source.as_deref(), destination.as_deref());
        match verdict {
            ReconcileVerdict::Completed => {
                let run_id = active_run_id(pool, &item.plan_id).await;
                // false: another recovery recorded it, or the plan resumed.
                if apply_repo::record_reconciled_outcome(
                    pool,
                    item,
                    "succeeded",
                    &run_id,
                    None,
                    &Timestamp::now_iso(),
                    &new_id(),
                )
                .await?
                {
                    report.healed += 1;
                }
            }
            ReconcileVerdict::NotStarted => {
                let run_id = active_run_id(pool, &item.plan_id).await;
                apply_repo::record_checked_not_started(
                    pool,
                    item,
                    &run_id,
                    &Timestamp::now_iso(),
                    &new_id(),
                )
                .await?;
                report.left_for_resume += 1;
            }
            ReconcileVerdict::Unreadable => {
                report.unreadable += 1;
            }
            ReconcileVerdict::Ambiguous => {
                let run_id = active_run_id(pool, &item.plan_id).await;
                if apply_repo::record_reconciled_outcome(
                    pool,
                    item,
                    "failed",
                    &run_id,
                    Some("filesystem state ambiguous at boot; needs user resume/repair"),
                    &Timestamp::now_iso(),
                    &new_id(),
                )
                .await?
                {
                    ambiguous.insert(item.plan_id.clone());
                }
            }
        }
    }

    report.ambiguous_plan_ids = ambiguous.into_iter().collect();
    Ok(report)
}

/// Resolve a root-relative path to an absolute path, mirroring the executor's
/// path resolution (`root.join(relative)` then lexical normalization). Returns
/// `None` when the root is unresolved or the relative path is empty — either
/// makes the item ambiguous.
fn resolve(
    root_map: &HashMap<String, Utf8PathBuf>,
    root_id: Option<&str>,
    relative: &str,
) -> Option<Utf8PathBuf> {
    if relative.is_empty() {
        return None;
    }
    let root = root_id.and_then(|rid| root_map.get(rid))?;
    Some(normalize_utf8(&root.join(relative)))
}

/// Resolve an archive item's destination from `archive_path`. When
/// `from_root_id` is set the stored path is root-relative; otherwise it is
/// already absolute (matching `archive_generator`'s two storage modes).
fn resolve_archive(
    root_map: &HashMap<String, Utf8PathBuf>,
    item: &apply_repo::UnreconciledItem,
) -> Option<Utf8PathBuf> {
    let archive = item.archive_path.as_deref()?;
    if archive.is_empty() {
        return None;
    }
    match item.from_root_id.as_deref().and_then(|rid| root_map.get(rid)) {
        Some(root) => Some(normalize_utf8(&root.join(archive))),
        None => Some(normalize_utf8(Utf8PathBuf::from(archive).as_path())),
    }
}

/// The crashed run id for a plan, used to link the reconciliation event. Falls
/// back to an empty string when no run row is found (the event still records
/// the transition; the run linkage is best-effort).
async fn active_run_id(pool: &SqlitePool, plan_id: &str) -> String {
    apply_repo::get_active_run(pool, plan_id).await.ok().flatten().map(|r| r.id).unwrap_or_default()
}
