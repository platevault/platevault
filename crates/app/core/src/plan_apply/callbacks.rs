use std::sync::Mutex;
use std::time::{Duration, Instant};

use fs_executor::failure::RollbackOutcome;
use persistence_core::repositories::audit_writes;
use persistence_lifecycle::repositories::events as events_repo;
use persistence_plans::repositories::plan_apply as apply_repo;

use super::{
    deterministic_entity_id, json, new_id, AuditLogEntry, EntityType, EventBus, ExecutorCallbacks,
    ItemProgressEvent, OpEventEmitter, OperationEventType, Outcome, PlanItemProgress, Severity,
    Source, SqlitePool, TOPIC_PLAN_ITEM_PROGRESS,
};

// ── Flush constants ───────────────────────────────────────────────────────────

/// Maximum number of items buffered before a flush is triggered at the next
/// item boundary.
const FLUSH_ITEM_COUNT: usize = 100;
/// Maximum wall-clock time between flushes, checked at item boundaries (no
/// background timer thread).
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);

// ── Buffered item ─────────────────────────────────────────────────────────────

/// One item's data captured at `on_item_progress` time, deferred until flush.
struct BufferedItem {
    item_id: String,
    prior_state: String,
    new_state: String,
    at: String,
    failure_reason: Option<String>,
    failure_code: Option<String>,
    failure_message: Option<String>,
    failure_recoverable: Option<bool>,
    rollback_attempted: bool,
    rollback_outcome: RollbackOutcome,
    rollback_message: Option<String>,
    audit_entry: AuditLogEntry,
    /// FR-007: a rollback attempt is its own audit event, carrying the
    /// rollback's real outcome; `None` when no rollback was attempted.
    rollback_audit_entry: Option<AuditLogEntry>,
    /// Pre-serialised `PlanItemProgress` payload for the events-table row.
    bus_payload_json: String,
    /// Data for the live long-op projection emit after the flush (best-effort,
    /// not part of the durable tx — additive per constitution §II).
    op_event: Option<OpEventPayload>,
}

struct OpEventPayload {
    event_type: OperationEventType,
    payload: serde_json::Value,
}

/// The failure detail an item's outcome event records.
fn event_failure(item: &BufferedItem) -> Option<apply_repo::EventFailure<'_>> {
    item.failure_code.as_deref().map(|code| apply_repo::EventFailure {
        code,
        message: item.failure_message.as_deref().unwrap_or(""),
        recoverable: item.failure_recoverable.unwrap_or(false),
    })
}

// ── Flush buffer ──────────────────────────────────────────────────────────────

struct FlushBuffer {
    items: Vec<BufferedItem>,
    last_flush: Instant,
}

impl FlushBuffer {
    fn new() -> Self {
        Self { items: Vec::with_capacity(FLUSH_ITEM_COUNT + 1), last_flush: Instant::now() }
    }

    fn should_flush(&self, timer_held: bool) -> bool {
        self.items.len() >= FLUSH_ITEM_COUNT
            || (!timer_held
                && !self.items.is_empty()
                && self.last_flush.elapsed() >= FLUSH_INTERVAL)
    }
}

// ── PlanApplyCallbacks ────────────────────────────────────────────────────────

pub(super) struct PlanApplyCallbacks {
    pub(super) pool: SqlitePool,
    pub(super) bus: EventBus,
    pub(super) plan_id: String,
    pub(super) run_id: String,
    /// Optional live long-op projection (spec 042 US16). `None` when the caller
    /// (e.g. a unit test) does not subscribe; the DB audit trail is unaffected.
    pub(super) op_emitter: Option<OpEventEmitter>,
    /// Buffered items awaiting the next flush transaction.
    buffer: Mutex<FlushBuffer>,
    /// Set once any flush fails twice, auto-flush included. Sticky: the run
    /// can no longer trust the plan's saved counters (GF-15).
    diverged: std::sync::atomic::AtomicBool,
    /// Test-only DB faults for the flush transaction.
    #[cfg(test)]
    pub(super) faults: FlushFaults,
}

