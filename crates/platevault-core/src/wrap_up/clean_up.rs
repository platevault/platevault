// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Wrap up's Clean up (spec 071 STO-FR-01/02/04/05/10; D19, D-W81, D-W98):
//! the entries Apply placed in `View/`, Copies ticked and Symlinks unticked,
//! and whatever `View (previous)/` still holds, unticked. Only the rows the
//! user confirmed are retired. A link `PlateVault` placed is deleted after
//! its no-follow check proves it is still the recorded link pointing at its
//! original; a copy goes to the OS Trash once it still holds the bytes
//! `PlateVault` placed (for an isolated patched copy, the bytes it was
//! proven to hold when written) and its original re-verifies, both
//! immediately before the move; a leftover goes to the OS Trash after its
//! recorded evidence re-verifies. Anything that fails stays, named.
//! Review reports each row's evidence and whether the OS Trash can take it,
//! per folder with movable and blocked counts, and Clean up runs only the
//! review it was given, by its digest.
//! `Processing/`, `Output/`, originals and library frames are never listed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use persistence_library::ApplyInputs;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::project_folder;
use crate::apply::files;
use crate::custody::trash::{self, OsTrash, Retirement};
use crate::custody::{same_identity, verify_source};
use crate::layout::{VIEW_FOLDER, VIEW_PREVIOUS_FOLDER};
use crate::library::{blocking, Library};
use crate::project_output::OutputProtection;
use crate::{
    inventory, CleanUpAction, CleanUpEntry, CleanUpEntryKind, CleanUpEvidence, CleanUpLocation,
    CleanUpOutcome, CleanUpReference, CleanUpReport, CleanUpRequest, CleanUpResult, CleanUpReview,
    EntryEvidence, EntryKind, EntryPlacement, ItemReason, KeptCopy, LibraryError, ManifestEntry,
    NativePath, ObservationFingerprint, PreviousItem, PreviousItemReason, PreviousItemReview,
    ReasonCode, RetainedOriginal, WrapUpOutcome, WrapUpStep,
};

impl Library {
    /// The Clean up step as it opens (STO-FR-01): every entry still in the
    /// installed View, Copies preselected, and every file `View (previous)/`
    /// still holds, unticked. Each row names what it relies on and whether
    /// `trash` can take it (STO-FR-04/05). Read-only; it re-verifies each
    /// placed copy's retained original against its recorded digest (hashing
    /// off the UI thread) and writes nothing.
    ///
    /// # Errors
    /// `InvalidInput` for a Project that is not open; `NotFound` for an
    /// unknown Project; catalog errors.
    pub async fn clean_up_review(
        &self,
        project_id: Uuid,
        trash: Arc<dyn OsTrash>,
    ) -> Result<CleanUpReview, LibraryError> {
        let inputs = self.catalog().apply_inputs(project_id).await?;
        if !inputs.lifecycle.is_open() {
            return Err(LibraryError::InvalidInput(format!(
                "a {} Project is locked; its Clean up is a read-only record",
                inputs.lifecycle
            )));
        }
        let removed = match &inputs.installed {
            Some(installed) => {
                self.catalog().view_entry_removals(project_id, installed.generation).await?
            }
            None => BTreeSet::new(),
        };
        let sources: BTreeSet<Uuid> = inputs
            .installed
            .iter()
            .flat_map(|installed| installed.entries.iter())
            .filter(|entry| !removed.contains(&entry.seq))
            .chain(inputs.leftovers.iter().filter_map(|item| placed_leftover(&inputs, item)))
            .map(files::source_id)
            .collect();
        let references = self
            .catalog()
            .clean_up_references(project_id, &sources, Path::new(VIEW_PREVIOUS_FOLDER))
            .await?;
        blocking(move || review(&inputs, &removed, &references, trash.as_ref())).await
    }

    /// Clean up the rows the user confirmed (STO-FR-04/05) and record the
    /// step: Finished, or Skipped when nothing was selected though something
    /// was offered. Once `View/` holds nothing more it is removed and its
    /// manifest retired; once `View (previous)/` is empty it goes too.
    ///
    /// # Errors
    /// `Conflict` when the Project, its View or the review moved since the
    /// user saw it;
    /// `InvalidInput` for a row the review doesn't offer, while Wrap up
    /// doesn't open or out of order; catalog errors.
    pub async fn clean_up(
        &self,
        request: &CleanUpRequest,
        trash: Arc<dyn OsTrash>,
    ) -> Result<CleanUpReport, LibraryError> {
        self.clean_up_with_progress(request, trash, &|_, _| {}).await
    }

