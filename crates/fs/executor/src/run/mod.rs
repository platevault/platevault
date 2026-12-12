// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Sequential per-item executor loop (spec 025, T013).
//!
//! Walks an approved plan's items in order. For each item:
//!   1. Check cancellation token (between items only — never mid-item).
//!   2. Check skip-set (user-requested skips injected between items).
//!   3. Check per-item FS CAS snapshot (R-FS-1).
//!   4. Perform the filesystem operation.
//!   5. Emit progress event via callbacks.
//!   6. Re-check retry-queue before advancing.
//!
//! Pause conditions (`volume.unavailable`, `disk.full`, `item.stale`)
//! halt the loop and return `ApplyOutcome::Paused`.
//!
//! Cancellation halts forward progress; remaining pending items are
//! batched to `cancelled` by the caller (app/core use case).
//!
//! This module has NO database or audit bus dependencies — those are
//! injected via `ExecutorCallbacks` so the crate can be unit-tested
//! with an in-process fake.
//!
//! Constitution §II: never overwrite silently; per-item audit via callbacks.
//!
//! Split by responsibility (refactor sweep #985): this file holds the
//! shared public types (progress events, item/action model, cancellation +
//! skip + retry coordination primitives); `loop_` is the `execute_plan`
//! forward loop + per-item gate pipeline; `dispatch` is the pure
//! action→filesystem-op dispatch.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use camino::Utf8PathBuf;
use domain_core::ids::Timestamp;
use tokio::sync::watch;

use crate::failure::{PlanItemFailure, RollbackOutcome};
use crate::ops::cas_check::CasSnapshot;

mod dispatch;
mod loop_;

#[cfg(test)]
mod tests;

pub use loop_::execute_plan;

/// Test-only forward-pass item gate. Absent unless the `test-pacing` feature is
/// on.
#[cfg(feature = "test-pacing")]
pub use loop_::pacing;

/// Whether a test holds the caller's timed flush for `plan_id` (see
/// `pacing::ItemGate::hold_timed_flush`). Always `false` without the
/// `test-pacing` feature, so a release build never delays a flush.
#[must_use]
pub fn timed_flush_held(plan_id: &str) -> bool {
    #[cfg(feature = "test-pacing")]
    {
        loop_::pacing::timed_flush_held(plan_id)
    }
    #[cfg(not(feature = "test-pacing"))]
    {
        let _ = plan_id;
        false
    }
}

// ── Public types ──────────────────────────────────────────────────────────────

/// Snapshot of counters at the end of a run (for terminal state computation).
#[derive(Clone, Debug, Default)]
pub struct TerminalCounts {
    pub succeeded: i64,
    pub failed: i64,
    pub skipped: i64,
    pub cancelled: i64,
}

impl TerminalCounts {
    /// Compute the terminal plan state string from the counters.
    /// `cancelled_flag` overrides when cancellation was observed.
    #[must_use]
    pub fn terminal_state(&self, cancelled_flag: bool) -> &'static str {
        if cancelled_flag {
            return "cancelled";
        }
        match (self.succeeded, self.failed) {
            (s, 0) if s > 0 => "applied",
            (0, f) if f > 0 => "failed",
            (s, f) if s > 0 && f > 0 => "partially_applied",
            _ => "failed", // zero successes, zero failures (all skipped)
        }
    }
}

/// Progress event emitted per item state transition.
#[derive(Clone, Debug)]
pub struct ItemProgressEvent {
    pub item_id: String,
    pub prior_state: String,
    pub new_state: String,
    pub at: String,
    pub failure: Option<PlanItemFailure>,
    pub rollback_attempted: bool,
    pub rollback_outcome: RollbackOutcome,
    pub rollback_message: Option<String>,
    /// Structured audit reason for refusals (e.g. `"root_escape"`, `"symlink"`,
    /// `"stale"`, `"destination_exists"`, `"destructive_unconfirmed"`).
    /// `None` for normal success/failure transitions.
    pub audit_reason: Option<String>,
}