/// Both attempts of a flush failed during this run, so the saved plan
/// counters miss items the executor finished. The run must not finalize.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a flush failed twice; the plan's saved state diverges from the executor's")]
pub(super) struct PersistDiverged;

/// Why one flush attempt did not commit; the transaction was dropped.
#[derive(Debug, thiserror::Error)]
enum FlushError {
    #[error("begin transaction: {0}")]
    Begin(sqlx::Error),
    #[error("write item states: {0}")]
    ItemStates(persistence_core::DbError),
    #[error("plan_apply_events row for item {item_id}: {source}")]
    Event { item_id: String, source: persistence_core::DbError },
    #[error("audit row for item {item_id}: {source}")]
    Audit { item_id: String, source: persistence_core::DbError },
    #[error("commit: {0}")]
    Commit(sqlx::Error),
}

/// Test-only DB faults: each counter fails that many attempts, then clears.
/// Per instance, so tests running in parallel never share a fault.
#[cfg(test)]
#[derive(Default)]
pub(super) struct FlushFaults {
    /// Commits to fail (the transaction is rolled back instead).
    pub(super) commits: std::sync::atomic::AtomicU32,
    /// `plan_item.rollback` audit inserts to fail.
    pub(super) rollback_audit_inserts: std::sync::atomic::AtomicU32,
    /// `plan_item.persist_divergence` marker inserts to fail.
    pub(super) divergence_inserts: std::sync::atomic::AtomicU32,
    /// Item-start journal writes to fail.
    pub(super) item_starts: std::sync::atomic::AtomicU32,
}

#[cfg(test)]
impl FlushFaults {
    fn take(counter: &std::sync::atomic::AtomicU32) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        counter.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok()
    }
}

impl PlanApplyCallbacks {
    pub(super) fn new(
        pool: SqlitePool,
        bus: EventBus,
        plan_id: String,
        run_id: String,
        op_emitter: Option<OpEventEmitter>,
    ) -> Self {
        Self {
            pool,
            bus,
            plan_id,
            run_id,
            op_emitter,
            buffer: Mutex::new(FlushBuffer::new()),
            diverged: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            faults: FlushFaults::default(),
        }
    }

    /// One audit row inside the flush transaction.
    async fn insert_audit(
        &self,
        tx: &mut sqlx::SqliteConnection,
        entry: &AuditLogEntry,
    ) -> persistence_core::DbResult<()> {
        #[cfg(test)]
        if entry.trigger == "plan_item.rollback"
            && FlushFaults::take(&self.faults.rollback_audit_inserts)
        {
            return Err(sqlx::Error::Protocol("injected audit insert failure".into()).into());
        }
        audit_writes::insert_audit_entry_conn(tx, entry).await
    }

    /// One divergence marker row, outside any flush transaction.
    async fn insert_divergence(&self, entry: &AuditLogEntry) -> persistence_core::DbResult<()> {
        #[cfg(test)]
        if FlushFaults::take(&self.faults.divergence_inserts) {
            return Err(sqlx::Error::Protocol("injected divergence insert failure".into()).into());
        }
        audit_writes::insert_audit_entry(&self.pool, entry).await
    }

    /// Commit the flush transaction.
    async fn commit(&self, tx: sqlx::Transaction<'_, sqlx::Sqlite>) -> Result<(), sqlx::Error> {
        #[cfg(test)]
        if FlushFaults::take(&self.faults.commits) {
            drop(tx);
            return Err(sqlx::Error::Protocol("injected commit failure".into()));
        }
        tx.commit().await
    }

    /// Test-only flush boundary: hold the 250 ms auto-flush for an hour, so
    /// a test decides when buffered items reach the DB (an explicit `flush`).
    #[cfg(test)]
    pub(super) fn hold_auto_flush(&self) {
        self.buffer.lock().expect("flush buffer poisoned").last_flush =
            Instant::now() + Duration::from_secs(3600);
    }

    /// Number of items buffered and not yet flushed.
    #[cfg(test)]
    pub(super) fn buffered_len(&self) -> usize {
        self.buffer.lock().expect("flush buffer poisoned").items.len()
    }