    /// [`Self::clean_up`] that calls `progress(done, total)` once the Project
    /// is reserved, with `done` 0, and again after each confirmed row is
    /// handled, kept rows included (STO-FR-05). A step with nothing selected
    /// runs no rows and reports none.
    ///
    /// # Errors
    /// As [`Self::clean_up`].
    #[allow(clippy::too_many_lines)]
    pub async fn clean_up_with_progress(
        &self,
        request: &CleanUpRequest,
        trash: Arc<dyn OsTrash>,
        progress: &(dyn Fn(u32, u32) + Send + Sync),
    ) -> Result<CleanUpReport, LibraryError> {
        let project_id = request.project_id;
        let review = self.clean_up_review(project_id, Arc::clone(&trash)).await?;
        if review.desired_revision != request.desired_revision
            || review.generation != request.generation
            || review.digest != request.digest
        {
            return Err(LibraryError::Conflict {
                id: project_id,
                current: review.desired_revision,
                successors: Vec::new(),
            });
        }
        let selected: BTreeSet<&NativePath> = request.selected.iter().collect();
        if let Some(stray) =
            selected.iter().find(|path| review.entries.iter().all(|entry| entry.path != ***path))
        {
            return Err(LibraryError::InvalidInput(format!(
                "Clean up doesn't offer {}; review it again",
                stray.display()
            )));
        }
        if selected.is_empty() {
            let outcome = if review.entries.is_empty() {
                WrapUpOutcome::Finished
            } else {
                WrapUpOutcome::Skipped
            };
            let record = self
                .catalog()
                .record_wrap_up_step(
                    project_id,
                    review.desired_revision,
                    WrapUpStep::CleanUp,
                    outcome,
                )
                .await?;
            return Ok(CleanUpReport { record, results: Vec::new(), view_removed: false });
        }
        let operation = self.reserve_clean_up(project_id, review.desired_revision).await?;
        let inputs = self.catalog().apply_inputs(project_id).await?;
        let protection = self.output_protection(project_id).await?;
        let project = project_folder(inputs.parent.as_ref(), &inputs.name)?.ok_or_else(|| {
            LibraryError::InvalidInput("the Project has no processing location yet".into())
        })?;
        let mut results = Vec::with_capacity(selected.len());
        let mut previous_touched = false;
        let total = u32::try_from(selected.len()).unwrap_or(u32::MAX);
        progress(0, total);
        for entry in review.entries.iter().filter(|entry| selected.contains(&entry.path)) {
            let absolute = project.join(entry.path.relative_path()?);
            let outcome = if let Some(refused) =
                refusal(&results, &protection, &absolute, &entry.action)
            {
                refused
            } else {
                match &entry.kind {
                    CleanUpEntryKind::Placed { seq, .. } => {
                        let installed =
                            inputs.installed.as_ref().ok_or_else(|| LibraryError::Conflict {
                                id: project_id,
                                current: review.desired_revision,
                                successors: Vec::new(),
                            })?;
                        let placed = installed
                            .entries
                            .iter()
                            .find(|placed| placed.seq == *seq)
                            .cloned()
                            .ok_or_else(|| LibraryError::NotFound(format!("View entry {seq}")))?;
                        let original =
                            files::Original::all(&inputs).remove(&files::source_id(&placed));
                        let trash = Arc::clone(&trash);
                        let outcome = blocking(move || {
                            Ok(remove_placed(&absolute, &placed, original.as_ref(), trash.as_ref()))
                        })
                        .await?;
                        if let CleanUpOutcome::Deleted | CleanUpOutcome::Trashed = outcome {
                            self.catalog()
                                .record_view_entry_removal(
                                    &operation,
                                    installed.generation,
                                    *seq,
                                    outcome == CleanUpOutcome::Trashed,
                                )
                                .await?;
                        }
                        outcome
                    }
                    CleanUpEntryKind::Leftover { .. } => {
                        previous_touched = true;
                        self.trash_leftover(project_id, &inputs, &entry.path, &trash).await?
                    }
                }
            };
            results.push(CleanUpResult { path: entry.path.clone(), outcome });
            progress(u32::try_from(results.len()).unwrap_or(u32::MAX), total);
        }
        let removed = match &inputs.installed {
            Some(installed) => {
                self.catalog().view_entry_removals(project_id, installed.generation).await?
            }
            None => BTreeSet::new(),
        };
        let every_entry_removed = inputs
            .installed
            .as_ref()
            .is_some_and(|installed| installed.entries.iter().all(|e| removed.contains(&e.seq)));
        let (view_removed, previous_gone) = blocking({
            let project = project.clone();
            move || Ok(remove_emptied(&project, every_entry_removed, previous_touched))
        })
        .await?;
        if previous_gone && inputs.previous.is_some() {
            self.catalog().retire_previous_view(project_id).await?;
        }
        let record = self.catalog().finish_clean_up(&operation, view_removed).await?;
        Ok(CleanUpReport { record, results, view_removed })
    }

