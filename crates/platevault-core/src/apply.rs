// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Apply (spec 066 VSEL-FR-14/20/21, 069 PREP-FR-02/03/04/06/09/15/16/18/19/
//! 20, PREP-AC-11, 071 STO-FR-10; D04, D19, D-W81, D-W98 to D-W100, D-W108,
//! D-W110, D-W113, D-W114, D-W122, D-W123):
//! the View rebuilt from the originals, a verified swap and a safe
//! retirement of the old View.
//!
//! The sheet ([`Library::apply_preview`]) lists the new View as a folder
//! tree and every reason Apply can't run: offline originals, a changed or
//! missing pinned calibration file, Symlinks where symlinks can't be made
//! or the Project's profile isn't evidenced to leave its inputs unchanged,
//! leftovers to review, another running operation. Apply refuses a sheet the
//! Project or the Library moved past. It reserves the Project, snapshots
//! every original (identity and SHA-256, against the basis recorded when it
//! was chosen or pinned), builds a complete `View (building)/` from them
//! alone, re-verifies the originals and the entries, then swaps it in beside
//! `View/`: the old View becomes `View (previous)/` and the new one `View/`.
//! The swap is two renames, not one atomic step; the journal and the folder
//! identities it recorded let the next start restore the old View or finish
//! installing the verified new one, never a partial one. On Windows a tool
//! holding a file makes Apply wait and continue by itself; Cancel keeps the
//! old View. After the swap, ticked foreign files move into the new View and
//! the old copies are deleted only once proven, with everything else kept in
//! `View (previous)/` for review.
//!
//! A Copies View places each held frame with a recorded correction as an
//! isolated patched copy whose primary header carries the corrected values
//! (PREP-FR-03, PREP-FR-20; D-W122, provisional D-W123). A correction no
//! patched copy can carry refuses Apply before it builds, naming the
//! session, the frame and the field.
//!
//! Apply doesn't wait for files the user kept in `View (previous)/`: right
//! before the old View moves aside, or the new one is installed where no
//! View is, they move to `View (kept)/` at their paths from inside the View,
//! numbered `-2`, `-3` … where a name is taken, each move claimed in the
//! journal before it starts and recorded as it ends, proven, read and moved
//! below `View (previous)/` without following a link, and nothing replaced
//! (D-W110). A kept file gone from disk is named in the report, never
//! skipped (D-W137).

mod api;
mod check;
pub(crate) mod files;
mod plan;
mod run;
pub(crate) mod siril;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use persistence_library::{ApplyInputs, ApplyRecord, ApplyReservation, KeptMove};
use uuid::Uuid;

use self::files::{Aside, Attempt, Ours, PlannedPatch, Rename};
use self::plan::{Plan, PlanEntry, PlanInput};
use crate::custody::trash::{self, OsTrash, Retirement};
use crate::custody::{observe_entry, observe_source_in, same_identity, transfer};
use crate::inventory::{self, observe_folder_identity};
use crate::layout::{
    self, VIEW_BUILDING_FOLDER, VIEW_FOLDER, VIEW_KEPT_FOLDER, VIEW_PREVIOUS_FOLDER,
};
use crate::library::{blocking, Library};
use crate::patched_copy::{self, HeaderPatch};
use crate::{
    require_subjects_and_rigs, ApplyBlocker, ApplyFailure, ApplyJournal, ApplyOutcome, ApplyPhase,
    ApplyPreview, ApplyProgress, ApplyReport, ApplyRequest, ApplyStatus, ApplyStop, CorrectedField,
    CorrectedValue, EntryEvidence, EntryPlacement, EntrySource, ErrorResponse, ExpectedTree,
    FileIdentity, ForeignFile, ForeignItem, ForeignItemFailure, ForeignItemState, InputKind,
    ItemReason, LayoutFolder, LayoutState, LibraryError, ManifestEntry, NativePath, OriginalChange,
    PinHealth, PreviousItem, PreviousItemReview, ProfileKind, ProjectRoot, ReasonCode, Revision,
    SymlinkCapability, ViewFootprint, ViewManifest, ViewMode, ViewPlanEntry,
};