    /// Drain all buffered items into a single DB transaction.
    ///
    /// Called at mandatory flush points (before returning any `ApplyOutcome`,
    /// before `pause_run` / `complete_run` / batch-cancel).
    ///
    /// # Errors
    ///
    /// [`PersistDiverged`] when this flush or any earlier one in the run
    /// (auto-flush included) failed twice. The caller must not finalize the
    /// plan from its saved counters.
    pub(super) async fn flush(&self) -> Result<(), PersistDiverged> {
        let items = {
            let mut buf = self.buffer.lock().expect("flush buffer poisoned");
            let drained =
                std::mem::replace(&mut buf.items, Vec::with_capacity(FLUSH_ITEM_COUNT + 1));
            buf.last_flush = Instant::now();
            drained
        };

        self.flush_items(items).await?;
        if self.diverged.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(PersistDiverged);
        }
        Ok(())
    }

    #[expect(
        clippy::cognitive_complexity,
        reason = "one flush with a single retry, then the batched live-progress emit"
    )]
    async fn flush_items(&self, items: Vec<BufferedItem>) -> Result<(), PersistDiverged> {
        if items.is_empty() {
            return Ok(());
        }

        // GF-15: terminal-state persist is TIER-1 durability, so a failed
        // attempt (a lost audit row or a commit error) is retried once with
        // the whole batch; a second failure records divergence for review.
        if let Err(e) = self.write_flush_tx(&items).await {
            tracing::error!(error = %e, item_count = items.len(), "group-commit flush failed; retrying once");
            if let Err(retry_err) = self.write_flush_tx(&items).await {
                tracing::error!(error = %retry_err, item_count = items.len(), "group-commit flush: retry also failed; recording divergence");
                self.diverged.store(true, std::sync::atomic::Ordering::SeqCst);
                self.record_divergence(&items).await;
                return Err(PersistDiverged);
            }
        }

        let delta_applied = items.iter().filter(|i| i.new_state == "succeeded").count();
        let delta_skipped = items.iter().filter(|i| i.new_state == "skipped").count();

        // One broadcast per flush — wakes the log forwarder once per flush
        // window instead of once per item.
        let _ = self.bus.broadcast_only(TOPIC_PLAN_ITEM_PROGRESS);

        // Live long-op projection (spec 042 US16, kyo7.52): one batched
        // Progress envelope per flush instead of one event per item.
        // Individual failure emits are preserved — they carry detail the UI
        // uses to show per-item error messages (rare, far below the item rate).
        // Plan-level Started / Completed / Paused events are unchanged.
        if let Some(emitter) = self.op_emitter.as_ref() {
            // Collect window failures for the batch Progress envelope.
            let window_failures: Vec<serde_json::Value> = items
                .iter()
                .filter(|i| i.failure_code.is_some())
                .map(|i| {
                    json!({
                        "itemId": i.item_id,
                        "code": i.failure_code,
                        "message": i.failure_message,
                    })
                })
                .collect();

            // Individual failure emits (kept for per-item detail in the UI).
            for item in &items {
                if let Some(ref op) = item.op_event {
                    if op.event_type == OperationEventType::ItemFailed {
                        emitter.emit(op.event_type, op.payload.clone());
                    }
                }
            }

            // One Progress event for the whole flush window. `itemsFailed` is
            // intentionally 0: individual ItemFailed emits above already
            // increment the UI counter, so including a non-zero delta here
            // would double-count failures (kyo7.52 finding 2).
            let last_item_id = items
                .last()
                .map_or(serde_json::Value::Null, |i| serde_json::Value::String(i.item_id.clone()));
            emitter.emit(
                OperationEventType::Progress,
                json!({
                    "planId": self.plan_id,
                    "runId": self.run_id,
                    "itemsApplied": delta_applied,
                    "itemsFailed": 0,
                    "itemsSkipped": delta_skipped,
                    "lastItemId": last_item_id,
                    "windowFailures": window_failures,
                }),
            );
        }
        Ok(())
    }

    /// One flush attempt: plan_items + plans counter + plan_apply_events +
    /// audit_log_entry + events in one transaction. Every audit row is
    /// required (FR-007): a failed audit insert drops the transaction, so no
    /// item state commits without its trail. Event-table rows stay
    /// best-effort, as before.
    #[expect(
        clippy::cognitive_complexity,
        reason = "batched item flush aggregating per-outcome counter deltas before one UPDATE"
    )]
    async fn write_flush_tx(&self, items: &[BufferedItem]) -> Result<(), FlushError> {
        let plan_id = self.plan_id.as_str();
        let run_id = self.run_id.as_str();

        let mut delta_applied: i64 = 0;
        let mut delta_failed: i64 = 0;
        let mut delta_skipped: i64 = 0;
        let mut owned_states: Vec<(String, String, Option<String>, bool)> =
            Vec::with_capacity(items.len());
        for item in items {
            match item.new_state.as_str() {
                "succeeded" => delta_applied += 1,
                "skipped" => delta_skipped += 1,
                _ => delta_failed += 1, // failed / stale / refused
            }
            owned_states.push((
                item.item_id.clone(),
                item.new_state.clone(),
                item.failure_reason.clone(),
                item.new_state == "stale",
            ));
        }
        let batch_states: Vec<apply_repo::BatchItemState<'_>> = owned_states
            .iter()
            .map(|(id, state, reason, is_stale)| apply_repo::BatchItemState {
                item_id: id.as_str(),
                new_state: state.as_str(),
                failure_reason: reason.as_deref(),
                is_stale: *is_stale,
            })
            .collect();

        let mut tx = self.pool.begin().await.map_err(FlushError::Begin)?;

        apply_repo::batch_flush_item_states(
            &mut tx,
            plan_id,
            &batch_states,
            delta_applied,
            delta_failed,
            delta_skipped,
        )
        .await
        .map_err(FlushError::ItemStates)?;

        // plan_apply_events — one row per item, required: the latest event
        // is the failure a Retry observes, so a `failed` row never commits
        // without it (astro_plan-x21gg review 2119-4 #4).
        for item in items {
            let failure_ref = event_failure(item);
            let rollback_ref = item.rollback_attempted.then(|| apply_repo::EventRollback {
                attempted: item.rollback_attempted,
                outcome: item.rollback_outcome.as_str(),
                message: item.rollback_message.as_deref(),
            });
            apply_repo::append_event_conn(
                &mut tx,
                &new_id(),
                run_id,
                plan_id,
                Some(item.item_id.as_str()),
                item.prior_state.as_str(),
                item.new_state.as_str(),
                item.at.as_str(),
                failure_ref.as_ref(),
                rollback_ref.as_ref(),
            )
            .await
            .map_err(|source| FlushError::Event { item_id: item.item_id.clone(), source })?;
        }

        // audit_log_entry — the item outcome, then its rollback attempt.
        for item in items {
            let audit_error = |source| FlushError::Audit { item_id: item.item_id.clone(), source };
            self.insert_audit(&mut tx, &item.audit_entry).await.map_err(audit_error)?;
            if let Some(rollback) = item.rollback_audit_entry.as_ref() {
                self.insert_audit(&mut tx, rollback).await.map_err(audit_error)?;
            }
        }

        // events — one row per item (the log forwarder wakes once per flush
        // broadcast, but each item still gets a durable events row).
        let emitted_at = domain_core::ids::Timestamp::now_iso();
        for item in items {
            if let Err(e) = events_repo::insert_event_conn(
                &mut tx,
                TOPIC_PLAN_ITEM_PROGRESS,
                "system",
                emitted_at.as_str(),
                item.bus_payload_json.as_str(),
            )
            .await
            {
                tracing::error!(item_id = %item.item_id, error = %e, "group-commit flush: insert_event_conn failed");
            }
        }

        self.commit(tx).await.map_err(FlushError::Commit)
    }

    /// GF-15: Record a durable divergence marker when both flush attempts fail.
    /// The crash-recovery sweep can later reconcile items whose DB state
    /// diverges from what the executor observed on disk.
    async fn record_divergence(&self, items: &[BufferedItem]) {
        for item in items {
            let entry = AuditLogEntry::new(
                EntityType::FilesystemPlan,
                deterministic_entity_id("plan_apply.divergence", &item.item_id),
                "plan_item.persist_divergence",
                "system",
                Outcome::Failed,
                Severity::Workflow,
                domain_core::ids::EntityId::new(),
            )
            .with_transition(item.prior_state.clone(), item.new_state.clone())
            .with_reason_code("flush_commit_failed_twice")
            .with_payload(json!({
                "planId": self.plan_id,
                "runId": self.run_id,
                "itemId": item.item_id,
                "intendedState": item.new_state,
            }));
            if let Err(e) = self.insert_divergence(&entry).await {
                tracing::error!(
                    item_id = %item.item_id,
                    error = %e,
                    "CRITICAL: divergence record itself failed to persist"
                );
            }
        }
    }
}