    /// Reserve the Project for its Clean up. An Open that verified the View
    /// starts its process first; an Open that starts later sees the
    /// reservation and refuses.
    async fn reserve_clean_up(
        &self,
        project_id: Uuid,
        expected: crate::Revision,
    ) -> Result<crate::ProjectOperation, LibraryError> {
        let _open = crate::handoff::view_swap_guard(project_id).await;
        self.catalog().begin_clean_up(project_id, expected).await
    }

    /// Move one leftover the user ticked to the OS Trash once it is still the
    /// recorded file, and record its review.
    async fn trash_leftover(
        &self,
        project_id: Uuid,
        inputs: &ApplyInputs,
        path: &NativePath,
        trash: &Arc<dyn OsTrash>,
    ) -> Result<CleanUpOutcome, LibraryError> {
        let Some(item) = inputs.leftovers.iter().find(|item| item.path == *path).cloned() else {
            return Ok(kept(ReasonCode::SourceUnavailable, format!("{} is gone", path.display())));
        };
        let trash = Arc::clone(trash);
        let retired = blocking(move || {
            Ok(retirement(trash::retire(trash.as_ref(), &item.evidence, &[], || Ok(()))))
        })
        .await?;
        if retired == CleanUpOutcome::Trashed {
            self.catalog()
                .review_previous_item(project_id, path, PreviousItemReview::Trashed)
                .await?;
        }
        Ok(retired)
    }
}

/// Why `absolute` stays before anything is asked of it: an earlier entry
/// could not put back an entry that took its path, which stops the rest, it
/// is protected Output, or the review the user confirmed refused it. A Trash
/// that returns since that review doesn't move a row it blocked.
fn refusal(
    results: &[CleanUpResult],
    protection: &OutputProtection,
    absolute: &Path,
    action: &CleanUpAction,
) -> Option<CleanUpOutcome> {
    let stopped = results.iter().any(|done| {
        matches!(&done.outcome, CleanUpOutcome::Uncertain { reason }
            if reason.code == ReasonCode::PutBackFailed)
    });
    if stopped {
        return Some(kept(
            ReasonCode::Stopped,
            format!("{} stays: an earlier entry could not be put back", absolute.display()),
        ));
    }
    if protection.protects(absolute) {
        return Some(kept(
            ReasonCode::Protected,
            format!("{} is protected Output", absolute.display()),
        ));
    }
    match action {
        CleanUpAction::Blocked { reason } => Some(CleanUpOutcome::Kept { reason: reason.clone() }),
        CleanUpAction::Trash | CleanUpAction::Delete => None,
    }
}

fn kept(code: ReasonCode, detail: String) -> CleanUpOutcome {
    CleanUpOutcome::Kept { reason: ItemReason::new(code, detail) }
}

fn retirement(retired: Retirement) -> CleanUpOutcome {
    match retired {
        Retirement::Moved => CleanUpOutcome::Trashed,
        Retirement::Unsupported(reason) | Retirement::Blocked(reason) => {
            CleanUpOutcome::Kept { reason }
        }
        Retirement::Uncertain(reason) => CleanUpOutcome::Uncertain { reason },
    }
}