impl ItemProgressEvent {
    /// Build a terminal-transition event with the rollback fields at their
    /// non-rollback defaults (`rollback_attempted: false`,
    /// `rollback_outcome: NotApplicable`, `rollback_message: None`).
    ///
    /// Covers every executor-loop transition that never invokes rollback
    /// (skip, gate refusal, stale, protected, success); the one site that
    /// carries a real rollback outcome (a failed mutation) builds the struct
    /// directly instead.
    #[must_use]
    pub fn terminal(
        item_id: impl Into<String>,
        prior_state: impl Into<String>,
        new_state: impl Into<String>,
        failure: Option<PlanItemFailure>,
        audit_reason: Option<String>,
    ) -> Self {
        Self {
            item_id: item_id.into(),
            prior_state: prior_state.into(),
            new_state: new_state.into(),
            at: Timestamp::now_iso(),
            failure,
            rollback_attempted: false,
            rollback_outcome: RollbackOutcome::NotApplicable,
            rollback_message: None,
            audit_reason,
        }
    }
}

/// Final outcome of an `execute_plan` call.
#[derive(Clone, Debug)]
pub enum ApplyOutcome {
    /// All items reached a terminal state.
    Completed(TerminalCounts),
    /// User cancelled; remaining items are pending (caller batch-cancels).
    Cancelled(TerminalCounts),
    /// Run paused due to a recoverable condition.
    Paused { reason: String, counts: TerminalCounts },
}

/// Pause reason when [`ExecutorCallbacks::on_item_start`] could not journal
/// an item; the item was not run.
pub const ITEM_START_UNSAVED: &str = "persist.item_start_failed";

/// Pause reason when the final close could not read the run's queued
/// retries: the run is left for recovery, never reported complete over a
/// retry it could not see (review 2119-8 #2).
pub const QUEUED_RETRIES_UNREADABLE: &str = "persist.queued_retries_unreadable";

/// What [`ExecutorCallbacks::on_item_start`] journaled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemStart {
    /// The item is journaled `applying`; it may touch the disk.
    Started,
    /// A Skip committed before the journal; the item must not run.
    Skipped,
    /// The claim limit is reached even after a flush: the item must not run
    /// and the run pauses with [`CLAIM_WINDOW_FULL`].
    WindowFull,
    /// A queued retry the run no longer owns (a Skip or an earlier attempt
    /// took it): the entry is dropped, nothing runs, nothing is recorded.
    Dropped,
}

/// Pause reason when [`ExecutorCallbacks::on_item_start`] found every claim
/// slot taken by outcomes that could not be saved; the item was not run.
pub const CLAIM_WINDOW_FULL: &str = "persist.claim_window_full";

