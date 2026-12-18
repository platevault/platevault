// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Shared fixture for F4 Wrap up Clean up and Trash (spec 065 PRJ-FR-15/16,
//! 071 STO-FR-01..05/10/17): an OS Trash stand-in. Included with
//! `#[path = "support/cleanup.rs"] mod cleanup_support;`.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::*;

/// A stand-in OS Trash: it moves the entry itself, never a link's target,
/// into its bin.
pub struct ScopedTrash {
    bin: PathBuf,
    moved: Mutex<Vec<PathBuf>>,
    next: AtomicUsize,
}

impl ScopedTrash {
    pub fn new(bin: &Path) -> Arc<Self> {
        fs::create_dir_all(bin).unwrap();
        Arc::new(Self {
            bin: bin.to_path_buf(),
            moved: Mutex::new(Vec::new()),
            next: AtomicUsize::new(0),
        })
    }

    /// Every path the OS Trash took, in order.
    pub fn moved(&self) -> Vec<PathBuf> {
        self.moved.lock().unwrap().clone()
    }

    pub fn dyn_trash(self: &Arc<Self>) -> Arc<dyn OsTrash> {
        Arc::clone(self) as Arc<dyn OsTrash>
    }
}

/// An OS Trash for reviews only: every location keeps what it takes, and
/// it moves nothing.
pub fn review_trash() -> Arc<dyn OsTrash> {
    struct Review;
    impl OsTrash for Review {
        fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
            TrashSupport::Supported
        }

        fn move_to_trash(
            &self,
            entry: &Path,
            _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
        ) -> Result<(), MoveRefused> {
            Err(MoveRefused::Refused(format!("a review moves nothing: {}", entry.display())))
        }
    }
    Arc::new(Review)
}

/// An OS Trash with no safe Trash anywhere below `folder`: it reports every
/// entry there as deleting immediately, and counts each move it is asked for.
pub struct NoTrashBelow {
    pub folder: PathBuf,
    pub asked: AtomicUsize,
}

impl NoTrashBelow {
    pub fn new(folder: &Path) -> Arc<Self> {
        Arc::new(Self { folder: folder.to_path_buf(), asked: AtomicUsize::new(0) })
    }

    pub fn dyn_trash(self: &Arc<Self>) -> Arc<dyn OsTrash> {
        Arc::clone(self) as Arc<dyn OsTrash>
    }
}

impl OsTrash for NoTrashBelow {
    fn support(&self, entry: &Path, _size_bytes: u64) -> TrashSupport {
        if entry.starts_with(&self.folder) {
            TrashSupport::Unsupported {
                reason: TrashUnsupported::DeletesImmediately,
                detail: "Scratch has no Trash".into(),
            }
        } else {
            TrashSupport::Supported
        }
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), MoveRefused> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Err(MoveRefused::Refused(format!("no Trash: {}", entry.display())))
    }
}

/// An OS Trash that has no safe Trash for its first `unsupported` support
/// checks, then takes everything into `bin`, as if the Trash came back.
pub struct TrashReturns {
    pub bin: Arc<ScopedTrash>,
    pub unsupported: AtomicUsize,
}

impl TrashReturns {
    pub fn new(bin: &Path, unsupported: usize) -> Arc<Self> {
        Arc::new(Self { bin: ScopedTrash::new(bin), unsupported: AtomicUsize::new(unsupported) })
    }

    pub fn dyn_trash(self: &Arc<Self>) -> Arc<dyn OsTrash> {
        Arc::clone(self) as Arc<dyn OsTrash>
    }
}

impl OsTrash for TrashReturns {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        let left = self.unsupported.load(Ordering::SeqCst);
        if left == 0 {
            return TrashSupport::Supported;
        }
        self.unsupported.store(left - 1, Ordering::SeqCst);
        TrashSupport::Unsupported {
            reason: TrashUnsupported::DeletesImmediately,
            detail: "Scratch has no Trash".into(),
        }
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), MoveRefused> {
        self.bin.move_to_trash(entry, reviewed)
    }
}

impl OsTrash for ScopedTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), MoveRefused> {
        let name = entry.file_name().ok_or("an entry has a name")?.to_string_lossy();
        let n = self.next.fetch_add(1, Ordering::SeqCst);
        fs::rename(entry, self.bin.join(format!("{n:03}-{name}")))
            .map_err(|error| error.to_string())?;
        self.moved.lock().unwrap().push(entry.to_path_buf());
        Ok(())
    }
}