/// The previous-View entry that placed `item`, when an earlier Apply did:
/// a changed or unverified copy or link, never a file the user added.
fn placed_leftover<'a>(inputs: &'a ApplyInputs, item: &PreviousItem) -> Option<&'a ManifestEntry> {
    if item.reason == PreviousItemReason::UntickedFile {
        return None;
    }
    let path = item.path.to_path_buf().ok()?;
    inputs.previous.as_ref()?.entries.iter().find(|entry| {
        entry
            .path
            .relative_path()
            .is_ok_and(|relative| Path::new(VIEW_PREVIOUS_FOLDER).join(relative) == path)
    })
}

/// The rows Clean up offers. A placed entry's retained original is the one
/// the catalogue records for it. A leftover an earlier Apply placed names
/// the original it was placed from, without claiming it still matches; a
/// file the user added has none on record. Each row's size is read now,
/// without following a link. Each row records the evidence execution
/// re-verifies and what it does with the row: a placed link is deleted, and
/// anything else goes to the OS Trash only where `trash` can take it. A copy
/// with no original on record or no identity recorded when it was written
/// is blocked, since execution could never prove it. An entry another
/// Project still references, or one that is blocked, is never preselected.
fn review(
    inputs: &ApplyInputs,
    removed: &BTreeSet<u32>,
    references: &BTreeMap<Uuid, Vec<CleanUpReference>>,
    trash: &dyn OsTrash,
) -> Result<CleanUpReview, LibraryError> {
    let project = project_folder(inputs.parent.as_ref(), &inputs.name)?;
    let originals = files::Original::all(inputs);
    let mut entries = Vec::new();
    if let (Some(project), Some(installed)) = (&project, &inputs.installed) {
        let view = project.join(VIEW_FOLDER);
        for entry in installed.entries.iter().filter(|entry| !removed.contains(&entry.seq)) {
            let relative = entry.path.relative_path()?;
            let Ok(metadata) = fs::symlink_metadata(view.join(&relative)) else { continue };
            let link = entry.placement == EntryPlacement::Symlink;
            let source = files::source_id(entry);
            let other_projects = references.get(&source).cloned().unwrap_or_default();
            let original = originals.get(&source);
            let retained_original = match original {
                Some(original) => RetainedOriginal::OnRecord {
                    root: original.root.clone(),
                    path: original.path.clone(),
                    size_bytes: entry.source_fingerprint.size_bytes,
                    sha256: entry.source_sha256.clone(),
                },
                None => RetainedOriginal::Missing,
            };
            let size_bytes = if link { 0 } else { metadata.len() };
            let action = if link {
                CleanUpAction::Delete
            } else {
                copy_action(trash, entry, original, &view.join(&relative), size_bytes)
            };
            entries.push(CleanUpEntry {
                path: NativePath::from_path(&Path::new(VIEW_FOLDER).join(&relative)),
                kind: CleanUpEntryKind::Placed { seq: entry.seq, placement: entry.placement },
                size_bytes,
                preselected: !link && other_projects.is_empty() && action == CleanUpAction::Trash,
                other_projects,
                retained_original,
                evidence: CleanUpEvidence {
                    identity: entry.written.clone(),
                    sha256: (!link).then(|| entry.copy_sha256().to_owned()),
                    link_target: original.filter(|_| link).map(|original| original.path.clone()),
                },
                action,
            });
        }
    }
    for item in &inputs.leftovers {
        let placed = placed_leftover(inputs, item);
        let source = placed.map(files::source_id);
        let other_projects =
            source.and_then(|source| references.get(&source).cloned()).unwrap_or_default();
        let retained_original = match (placed, source.and_then(|source| originals.get(&source))) {
            (Some(entry), Some(original)) => RetainedOriginal::PlacedFrom {
                root: original.root.clone(),
                path: original.path.clone(),
                size_bytes: entry.source_fingerprint.size_bytes,
                sha256: entry.source_sha256.clone(),
            },
            _ => RetainedOriginal::Missing,
        };
        // The recorded evidence stays the removal check; the size shown is
        // what the file holds now. A link or a vanished file frees nothing.
        let absolute = project
            .as_ref()
            .and_then(|project| Some(project.join(item.path.relative_path().ok()?)));
        let size_bytes = absolute
            .as_ref()
            .and_then(|path| fs::symlink_metadata(path).ok())
            .filter(fs::Metadata::is_file)
            .map_or(0, |metadata| metadata.len());
        // A leftover link goes to the OS Trash itself, like a file.
        let action = match &absolute {
            Some(path) => trash_action(trash, path, size_bytes),
            None => CleanUpAction::Blocked {
                reason: ItemReason::new(
                    ReasonCode::SourceUnavailable,
                    format!("{} has no Project folder to be found in", item.path.display()),
                ),
            },
        };
        entries.push(CleanUpEntry {
            path: item.path.clone(),
            kind: CleanUpEntryKind::Leftover { reason: item.reason },
            size_bytes,
            other_projects,
            retained_original,
            evidence: recorded(&item.evidence),
            action,
            preselected: false,
        });
    }
    let locations = locations(project.as_deref(), &entries, trash);
    let generation = inputs.installed.as_ref().map(|installed| installed.generation);
    let digest = consent_digest(inputs, generation, &locations, &entries)?;
    Ok(CleanUpReview {
        project_id: inputs.project_id,
        desired_revision: inputs.desired_revision,
        generation,
        digest,
        locations,
        entries,
    })
}