/// Callbacks injected by the use case layer for persistence + audit.
///
/// Each method is async and returns a `Result<(), String>` where the `String`
/// is an error description. The executor does NOT retry on callback failures —
/// it logs them at `tracing::error!` level and continues.
pub trait ExecutorCallbacks: Send + Sync {
    /// Called when an item transitions to `applying`, before any gate or
    /// filesystem step touches it.
    ///
    /// The caller journals the item here. `Ok(ItemStart::Started)` means the
    /// journal committed and the item may run. `Ok(ItemStart::Skipped)` means a
    /// Skip committed first: the executor records the skip and does not run the
    /// item. An `Err` means that write did not commit: the executor does not
    /// run the item, leaves it `pending` and pauses the run with
    /// [`ITEM_START_UNSAVED`], so no item reaches the disk without a durable
    /// record that it may have.
    fn on_item_start(
        &self,
        item_id: &str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ItemStart, String>> + Send + '_>>;

    /// Called instead of [`ExecutorCallbacks::on_item_start`] for a drained
    /// retry, with the queued event its entry was pushed under. The caller
    /// claims it only while that event is still current, and answers
    /// [`ItemStart::Dropped`] otherwise. Defaults to `on_item_start`.
    fn on_retry_start<'a>(
        &'a self,
        item_id: &'a str,
        queued_event: Option<&'a str>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ItemStart, String>> + Send + 'a>>
    {
        let _ = queued_event;
        self.on_item_start(item_id)
    }

    /// The run's queued retries as the durable record holds them: each item
    /// whose latest event is a `retry_queued` the drain has not claimed, with
    /// that event's id. The final drain re-queues these before it closes the
    /// queue, so a retry the database still holds is never closed over
    /// (review 2119-7). An `Err` means the record could not be read: the run
    /// pauses with [`QUEUED_RETRIES_UNREADABLE`]. Defaults to none.
    #[allow(clippy::type_complexity)]
    fn queued_retries(
        &self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<(String, String)>, String>> + Send + '_>,
    > {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Called when an item resolves (succeeded, failed, skipped, stale).
    fn on_item_progress(
        &self,
        event: ItemProgressEvent,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>>;
}

/// An item description passed to the executor (de-coupled from the DB row).
#[derive(Clone, Debug)]
pub struct ExecutorItem {
    pub id: String,
    pub plan_id: String,
    pub action: ExecutorItemAction,
    /// **Relative** source path (executor resolves against `library_root` via the path gate).
    ///
    /// Set to `None` for actions that have no source (e.g. `NoOp`, `Mkdir`).
    pub source_path: Option<Utf8PathBuf>,
    /// **Relative** destination path (executor resolves against `destination_root`,
    /// falling back to `library_root`, via the path gate).
    ///
    /// Set to `None` when the destination is implicit (e.g. `Trash`).
    pub destination_path: Option<Utf8PathBuf>,
    /// Absolute source library root — `source_path` is joined against this.
    ///
    /// `None` means "use the path as-is" (legacy / test items with pre-resolved paths).
    pub library_root: Option<Utf8PathBuf>,
    /// Absolute destination library root — `destination_path` is joined against
    /// this instead of `library_root` when set (#765: a cross-root move/link/
    /// mkdir must land under the *picked* destination root, not the source
    /// root). `None` falls back to `library_root`, which preserves same-root
    /// behavior (archive/trash/catalogue, or move within one root) unchanged.
    pub destination_root: Option<Utf8PathBuf>,
    /// Approval-time CAS snapshot (R-FS-1).
    pub cas_snapshot: CasSnapshot,
    /// Protection status from spec-016 (FR-008).
    pub is_protected: bool,
    /// Whether this item requires destructive confirmation (FR-003, D9).
    ///
    /// Derived from action type: `delete` and `trash` ⇒ `true`. Independent of
    /// `is_protected`. Replaces the old `confirm_required = is_protected` inversion.
    pub requires_destructive_confirm: bool,
    /// Whether the destructive confirmation has been satisfied by the user (FR-003).
    pub destructive_confirmed: bool,
    /// Current state when the executor picks it up.
    pub current_state: String,
}

/// Item action categories understood by the executor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutorItemAction {
    Move,
    Archive {
        archive_destination: Utf8PathBuf,
    },
    /// Move to OS trash. Falls back to archive at `fallback_archive_destination` if provided.
    Trash {
        /// Absolute path to use as the archive fallback destination when OS trash is unavailable.
        fallback_archive_destination: Option<Utf8PathBuf>,
    },
    Delete,
    /// Record-in-place: no filesystem mutation. Signals that the file is already
    /// at its final location and only needs to be catalogued (spec 041, T007).
    Catalogue,
    /// Create the destination directory (project scaffolding, spec 008).
    ///
    /// Destination-only (no source). Idempotent when the directory already
    /// exists; a non-directory entry at the destination fails with
    /// `conflict.destination_exists` (constitution §II: never overwrite).
    Mkdir,
    /// Create a real link (or, with `Materialization::Copy`, a real copy) from
    /// source to destination (spec 049 — source view generation).
    Link {
        kind: domain_core::source_view::Materialization,
    },
    /// Write the app-owned project marker file (spec 008 F-1, astro-plan-l3y0).
    ///
    /// Destination-only (no source). `project_id` is the plan item's
    /// `linked_entity`; the executor refuses (rather than guesses) when it is
    /// absent. Idempotent when the destination already holds identical
    /// content — see `ops::write_manifest_op`.
    WriteManifest {
        project_id: String,
    },
    /// RecordOnly — no FS mutation; mark succeeded.
    NoOp,
}

/// Configuration for a single executor run.
#[derive(Clone, Debug)]
pub struct RunConfig {
    pub plan_id: String,
    pub run_id: String,
}

/// A shared cancellation token.
///
/// The apply use case signals cancellation by calling `cancel()`.
/// The executor loop checks `is_cancelled()` between items.
#[derive(Clone, Debug)]
pub struct CancellationToken {
    sender: watch::Sender<bool>,
    receiver: watch::Receiver<bool>,
}

impl CancellationToken {
    /// Create a new token that starts in the non-cancelled state.
    #[must_use]
    pub fn new() -> Self {
        let (sender, receiver) = watch::channel(false);
        Self { sender, receiver }
    }

    /// Signal cancellation.
    pub fn cancel(&self) {
        let _ = self.sender.send(true);
    }

    /// Return true if cancellation has been signalled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.receiver.borrow()
    }
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

/// A shared skip-set: item ids the user has requested to skip.
///
/// The use case injects skip requests between items; the executor checks
/// before picking up each pending item.
///
/// One set lives exactly as long as one executor run: it carries that run's
/// generation, and [`SkipSet::close`] ends it when the executor returns. A
/// resume builds a new set, so a Skip still holding an old set can tell its
/// run is gone and refuse instead of writing over the new run's claims
/// (astro_plan-x21gg R3).
///
/// Access is synchronous: each operation takes a `std::sync::Mutex` for a
/// brief, non-blocking critical section (a `HashSet` insert/remove), so there
/// is no need for an async lock — the guard is never held across an `.await`.
#[derive(Clone, Debug, Default)]
pub struct SkipSet {
    inner: Arc<Mutex<SkipSetInner>>,
}

#[derive(Debug, Default)]
struct SkipSetInner {
    /// Ids the user asked to skip that the executor has not reached yet. Each
    /// reservation has one owner: the Skip call that made it.
    skipped: HashSet<String>,
    /// Ids the executor has reached in their current attempt. A skip can no
    /// longer stop them. A retry starts a new attempt ([`SkipSet::rearm`]).
    started: HashSet<String>,
    /// Set once the run that owns this set has stopped executing.
    closed: bool,
}

/// What [`SkipSet::try_skip`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReservation {
    /// This caller now owns the reservation.
    Reserved,
    /// Another Skip call already owns a reservation for the item.
    AlreadyReserved,
    /// The executor already reached the item in its current attempt.
    Started,
    /// The run that owned this set has stopped; nothing will consume a skip.
    Closed,
}

impl SkipSet {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add an item id to the skip set, whether or not it has started.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned (only if another thread
    /// panicked while holding the lock — not reachable in normal operation).
    pub fn insert(&self, item_id: &str) {
        self.inner.lock().expect("skip-set mutex poisoned").skipped.insert(item_id.to_owned());
    }

    /// Reserve a skip for an item the executor has not reached, atomically
    /// with [`SkipSet::take_or_start`]. Only [`SkipReservation::Reserved`]
    /// records anything; the caller then owns the reservation and is the only
    /// one that may [`SkipSet::withdraw`] it.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn try_skip(&self, item_id: &str) -> SkipReservation {
        let mut inner = self.inner.lock().expect("skip-set mutex poisoned");
        if inner.closed {
            return SkipReservation::Closed;
        }
        if inner.started.contains(item_id) {
            return SkipReservation::Started;
        }
        let reserved = inner.skipped.insert(item_id.to_owned());
        drop(inner);
        if reserved {
            SkipReservation::Reserved
        } else {
            SkipReservation::AlreadyReserved
        }
    }

    /// Withdraw the caller's own reservation made by [`SkipSet::try_skip`].
    /// Returns `false` when the executor had already consumed it.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn withdraw(&self, item_id: &str) -> bool {
        self.inner.lock().expect("skip-set mutex poisoned").skipped.remove(item_id)
    }

    /// The executor's check before it runs an item: `true` when the user
    /// skipped it (the reservation is consumed), otherwise the item is marked
    /// started. Either way the item is reached, so a later
    /// [`SkipSet::try_skip`] refuses until a retry re-arms it.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn take_or_start(&self, item_id: &str) -> bool {
        let mut inner = self.inner.lock().expect("skip-set mutex poisoned");
        inner.started.insert(item_id.to_owned());
        inner.skipped.remove(item_id)
    }