#[allow(clippy::wildcard_imports)]
use self::check::*;
#[allow(clippy::wildcard_imports)]
use self::run::*;

/// What Apply asks while it runs (PREP-FR-09, PREP-FR-18).
pub trait ApplyControl: Send + Sync {
    /// Apply reserved the Project as `operation_id`. Called once, before any
    /// other question; every later one is about this operation.
    fn reserved(&self, _operation_id: Uuid) {}

    /// The caller's own Cancel: stop where it is safe. Once the new View is
    /// being installed, Apply finishes instead. [`Library::cancel_apply`]
    /// cancels a running Apply the same way, whatever this answers.
    fn canceled(&self) -> bool {
        false
    }

    /// `PlateVault` is closing: stop right after `phase` is recorded. The
    /// next start restores the old View or finishes installing the new one.
    fn interrupted(&self, _phase: ApplyPhase) -> bool {
        false
    }

    /// "Waiting for a tool to release a file in View" begins, naming the
    /// folder a tool holds a file in (`Some`), or ends (`None`).
    fn waiting(&self, _held: Option<&Path>) {}
}

/// Apply with nobody to ask: never canceled or interrupted.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unattended;

impl ApplyControl for Unattended {}

/// What this process knows of one Apply it ran: running now, with whether
/// Cancel asked it to stop, or broken off with the error its run returned.
/// An unsettled Apply missing here reads Stopped with no error: nothing in
/// this process runs it or said why it stopped, as when `PlateVault` closed
/// during it.
enum Ran {
    Running(Arc<Live>),
    BrokeOff(ErrorResponse),
}

/// The Applies this process ran. A broken-off one stays for the rest of the
/// process: while its journal is unsettled, its status reads Stopped with
/// why, until the next start settles it.
static RAN: LazyLock<Mutex<HashMap<Uuid, Ran>>> = LazyLock::new(Mutex::default);

/// Recovers from poisoning: a run that panicked must leave the registry
/// usable, and a panicking `Drop` would abort.
fn ran() -> MutexGuard<'static, HashMap<Uuid, Ran>> {
    RAN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a running Apply shares with its status reads: whether Cancel asked,
/// and the entries placed so far of the entries to place (PREP-FR-09).
#[derive(Default)]
struct Live {
    cancel: AtomicBool,
    placed: AtomicU64,
    total: AtomicU64,
}

impl Live {
    /// `progress` with the counts this run holds.
    fn counted(&self, mut progress: ApplyProgress) -> ApplyProgress {
        progress.placed = self.placed.load(Ordering::Acquire);
        progress.total = self.total.load(Ordering::Acquire);
        progress
    }
}

/// This process's claim on one Apply, from the commit of its reservation
/// until its run returns: while held, the Apply reads Running and Cancel
/// reaches it.
struct Claim {
    operation_id: Uuid,
    live: Arc<Live>,
}

impl Claim {
    fn take(operation_id: Uuid) -> Self {
        let live = Arc::new(Live::default());
        ran().insert(operation_id, Ran::Running(Arc::clone(&live)));
        Self { operation_id, live }
    }

    /// The run returned `error`: while its journal stays unsettled, the
    /// Apply reads Stopped with it. Replaced in one step, so no status read
    /// sees it Stopped without its error.
    fn broke_off(&self, error: ErrorResponse) {
        ran().insert(self.operation_id, Ran::BrokeOff(error));
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut ran = ran();
        if matches!(ran.get(&self.operation_id), Some(Ran::Running(_))) {
            ran.remove(&self.operation_id);
        }
    }
}

/// The control a claimed Apply runs under: the caller's, canceled too once
/// [`Library::cancel_apply`] asked.
struct Claimed<'a> {
    control: &'a dyn ApplyControl,
    cancel: &'a AtomicBool,
}