/// A leftover's evidence as Apply recorded it.
fn recorded(evidence: &EntryEvidence) -> CleanUpEvidence {
    CleanUpEvidence {
        identity: Some(evidence.fingerprint.identity.clone()),
        sha256: evidence.sha256.clone(),
        link_target: match &evidence.kind {
            EntryKind::Link { target } => Some(target.clone()),
            EntryKind::File => None,
        },
    }
}

/// What the user consents to: each row's identity, evidence, the other
/// Projects it warns about and its action. A size read now stays out: drift
/// in one file stops that row at execution, not the whole Clean up
/// (STO-FR-02/04).
fn consent_digest(
    inputs: &ApplyInputs,
    generation: Option<crate::Revision>,
    locations: &[CleanUpLocation],
    entries: &[CleanUpEntry],
) -> Result<String, LibraryError> {
    let rows: Vec<_> = entries
        .iter()
        .map(|entry| {
            (
                &entry.path,
                &entry.kind,
                &entry.retained_original,
                &entry.evidence,
                &entry.other_projects,
                &entry.action,
            )
        })
        .collect();
    let encoded = serde_json::to_vec(&(
        inputs.project_id,
        inputs.desired_revision,
        generation,
        locations,
        rows,
    ))
    .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
    Ok(hex::encode(Sha256::digest(encoded)))
}

/// STO-AC-04: the original a copy was placed from still holds the bytes its
/// snapshot recorded where the catalogue keeps it, reached from its registered
/// root without following a link. Review reads and hashes it (`verify_source`,
/// the same proof execution uses): a size match is not enough, and any read
/// error leaves the copy unproven.
fn original_holds(original: &files::Original, entry: &ManifestEntry) -> Result<(), ItemReason> {
    verify_source(&original.as_placed_by(entry))
}

/// A placed copy's action: blocked when Clean up could never prove it is
/// still the copy `PlateVault` placed, or re-verify its original, so it is
/// never ticked or counted as movable (STO-FR-04); and blocked when its
/// original no longer verifies against its recorded digest (gone, changed or
/// unreadable), since the copy may then hold the last good bytes
/// (STO-AC-04). Else the Trash's answer.
fn copy_action(
    trash: &dyn OsTrash,
    entry: &ManifestEntry,
    original: Option<&files::Original>,
    path: &Path,
    size_bytes: u64,
) -> CleanUpAction {
    let why = match original {
        None => format!("the original of {} is not on record", path.display()),
        Some(_) if entry.written.is_none() => {
            format!("{} has no identity recorded from when PlateVault wrote it", path.display())
        }
        Some(original) => match original_holds(original, entry) {
            Ok(()) => return trash_action(trash, path, size_bytes),
            Err(reason) => format!(
                "the original of {} could not be verified: {}",
                path.display(),
                reason.detail
            ),
        },
    };
    CleanUpAction::Blocked {
        reason: ItemReason::new(ReasonCode::KeptCopyUnproven, format!("{why}; the copy stays")),
    }
}

/// A row bound for the OS Trash: moved where its location's Trash keeps it
/// restorable, else blocked, naming why (STO-FR-04/05).
fn trash_action(trash: &dyn OsTrash, path: &Path, size_bytes: u64) -> CleanUpAction {
    match trash::refusal(&trash.support(path, size_bytes), path) {
        Some(reason) => CleanUpAction::Blocked { reason },
        None => CleanUpAction::Trash,
    }
}