impl ExecutorCallbacks for PlanApplyCallbacks {
    fn on_item_start(
        &self,
        item_id: &str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<fs_executor::ItemStart, String>> + Send + '_>,
    > {
        // Journal before the disk (GF-15): a committed `pending -> applying`
        // (or queued-retry `failed -> applying`) write comes first, so an item whose outcome flush is later lost is
        // left `applying`. Boot recovery marks it interrupted and resume does
        // not run it again without an explicit retry. If this write fails the
        // executor does not run the item.
        let item_id = item_id.to_owned();
        Box::pin(async move {
            #[cfg(test)]
            if FlushFaults::take(&self.faults.item_starts) {
                return Err("injected item start failure".to_owned());
            }
            // An outcome batch that could not be saved holds every slot, with
            // free slots or not: no new claim until it commits, and a batch
            // that failed twice never does (review 2119-4 #2).
            if self.diverged.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(fs_executor::ItemStart::WindowFull);
            }
            let mut start = apply_repo::item_start_applying(&self.pool, &self.plan_id, &item_id)
                .await
                .map_err(|e| e.to_string())?;
            // Every claim slot holds an unsaved outcome: save them, then try
            // once more. A flush that cannot save them frees no slot, so the
            // item does not run (astro_plan-x21gg B5).
            if start == apply_repo::ItemStart::WindowFull && self.flush().await.is_ok() {
                start = apply_repo::item_start_applying(&self.pool, &self.plan_id, &item_id)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            match start {
                apply_repo::ItemStart::Started => Ok(fs_executor::ItemStart::Started),
                apply_repo::ItemStart::WindowFull => Ok(fs_executor::ItemStart::WindowFull),
                // A Skip committed first: the executor records it, no disk work.
                apply_repo::ItemStart::Skipped => Ok(fs_executor::ItemStart::Skipped),
                // Any other missed write: do not run the item; pause.
                apply_repo::ItemStart::Missed(state) => {
                    Err(format!("item start not journaled: row reads '{state}', not 'pending'"))
                }
                apply_repo::ItemStart::Dropped => Ok(fs_executor::ItemStart::Dropped),
            }
        })
    }

    fn on_retry_start<'a>(
        &'a self,
        item_id: &'a str,
        queued_event: Option<&'a str>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<fs_executor::ItemStart, String>> + Send + 'a>,
    > {
        // An entry with no queued event (none is pushed in production) keeps
        // the item-id claim.
        let Some(queued_event) = queued_event else { return self.on_item_start(item_id) };
        // The drain claims a queued retry only while its queued event is the
        // row's latest and the row reads `failed`; anything else is dropped
        // with no write (astro_plan-x21gg review 2119-6 #2).
        Box::pin(async move {
            #[cfg(test)]
            if FlushFaults::take(&self.faults.item_starts) {
                return Err("injected item start failure".to_owned());
            }
            if self.diverged.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(fs_executor::ItemStart::WindowFull);
            }
            let claim = || {
                apply_repo::retry_start_applying(&self.pool, &self.plan_id, item_id, queued_event)
            };
            let mut start = claim().await.map_err(|e| e.to_string())?;
            if start == apply_repo::ItemStart::WindowFull && self.flush().await.is_ok() {
                start = claim().await.map_err(|e| e.to_string())?;
            }
            Ok(match start {
                apply_repo::ItemStart::Started => fs_executor::ItemStart::Started,
                apply_repo::ItemStart::WindowFull => fs_executor::ItemStart::WindowFull,
                _ => fs_executor::ItemStart::Dropped,
            })
        })
    }

