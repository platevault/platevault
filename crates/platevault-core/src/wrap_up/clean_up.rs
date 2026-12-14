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
//! `Processing/`, `Output/`, originals and library frames are never listed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use persistence_library::ApplyInputs;
use uuid::Uuid;

use super::project_folder;
use crate::apply::files;
use crate::custody::same_identity;
use crate::custody::trash::{self, OsTrash, Retirement};
use crate::layout::{VIEW_FOLDER, VIEW_PREVIOUS_FOLDER};
use crate::library::{blocking, Library};
use crate::project_output::OutputProtection;
use crate::{
    inventory, CleanUpEntry, CleanUpEntryKind, CleanUpOutcome, CleanUpReference, CleanUpReport,
    CleanUpRequest, CleanUpResult, CleanUpReview, EntryEvidence, EntryKind, EntryPlacement,
    ItemReason, KeptCopy, LibraryError, ManifestEntry, NativePath, ObservationFingerprint,
    PreviousItem, PreviousItemReason, PreviousItemReview, ReasonCode, RetainedOriginal,
    WrapUpOutcome, WrapUpStep,
};

impl Library {
    /// The Clean up step as it opens (STO-FR-01): every entry still in the
    /// installed View, Copies preselected, and every file `View (previous)/`
    /// still holds, unticked. Read-only; it hashes nothing.
    ///
    /// # Errors
    /// `InvalidInput` for a Project that is not open; `NotFound` for an
    /// unknown Project; catalog errors.
    pub async fn clean_up_review(&self, project_id: Uuid) -> Result<CleanUpReview, LibraryError> {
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
        blocking(move || review(&inputs, &removed, &references)).await
    }

    /// Clean up the rows the user confirmed (STO-FR-04/05) and record the
    /// step: Finished, or Skipped when nothing was selected though something
    /// was offered. Once `View/` holds nothing more it is removed and its
    /// manifest retired; once `View (previous)/` is empty it goes too.
    ///
    /// # Errors
    /// `Conflict` when the Project or its View moved since the review;
    /// `InvalidInput` for a row the review doesn't offer, while Wrap up
    /// doesn't open or out of order; catalog errors.
    #[allow(clippy::too_many_lines)]
    pub async fn clean_up(
        &self,
        request: &CleanUpRequest,
        trash: Arc<dyn OsTrash>,
    ) -> Result<CleanUpReport, LibraryError> {
        let project_id = request.project_id;
        let review = self.clean_up_review(project_id).await?;
        if review.desired_revision != request.desired_revision
            || review.generation != request.generation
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
        for entry in review.entries.iter().filter(|entry| selected.contains(&entry.path)) {
            let absolute = project.join(entry.path.relative_path()?);
            let outcome = if let Some(refused) = refusal(&results, &protection, &absolute) {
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
/// could not put back an entry that took its path, which stops the rest, or
/// it is protected Output.
fn refusal(
    results: &[CleanUpResult],
    protection: &OutputProtection,
    absolute: &Path,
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
    protection
        .protects(absolute)
        .then(|| kept(ReasonCode::Protected, format!("{} is protected Output", absolute.display())))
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
/// without following a link. An entry another Project still references is
/// never preselected.
fn review(
    inputs: &ApplyInputs,
    removed: &BTreeSet<u32>,
    references: &BTreeMap<Uuid, Vec<CleanUpReference>>,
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
            let retained_original = match originals.get(&source) {
                Some(original) => RetainedOriginal::OnRecord {
                    root: original.root.clone(),
                    path: original.path.clone(),
                    size_bytes: entry.source_fingerprint.size_bytes,
                    sha256: entry.source_sha256.clone(),
                },
                None => RetainedOriginal::Missing,
            };
            entries.push(CleanUpEntry {
                path: NativePath::from_path(&Path::new(VIEW_FOLDER).join(&relative)),
                kind: CleanUpEntryKind::Placed { seq: entry.seq, placement: entry.placement },
                size_bytes: if link { 0 } else { metadata.len() },
                preselected: !link && other_projects.is_empty(),
                other_projects,
                retained_original,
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
        let size_bytes = project
            .as_ref()
            .and_then(|project| Some(project.join(item.path.relative_path().ok()?)))
            .and_then(|path| fs::symlink_metadata(path).ok())
            .filter(fs::Metadata::is_file)
            .map_or(0, |metadata| metadata.len());
        entries.push(CleanUpEntry {
            path: item.path.clone(),
            kind: CleanUpEntryKind::Leftover { reason: item.reason },
            size_bytes,
            other_projects,
            retained_original,
            preselected: false,
        });
    }
    Ok(CleanUpReview {
        project_id: inputs.project_id,
        desired_revision: inputs.desired_revision,
        generation: inputs.installed.as_ref().map(|installed| installed.generation),
        entries,
    })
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
