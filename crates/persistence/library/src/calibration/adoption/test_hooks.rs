// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// Faults a catalog unit test injects into the next adoption on its thread.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hook {
    /// Overwrite the installed copy's first bytes before it is re-read.
    CorruptInstalled,
    /// Stop after `installed` committed, as if the process ended there.
    InterruptAfterInstalled,
    /// Limit the writer's pages so registration hits `SQLITE_FULL`.
    FullBeforeRegister,
    /// Rewrite the source with other bytes after the copy verified, just before
    /// registration.
    ChangeSourceBeforeRegister,
}

#[cfg(test)]
thread_local! {
    static HOOK: std::cell::Cell<Option<Hook>> = const { std::cell::Cell::new(None) };
    static GATE: std::cell::RefCell<Option<Arc<Gate>>> = const { std::cell::RefCell::new(None) };
}

/// Where a confirmation can be held by a [`Gate`]: outside any transaction.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Point {
    /// After the reads and the destination check, before the writer starts
    /// the operation.
    BeforeStart,
    /// After the copy verified, before the writer registers the master.
    BeforeRegister,
}

/// Holds the first confirmation on its thread that reaches `point` until the
/// test releases it: a deterministic interleaving of two calls.
#[cfg(test)]
pub struct Gate {
    point: Point,
    pub reached: tokio::sync::Notify,
    pub release: tokio::sync::Notify,
}

// Its callers are the Unix-only tests in adoption.rs. It stays on every OS
// because it is the only constructor of `Gate`, which `pause` reads there.
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
pub fn set_gate(point: Point) -> Arc<Gate> {
    let gate = Arc::new(Gate {
        point,
        reached: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    GATE.with(|slot| *slot.borrow_mut() = Some(Arc::clone(&gate)));
    gate
}

#[cfg(test)]
pub(super) async fn pause(point: Point) {
    let gate = GATE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|gate| gate.point == point) {
            slot.take()
        } else {
            None
        }
    });
    if let Some(gate) = gate {
        gate.reached.notify_one();
        gate.release.notified().await;
    }
}

// Its callers are the Unix-only tests in adoption.rs.
#[cfg(all(test, unix))]
pub fn set_hook(hook: Hook) {
    HOOK.with(|slot| slot.set(Some(hook)));
}

#[cfg(test)]
pub(super) fn fire(points: &[Hook]) -> Option<Hook> {
    HOOK.with(|slot| {
        let hook = slot.get().filter(|hook| points.contains(hook));
        if hook.is_some() {
            slot.set(None);
        }
        hook
    })
}

#[cfg(test)]
pub(super) fn corrupt(path: &Path) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.write_all(b"corrupted").unwrap();
    file.sync_all().unwrap();
}

#[cfg(test)]
pub(super) fn rewrite(path: &Path) {
    std::fs::write(path, b"re-stacked between copy and registration").unwrap();
}