    /// Start a new attempt for a queued retry: the item may be skipped again
    /// until the executor reaches it.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    pub fn rearm(&self, item_id: &str) {
        self.inner.lock().expect("skip-set mutex poisoned").started.remove(item_id);
    }

    /// End this set's run: every later [`SkipSet::try_skip`] refuses and
    /// [`SkipSet::is_open`] reads `false`. Call once the executor returned.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    pub fn close(&self) {
        self.inner.lock().expect("skip-set mutex poisoned").closed = true;
    }

    /// Whether the run that owns this set may still consume a skip.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn is_open(&self) -> bool {
        !self.inner.lock().expect("skip-set mutex poisoned").closed
    }
}

/// A queued retry: the item id and the queued event it was pushed under
/// (`None` for an entry with no durable event).
pub type QueuedRetry = (String, Option<String>);

/// A shared retry queue: item ids to re-attempt (per-item retry, US4), each
/// with the queued event it was pushed under. The queue is advisory: the
/// drain claims an entry only while that event is still current.
///
/// Entries are distinct `(item_id, queued_event)` pairs: a push adds one and
/// never replaces another, so a late push of a stale retry cannot erase a
/// newer one; the drain's claim drops the stale entry (review 2119-7). The
/// same pair is held at most once.
///
/// Access is synchronous for the same reason as [`SkipSet`]: the critical
/// section is a single `HashSet` operation, never held across an `.await`.
///
/// The queue has a one-way `open -> closed` lifecycle. While open, an
/// enqueued id is guaranteed to be observed by a later [`RetryQueue::drain_all`]
/// or to be reported by [`RetryQueue::take_orphaned`]. Once closed,
/// [`RetryQueue::push`] refuses. The transition is what makes retry acceptance
/// and executor readiness a single atomic step (astro-plan-ts1z): an id is
/// either queued to a run that will drain it, or refused outright. Without it,
/// a retry accepted for a run that had already stopped draining was swept to
/// `cancelled` without ever executing — indistinguishable from a cancellation
/// the user asked for.
#[derive(Clone, Debug)]
pub struct RetryQueue {
    inner: Arc<Mutex<RetryQueueInner>>,
    /// The plan's close barrier (reviews 2119-8, 2119-9). A Retry holds it
    /// shared across its database commit and its push; every close of a
    /// queue (the final close, and the halting close on pause or cancel)
    /// holds it exclusively across its database read and the close. So no
    /// Retry commits between that read and the close, and a Retry that starts
    /// after the close sees it and refuses before writing anything. It belongs
    /// to the plan, not to one queue: a resumed segment's queue shares the
    /// paused one's (see [`RetryQueue::with_barrier`]), so a Retry still
    /// holding the old segment's barrier also holds off the new one's close.
    barrier: CloseBarrier,
}

