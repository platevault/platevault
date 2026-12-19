// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Test-only pause points (feature `test-counters`). A test parks a read
//! where it happens and commits a write while it is parked, so a race
//! between a multi-read view and a writer replays in one fixed order
//! instead of depending on timing.

use std::sync::{Mutex, PoisonError};

use tokio::sync::oneshot;
use uuid::Uuid;

use crate::Catalog;

struct Armed {
    target: Uuid,
    reached: oneshot::Sender<()>,
    resume: oneshot::Receiver<()>,
}

static TARGET_READ: Mutex<Option<Armed>> = Mutex::new(None);

/// The post-commit fence of one awaited call: set once a write transaction
/// commits, then counting every connection the catalog hands out after it.
#[derive(Default)]
struct Fence {
    committed: std::sync::atomic::AtomicBool,
    late: std::sync::atomic::AtomicUsize,
}

tokio::task_local! {
    static FENCE: Fence;
}

/// A write transaction committed in the fenced call.
pub fn committed() {
    FENCE.try_with(|fence| fence.committed.store(true, std::sync::atomic::Ordering::SeqCst)).ok();
}

/// The catalog hands out a reader or the writer in the fenced call.
pub fn touched() {
    FENCE
        .try_with(|fence| {
            if fence.committed.load(std::sync::atomic::Ordering::SeqCst) {
                fence.late.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        })
        .ok();
}

/// Park this read of Target `id` when a test armed it: signal `reached`,
/// then wait for `resume`. Every other read passes straight through.
pub async fn target_read(id: Uuid) {
    let armed = {
        let mut slot = TARGET_READ.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.as_ref().is_some_and(|armed| armed.target == id) {
            slot.take()
        } else {
            None
        }
    };
    if let Some(Armed { reached, resume, .. }) = armed {
        reached.send(()).ok();
        resume.await.ok();
    }
}

impl Catalog {
    /// Run `call` and count the reads and writes any catalog makes in it after
    /// its first committed write transaction (063 FR-029): an Undo or an
    /// Undo-issuing action that answers from its committed write counts 0.
    pub async fn fence_after_commit_for_test<F: std::future::Future>(
        call: F,
    ) -> (F::Output, usize) {
        FENCE
            .scope(Fence::default(), async {
                let output = call.await;
                let late = FENCE.with(|fence| fence.late.load(std::sync::atomic::Ordering::SeqCst));
                (output, late)
            })
            .await
    }
    /// Park the next read of Target `id` until the returned sender fires;
    /// the returned receiver fires once the read is parked. Arming again
    /// replaces an unused pause.
    #[must_use]
    pub fn pause_next_target_read_for_test(
        id: Uuid,
    ) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (reached, parked) = oneshot::channel();
        let (resume, resumed) = oneshot::channel();
        *TARGET_READ.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(Armed { target: id, reached, resume: resumed });
        (parked, resume)
    }
}