impl ApplyControl for Claimed<'_> {
    fn reserved(&self, operation_id: Uuid) {
        self.control.reserved(operation_id);
    }

    fn canceled(&self) -> bool {
        self.cancel.load(Ordering::Acquire) || self.control.canceled()
    }

    fn interrupted(&self, phase: ApplyPhase) -> bool {
        self.control.interrupted(phase)
    }

    fn waiting(&self, held: Option<&Path>) {
        self.control.waiting(held);
    }
}

/// How often Apply retries moving a View a tool holds a file in.
const RELEASE_POLL: Duration = Duration::from_millis(500);

/// The operating-system boundary Apply crosses: renaming the View folders,
/// how long to wait for a tool, and the symlink and clone probes.
#[derive(Clone, Copy)]
struct Os {
    rename: Rename,
    poll: Duration,
    symlinks: fn(&Path) -> std::io::Result<SymlinkCapability>,
    /// Whether a copy of an original made in a folder becomes a clone.
    clones: fn(&Path, &Path) -> bool,
    /// Why the processing location is refused as a Project's parent: the
    /// registered location it overlaps (by name), a system folder or a
    /// folder that can't be written (PREP-FR-22).
    parent_guard: fn(&NativePath, Option<&str>) -> Option<crate::ProjectFolderRefusal>,
}

impl Os {
    const SYSTEM: Self = Self {
        #[cfg(not(feature = "test-pacing"))]
        rename: transfer::rename_noreplace,
        #[cfg(feature = "test-pacing")]
        rename: pacing::rename,
        poll: RELEASE_POLL,
        symlinks: files::probe_symlinks,
        clones: files::probe_clone,
        parent_guard: crate::project_folder::here,
    };
}

/// A test's stand-in for a tool holding a file in a folder (PREP-FR-18), so
/// a test outside this crate (the shell's IPC tests) holds a real Apply
/// where a tool would: waiting before it moves the old View aside, until the
/// test cancels it or lets the folder go.
///
/// Keyed by folder, because tests share one process: a hold affects only the
/// Apply that moves that folder.
///
/// The whole module is behind the `test-pacing` feature, which is off by
/// default and reachable only through a `[dev-dependencies]` edge, so no
/// release binary contains a way to stall a real Apply.
#[cfg(feature = "test-pacing")]
pub mod pacing {
    use std::collections::BTreeSet;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use crate::custody::transfer;

    static HELD: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

    /// Recovers from poisoning: a test panicking while it holds a folder must
    /// still leave the registry usable, and a panicking `Drop` would abort.
    fn held() -> MutexGuard<'static, BTreeSet<PathBuf>> {
        HELD.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A held folder; dropping it lets go, as a tool releasing its file.
    pub struct HeldFolder(PathBuf);

    impl HeldFolder {
        /// Hold `folder`: moving it reports a busy resource, as a tool
        /// holding a file in it does, until the returned value drops.
        ///
        /// # Panics
        /// If `folder` is already held.
        #[must_use]
        pub fn hold(folder: &Path) -> Self {
            assert!(held().insert(folder.to_path_buf()), "{} is already held", folder.display());
            Self(folder.to_path_buf())
        }
    }

    impl Drop for HeldFolder {
        fn drop(&mut self) {
            held().remove(&self.0);
        }
    }

    /// The host rename, unless a test holds `from`.
    pub(super) fn rename(from: &Path, to: &Path) -> io::Result<()> {
        if held().contains(from) {
            return Err(io::Error::from(io::ErrorKind::ResourceBusy));
        }
        transfer::rename_noreplace(from, to)
    }
}

/// Recover unsettled Applies when the library opens; one that can't finish
/// stays reserved and is retried at the next start.
pub(crate) async fn reconcile(library: &Library) {
    if let Ok(journals) = library.catalog().unsettled_applies().await {
        for journal in journals {
            let _ = library.recover(journal, Os::SYSTEM).await;
        }
    }
}

/// Whether `phase` comes before `other` in an Apply's journal.
const fn before(phase: ApplyPhase, other: ApplyPhase) -> bool {
    phase.rank() < other.rank()
}