/// A plan's close barrier, shared by every queue segment of the plan.
pub type CloseBarrier = Arc<tokio::sync::RwLock<()>>;

#[derive(Debug)]
struct RetryQueueInner {
    /// `None` once closed.
    queue: Option<HashSet<QueuedRetry>>,
    /// Ids that were accepted while open but closed before any drain reached
    /// them. Their database row is already `applying` (flipped by the caller
    /// before the enqueue), so whoever closed the queue owns restoring them.
    orphaned: Vec<QueuedRetry>,
}

impl RetryQueue {
    #[must_use]
    pub fn new() -> Self {
        Self::with_barrier(CloseBarrier::default())
    }

    /// An open queue that closes through `barrier`, the plan's close barrier
    /// (review 2119-9). Pass the same barrier for every segment of a plan.
    #[must_use]
    pub fn with_barrier(barrier: CloseBarrier) -> Self {
        Self {
            inner: Arc::new(Mutex::new(RetryQueueInner {
                queue: Some(HashSet::new()),
                orphaned: Vec::new(),
            })),
            barrier,
        }
    }

    /// Hold the close barrier shared, for a Retry's commit and push. Retries
    /// do not wait on each other, only on a close.
    pub async fn hold_open(&self) -> tokio::sync::OwnedRwLockReadGuard<()> {
        self.barrier.clone().read_owned().await
    }

    /// Hold the close barrier exclusively, for the final read and close.
    pub async fn hold_close(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        self.barrier.clone().write_owned().await
    }