/// Trash support per folder that has rows (`View/`, then `View (previous)/`),
/// with its rows counted as movable or blocked.
fn locations(
    project: Option<&Path>,
    entries: &[CleanUpEntry],
    trash: &dyn OsTrash,
) -> Vec<CleanUpLocation> {
    let Some(project) = project else { return Vec::new() };
    [VIEW_FOLDER, VIEW_PREVIOUS_FOLDER]
        .into_iter()
        .filter_map(|folder| {
            let rows: Vec<&CleanUpEntry> = entries
                .iter()
                .filter(|entry| {
                    entry.path.relative_path().is_ok_and(|path| path.starts_with(folder))
                })
                .collect();
            if rows.is_empty() {
                return None;
            }
            let blocked = rows
                .iter()
                .filter(|entry| matches!(entry.action, CleanUpAction::Blocked { .. }))
                .count();
            Some(CleanUpLocation {
                folder: NativePath::from_path(Path::new(folder)),
                support: trash.support(&project.join(folder), 0),
                movable: rows.len() - blocked,
                blocked,
            })
        })
        .collect()
}

/// Retire one placed entry (STO-FR-04): a link deleted once it is still the
/// recorded link pointing at its original, never followed; a copy moved to
/// the OS Trash once it still holds the bytes `PlateVault` placed and its
/// original, reached from its registered root without following a link,
/// is still the file its snapshot recorded with those bytes. A patched
/// copy's bytes are the ones it was proven to hold when written
/// (PREP-FR-03).
fn remove_placed(
    path: &Path,
    entry: &ManifestEntry,
    original: Option<&files::Original>,
    trash: &dyn OsTrash,
) -> CleanUpOutcome {
    match entry.placement {
        EntryPlacement::Symlink => match files::old_link(path, entry, original) {
            Ok(()) => match fs::remove_file(path) {
                Ok(()) => CleanUpOutcome::Deleted,
                Err(error) => kept(ReasonCode::WriteFailed, format!("{}: {error}", path.display())),
            },
            Err(_) => kept(
                ReasonCode::DestinationChanged,
                format!(
                    "{} is no longer the link PlateVault placed to its original; it stays",
                    path.display()
                ),
            ),
        },
        EntryPlacement::Copy | EntryPlacement::Clone => {
            let Some(original) = original else {
                return kept(
                    ReasonCode::KeptCopyUnproven,
                    format!("the original of {} is not on record; the copy stays", path.display()),
                );
            };
            let ours = inventory::probe_fingerprint(path).ok().filter(|observed| {
                entry
                    .written
                    .as_ref()
                    .is_some_and(|written| same_identity(&observed.identity, written))
            });
            let Some(observed) = ours else {
                return kept(
                    ReasonCode::SourceDrift,
                    format!("{} is no longer the copy PlateVault placed; it stays", path.display()),
                );
            };
            let copy = EntryEvidence {
                path: NativePath::from_path(path),
                root: None,
                kind: EntryKind::File,
                fingerprint: ObservationFingerprint { content_sha256: None, ..observed },
                sha256: Some(entry.copy_sha256().to_owned()),
            };
            let recorded = original.as_placed_by(entry);
            let retained = KeptCopy {
                path: recorded.path,
                root: recorded.root,
                fingerprint: recorded.fingerprint,
                sha256: entry.source_sha256.clone(),
            };
            retirement(trash::retire(trash, &copy, &[retained], || Ok(())))
        }
    }
}

/// Remove `View/` once every entry left it and it holds nothing, and
/// `View (previous)/` once it holds nothing; only emptied folders go, never
/// anything recursively. Returns whether each is gone.
fn remove_emptied(
    project: &Path,
    every_entry_removed: bool,
    previous_touched: bool,
) -> (bool, bool) {
    let view = project.join(VIEW_FOLDER);
    let view_gone = every_entry_removed && {
        if files::holds_nothing(&view) {
            files::remove_empty_folders(&view);
        }
        fs::symlink_metadata(&view).is_err()
    };
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    let previous_gone = previous_touched && {
        if files::holds_nothing(&previous) {
            files::remove_empty_folders(&previous);
        }
        fs::symlink_metadata(&previous).is_err()
    };
    (view_gone, previous_gone)
}
