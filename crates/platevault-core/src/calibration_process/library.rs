// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's calibration process commands and the file work behind each
//! step: Stack launches the chosen application on the output folder, Detect
//! reads the folder's settled masters, Import copies the master into the
//! Calibration location under its naming template without replacing a file,
//! Register records it (D-W93: no raw inputs), and Raws records that the
//! session's frames stay in place. Only [`Library::calibration_trash_raws`], after the
//! user's confirmation, moves a raw frame.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use persistence_library::{CalibrationInputSummary, InputQuery, SourceProbe, StoredMaster};
use uuid::Uuid;

use super::{LaunchRefusal, ProcessEffects, ProcessStore, StepError, StepFailure};
use crate::calibration::Rules;
use crate::custody::trash::{retire, OsTrash, Retirement};
use crate::custody::{observe_source, same_identity};
use crate::handoff::{ViewLaunch, ViewLauncher};
use crate::import::{naming_metadata, read_header, sha256_of};
use crate::library::{blocking, InventoryProbe, Library};
use crate::{Availability, CaptureEvidence, CaptureMetadata, EvidenceField};
use crate::{
    CalibrationProcess, CalibrationRules, CandidateRef, DetectedMaster, EntryKind, FrozenRaw,
    ImportCopy, InputForm, InputKind, ItemReason, LibraryError, LocationLifecycle, LocationRole,
    MasterBasis, NamingFrameType, NativePath, OpenCalibrationProcess, ProcessReason, RawMove,
    RawMoveState, RawsOutcome, RawsRetirement, RawsTrashRemaining, RawsTrashReport, ReasonCode,
    RetirementBlock, RetirementBlocker, StepState, ToolOutput,
};

mod api;
mod copy;
mod effects;
mod helpers;
mod install_folder;
mod resume;

#[allow(clippy::wildcard_imports)]
use self::copy::*;
#[allow(clippy::wildcard_imports)]
use self::helpers::*;
#[allow(clippy::wildcard_imports)]
use self::install_folder::*;
#[allow(clippy::wildcard_imports)]
use self::resume::*;

/// A master's last write must be this old before Detect takes it as done.
const SETTLED: Duration = Duration::from_secs(10);

/// Processes an operation of this app run owns (review 3, blocker 8): a
/// relaunch pass and the watch leave them alone, and a second operation on
/// one is refused. A new run starts with none, so a Running step the catalog
/// holds from an earlier run is abandoned, and one this run holds is live.
static LIVE: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

fn live() -> MutexGuard<'static, HashSet<Uuid>> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Processes whose copy install has a thread writing a master's bytes
/// (astro_plan-ih7r5). A [`Claim`] on one is refused while it is here, so a
/// caller future dropped mid-copy never frees the process for a recovery
/// before the thread that still writes has returned.
static COPYING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

fn copying() -> MutexGuard<'static, HashSet<Uuid>> {
    COPYING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The copy fence on one process, released when the last owner drops it.
/// Every thread and owned task that touches the claim file holds a clone
/// until it has returned. Only the Linux and macOS copy install takes it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Copying(Uuid);

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Copying {
    fn take(id: Uuid) -> Option<Arc<Self>> {
        copying().insert(id).then(|| Arc::new(Self(id)))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for Copying {
    fn drop(&mut self) {
        copying().remove(&self.0);
    }
}

/// This run's claim on one process, released when dropped.
struct Claim(Uuid);

impl Claim {
    #[allow(clippy::significant_drop_tightening)] // the live lock must span the copying check
    fn take(id: Uuid) -> Option<Self> {
        // Build the claim only once inserted: a dropped one would release
        // another operation's claim. A process whose copy still writes is
        // never free, whatever dropped its claim.
        let mut held = live();
        if copying().contains(&id) {
            return None;
        }
        let inserted = held.insert(id);
        inserted.then(|| Self(id))
    }

    fn require(id: Uuid) -> Result<Self, LibraryError> {
        Self::take(id).ok_or_else(|| {
            LibraryError::InvalidInput("another operation on the process is in flight".into())
        })
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        live().remove(&self.0);
    }
}

/// What one process's watch pass came to.
enum Watched {
    /// Examined, its saved step pairs repaired.
    Done,
    /// The pass failed (a store error included); the next pass, relaunch or
    /// not, recovers it.
    Unrecovered,
    /// Another operation held it, so the relaunch pass left it untouched;
    /// the next relaunch pass examines it.
    Busy,
}

impl Watched {
    /// A process another operation holds: pending on a relaunch pass.
    fn busy(process: &CalibrationProcess, relaunch: bool) -> Self {
        if relaunch {
            tracing::warn!(process = %process.id, "calibration process busy; recovery waits");
            return Self::Busy;
        }
        Self::Done
    }
}

/// Hold `id`'s claim, as an operation in flight does, until the guard drops
/// (a test makes a relaunch pass meet a busy process).
#[cfg(feature = "test-pacing")]
#[must_use]
pub(super) fn hold_claim_for_test(id: Uuid) -> Option<impl Drop> {
    Claim::take(id)
}

/// The application launch a process uses; tests supply a fake.
#[derive(Clone)]
pub struct ProcessHost {
    pub launcher: Arc<dyn ViewLauncher>,
}

struct Effects<'a> {
    library: &'a Library,
    host: &'a ProcessHost,
}

struct Store<'a>(&'a Library);

impl ProcessStore for Store<'_> {
    async fn save(&self, process: &mut CalibrationProcess) -> Result<(), LibraryError> {
        #[cfg(feature = "test-pacing")]
        super::pacing::refuse_save(process)?;
        self.0.catalog().save_calibration_process(process).await
    }
}

fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn refuse_retry(folder: &Path) -> LibraryError {
    LibraryError::InvalidInput(format!(
        "the last Stack left {}; remove it, then retry",
        folder.display()
    ))
}

fn step(reason: ProcessReason) -> impl Fn(LibraryError) -> StepError {
    move |error| StepError::new(reason, error.to_string())
}

const fn master_type(kind: InputKind) -> NamingFrameType {
    match kind {
        InputKind::Bias => NamingFrameType::MasterBias,
        InputKind::Dark => NamingFrameType::MasterDark,
        InputKind::Flat => NamingFrameType::MasterFlat,
    }
}

#[cfg(test)]
mod tests;