    fn queued_retries(
        &self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<(String, String)>, String>> + Send + '_>,
    > {
        // An unreadable record is an error, never an empty queue: the run
        // pauses for recovery (review 2119-8 #2).
        Box::pin(async move {
            apply_repo::list_queued_retries(&self.pool, &self.plan_id)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn on_item_progress(
        &self,
        event: ItemProgressEvent,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let item_id = event.item_id.clone();
            let at = event.at.clone();

            let bus_payload = PlanItemProgress {
                plan_id: self.plan_id.clone(),
                run_id: self.run_id.clone(),
                item_id: item_id.clone(),
                prior_state: event.prior_state.clone(),
                new_state: event.new_state.clone(),
                at: at.clone(),
                failure_code: event.failure.as_ref().map(|f| f.code.as_str().to_owned()),
                failure_message: event.failure.as_ref().map(|f| f.message.clone()),
                failure_recoverable: event.failure.as_ref().map(|f| f.recoverable),
            };
            let bus_payload_json =
                serde_json::to_string(&bus_payload).unwrap_or_else(|_| "{}".to_owned());

            let outcome = match event.new_state.as_str() {
                "succeeded" => Outcome::Applied,
                "failed" => Outcome::Failed,
                _ => Outcome::Refused,
            };
            let reason_code = event
                .audit_reason
                .clone()
                .or_else(|| event.failure.as_ref().map(|f| f.code.as_str().to_owned()));

            let mut audit_entry = AuditLogEntry::new(
                EntityType::FilesystemPlan,
                deterministic_entity_id("plan_apply.item", &item_id),
                format!("plan_item.{}", event.new_state),
                "user",
                outcome,
                Severity::Workflow,
                domain_core::ids::EntityId::new(),
            )
            .with_transition(event.prior_state.clone(), event.new_state.clone())
            .with_payload(json!({
                "planId": self.plan_id,
                "runId": self.run_id,
                "itemId": item_id,
                "failureCode": event.failure.as_ref().map(|f| f.code.as_str()),
                "failureMessage": event.failure.as_ref().map(|f| f.message.clone()),
            }));
            if let Some(reason) = reason_code {
                audit_entry = audit_entry.with_reason_code(reason);
            }

            let rollback_audit_entry = event.rollback_attempted.then(|| {
                rollback_audit_entry(
                    &self.plan_id,
                    &self.run_id,
                    &item_id,
                    event.failure.as_ref().map(|f| f.code.as_str()),
                    event.rollback_outcome,
                    event.rollback_message.as_deref(),
                )
            });

            let op_event = self.op_emitter.as_ref().map(|_| {
                let event_type = match event.new_state.as_str() {
                    "succeeded" => OperationEventType::ItemApplied,
                    "failed" | "stale" => OperationEventType::ItemFailed,
                    _ => OperationEventType::Progress,
                };
                OpEventPayload {
                    event_type,
                    payload: json!({
                        "planId": self.plan_id,
                        "runId": self.run_id,
                        "itemId": item_id,
                        "priorState": event.prior_state,
                        "newState": event.new_state,
                        "at": at,
                        "failureCode": event.failure.as_ref().map(|f| f.code.as_str()),
                        "failureMessage": event.failure.as_ref().map(|f| f.message.clone()),
                    }),
                }
            });

            let buffered = BufferedItem {
                item_id: item_id.clone(),
                prior_state: event.prior_state.clone(),
                new_state: event.new_state.clone(),
                at: at.clone(),
                failure_reason: event.failure.as_ref().map(std::string::ToString::to_string),
                failure_code: event.failure.as_ref().map(|f| f.code.as_str().to_owned()),
                failure_message: event.failure.as_ref().map(|f| f.message.clone()),
                failure_recoverable: event.failure.as_ref().map(|f| f.recoverable),
                rollback_attempted: event.rollback_attempted,
                rollback_outcome: event.rollback_outcome,
                rollback_message: event.rollback_message,
                audit_entry,
                rollback_audit_entry,
                bus_payload_json,
                op_event,
            };

            // A test can hold the timer through the executor's pacing seam;
            // always false in a release build.
            let timer_held = fs_executor::run::timed_flush_held(&self.plan_id);
            let should_flush = {
                let mut buf = self.buffer.lock().expect("flush buffer poisoned");
                buf.items.push(buffered);
                buf.should_flush(timer_held)
            };

            if should_flush {
                // A divergence is kept on `self.diverged`; the run's final
                // flush returns it to the caller.
                let _ = self.flush().await;
            }
        })
    }
}

/// The FR-007 audit event for one rollback attempt. Its outcome is the
/// rollback's own result (`applied` only when the copy was removed), so a
/// rollback is never assumed to succeed.
fn rollback_audit_entry(
    plan_id: &str,
    run_id: &str,
    item_id: &str,
    failure_code: Option<&str>,
    rollback_outcome: RollbackOutcome,
    rollback_message: Option<&str>,
) -> AuditLogEntry {
    let outcome = if rollback_outcome == RollbackOutcome::Succeeded {
        Outcome::Applied
    } else {
        Outcome::Failed
    };
    AuditLogEntry::new(
        EntityType::FilesystemPlan,
        deterministic_entity_id("plan_apply.rollback", item_id),
        "plan_item.rollback",
        "system",
        outcome,
        Severity::Workflow,
        domain_core::ids::EntityId::new(),
    )
    .with_reason_code(format!("rollback.{}", rollback_outcome.as_str()))
    .with_payload(json!({
        "planId": plan_id,
        "runId": run_id,
        "itemId": item_id,
        "failureCode": failure_code,
        "rollbackOutcome": rollback_outcome.as_str(),
        "rollbackMessage": rollback_message,
    }))
}

/// Emit both a `plan_apply_events` row and a durable `audit_log_entry` row for
/// one item forced into `cancelled` by a bulk-cancel path (#750). The forward
/// executor loop's terminal transitions go through `on_item_progress`; this
/// helper only covers the bulk-cancel paths that bypass it.
pub(super) async fn audit_item_cancelled(
    pool: &SqlitePool,
    bus: &EventBus,
    run_id: &str,
    plan_id: &str,
    item_id: &str,
    prior_state: &str,
    at: &str,
) {
    let _ = apply_repo::append_event(
        pool,
        &new_id(),
        run_id,
        plan_id,
        Some(item_id),
        prior_state,
        "cancelled",
        at,
        None,
        None,
    )
    .await;

    log_item_cancelled(bus, run_id, plan_id, item_id, prior_state, at).await;
}

/// The durable `audit_log_entry` row of [`audit_item_cancelled`], for a cancel
/// whose `plan_apply_events` row its own transaction already wrote.
pub(super) async fn log_item_cancelled(
    bus: &EventBus,
    run_id: &str,
    plan_id: &str,
    item_id: &str,
    prior_state: &str,
    at: &str,
) {
    let entry = AuditLogEntry::new(
        EntityType::FilesystemPlan,
        deterministic_entity_id("plan_apply.item", item_id),
        "plan_item.cancelled",
        "user",
        Outcome::Refused,
        Severity::Workflow,
        domain_core::ids::EntityId::new(),
    )
    .with_transition(prior_state.to_owned(), "cancelled".to_owned())
    .with_payload(json!({ "planId": plan_id, "runId": run_id, "itemId": item_id }));

    let bus_payload = PlanItemProgress {
        plan_id: plan_id.to_owned(),
        run_id: run_id.to_owned(),
        item_id: item_id.to_owned(),
        prior_state: prior_state.to_owned(),
        new_state: "cancelled".to_owned(),
        at: at.to_owned(),
        failure_code: None,
        failure_message: None,
        failure_recoverable: None,
    };

    if let Err(e) =
        bus.write_audit(entry, TOPIC_PLAN_ITEM_PROGRESS, Source::System, bus_payload).await
    {
        tracing::error!(%item_id, error=%e, "durable audit write failed for cancelled item");
    }
}