/// The Apply refusal: `SymlinksUnavailable` when Windows Developer Mode is off
/// (PREP-FR-15, PREP-AC-08), else `LinksUnsupported` scoped to a
/// processing location that holds no links (PREP-AC-03), else
/// `CorrectionUndeliverable` for the first held frame whose correction no
/// patched copy can carry (PREP-FR-03), else `SessionNotReady` naming the
/// first held session that isn't Ready (FR-034; D-W100, D-W140), else
/// `InvalidInput`, naming every blocker.
fn refusal(blockers: &[ApplyBlocker]) -> LibraryError {
    let message = blockers.iter().map(ApplyBlocker::describe).collect::<Vec<_>>().join("; ");
    if blockers.contains(&ApplyBlocker::SymlinksUnavailable) {
        return LibraryError::SymlinksUnavailable(message);
    }
    for blocker in blockers {
        if let ApplyBlocker::LinksUnsupported { path } = blocker {
            return LibraryError::Context {
                error: Box::new(LibraryError::LinksUnsupported(message)),
                scope: Some(path.clone()),
                identity: None,
            };
        }
    }
    for blocker in blockers {
        if let ApplyBlocker::CorrectionUndeliverable { session_id, path, field, refusal } = blocker
        {
            return LibraryError::CorrectionUndeliverable {
                identity: *session_id,
                path: Some(path.clone()),
                field: field.clone(),
                refusal: *refusal,
            };
        }
    }
    for blocker in blockers {
        if let ApplyBlocker::SessionNotReady { session_id, .. } = blocker {
            return LibraryError::SessionNotReady(message).concerning(*session_id);
        }
    }
    LibraryError::InvalidInput(message)
}

fn project_folder(inputs: &ApplyInputs) -> Result<PathBuf, LibraryError> {
    let parent = inputs
        .parent
        .as_ref()
        .ok_or_else(|| LibraryError::InvalidInput("no processing location is chosen".into()))?;
    layout::project_folder(&parent.to_path_buf()?, &inputs.name)
}

// ── The sheet ────────────────────────────────────────────────────────────────

// ── One Apply ────────────────────────────────────────────────────────────────

/// How recovery found the folders of an interrupted Apply.
enum Recovered {
    /// The verified new View is `View/`, or was just renamed there.
    Installed,
    /// The new View was never installed; the old View is in place: the
    /// Apply ends [`ApplyStop::Interrupted`].
    NotInstalled,
    /// Neither could be proven; nothing was touched.
    Stuck(String),
    /// Only installing the build would settle it, and the Project has no
    /// subject or no rig (J20 S9); nothing was touched.
    Refused,
}

/// Put the folders of an interrupted Apply back in a state its journal can
/// settle: an Apply that recorded `NewInstalled`, or whose `View/` already is
/// the verified build, finishes; one that moved the old View aside without
/// installing the new one moves it back. Without `may_install`, the one
/// forward step, renaming the build into `View/` once the journal recorded
/// `NewInstalled`, is not taken and nothing moves: past that phase the old
/// View can't come back, so the next start tries again.
fn recover_folders(
    root: &Path,
    expected: &ExpectedTree,
    phase: ApplyPhase,
    rename: Rename,
    may_install: bool,
) -> Recovered {
    let view = root.join(VIEW_FOLDER);
    let building = root.join(VIEW_BUILDING_FOLDER);
    let previous = root.join(VIEW_PREVIOUS_FOLDER);
    let is = |path: &Path, identity: Option<&FileIdentity>| {
        identity.is_some_and(|identity| {
            observe_folder_identity(path).is_ok_and(|observed| same_identity(&observed, identity))
        })
    };
    if before(phase, ApplyPhase::BuildVerified) {
        return Recovered::NotInstalled;
    }
    if is(&view, expected.building.as_ref()) {
        return Recovered::Installed;
    }
    if !before(phase, ApplyPhase::NewInstalled) {
        if fs::symlink_metadata(&view).is_err() && is(&building, expected.building.as_ref()) {
            if !may_install {
                return Recovered::Refused;
            }
            return match rename(&building, &view) {
                Ok(()) => Recovered::Installed,
                Err(error) => {
                    Recovered::Stuck(format!("installing {} failed: {error}", building.display()))
                }
            };
        }
        return Recovered::Stuck(format!("{} is not the View this Apply built", view.display()));
    }
    if fs::symlink_metadata(&view).is_err() && is(&previous, expected.view.as_ref()) {
        return match rename(&previous, &view) {
            Ok(()) => Recovered::NotInstalled,
            Err(error) => Recovered::Stuck(format!("restoring {} failed: {error}", view.display())),
        };
    }
    Recovered::NotInstalled
}