    /// Whether the queue is closed and refuses every push.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.inner.lock().expect("retry-queue mutex poisoned").queue.is_none()
    }

    /// Enqueue an item for retry. Returns `false` when the queue is closed,
    /// meaning no executor will ever drain the id and the caller must refuse
    /// the retry rather than report it as accepted.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn push(&self, item_id: &str) -> bool {
        self.push_entry(item_id, None)
    }

    /// [`RetryQueue::push`], bound to the `retry_queued` event the caller
    /// committed: the drain claims the entry only while that event is current.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn push_queued(&self, item_id: &str, queued_event: &str) -> bool {
        self.push_entry(item_id, Some(queued_event))
    }

    fn push_entry(&self, item_id: &str, queued_event: Option<&str>) -> bool {
        let mut guard = self.inner.lock().expect("retry-queue mutex poisoned");
        match guard.queue.as_mut() {
            Some(set) => {
                set.insert((item_id.to_owned(), queued_event.map(str::to_owned)));
                true
            }
            None => false,
        }
    }

    /// Remove every entry of the item; return true if it had one.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn take(&self, item_id: &str) -> bool {
        self.inner.lock().expect("retry-queue mutex poisoned").queue.as_mut().is_some_and(|set| {
            let before = set.len();
            set.retain(|(id, _)| id != item_id);
            set.len() != before
        })
    }

    /// Remove and return every queued item id (order unspecified).
    ///
    /// Used between forward-loop items to pick up any retry requests filed
    /// against already-passed items (issue #742) — a plain `take` only
    /// checks a single id, so a retry filed for an EARLIER item was never
    /// consumed by anything.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn drain_all(&self) -> Vec<String> {
        self.drain_queued().into_iter().map(|(id, _)| id).collect()
    }

    /// [`RetryQueue::drain_all`] with each entry's queued event.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn drain_queued(&self) -> Vec<QueuedRetry> {
        self.inner
            .lock()
            .expect("retry-queue mutex poisoned")
            .queue
            .as_mut()
            .map(|set| set.drain().collect())
            .unwrap_or_default()
    }

    /// Close the queue only if nothing is queued. Returns `true` when it is
    /// now closed.
    ///
    /// Checked and closed under one lock acquisition, so a concurrent
    /// [`RetryQueue::push`] either lands before the close — reported here as
    /// `false`, obliging the caller to drain again — or is refused after it.
    /// No ordering exists in which a push succeeds and is then dropped.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn close_if_empty(&self) -> bool {
        let mut guard = self.inner.lock().expect("retry-queue mutex poisoned");
        match guard.queue.as_ref() {
            Some(set) if !set.is_empty() => false,
            _ => {
                guard.queue = None;
                true
            }
        }
    }

    /// Close the queue unconditionally, moving anything still queued to the
    /// orphan list for [`RetryQueue::take_orphaned`]. Idempotent.
    ///
    /// Used on the run-halting paths (cancel, pause), where remaining retries
    /// will not be executed but the queue must stop accepting new ones in the
    /// same instant.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    pub fn close(&self) {
        let mut guard = self.inner.lock().expect("retry-queue mutex poisoned");
        if let Some(set) = guard.queue.take() {
            guard.orphaned.extend(set);
        }
    }

    /// Record ids that were drained but not executed, so they are reported by
    /// [`RetryQueue::take_orphaned`] rather than lost.
    ///
    /// [`RetryQueue::drain_all`] removes ids from the queue before executing
    /// them; a halt part-way through the drained batch would otherwise drop the
    /// remainder with their database row left `applying` and no record of why.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    pub fn orphan<I: IntoIterator<Item = String>>(&self, item_ids: I) {
        self.orphan_queued(item_ids.into_iter().map(|id| (id, None)));
    }

    /// [`RetryQueue::orphan`] for drained entries, keeping their queued event.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    pub fn orphan_queued<I: IntoIterator<Item = QueuedRetry>>(&self, entries: I) {
        self.inner.lock().expect("retry-queue mutex poisoned").orphaned.extend(entries);
    }

    /// Take the ids accepted but never executed, so their `applying` database
    /// row can be restored. Draining, so two callers cannot both act on the
    /// same id.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn take_orphaned(&self) -> Vec<String> {
        self.take_orphaned_queued().into_iter().map(|(id, _)| id).collect()
    }

    /// [`RetryQueue::take_orphaned`] with each entry's queued event.
    ///
    /// # Panics
    /// Panics if the internal mutex is poisoned.
    #[must_use]
    pub fn take_orphaned_queued(&self) -> Vec<QueuedRetry> {
        std::mem::take(&mut self.inner.lock().expect("retry-queue mutex poisoned").orphaned)
    }
}

impl Default for RetryQueue {
    fn default() -> Self {
        Self::new()
    }
}
