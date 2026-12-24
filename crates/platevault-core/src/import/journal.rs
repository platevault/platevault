// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) fn missing_evidence(item: &ImportItem) -> LibraryError {
    LibraryError::PersistenceFailure(format!(
        "approved import item {} has no reviewed evidence",
        item.seq
    ))
}

pub(super) fn transfer_draft(
    record: &ImportItemRecord,
    roots: &Roots,
) -> Result<StorageItemDraft, LibraryError> {
    let source = record.evidence.clone().ok_or_else(|| missing_evidence(&record.item))?;
    let (Some(location_id), Some(relative)) =
        (record.item.destination_location_id, record.item.destination_path.clone())
    else {
        return Err(LibraryError::PersistenceFailure(format!(
            "approved import item {} has no destination",
            record.item.seq
        )));
    };
    let root = roots.destination(location_id)?.path.clone();
    Ok(StorageItemDraft {
        source,
        relied_on: Vec::new(),
        destination: Some(TransferDestination { root, relative }),
    })
}

/// Import item changes the journal's recorded progress implies: a copy that
/// verified is landed, a settled item takes its outcome, and an item stopped
/// because its source or destination went offline stays pending for Retry.
/// `online` is [`Roots::online`] for this record: the journal's items are its
/// unsettled ones, so it covers each of their sources and destinations.
pub(super) fn journal_changes(
    record: &ImportRecord,
    operation: &StorageOperation,
    online: bool,
) -> Result<Vec<ImportItemRecord>, LibraryError> {
    let mut changes = Vec::new();
    for current in &record.items {
        let Some(storage) = current.storage.filter(|storage| storage.operation_id == operation.id)
        else {
            continue;
        };
        let journal =
            operation.items.iter().find(|item| item.seq == storage.seq).ok_or_else(|| {
                LibraryError::PersistenceFailure(format!(
                    "storage operation {} has no item {} for import item {}",
                    operation.id, storage.seq, current.item.seq
                ))
            })?;
        let next = settle_from_journal(current, journal, operation.kind, online);
        if next.item != current.item
            || next.storage != current.storage
            || next.written != current.written
        {
            changes.push(next);
        }
    }
    Ok(changes)
}

pub(super) fn settle_from_journal(
    current: &ImportItemRecord,
    journal: &StorageItem,
    kind: StorageOperationKind,
    online: bool,
) -> ImportItemRecord {
    let mut next = current.clone();
    let verified = matches!(journal.phase, ItemPhase::DestinationVerified | ItemPhase::Retiring);
    if verified
        || matches!(
            journal.outcome,
            Some(ItemOutcome::Copied | ItemOutcome::Moved | ItemOutcome::SourceKept)
        )
    {
        mark_landed(&mut next, journal);
    }
    let Some(outcome) = journal.outcome else { return next };
    next.storage = None;
    next.item.reason.clone_from(&journal.reason);
    let stopped_by_unmount = outcome == ItemOutcome::Blocked
        && !online
        && journal.reason.as_ref().is_some_and(|reason| {
            matches!(
                reason.code,
                ReasonCode::SourceUnavailable
                    | ReasonCode::WriteFailed
                    | ReasonCode::DestinationChanged
            )
        });
    next.item.phase = match outcome {
        _ if stopped_by_unmount && next.item.landed => ImportItemPhase::Landed,
        _ if stopped_by_unmount => ImportItemPhase::Pending,
        ItemOutcome::Copied => ImportItemPhase::Copied,
        ItemOutcome::Moved | ItemOutcome::Trashed => ImportItemPhase::Moved,
        ItemOutcome::SourceKept => ImportItemPhase::SourceKept,
        ItemOutcome::Blocked if next.item.landed => ImportItemPhase::SourceKept,
        ItemOutcome::Blocked => ImportItemPhase::Failed,
        ItemOutcome::Uncertain => ImportItemPhase::Uncertain,
    };
    if kind == StorageOperationKind::Trash && outcome == ItemOutcome::Trashed {
        next.item.reason = None;
    }
    next
}

pub(super) fn mark_landed(next: &mut ImportItemRecord, journal: &StorageItem) {
    next.item.landed = true;
    if next.written.is_none() {
        next.written = journal.written.as_ref().map(|written| written.identity.clone());
    }
}

/// Phases whose items occupy their destination's count and bytes.
pub(super) const fn counts_toward(phase: ImportItemPhase) -> bool {
    matches!(
        phase,
        ImportItemPhase::Ready
            | ImportItemPhase::Pending
            | ImportItemPhase::Landed
            | ImportItemPhase::Copied
            | ImportItemPhase::Moved
            | ImportItemPhase::SourceKept
    )
}

/// How a started import reads in its list; `None` for a preview. A settled
/// import that [falls short](ImportSummary::falls_short) is Failed or
/// Partial, the rule [`persistence_library::Catalog::import_records`]
/// prefilters on and the run page reads as partial.
pub(super) fn list_state(state: ImportState, summary: &ImportSummary) -> Option<ImportListState> {
    Some(match state {
        ImportState::Previewed => return None,
        ImportState::Running => ImportListState::Running,
        ImportState::Interrupted => ImportListState::Interrupted,
        ImportState::Settled if !summary.falls_short() => ImportListState::Settled,
        ImportState::Settled if summary.imported == 0 => ImportListState::Failed,
        ImportState::Settled => ImportListState::Partial,
    })
}

pub(super) fn summarize(items: &[ImportItem]) -> ImportSummary {
    let mut summary = ImportSummary::default();
    for item in items {
        if item.landed {
            summary.imported += 1;
        }
        let count = match item.phase {
            ImportItemPhase::Ready => &mut summary.ready,
            ImportItemPhase::Unclassified => &mut summary.unclassified,
            ImportItemPhase::Settling => &mut summary.settling,
            ImportItemPhase::Duplicate => &mut summary.duplicates,
            ImportItemPhase::Blocked => &mut summary.blocked,
            ImportItemPhase::Excluded => &mut summary.excluded,
            ImportItemPhase::Pending | ImportItemPhase::Landed => &mut summary.pending,
            ImportItemPhase::Moved => &mut summary.sources_trashed,
            ImportItemPhase::SourceKept => &mut summary.sources_kept,
            ImportItemPhase::Failed => &mut summary.failed,
            ImportItemPhase::Uncertain => &mut summary.uncertain,
            ImportItemPhase::Copied => continue,
        };
        *count += 1;
        let verification = item
            .reason
            .as_ref()
            .is_some_and(|reason| ReasonCode::VERIFICATION.contains(&reason.code));
        if verification
            && matches!(item.phase, ImportItemPhase::SourceKept | ImportItemPhase::Failed)
        {
            summary.failed_verification += 1;
        }
    }
    summary
}