/// What an installed View delivers: its isolated patched copies
/// (PREP-FR-03), "N corrected values written to patched copies", and its
/// footprint as the build placed it (PREP-FR-04).
#[derive(Clone, Debug, Default)]
struct Delivered {
    /// One per held session, field and distinct value (J23 S10).
    corrected_values: u64,
    corrected: Vec<CorrectedValue>,
    patched_copies: u64,
    footprint: ViewFootprint,
}

impl Delivered {
    fn of(manifest: &ViewManifest) -> Self {
        let patched: Vec<&ManifestEntry> =
            manifest.entries.iter().filter(|entry| !entry.header_patch.is_empty()).collect();
        let corrected = corrected_values(
            &manifest.basis,
            patched.iter().map(|entry| (entry.source, entry.header_patch.as_slice())),
        );
        let count = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        Self {
            corrected_values: count(corrected.len()),
            corrected,
            patched_copies: count(patched.len()),
            footprint: manifest_footprint(manifest),
        }
    }
}

/// Free bytes at the processing location, and whether the read failed.
/// No location chosen is `(None, false)`; a chosen location whose volume
/// can't be read is `(None, true)`, so the sheet never treats it as room.
fn free_space(
    folder: Option<&Path>,
    read: impl FnOnce(&Path) -> std::io::Result<u64>,
) -> (Option<u64>, bool) {
    match folder.map(read) {
        None => (None, false),
        Some(Ok(bytes)) => (Some(bytes), false),
        Some(Err(_)) => (None, true),
    }
}

/// An installed View's footprint as its build placed it (PREP-FR-04).
fn manifest_footprint(manifest: &ViewManifest) -> ViewFootprint {
    ViewFootprint::of(
        manifest.entries.iter().map(|entry| (entry.placement, entry.source_fingerprint.size_bytes)),
    )
}

/// Each corrected value the patched copies of `entries` carry (PREP-FR-03,
/// J23 S10), one per held session, field and distinct header and corrected
/// value, in night, session and field order: two frames of one session
/// corrected to different values list both. The sheet lists them from the
/// plan before Apply and the report from the installed manifest, both
/// through here, so the two never disagree.
fn corrected_values<'a>(
    basis: &crate::ProjectBasis,
    entries: impl IntoIterator<Item = (EntrySource, &'a [CorrectedField])>,
) -> Vec<CorrectedValue> {
    let session_of: BTreeMap<Uuid, (Uuid, Option<time::Date>)> = basis
        .groups
        .iter()
        .flat_map(|group| &group.sessions)
        .flat_map(|session| {
            session
                .captures
                .iter()
                .map(|capture| (capture.capture_key, (session.session_id, session.night)))
        })
        .collect();
    let mut values = BTreeSet::new();
    for (source, changes) in entries {
        let session = match source {
            EntrySource::Light { capture_key, .. } => session_of.get(&capture_key).copied(),
            _ => None,
        };
        let (session_id, night) = (session.map(|s| s.0), session.and_then(|s| s.1));
        for (field, header, corrected) in listed(changes) {
            values.insert((night, session_id, field, header, corrected));
        }
    }
    values
        .into_iter()
        .map(|(night, session_id, field, header, corrected)| CorrectedValue {
            session_id,
            night,
            field,
            header,
            corrected,
        })
        .collect()
}

/// The capture fields one rig choice at intake sets (J19 S10).
const RIG_FIELDS: [&str; 3] = ["telescope", "camera", "focalLengthMm"];

/// One frame's patch as the sheet lists it, as (field, header, corrected):
/// its rig fields as one `equipment` value, the telescope's, else the
/// camera's, else the focal length's (J23 S10); every other field as is.
/// The patch itself still writes each rig field.
fn listed(changes: &[CorrectedField]) -> Vec<(String, Option<String>, Option<String>)> {
    let rig = RIG_FIELDS
        .iter()
        .find_map(|field| changes.iter().find(|change| change.field == *field))
        .map(|change| ("equipment".to_owned(), change.header.clone(), change.catalog.clone()));
    changes
        .iter()
        .filter(|change| !RIG_FIELDS.contains(&change.field.as_str()))
        .map(|change| (change.field.clone(), change.header.clone(), change.catalog.clone()))
        .chain(rig)
        .collect()
}

/// An Apply whose reservation committed, claimed by this process, with
/// what its run builds.
struct Started {
    claim: Claim,
    /// When the reservation committed (RFC 3339, UTC).
    reserved_at: String,
    journal: ApplyJournal,
    project: PathBuf,
    inputs: Arc<ApplyInputs>,
    plan: Plan,
    ticked: BTreeSet<PathBuf>,
    kept_missing: Vec<NativePath>,
}

/// The catalog state one Apply builds against, read right after its
/// reservation, which the swap reads again (plan §3): any desired-state
/// edit moves the Project revision, and any global change the basis
/// carries (a review, a calibration pin, a correction) moves the digest.
struct Reserved {
    desired_revision: Revision,
    /// The basis digest with the entry names the reservation added.
    basis_digest: String,
    /// The manifest generation the new View replaces.
    applied_generation: Option<Revision>,
}

impl Reserved {
    /// `after`, read once the reservation committed, when it is still the
    /// state `before` planned from. Reserving adds only entry names, which
    /// move the digest, so the parts an edit moves are compared instead: a
    /// different revision, basis, correction, readiness or installed View
    /// means an edit landed between the two reads. Readiness is compared on
    /// its own: a held session that stops being Ready leaves the basis as it
    /// was (FR-034; D-W100).
    fn of(before: &ApplyInputs, after: &ApplyInputs) -> Option<Self> {
        let unmoved = after.desired_revision == before.desired_revision
            && after.basis == before.basis
            && after.corrected == before.corrected
            && after.not_ready == before.not_ready
            && applied_generation(after) == applied_generation(before);
        unmoved.then(|| Self {
            desired_revision: after.desired_revision,
            basis_digest: after.basis_digest.clone(),
            applied_generation: applied_generation(after),
        })
    }

    /// Whether `now` is still the reserved state, with the Project still
    /// held by this Apply's operation.
    fn holds(&self, now: &ApplyInputs, operation_id: Uuid) -> bool {
        now.desired_revision == self.desired_revision
            && now.basis_digest == self.basis_digest
            && applied_generation(now) == self.applied_generation
            && now.running.as_ref().is_some_and(|running| running.id == operation_id)
    }
}

fn applied_generation(inputs: &ApplyInputs) -> Option<Revision> {
    inputs.installed.as_ref().map(|manifest| manifest.generation)
}

/// Make `Processing/<Tool>/` and `Output/` where they are missing
/// (PREP-FR-06, PREP-FR-07). Never replaces or enters what is in the way.
///
/// # Errors
/// `ProjectFolderOccupied` when a link or a file is in the way; the I/O error
/// when a folder cannot be made.
pub(crate) fn make_tool_folders(project: &Path, tool: &str) -> Result<(), LibraryError> {
    if let Some(path) = layout_occupied(project, tool) {
        return Err(refusal(&[ApplyBlocker::ProjectFolderOccupied {
            path: NativePath::from_path(&path),
        }]));
    }
    for folder in tool_layout(tool) {
        let path = project.join(folder);
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(LibraryError::from_io(&path, &error)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
