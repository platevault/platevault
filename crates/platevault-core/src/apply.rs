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

pub(crate) mod files;
mod plan;
pub(crate) mod siril;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use persistence_library::{ApplyInputs, ApplyRecord, ApplyReservation, KeptMove};
use uuid::Uuid;

use self::files::{Aside, Attempt, Ours, PlannedPatch, Rename};
use self::plan::{Plan, PlanEntry, PlanInput};
use crate::custody::trash::{self, OsTrash, Retirement};
use crate::custody::{observe_entry, observe_source, same_identity, transfer};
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
    ItemReason, LibraryError, ManifestEntry, NativePath, PinHealth, PreviousItem,
    PreviousItemReview, Profile, ProfileKind, ProjectRoot, ReasonCode, Revision, SymlinkCapability,
    ViewFootprint, ViewManifest, ViewMode, ViewPlanEntry,
};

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
    Running(Arc<AtomicBool>),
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

/// This process's claim on one Apply, from the commit of its reservation
/// until its run returns: while held, the Apply reads Running and Cancel
/// reaches it.
struct Claim {
    operation_id: Uuid,
    cancel: Arc<AtomicBool>,
}

impl Claim {
    fn take(operation_id: Uuid) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        ran().insert(operation_id, Ran::Running(Arc::clone(&cancel)));
        Self { operation_id, cancel }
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

    /// The host rename, unless a test holds `from`; first, a test's rename
    /// hook for the folder holding `from` ([`on_rename`]).
    pub(super) fn rename(from: &Path, to: &Path) -> io::Result<()> {
        #[cfg(unix)]
        hooks::renaming(from, to);
        if held().contains(from) {
            return Err(io::Error::from(io::ErrorKind::ResourceBusy));
        }
        transfer::rename_noreplace(from, to)
    }

    pub use super::files::Removal;
    #[cfg(unix)]
    pub(super) use hooks::removing;
    #[cfg(unix)]
    pub use hooks::{on_removal, on_rename, Hooked};

    /// A test's hooks into one Apply's renames and removals, keyed by the
    /// Project folder's device and inode, so they reach it whatever path
    /// names it: its own, or the pin's anchor.
    #[cfg(unix)]
    mod hooks {
        use std::os::unix::fs::MetadataExt as _;
        use std::path::Path;
        use std::sync::{Mutex, MutexGuard, PoisonError};

        use super::Removal;

        type Key = (u64, u64);
        type RemovalHook = Box<dyn FnMut(Removal, &Path) + Send>;
        type RenameHook = Box<dyn FnMut(&Path, &Path) + Send>;

        static REMOVALS: Mutex<Vec<(Key, RemovalHook)>> = Mutex::new(Vec::new());
        static RENAMES: Mutex<Vec<(Key, RenameHook)>> = Mutex::new(Vec::new());

        fn lock<T>(hooks: &'static Mutex<T>) -> MutexGuard<'static, T> {
            hooks.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn key(folder: &Path) -> Option<Key> {
            std::fs::metadata(folder).ok().map(|meta| (meta.dev(), meta.ino()))
        }

        /// A registered hook; dropping it removes it.
        pub struct Hooked(Key);

        impl Drop for Hooked {
            fn drop(&mut self) {
                lock(&REMOVALS).retain(|(key, _)| *key != self.0);
                lock(&RENAMES).retain(|(key, _)| *key != self.0);
            }
        }

        /// Call `hook` at each step of each removal Apply makes in the
        /// Project folder `project`, with the entry's path relative to it.
        ///
        /// # Panics
        /// If `project` can't be read.
        #[must_use]
        pub fn on_removal(
            project: &Path,
            hook: impl FnMut(Removal, &Path) + Send + 'static,
        ) -> Hooked {
            let key = key(project).expect("the Project folder is readable");
            lock(&REMOVALS).push((key, Box::new(hook)));
            Hooked(key)
        }

        /// Call `hook` right before each View folder rename Apply makes in
        /// the Project folder `project`, with the two names.
        ///
        /// # Panics
        /// If `project` can't be read.
        #[must_use]
        pub fn on_rename(
            project: &Path,
            hook: impl FnMut(&Path, &Path) + Send + 'static,
        ) -> Hooked {
            let key = key(project).expect("the Project folder is readable");
            lock(&RENAMES).push((key, Box::new(hook)));
            Hooked(key)
        }

        pub(in crate::apply) fn removing(project: &Path, step: Removal, relative: &Path) {
            let Some(at) = key(project) else { return };
            for (key, hook) in lock(&REMOVALS).iter_mut() {
                if *key == at {
                    hook(step, relative);
                }
            }
        }

        pub(super) fn renaming(from: &Path, to: &Path) {
            let Some(at) = from.parent().and_then(key) else { return };
            let (Some(from), Some(to)) = (from.file_name(), to.file_name()) else { return };
            for (key, hook) in lock(&RENAMES).iter_mut() {
                if *key == at {
                    hook(Path::new(from), Path::new(to));
                }
            }
        }
    }
}

/// The hook each removal through the pin calls at each step: a test's
/// ([`pacing::on_removal`]) for the Project folder `project` names, else
/// none.
fn removal_hook(project: &Path) -> impl FnMut(files::Removal, &Path) + '_ {
    move |step, relative| {
        #[cfg(all(unix, feature = "test-pacing"))]
        pacing::removing(project, step, relative);
        #[cfg(not(all(unix, feature = "test-pacing")))]
        let _ = (project, step, relative);
    }
}

impl Library {
    /// Whether `folder` can hold the symlinks of a Symlinks View: on Windows,
    /// whether Developer Mode is on; elsewhere, whether its filesystem holds
    /// links (PREP-FR-15). Setup, Settings and the Apply sheet check it.
    ///
    /// # Errors
    /// `NotFound`, `AccessDenied` or `SourceUnavailable`, scoped to
    /// `folder`, when it can't hold a file at all.
    pub async fn check_symlinks(
        &self,
        folder: NativePath,
    ) -> Result<SymlinkCapability, LibraryError> {
        let path = folder.to_path_buf()?;
        blocking(move || {
            (Os::SYSTEM.symlinks)(&path).map_err(|error| LibraryError::from_io(&path, &error))
        })
        .await
    }

    /// The Apply sheet's backend part (VSEL-FR-14): the new View as a folder
    /// tree, every reason Apply can't run, the files `PlateVault` didn't
    /// place, the copies a tool changed, and what `View (previous)/` holds,
    /// with the footprint of the new View: which copies become clones.
    /// Reads originals' fingerprints, and only the primary header of a
    /// corrected FITS original, never their other bytes; writes nothing but
    /// the hidden symlink and clone probes it removes.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `InvalidInput` when it has no
    /// subject or no rig (J20 S9), before any file is probed; catalog errors.
    pub async fn apply_preview(&self, project_id: Uuid) -> Result<ApplyPreview, LibraryError> {
        let inputs = self.catalog().apply_inputs(project_id).await?;
        require_subjects_and_rigs(inputs.subjects, inputs.rigs)?;
        blocking(move || Ok(preview(&inputs, Os::SYSTEM))).await
    }

    /// Apply the reviewed sheet in the caller's task, to its settlement:
    /// rebuild the View from the originals, swap it in and retire the old
    /// one (PREP-FR-06/09). [`Self::start_apply`] runs the same Apply in
    /// the background instead.
    ///
    /// # Errors
    /// `Conflict` when the Project or the Library moved since the sheet;
    /// `InputWriteRisk` when the Project's profile isn't evidenced read-only,
    /// `SymlinksUnavailable` when Windows Developer Mode is off and
    /// `LinksUnsupported` when the processing location holds no links, for
    /// a Symlinks View;
    /// `CorrectionUndeliverable` naming a held frame whose recorded
    /// correction no patched copy can carry; `InvalidInput` when the Project
    /// has no subject or no rig (J20 S9), and naming every other blocker;
    /// `IdentityConflict` when
    /// both the install and restoring the old View failed (the next start
    /// recovers); catalog errors. A build that fails or is canceled reports
    /// that outcome instead.
    pub async fn apply(
        &self,
        request: &ApplyRequest,
        control: &dyn ApplyControl,
    ) -> Result<ApplyReport, LibraryError> {
        self.apply_with(request, control, Os::SYSTEM).await
    }

    /// Start the reviewed Apply (PREP-FR-09): return as soon as its
    /// reservation committed, Running with its operation id, while it runs
    /// on in the background to its settlement, which [`Self::apply_status`]
    /// reads and [`Self::cancel_apply`] can ask for early.
    ///
    /// # Errors
    /// As [`Self::apply`], for whatever refuses it before it reserves the
    /// Project; once reserved it returns Running. A run that breaks off
    /// unsettled reads Stopped with its error, keeping the Project reserved
    /// for the next start to settle.
    pub async fn start_apply(
        self: &Arc<Self>,
        request: &ApplyRequest,
        control: Arc<dyn ApplyControl>,
    ) -> Result<ApplyStatus, LibraryError> {
        let mut started = self.reserve(request, control.as_ref(), Os::SYSTEM).await?;
        // Read from the reservation, never the catalog: once the run is
        // spawned, nothing may turn the start into an error.
        let status = ApplyStatus::Running {
            progress: ApplyProgress {
                operation_id: started.journal.operation_id,
                project_id: started.journal.project_id,
                phase: started.journal.phase,
                started_at: std::mem::take(&mut started.reserved_at),
                waiting: None,
            },
            cancel_requested: false,
        };
        let operation_id = started.journal.operation_id;
        let library = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(error) = library.run(started, control.as_ref(), Os::SYSTEM).await {
                tracing::error!(
                    %operation_id,
                    %error,
                    "Apply broke off unsettled; the next start settles it"
                );
            }
        });
        Ok(status)
    }

    /// The durable state of Apply `operation_id` (PREP-FR-09/18): Running
    /// while this process runs it, with where its journal stands and its
    /// wait for a tool; Stopped when it is unsettled with nothing running
    /// it, with the error its run broke off with in this process; Settled
    /// with the report it settled with.
    ///
    /// # Errors
    /// `NotFound` for an unknown Apply; catalog errors.
    pub async fn apply_status(&self, operation_id: Uuid) -> Result<ApplyStatus, LibraryError> {
        // Read before the journal: a claim is released only once its run
        // returned, so a claim seen here with an unsettled journal read
        // after it means the run is still going.
        let here = ran().get(&operation_id).map(|ran| match ran {
            Ran::Running(cancel) => Ok(cancel.load(Ordering::Acquire)),
            Ran::BrokeOff(error) => Err(error.clone()),
        });
        Ok(match self.catalog().apply_record(operation_id).await? {
            ApplyRecord::Settled(report) => ApplyStatus::Settled { report },
            ApplyRecord::Unsettled(progress) => match here {
                Some(Ok(cancel_requested)) => ApplyStatus::Running { progress, cancel_requested },
                Some(Err(error)) => ApplyStatus::Stopped { progress, error: Some(error) },
                None => ApplyStatus::Stopped { progress, error: None },
            },
        })
    }

    /// Ask the Apply `operation_id` this process runs to stop where it is
    /// safe (PREP-FR-09/18): it keeps the old View, or finishes once the new
    /// View is being installed. Returns its status, never an outcome of its
    /// own: Running with Cancel requested until it stopped, then Settled
    /// with the report that says how it ended. An Apply that settled or
    /// that nothing runs is left as it is.
    ///
    /// # Errors
    /// `NotFound` for an unknown Apply; catalog errors.
    pub async fn cancel_apply(&self, operation_id: Uuid) -> Result<ApplyStatus, LibraryError> {
        if let Some(Ran::Running(cancel)) = ran().get(&operation_id) {
            cancel.store(true, Ordering::Release);
        }
        self.apply_status(operation_id).await
    }

    /// Finish or roll back every Apply an earlier run of `PlateVault` left
    /// unsettled, by its journal and the folder identities it recorded.
    ///
    /// # Errors
    /// Catalog errors; the first recovery that couldn't finish, among them
    /// `InvalidInput` for one only installing its build would settle while the
    /// Project has no subject or no rig (J20 S9).
    pub async fn recover_applies(&self) -> Result<Vec<ApplyReport>, LibraryError> {
        let mut reports = Vec::new();
        for journal in self.catalog().unsettled_applies().await? {
            reports.push(self.recover(journal, Os::SYSTEM).await?);
        }
        Ok(reports)
    }

    /// Review one file `View (previous)/` still holds (D-W110): keep it
    /// where it is (never asked again), move it into `View/` at the same
    /// place, or move it to the OS Trash. A file that changed since it was
    /// recorded is refused.
    ///
    /// # Errors
    /// `NotFound` for an unknown leftover; `InvalidInput` for a review it
    /// can't take, a destination `View/` already holds, or a file that
    /// changed; `IdentityConflict` when the OS Trash can't take it.
    pub async fn review_view_leftover(
        &self,
        project_id: Uuid,
        path: NativePath,
        review: PreviousItemReview,
        os_trash: &dyn OsTrash,
    ) -> Result<(), LibraryError> {
        let inputs = self.catalog().apply_inputs(project_id).await?;
        let mut item = inputs
            .leftovers
            .iter()
            .find(|item| item.path == path)
            .cloned()
            .ok_or_else(|| LibraryError::NotFound(format!("leftover {}", path.display())))?;
        if !item.review.can_become(review) {
            return Err(LibraryError::InvalidInput(format!(
                "{} was already reviewed ({:?})",
                path.display(),
                item.review
            )));
        }
        let project = project_folder(&inputs)?;
        let (at, moved) = (project.clone(), item.clone());
        let ended = review == PreviousItemReview::Moved
            && blocking(move || Ok(leftover_moved(&at, &moved))).await?;
        if !ended {
            // A move an interruption ended may have left the file moved
            // aside: each review acts on it back at its name, never on a
            // hidden file, and the leftover's record takes the file put
            // back, which may be a copy with an identity of its own.
            let (at, moved) = (project.clone(), item.clone());
            if let Some(evidence) = blocking(move || put_back_leftover(&at, &moved)).await? {
                self.catalog().record_previous_item_evidence(project_id, &path, &evidence).await?;
                item.evidence = evidence;
            }
            match review {
                PreviousItemReview::Pending | PreviousItemReview::Kept => {}
                PreviousItemReview::Moved => {
                    let (project, item) = (project.clone(), item.clone());
                    blocking(move || move_leftover(&project, &item)).await?;
                }
                PreviousItemReview::Trashed => {
                    match trash::retire(os_trash, &item.evidence, &[], || Ok(())) {
                        Retirement::Moved => {}
                        Retirement::Unsupported(reason)
                        | Retirement::Blocked(reason)
                        | Retirement::Uncertain(reason) => {
                            return Err(LibraryError::IdentityConflict(reason.detail));
                        }
                    }
                }
            }
        }
        self.catalog().review_previous_item(project_id, &path, review).await?;
        if matches!(review, PreviousItemReview::Moved | PreviousItemReview::Trashed) {
            let previous = project.join(VIEW_PREVIOUS_FOLDER);
            let gone = blocking(move || {
                if files::holds_nothing(&previous) {
                    files::remove_empty_folders(&previous);
                }
                Ok(fs::symlink_metadata(&previous).is_err())
            })
            .await?;
            if gone {
                self.catalog().retire_previous_view(project_id).await?;
            }
        }
        Ok(())
    }

    async fn apply_with(
        &self,
        request: &ApplyRequest,
        control: &dyn ApplyControl,
        os: Os,
    ) -> Result<ApplyReport, LibraryError> {
        let started = self.reserve(request, control, os).await?;
        self.run(started, control, os).await
    }

    /// Check the reviewed sheet and reserve the Project for its Apply,
    /// claimed by this process from the moment the reservation commits.
    async fn reserve(
        &self,
        request: &ApplyRequest,
        control: &dyn ApplyControl,
        os: Os,
    ) -> Result<Started, LibraryError> {
        // An Open that verified the View starts its process first.
        let _open = crate::handoff::view_swap_guard(request.project_id).await;
        let inputs = self.catalog().apply_inputs(request.project_id).await?;
        // Before the revision check: a sheet whose criteria were cleared
        // since is refused for what it lacks, not as stale.
        require_subjects_and_rigs(inputs.subjects, inputs.rigs)?;
        if inputs.desired_revision != request.desired_revision
            || inputs.basis_digest != request.basis_digest
        {
            return Err(LibraryError::Conflict {
                id: request.project_id,
                current: inputs.desired_revision,
                successors: Vec::new(),
            });
        }
        let inputs = Arc::new(inputs);
        let shared = Arc::clone(&inputs);
        let checked = blocking(move || Ok(check(&shared, os))).await?;
        if !checked.blockers.is_empty() {
            return Err(match checked.unproven_root {
                Some(folder) => unproven_refusal(&folder, &checked.blockers),
                None => refusal(&checked.blockers),
            });
        }
        let (Some(project), Some(plan)) = (checked.project, checked.plan) else {
            return Err(LibraryError::InvalidInput("nothing to apply".into()));
        };
        let previous_gone = checked.previous_gone;
        let kept_missing = checked.kept_missing;
        let root = checked.root.unwrap_or(ProjectRoot::Unrelated);
        let root_identity = checked.root_identity;
        let folder = project.clone();
        let (expected, pin) =
            blocking(move || prepare_tree(&folder, previous_gone, root, root_identity.as_ref()))
                .await?;
        let reserved = self
            .catalog()
            .reserve_apply(&ApplyReservation {
                project_id: request.project_id,
                desired_revision: request.desired_revision,
                basis_digest: &request.basis_digest,
                names: &plan.names,
                expected: &expected,
                previous_gone,
            })
            .await?;
        let claim = Claim::take(reserved.operation_id);
        control.reserved(reserved.operation_id);
        let journal = ApplyJournal {
            operation_id: reserved.operation_id,
            project_id: request.project_id,
            generation: reserved.generation,
            phase: ApplyPhase::Reserved,
            settled_from: None,
            outcome: None,
            expected,
            stop: None,
        };
        let ticked: BTreeSet<PathBuf> =
            request.ticked.iter().filter_map(|path| path.relative_path().ok()).collect();
        Ok(Started {
            claim,
            reserved_at: reserved.reserved_at,
            journal,
            pin: Arc::new(pin),
            inputs,
            plan,
            ticked,
            kept_missing,
        })
    }

    /// Build, verify, swap and settle a reserved Apply; its claim ends as
    /// this returns, with the error it broke off with, if any.
    async fn run(
        &self,
        started: Started,
        control: &dyn ApplyControl,
        os: Os,
    ) -> Result<ApplyReport, LibraryError> {
        let Started { claim, journal, pin, inputs, plan, ticked, kept_missing, .. } = started;
        let control = Claimed { control, cancel: &claim.cancel };
        let project_id = journal.project_id;
        let named = journal.expected.root.to_path_buf()?;
        let mut run = Run {
            library: self,
            control: &control,
            os,
            journal,
            project: pin.path().to_path_buf(),
            pin: Some(pin),
            named,
            inputs,
            snapshots: Arc::new(BTreeMap::new()),
            patches: Arc::new(BTreeMap::new()),
            built: Vec::new(),
            failures: Vec::new(),
            building_made: false,
            kept_missing,
        };
        let ended = async {
            // What the reservation left, which the swap reads again (plan §3).
            let after = self.catalog().apply_inputs(project_id).await?;
            let Some(reserved) = Reserved::of(&run.inputs, &after) else {
                return run.end(ApplyStop::CatalogMoved).await;
            };
            run.build(plan, &ticked, &reserved).await
        }
        .await;
        if let Err(error) = &ended {
            claim.broke_off(error.response(Some(project_id), None));
        }
        ended
    }

    /// Recover one unsettled Apply after a restart.
    async fn recover(&self, journal: ApplyJournal, os: Os) -> Result<ApplyReport, LibraryError> {
        let inputs = Arc::new(self.catalog().apply_inputs(journal.project_id).await?);
        // J20 S9: a Project with no subject or no rig may not have a View
        // installed now; restoring the old one and settling stay possible.
        let refused = require_subjects_and_rigs(inputs.subjects, inputs.rigs).err();
        let may_install = refused.is_none();
        let named = journal.expected.root.to_path_buf()?;
        // Recovery re-pins the Project folder by its recorded ID; it writes
        // only through that pin. Before the build nothing is written, so a
        // folder that can't be pinned (replaced, or a drive with no stable
        // folder IDs) only settles the journal (`3zacf-write-states.md` 15).
        let (identity, at) = (journal.expected.root_identity.clone(), named.clone());
        let pin = blocking(move || Ok(files::Pin::prove(&at, &identity).map(Arc::new))).await?;
        if pin.is_none() && !before(journal.phase, ApplyPhase::BuildVerified) {
            return Err(LibraryError::IdentityConflict(format!(
                "{} can't be proven the Project folder this Apply was writing in; nothing is \
                 changed there, and PlateVault tries again at the next start",
                named.display()
            )));
        }
        let root = pin.as_ref().map_or_else(|| named.clone(), |pin| pin.path().to_path_buf());
        let expected = journal.expected.clone();
        let phase = journal.phase;
        let installed =
            blocking(move || Ok(recover_folders(&root, &expected, phase, os.rename, may_install)))
                .await?;
        let project = pin.as_ref().map_or_else(|| named.clone(), |pin| pin.path().to_path_buf());
        let mut run = Run {
            library: self,
            control: &Unattended,
            os,
            journal,
            project,
            pin,
            named,
            inputs,
            snapshots: Arc::new(BTreeMap::new()),
            patches: Arc::new(BTreeMap::new()),
            built: Vec::new(),
            failures: Vec::new(),
            building_made: false,
            kept_missing: Vec::new(),
        };
        match installed {
            Recovered::Installed => {
                run.settle_kept_claims().await?;
                if before(run.journal.phase, ApplyPhase::NewInstalled) {
                    run.advance(ApplyPhase::NewInstalled, None).await?;
                }
                run.finish_installed().await
            }
            Recovered::NotInstalled => {
                run.settle_kept_claims().await?;
                run.end(ApplyStop::Interrupted).await
            }
            Recovered::Stuck(detail) => Err(LibraryError::IdentityConflict(detail)),
            Recovered::Refused => Err(refused
                .unwrap_or_else(|| LibraryError::InvalidInput("the Project can't Apply".into()))),
        }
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

/// The Apply refusal: `InputWriteRisk` concerning a profile not evidenced
/// read-only (PREP-AC-11), first because no setting of this machine lifts
/// it, else `SymlinksUnavailable` when Windows Developer Mode is off
/// (PREP-FR-15, PREP-AC-08), else `LinksUnsupported` scoped to a
/// processing location that holds no links (PREP-AC-03), else
/// `CorrectionUndeliverable` for the first held frame whose correction no
/// patched copy can carry (PREP-FR-03), else `SessionNotReady` naming the
/// first held session that isn't Ready (FR-034; D-W100, D-W140), else
/// `InvalidInput`, naming every blocker.
fn refusal(blockers: &[ApplyBlocker]) -> LibraryError {
    let message = blockers.iter().map(ApplyBlocker::describe).collect::<Vec<_>>().join("; ");
    for blocker in blockers {
        if let ApplyBlocker::InputWriteRisk { profile_id, .. } = blocker {
            return LibraryError::InputWriteRisk(message).concerning(*profile_id);
        }
    }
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

/// What the preflight found.
struct Checked {
    blockers: Vec<ApplyBlocker>,
    plan: Option<Plan>,
    project: Option<PathBuf>,
    /// What `project` is to the Project (PREP-FR-06).
    root: Option<ProjectRoot>,
    /// The folder ID that proved `project` the Project's own.
    root_identity: Option<FileIdentity>,
    /// `project`, when it is the Project's recorded folder by path but on a
    /// drive whose folders have no stable ID (FAT, `exFAT`), so it is
    /// unrelated because it can't be proven the Project's own.
    unproven_root: Option<PathBuf>,
    /// `View (previous)/` is absent or holds nothing.
    previous_gone: bool,
    /// The kept files of `View (previous)/` gone from disk (D-W137).
    kept_missing: Vec<NativePath>,
    /// The current View's files `PlateVault` didn't place (VSEL-FR-20).
    foreign: Vec<(PathBuf, EntryEvidence)>,
}

fn preview(inputs: &ApplyInputs, os: Os) -> ApplyPreview {
    let checked = check(inputs, os);
    let mut clones = Clones {
        folder: checked.project.as_deref().and_then(Path::parent),
        probe: os.clones,
        volumes: BTreeMap::new(),
    };
    let free = free_space(clones.folder, |folder| fs4::available_space(folder));
    let entries: Vec<ViewPlanEntry> = checked
        .plan
        .iter()
        .flat_map(|plan| &plan.entries)
        .map(|entry| ViewPlanEntry {
            path: NativePath::from_path(&entry.path),
            source: entry.source,
            placement: clones.placement(entry, &inputs.sources),
            size_bytes: entry.basis.size_bytes,
        })
        .collect();
    let footprint =
        ViewFootprint::of(entries.iter().map(|entry| (entry.placement, entry.size_bytes)));
    let changed_copies = match (&checked.project, &inputs.installed) {
        (Some(project), Some(installed)) => changed_copies(&project.join(VIEW_FOLDER), installed),
        _ => Vec::new(),
    };
    let foreign = checked
        .foreign
        .into_iter()
        .map(|(path, evidence)| ForeignFile { path: NativePath::from_path(&path), evidence })
        .collect();
    ApplyPreview {
        project_id: inputs.project_id,
        desired_revision: inputs.desired_revision,
        applied_generation: inputs.installed.as_ref().map(|manifest| manifest.generation),
        basis_digest: inputs.basis_digest.clone(),
        project_folder: checked.project.as_deref().map(NativePath::from_path),
        project_root: checked.root,
        mode: inputs.basis.mode,
        entries,
        footprint,
        installed_footprint: inputs.installed.as_ref().map(manifest_footprint).unwrap_or_default(),
        free_bytes: free.0,
        free_unreadable: free.1,
        foreign,
        changed_copies,
        leftovers: inputs.leftovers.clone(),
        kept_missing: checked.kept_missing,
        dark_keys: plan::dark_keys(&inputs.metadata),
        corrected: corrected_values(
            &inputs.basis,
            checked
                .plan
                .iter()
                .flat_map(|plan| &plan.entries)
                .filter_map(|entry| Some((entry.source, entry.patch.as_ref()?.changes.as_slice()))),
        ),
        blockers: checked.blockers,
    }
}

/// Which Copies entries the build makes as copy-on-write clones
/// (PREP-FR-04, PREP-AC-25): those whose original clones into the
/// processing location, probed once per volume the originals are on.
struct Clones<'a> {
    folder: Option<&'a Path>,
    probe: fn(&Path, &Path) -> bool,
    volumes: BTreeMap<u64, bool>,
}

impl Clones<'_> {
    /// `entry`'s placement as the build makes it: a Copies entry is a clone
    /// where its original's volume clones into the processing location; a
    /// patched copy never is.
    fn placement(
        &mut self,
        entry: &PlanEntry,
        sources: &BTreeMap<Uuid, persistence_library::SourcePath>,
    ) -> EntryPlacement {
        if entry.placement != EntryPlacement::Copy || entry.patch.is_some() {
            return entry.placement;
        }
        let Some(folder) = self.folder else { return entry.placement };
        let Some(original) =
            sources.get(&entry.source_id).and_then(|source| source.path.to_path_buf().ok())
        else {
            return entry.placement;
        };
        let Some(volume) = files::clone_volume(&original) else { return entry.placement };
        let probe = self.probe;
        if *self.volumes.entry(volume).or_insert_with(|| probe(&original, folder)) {
            EntryPlacement::Clone
        } else {
            entry.placement
        }
    }
}

/// The paths of `installed`'s entries, relative to `View/`.
fn placed(installed: &ViewManifest) -> BTreeSet<PathBuf> {
    installed.entries.iter().filter_map(|entry| entry.path.relative_path().ok()).collect()
}

/// Each entry a walk couldn't read, as the sheet's blocker naming it.
fn unreadable_blockers(unreadable: files::Unreadable) -> impl Iterator<Item = ApplyBlocker> {
    unreadable.into_iter().map(|(path, why)| ApplyBlocker::ViewUnreadable {
        path: NativePath::from_path(&path),
        reason: why.code,
    })
}

/// The current View's copies that differ from what `PlateVault` placed
/// (VSEL-AC-28, VSEL-AC-32): each re-read to the bytes it placed, a patched
/// copy's being the digest it was proven to hold. Only a size change shows
/// without reading; an equal time proves nothing (VSEL-FR-14).
fn changed_copies(view: &Path, installed: &ViewManifest) -> Vec<NativePath> {
    installed
        .entries
        .iter()
        .filter(|entry| entry.placement != EntryPlacement::Symlink)
        .filter(|entry| {
            let Ok(relative) = entry.path.relative_path() else { return false };
            let path = view.join(relative);
            match inventory::probe_fingerprint(&path) {
                // A patched copy's header may have grown; its digest decides.
                Ok(now)
                    if entry.patched_sha256.is_none()
                        && now.size_bytes != entry.source_fingerprint.size_bytes =>
                {
                    true
                }
                Ok(_) => !files::holds_placed_copy(&path, entry),
                Err(_) => fs::symlink_metadata(&path).is_ok(),
            }
        })
        .map(|entry| entry.path.clone())
        .collect()
}

/// Every reason Apply can't run now, the copies it would place and the
/// layout, from fingerprints alone.
fn check(inputs: &ApplyInputs, os: Os) -> Checked {
    let mut blockers = Vec::new();
    if !inputs.lifecycle.is_open() {
        blockers.push(ApplyBlocker::ProjectLocked { lifecycle: inputs.lifecycle });
    }
    if let Some(running) = &inputs.running {
        blockers
            .push(ApplyBlocker::OperationRunning { operation_id: running.id, kind: running.kind });
    }
    let pending =
        inputs.leftovers.iter().filter(|item| item.review == PreviousItemReview::Pending).count();
    if pending > 0 {
        blockers.push(ApplyBlocker::LeftoversPending {
            count: u64::try_from(pending).unwrap_or(u64::MAX),
        });
    }
    for (session_id, kinds) in &inputs.unsettled {
        blockers.push(ApplyBlocker::CalibrationUnsettled {
            session_id: *session_id,
            kinds: kinds.clone(),
        });
    }
    // A held session's review never reaches a Closed or Archived Project,
    // which reads only Locked (LIB-AC-22).
    if inputs.lifecycle.is_open() {
        for (session_id, readiness) in &inputs.not_ready {
            blockers.push(ApplyBlocker::SessionNotReady {
                session_id: *session_id,
                readiness: *readiness,
            });
        }
    }
    if inputs.basis.mode == ViewMode::Symlinks {
        blockers.extend(inputs.profile.as_ref().and_then(input_write_risk));
    }
    let mut project = None;
    let (mut root, mut root_identity, mut unproven_root) = (None, None, None);
    let mut found = Found::default();
    match &inputs.parent {
        None => blockers.push(ApplyBlocker::NoProcessingLocation),
        Some(parent) => match location(parent, &inputs.name) {
            Err(blocker) => blockers.push(blocker),
            Ok((parent, folder)) => {
                let (kind, identity, unproven) = project_root(inputs, &folder, &mut blockers);
                (root, root_identity) = (Some(kind), identity);
                unproven_root = unproven.then(|| folder.clone());
                found = folder_blockers(inputs, &folder, &mut blockers);
                // Siril's sets are symlinks in either View mode (PREP-FR-17,
                // PREP-AC-08): no copy of the View gives Siril its sets.
                if inputs.basis.mode == ViewMode::Symlinks || for_siril(inputs) {
                    if let Some(blocker) = symlink_blocker(&parent, (os.symlinks)(&parent)) {
                        blockers.push(blocker);
                    }
                }
                if for_siril(inputs) {
                    let sets =
                        plan::siril_sets(&inputs.basis, &inputs.metadata).unwrap_or_default();
                    if let Some(path) = siril::occupied(&folder, &sets) {
                        blockers.push(ApplyBlocker::ProjectFolderOccupied {
                            path: NativePath::from_path(&path),
                        });
                    }
                }
                project = Some(folder);
            }
        },
    }
    let online: BTreeSet<Uuid> = inputs
        .locations
        .values()
        .filter(|location| inventory::validate_location_root(location).is_ok())
        .map(|location| location.id)
        .collect();
    let chosen = choose_copies(inputs, &online, &mut blockers);
    pin_health(inputs, &online, &mut blockers);
    let mut plan = match plan::plan(&PlanInput {
        basis: &inputs.basis,
        metadata: &inputs.metadata,
        sources: &inputs.sources,
        names: &inputs.names,
        chosen: &chosen,
    }) {
        Ok(plan) => Some(plan),
        Err(blocker) => {
            blockers.push(blocker);
            None
        }
    };
    if let Some(plan) = &mut plan {
        patch_corrections(inputs, plan, &mut blockers);
    }
    let mut seen = BTreeSet::new();
    blockers.retain(|blocker| seen.insert(format!("{blocker:?}")));
    Checked {
        blockers,
        plan,
        project,
        root,
        root_identity,
        unproven_root,
        previous_gone: found.previous_gone,
        kept_missing: found.kept_missing,
        foreign: found.foreign,
    }
}

/// Every held frame placed with a recorded correction is an isolated
/// patched copy carrying it (PREP-FR-03, PREP-FR-20; D-W122): its entry
/// takes the reviewed change, as a Copy also in a Symlinks View, which
/// holds symlinks beside such copies (PREP-FR-04), so the sheet's footprint
/// counts its bytes. A frame the patched-copy seam refuses, a value its
/// header can't hold or an input neither FITS nor XISF, is a named blocker,
/// so Apply refuses before it builds and the source value never reaches
/// the tool (D-W123).
fn patch_corrections(inputs: &ApplyInputs, plan: &mut Plan, blockers: &mut Vec<ApplyBlocker>) {
    let route = correction_route(inputs);
    for entry in &mut plan.entries {
        let Some(corrected) = inputs.corrected.get(&entry.source_id) else { continue };
        let Some(source) = inputs.sources.get(&entry.source_id) else { continue };
        let changes = patched_copy::corrections(&corrected.observed, &corrected.effective);
        if changes.is_empty() {
            continue;
        }
        let checked = source
            .path
            .to_path_buf()
            .map_or(Ok(()), |path| patched_copy::check(&path, corrected.format, &changes));
        match checked {
            Ok(()) => match route {
                crate::CorrectionRoute::PatchedCopies => {
                    entry.placement = EntryPlacement::Copy;
                    entry.patch = Some(HeaderPatch { format: corrected.format, changes });
                }
            },
            Err(refused) => blockers.push(ApplyBlocker::CorrectionUndeliverable {
                session_id: corrected.session_id,
                path: source.path.clone(),
                field: refused.field,
                refusal: refused.reason,
            }),
        }
    }
}

/// The route Apply delivers corrected values by: the Project's profile's
/// `correction_route`, the same field the Applications page shows, or the
/// default when the Project has no profile.
fn correction_route(inputs: &ApplyInputs) -> crate::CorrectionRoute {
    inputs
        .profile
        .as_ref()
        .map_or_else(crate::CorrectionRoute::default, |profile| profile.correction_route)
}

/// The processing location as a real folder, and the Project folder in it.
fn location(parent: &NativePath, name: &str) -> Result<(PathBuf, PathBuf), ApplyBlocker> {
    let unavailable = |detail: String| ApplyBlocker::ProcessingLocationUnavailable {
        path: parent.clone(),
        detail,
    };
    let path = parent.to_path_buf().map_err(|error| unavailable(error.to_string()))?;
    match fs::metadata(&path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(unavailable("it is not a folder".into())),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "the processing location can't be read");
            return Err(unavailable("it is missing or can't be read".into()));
        }
    }
    let folder =
        layout::project_folder(&path, name).map_err(|error| unavailable(error.to_string()))?;
    Ok((path, folder))
}

/// Whether the Project's View opens in Siril, whose working sets Apply
/// installs in `Processing/Siril/` (PREP-FR-17).
fn for_siril(inputs: &ApplyInputs) -> bool {
    inputs.profile.as_ref().is_some_and(|profile| profile.kind == ProfileKind::Siril)
}

/// The blocker a Symlinks View meets in `parent`, by what the probe found
/// there: Windows Developer Mode off (PREP-AC-08), a filesystem without
/// links (PREP-AC-03), or a folder that can't hold a file at all.
fn symlink_blocker(
    parent: &Path,
    probed: std::io::Result<SymlinkCapability>,
) -> Option<ApplyBlocker> {
    match probed {
        Ok(SymlinkCapability::Available) => None,
        Ok(SymlinkCapability::DeveloperModeOff) => Some(ApplyBlocker::SymlinksUnavailable),
        Ok(SymlinkCapability::Unsupported) => {
            Some(ApplyBlocker::LinksUnsupported { path: NativePath::from_path(parent) })
        }
        Err(error) => {
            tracing::warn!(path = %parent.display(), %error, "the processing location can't hold a file");
            Some(ApplyBlocker::ProcessingLocationUnavailable {
                path: NativePath::from_path(parent),
                detail: "it can't hold a file".into(),
            })
        }
    }
}

/// The blocker a Symlinks View meets in the profile the Project's View
/// opens in: a symlink hands the application the original itself, so a
/// profile not evidenced to leave its inputs unchanged names the
/// input-write risk, and the sheet offers Copies without switching the mode
/// (PREP-FR-02, PREP-AC-11; D04, D-W81).
fn input_write_risk(profile: &Profile) -> Option<ApplyBlocker> {
    let evidence = &profile.capability_evidence;
    (!evidence.inputs_read_only()).then_some(ApplyBlocker::InputWriteRisk {
        profile_id: profile.id,
        input_behavior: evidence.input_behavior,
    })
}

/// What the folder at the Project's path is to the Project (PREP-FR-06,
/// PREP-AC-02). Nothing there is new. It is the Project's own only when it
/// is, by path and folder ID, the folder an earlier Apply of this Project
/// recorded as its own: an installed View proves nothing about the folder
/// at the path today, which may have been renamed and replaced. Anything
/// else is unrelated, even an empty folder or one holding only Project
/// folder names, and refuses Apply. The Project's own comes with the
/// identity it was proven by, which binds the Apply's writes; an unrelated
/// one says whether only its drive kept it from being proven.
fn project_root(
    inputs: &ApplyInputs,
    folder: &Path,
    blockers: &mut Vec<ApplyBlocker>,
) -> (ProjectRoot, Option<FileIdentity>, bool) {
    let (root, identity) = root_of(inputs, folder);
    let unrelated = root == ProjectRoot::Unrelated;
    if unrelated {
        blockers.push(ApplyBlocker::ProjectFolderOccupied { path: NativePath::from_path(folder) });
    }
    (root, identity, unrelated && volume_only_record(inputs, folder))
}

fn root_of(inputs: &ApplyInputs, folder: &Path) -> (ProjectRoot, Option<FileIdentity>) {
    match fs::symlink_metadata(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (ProjectRoot::New, None);
        }
        Ok(meta) if meta.is_dir() && !fs_pathsafe::is_link_or_junction_metadata(&meta) => {}
        _ => return (ProjectRoot::Unrelated, None),
    }
    let Some((path, recorded)) = inputs.owned_root.as_ref() else {
        return (ProjectRoot::Unrelated, None);
    };
    if !path.to_path_buf().is_ok_and(|path| path == folder) {
        return (ProjectRoot::Unrelated, None);
    }
    match observe_folder_identity(folder) {
        Ok(now) if proves_folder(&now, recorded) => (ProjectRoot::Owned, Some(now)),
        _ => (ProjectRoot::Unrelated, None),
    }
}

/// Whether `now` is the folder `recorded` names. A volume whose folders
/// have no stable ID (FAT, `exFAT`) can't tell two folders on one drive
/// apart, so a volume-only match proves nothing (as `handoff` holds).
fn proves_folder(now: &FileIdentity, recorded: &FileIdentity) -> bool {
    folder_specific(recorded) && same_identity(now, recorded)
}

/// Whether `identity` names one folder, not only its volume.
fn folder_specific(identity: &FileIdentity) -> bool {
    identity.volume.file_ids_stable && identity.file_id.is_some()
}

/// Whether `folder` is the Project's recorded folder by path, recorded on a
/// drive whose folders have no stable ID, so no folder there proves it.
fn volume_only_record(inputs: &ApplyInputs, folder: &Path) -> bool {
    inputs.owned_root.as_ref().is_some_and(|(path, recorded)| {
        !folder_specific(recorded) && path.to_path_buf().is_ok_and(|path| path == folder)
    })
}

/// Apply's refusal when the Project's folder is refused only because its
/// drive can't tell two folders apart (FAT, `exFAT`): an identity conflict
/// scoped to the folder, not a claim that it holds files `PlateVault`
/// didn't place. A blocker refused more specifically keeps its refusal.
fn unproven_refusal(folder: &Path, blockers: &[ApplyBlocker]) -> LibraryError {
    let error = refusal(blockers);
    if !matches!(error, LibraryError::InvalidInput(_)) {
        return error;
    }
    let path = NativePath::from_path(folder);
    let occupied = ApplyBlocker::ProjectFolderOccupied { path: path.clone() };
    let message = std::iter::once(format!(
        "{} is on a drive whose folders can't be told apart (such as FAT or exFAT), so it \
         can't be proven this Project's folder",
        folder.display()
    ))
    .chain(blockers.iter().filter(|blocker| **blocker != occupied).map(ApplyBlocker::describe))
    .collect::<Vec<_>>()
    .join("; ");
    LibraryError::Context {
        error: Box::new(LibraryError::IdentityConflict(message)),
        scope: Some(path),
        identity: None,
    }
}

/// What the Project folder holds that the sheet reports.
struct Found {
    /// `View (previous)/` is absent or holds nothing.
    previous_gone: bool,
    /// The files the user kept in `View (previous)/` that are gone from
    /// disk (D-W137), relative to the Project folder.
    kept_missing: Vec<NativePath>,
    /// The current View's files `PlateVault` didn't place.
    foreign: Vec<(PathBuf, EntryEvidence)>,
}

impl Default for Found {
    fn default() -> Self {
        Self { previous_gone: true, kept_missing: Vec::new(), foreign: Vec::new() }
    }
}

/// What the Project folder holds that keeps Apply from running, whether
/// `View (previous)/` is absent or empty, the kept files gone from it and
/// the current View's foreign files; an entry of either View that can't be
/// read is a blocker naming it, never left out (VSEL-FR-20, STO-FR-05/16).
fn folder_blockers(inputs: &ApplyInputs, folder: &Path, blockers: &mut Vec<ApplyBlocker>) -> Found {
    let Ok(metadata) = fs::symlink_metadata(folder) else { return Found::default() };
    if fs_pathsafe::is_link_or_junction_metadata(&metadata) || !metadata.is_dir() {
        blockers.push(ApplyBlocker::ProjectFolderOccupied { path: NativePath::from_path(folder) });
        return Found::default();
    }
    let building = folder.join(VIEW_BUILDING_FOLDER);
    if fs::symlink_metadata(&building).is_ok() {
        let ours = observe_folder_identity(&building).is_ok_and(|identity| {
            inputs
                .failed_building
                .as_ref()
                .is_some_and(|recorded| same_identity(&identity, recorded))
        });
        if !ours {
            blockers
                .push(ApplyBlocker::BuildingOccupied { path: NativePath::from_path(&building) });
        }
    }
    let previous = folder.join(VIEW_PREVIOUS_FOLDER);
    let previous_gone = fs::symlink_metadata(&previous).is_err() || files::holds_nothing(&previous);
    if !previous_gone {
        if let Err(unreadable) = files::files_below(&previous) {
            blockers.extend(unreadable_blockers(unreadable));
        }
    }
    let kept_missing = kept_missing(inputs, folder);
    let mut foreign = Vec::new();
    if let Some(installed) = &inputs.installed {
        match files::foreign_files(&folder.join(VIEW_FOLDER), &placed(installed)) {
            Ok(found) => foreign = found,
            Err(unreadable) => blockers.extend(unreadable_blockers(unreadable)),
        }
    }
    if inputs.installed.is_none() {
        let occupied = fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            !matches!(
                name.as_ref(),
                layout::PROCESSING_FOLDER
                    | layout::OUTPUT_FOLDER
                    | VIEW_BUILDING_FOLDER
                    | VIEW_PREVIOUS_FOLDER
                    | VIEW_KEPT_FOLDER
            )
        });
        if occupied {
            blockers
                .push(ApplyBlocker::ProjectFolderOccupied { path: NativePath::from_path(folder) });
        }
    }
    Found { previous_gone, kept_missing, foreign }
}

/// The files the user kept in `View (previous)/` that are gone from disk,
/// which Apply names rather than skips (D-W137).
fn kept_missing(inputs: &ApplyInputs, folder: &Path) -> Vec<NativePath> {
    let previous = folder.join(VIEW_PREVIOUS_FOLDER);
    inputs
        .leftovers
        .iter()
        .filter(|item| item.review == PreviousItemReview::Kept)
        .filter(|item| {
            files::in_previous(&item.path).is_some_and(|relative| {
                fs::symlink_metadata(previous.join(relative))
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            })
        })
        .map(|item| item.path.clone())
        .collect()
}

/// The copy each included capture places: its first copy on an online
/// location, which must still be the file its basis recorded. A capture with
/// no online copy is offline (VSEL-AC-31).
fn choose_copies(
    inputs: &ApplyInputs,
    online: &BTreeSet<Uuid>,
    blockers: &mut Vec<ApplyBlocker>,
) -> BTreeMap<Uuid, Uuid> {
    let mut chosen = BTreeMap::new();
    let captures = inputs
        .basis
        .groups
        .iter()
        .flat_map(|group| &group.sessions)
        .flat_map(|session| &session.captures)
        .filter(|capture| capture.included);
    for capture in captures {
        let mut first_offline = None;
        let mut placed = false;
        for copy in &capture.copies {
            let Some(source) = inputs.sources.get(&copy.asset_id) else { continue };
            if !online.contains(&source.location_id) {
                first_offline.get_or_insert(source);
                continue;
            }
            let Ok(path) = source.path.to_path_buf() else { continue };
            match inventory::probe_fingerprint(&path) {
                Ok(now) if files::same_file(&now, &copy.fingerprint) => {}
                Ok(_) => blockers.push(ApplyBlocker::OriginalChanged {
                    path: source.path.clone(),
                    detail: "changed since it was added to the Project".into(),
                }),
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "an original can't be read");
                    blockers.push(ApplyBlocker::OriginalChanged {
                        path: source.path.clone(),
                        detail: "can't be read".into(),
                    });
                }
            }
            chosen.insert(capture.capture_key, copy.asset_id);
            placed = true;
            break;
        }
        if let (false, Some(source)) = (placed, first_offline) {
            blockers.push(ApplyBlocker::OriginalOffline {
                path: source.path.clone(),
                location_id: source.location_id,
            });
        }
    }
    chosen
}

/// A pinned kind whose file changed or went missing refuses Apply with its
/// file name and the session's Reassign action (D-W113); an offline file is
/// reported as offline.
fn pin_health(inputs: &ApplyInputs, online: &BTreeSet<Uuid>, blockers: &mut Vec<ApplyBlocker>) {
    for session in inputs.basis.groups.iter().flat_map(|group| &group.sessions) {
        if !session.captures.iter().any(|capture| capture.included) {
            continue;
        }
        for kind in [InputKind::Bias, InputKind::Dark, InputKind::Flat] {
            let Some(target) = session.calibration.kind(kind).target() else { continue };
            let mut health = PinHealth::Intact;
            let mut drift_path = None;
            for file in &target.files {
                let id = match target.input {
                    crate::InputRef::Master { master_id, .. } => master_id,
                    crate::InputRef::RawSet { .. } => match file.asset_id {
                        Some(asset_id) => asset_id,
                        None => continue,
                    },
                };
                let Some(source) = inputs.sources.get(&id) else {
                    health = PinHealth::Missing;
                    continue;
                };
                if !online.contains(&source.location_id) {
                    blockers.push(ApplyBlocker::OriginalOffline {
                        path: source.path.clone(),
                        location_id: source.location_id,
                    });
                    continue;
                }
                let root = inputs
                    .locations
                    .get(&source.location_id)
                    .and_then(|location| location.path.to_path_buf().ok());
                let observed = source.path.to_path_buf().ok().and_then(|path| {
                    inventory::probe_fingerprint(&path).ok().map(|now| (path, now))
                });
                match observed {
                    None => {
                        health = PinHealth::Missing;
                        drift_path.get_or_insert_with(|| source.path.clone());
                    }
                    Some((path, now))
                        if !platevault_model::pin_matches(file, &now, || {
                            root.as_deref().and_then(|root| pinned_digest(root, &path, &now))
                        }) =>
                    {
                        if health == PinHealth::Intact {
                            health = PinHealth::Changed;
                        }
                        drift_path.get_or_insert_with(|| source.path.clone());
                    }
                    Some(_) => {}
                }
            }
            if health.blocks_apply() {
                let session_id = session.session_id;
                blockers.push(ApplyBlocker::PinDrift {
                    session_id,
                    kind,
                    path: drift_path,
                    health,
                });
            }
        }
    }
}

/// The SHA-256 of the file at `path` below its location's `root` when the
/// read that hashed it observed the same file as `now`, so
/// [`platevault_model::pin_matches`] compares the bytes of the file Apply
/// checked. The file is reached from the root one folder at a time without
/// following a link, as the build's snapshot reaches it (STO-FR-07).
fn pinned_digest(root: &Path, path: &Path, now: &crate::ObservationFingerprint) -> Option<String> {
    let evidence = observe_source(root, path).ok()?;
    if evidence.kind != crate::EntryKind::File || !files::same_file(&evidence.fingerprint, now) {
        return None;
    }
    evidence.sha256
}

/// Make a new Project folder, or prove the Project's own is still the
/// folder the check proved, and pin it ([`files::Pin`]); then record the
/// identities the swap expects and only after that remove an empty
/// `View (previous)/`, through the pin. A folder that appeared at a new
/// Project's path since the check, or replaced the Project's own, is never
/// adopted or cleared (PREP-FR-06, PREP-AC-02). Where no pin can be made
/// (no anchor on this platform or volume), Apply writes nothing more.
fn prepare_tree(
    project: &Path,
    previous_gone: bool,
    root: ProjectRoot,
    proven: Option<&FileIdentity>,
) -> Result<(ExpectedTree, files::Pin), LibraryError> {
    prepare_tree_with(project, previous_gone, root, proven, || {}, removal_hook(project))
}

/// [`prepare_tree`], calling `before_pin` once a New root is made, before it
/// is pinned, and `removal` at each step of clearing `View (previous)/`
/// ([`files::remove_empty_folders_in_with`]), where a test changes the tree.
fn prepare_tree_with(
    project: &Path,
    previous_gone: bool,
    root: ProjectRoot,
    proven: Option<&FileIdentity>,
    before_pin: impl FnOnce(),
    removal: impl FnMut(files::Removal, &Path),
) -> Result<(ExpectedTree, files::Pin), LibraryError> {
    let occupied =
        || refusal(&[ApplyBlocker::ProjectFolderOccupied { path: NativePath::from_path(project) }]);
    let unpinned = || {
        LibraryError::IdentityConflict(format!(
            "{} can't be held open as the Project folder on this drive, so Apply writes nothing \
             there",
            project.display()
        ))
    };
    let (root_identity, pin) = match root {
        ProjectRoot::New => match fs::create_dir(project) {
            Ok(()) => {
                before_pin();
                let pin = files::Pin::made(project).ok_or_else(unpinned)?;
                // The identity the journal records is the pinned folder's,
                // read from the pin itself (review r3 finding 1).
                (pin.identity(project)?, pin)
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(occupied());
            }
            Err(error) => return Err(LibraryError::from_io(project, &error)),
        },
        ProjectRoot::Owned => {
            let Some(proven) = proven else { return Err(occupied()) };
            let now = match observe_folder_identity(project) {
                Ok(now) if proves_folder(&now, proven) => now,
                _ => return Err(occupied()),
            };
            (now, files::Pin::prove(project, proven).ok_or_else(occupied)?)
        }
        ProjectRoot::Unrelated => return Err(occupied()),
    };
    let view = pin.path().join(VIEW_FOLDER);
    let expected = ExpectedTree {
        root: NativePath::from_path(project),
        root_identity,
        view: fs::symlink_metadata(&view)
            .is_ok()
            .then(|| files::opened_folder_identity(&view))
            .transpose()?,
        building: None,
        previous: None,
        root_owned: true,
    };
    if previous_gone {
        let cleared = files::remove_empty_folders_in_with(&pin, VIEW_PREVIOUS_FOLDER, removal);
        if !cleared.obstructed.is_empty() {
            // Every folder kept is named (review r4 finding 5).
            let kept: Vec<String> =
                cleared.obstructed.iter().map(|kept| kept.describe(project)).collect();
            return Err(LibraryError::IdentityConflict(format!(
                "clearing the empty {VIEW_PREVIOUS_FOLDER} found folders holding something in \
                 place of emptied ones: {}; Apply writes nothing in {}",
                kept.join("; "),
                project.display(),
            )));
        }
    }
    Ok((expected, pin))
}

// ── One Apply ────────────────────────────────────────────────────────────────

/// How making `View (building)/` ended ([`Run::make_building`]).
enum NewBuilding {
    /// Made in the proven Project folder, with its identity.
    Made(FileIdentity),
    /// A leftover held these files, not proven this Apply's own, or entries
    /// clearing it found in place of ones it removed that couldn't go back
    /// under their name: each failure.
    Kept(Vec<(PathBuf, ItemReason)>),
    /// The Project folder is no longer the one proven; nothing was written.
    Stopped(ApplyStop),
}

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
        identity.is_some_and(|identity| files::is_folder(path, identity))
    };
    if before(phase, ApplyPhase::BuildVerified) {
        return Recovered::NotInstalled;
    }
    if is(&view, expected.building.as_ref()) {
        return Recovered::Installed;
    }
    let view_free = fs::symlink_metadata(&view).is_err();
    if !before(phase, ApplyPhase::NewInstalled) {
        let built = expected
            .building
            .as_ref()
            .filter(|_| view_free && is(&building, expected.building.as_ref()));
        let Some(built) = built else {
            return Recovered::Stuck(format!(
                "{} is not the View this Apply built",
                view.display()
            ));
        };
        if !may_install {
            return Recovered::Refused;
        }
        return recovery_rename(rename, &building, &view, built).map_or_else(
            |why| Recovered::Stuck(format!("installing {} {why}", building.display())),
            |()| Recovered::Installed,
        );
    }
    // Before the install, the Apply is released only once the old View is
    // proven where it was, or put back there (review r4 finding 4): else it
    // stays unsettled, both folders named, and the next start tries again.
    let Some(old) = expected.view.as_ref() else { return Recovered::NotInstalled };
    if files::is_folder(&view, old) {
        return Recovered::NotInstalled;
    }
    if fs::symlink_metadata(&previous).is_err() {
        // Nothing is aside under this Apply's name: nothing to strand.
        return Recovered::NotInstalled;
    }
    if !view_free || !files::is_folder(&previous, old) {
        return Recovered::Stuck(format!(
            "the old View can't be put back: {} {}, and {} is {}the old View this Apply moved \
             aside; PlateVault tries again at the next start",
            view.display(),
            if view_free { "is free" } else { "holds another folder" },
            previous.display(),
            if files::is_folder(&previous, old) { "" } else { "not " },
        ));
    }
    recovery_rename(rename, &previous, &view, old).map_or_else(
        |why| Recovered::Stuck(format!("restoring {} {why}", view.display())),
        |()| Recovered::NotInstalled,
    )
}

/// A rename recovery makes, only while what it moves is the folder
/// recorded, before and after ([`files::rename_held`], review r3 finding 2);
/// why not, when it didn't.
fn recovery_rename(
    rename: Rename,
    from: &Path,
    to: &Path,
    identity: &FileIdentity,
) -> Result<(), String> {
    match files::rename_held(rename, from, to, identity) {
        files::HeldRename::Renamed => Ok(()),
        files::HeldRename::Refused(error) => Err(format!("failed: {error}")),
        files::HeldRename::NotHeld => {
            Err(format!("stopped: {} is not the folder this Apply recorded", from.display()))
        }
        files::HeldRename::Unproven(detail) => Err(format!("stopped: {detail}")),
    }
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
    /// The pinned Project folder ([`files::Pin`]).
    pin: Arc<files::Pin>,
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

/// One Apply from its reservation to its settlement.
struct Run<'a> {
    library: &'a Library,
    control: &'a dyn ApplyControl,
    os: Os,
    journal: ApplyJournal,
    /// Where every write goes: the pinned Project folder ([`files::Pin`]),
    /// or, with no pin, the Project path, where nothing is written (only a
    /// recovery before the build may run without one).
    project: PathBuf,
    /// The Project folder this Apply proved, held open until it returns.
    pin: Option<Arc<files::Pin>>,
    /// The Project's path, which may come to name another folder.
    named: PathBuf,
    inputs: Arc<ApplyInputs>,
    snapshots: Arc<BTreeMap<Uuid, EntryEvidence>>,
    /// Each patched copy the build plans, by entry path.
    patches: Arc<BTreeMap<PathBuf, PlannedPatch>>,
    built: Vec<ManifestEntry>,
    failures: Vec<ApplyFailure>,
    building_made: bool,
    /// The kept files of `View (previous)/` found gone from disk (D-W137).
    kept_missing: Vec<NativePath>,
}

impl Run<'_> {
    fn building(&self) -> PathBuf {
        self.project.join(VIEW_BUILDING_FOLDER)
    }

    /// `path` as the Project path names it, not the pin: what the catalog
    /// and the report keep, as before the pin.
    fn unpinned(&self, path: &NativePath) -> NativePath {
        path.to_path_buf()
            .ok()
            .and_then(|path| {
                path.strip_prefix(&self.project).ok().map(|below| self.named.join(below))
            })
            .map_or_else(|| path.clone(), |named| NativePath::from_path(&named))
    }

    /// [`Self::unpinned`] for every path `evidence` carries.
    fn unpin(&self, evidence: &mut EntryEvidence) {
        evidence.path = self.unpinned(&evidence.path);
        evidence.root = evidence.root.as_ref().map(|root| self.unpinned(root));
    }

    /// [`bound`] for this Apply's next write step.
    async fn unbound(&self) -> Result<Option<ApplyStop>, LibraryError> {
        let (pin, named) = (self.pin.clone(), self.named.clone());
        blocking(move || Ok(bound(pin.as_deref(), &named))).await
    }

    /// After the new View is installed, a write step goes ahead only while
    /// the Project folder is still the one it was installed in ([`bound`]);
    /// otherwise Apply breaks off, writing nothing more there, and the next
    /// start finds it so again.
    async fn still_root(&self) -> Result<(), LibraryError> {
        match self.unbound().await? {
            None => Ok(()),
            Some(_) => Err(LibraryError::IdentityConflict(format!(
                "{} is no longer the Project folder this Apply installed its View in; nothing \
                 more is written there",
                self.named.display()
            ))),
        }
    }

    async fn advance(
        &mut self,
        phase: ApplyPhase,
        expected: Option<ExpectedTree>,
    ) -> Result<(), LibraryError> {
        self.library
            .catalog()
            .advance_apply(self.journal.operation_id, phase, expected.as_ref())
            .await?;
        self.journal.phase = phase;
        if let Some(expected) = expected {
            self.journal.expected = expected;
        }
        Ok(())
    }

    fn report(
        &self,
        outcome: Option<ApplyOutcome>,
        foreign: Vec<ForeignItem>,
        leftovers: Vec<PreviousItem>,
        delivered: Delivered,
    ) -> ApplyReport {
        ApplyReport {
            project_id: self.journal.project_id,
            operation_id: self.journal.operation_id,
            generation: self.journal.generation,
            outcome,
            failures: self.failures.clone(),
            foreign,
            leftovers,
            kept_missing: self.kept_missing.clone(),
            corrected_values: delivered.corrected_values,
            corrected: delivered.corrected,
            patched_copies: delivered.patched_copies,
            footprint: delivered.footprint,
            stop: self.journal.stop,
        }
    }

    /// `PlateVault` is closing: stop here, the journal unsettled.
    fn interrupted(&self) -> Option<ApplyReport> {
        self.control
            .interrupted(self.journal.phase)
            .then(|| self.report(None, Vec::new(), Vec::new(), Delivered::default()))
    }

    /// End before the new View is installed, Failed or Canceled as `stop`
    /// says: the old View stays. The report carries only the code; what
    /// led to it was logged where it happened.
    async fn end(&mut self, stop: ApplyStop) -> Result<ApplyReport, LibraryError> {
        let outcome = stop.outcome();
        tracing::info!(
            operation_id = %self.journal.operation_id,
            project_id = %self.journal.project_id,
            ?stop,
            "Apply ended {outcome:?}; the current View is unchanged"
        );
        if outcome == ApplyOutcome::Canceled && self.building_made {
            let (pin, named) = (self.pin.clone(), self.named.clone());
            let ours = self.ours();
            let obstructed = blocking(move || {
                // Only through the pin, and only while the Project path
                // still names it (`3zacf-write-states.md` 16).
                let Some(pin) = pin.filter(|pin| bound(Some(&**pin), &named).is_none()) else {
                    return Ok(Vec::new());
                };
                let left = files::clear_building(&pin, &ours, removal_hook(pin.path()));
                let cleared = files::remove_empty_folders_in_with(
                    &pin,
                    VIEW_BUILDING_FOLDER,
                    removal_hook(pin.path()),
                );
                // What Cancel's cleanup kept is named in the report (review
                // r4 finding 1): a file not proven its own stays.
                let project = pin.path();
                let mut failures: Vec<(PathBuf, ItemReason)> =
                    left.kept.into_iter().map(files::not_placed).collect();
                failures.extend(
                    left.obstructed
                        .iter()
                        .chain(&cleared.obstructed)
                        .flat_map(|kept| kept.failures(project)),
                );
                Ok(failures)
            })
            .await?;
            // An entry found in place of one cleared that couldn't go back
            // is named in the report (review r3 finding 4).
            self.record(obstructed);
        }
        self.journal.stop = Some(stop);
        let report = self.report(Some(outcome), Vec::new(), Vec::new(), Delivered::default());
        self.library.catalog().discard_apply(&self.journal, &self.built, &report).await?;
        Ok(report)
    }

    async fn cancel(&mut self) -> Result<ApplyReport, LibraryError> {
        self.end(ApplyStop::Canceled).await
    }

    /// What a `View (building)/` may hold of this Apply's own: copies of the
    /// snapshotted originals and the patched copies it plans.
    fn ours(&self) -> Ours {
        Ours {
            digests: self
                .snapshots
                .values()
                .filter_map(|snapshot| snapshot.sha256.clone())
                .collect(),
            patches: Arc::clone(&self.patches),
        }
    }

    /// Record each failure for the report, named by the Project's path, not
    /// the pin's; how many there were.
    fn record(&mut self, failures: Vec<(PathBuf, ItemReason)>) -> u64 {
        let count = u64::try_from(failures.len()).unwrap_or(u64::MAX);
        let (at, named) = (&self.project, &self.named);
        self.failures.extend(failures.into_iter().map(|(path, reason)| {
            let path =
                path.strip_prefix(at).map_or_else(|_| path.clone(), |below| named.join(below));
            ApplyFailure {
                reason: files::reported(&path, &reason),
                path: NativePath::from_path(&path),
            }
        }));
        count
    }

    /// A fresh `View (building)/` in the pinned Project folder, after
    /// clearing one an earlier failed Apply of this Project left: its
    /// identity, the files that clearing couldn't prove its own, or the stop
    /// when the Project path no longer names the pinned folder (review r1
    /// finding 1). Every write goes through the pin. A leftover emptied but
    /// not removed, where no handle binds the removal (Windows), is taken as
    /// the new one: it is in the pinned Project folder and holds nothing.
    async fn make_building(&self) -> Result<NewBuilding, LibraryError> {
        let (pin, named) = (self.pin.clone(), self.named.clone());
        let building = self.building();
        let ours = self.ours();
        blocking(move || {
            let pin = match bound(pin.as_deref(), &named) {
                Some(stop) => return Ok(NewBuilding::Stopped(stop)),
                None => pin.ok_or_else(|| LibraryError::InvalidInput("no pin".into()))?,
            };
            if fs::symlink_metadata(&building).is_ok() {
                let left = files::clear_building(&pin, &ours, removal_hook(pin.path()));
                let project = pin.path();
                if !left.kept.is_empty() || !left.obstructed.is_empty() {
                    let mut failures: Vec<(PathBuf, ItemReason)> =
                        left.kept.into_iter().map(files::not_placed).collect();
                    failures.extend(left.obstructed.iter().flat_map(|kept| kept.failures(project)));
                    return Ok(NewBuilding::Kept(failures));
                }
                let cleared = files::remove_empty_folders_in_with(
                    &pin,
                    VIEW_BUILDING_FOLDER,
                    removal_hook(pin.path()),
                );
                // An entry found in place of one cleared that couldn't go
                // back stops Apply, named (review r3 finding 4).
                if !cleared.obstructed.is_empty() {
                    let failures =
                        cleared.obstructed.iter().flat_map(|kept| kept.failures(project)).collect();
                    return Ok(NewBuilding::Kept(failures));
                }
            }
            match fs::create_dir(&building) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == std::io::ErrorKind::AlreadyExists
                        && files::holds_nothing(&building) => {}
                Err(error) => return Err(LibraryError::from_io(&building, &error)),
            }
            // Its identity from the handle that opened it, not a second
            // lookup by name (review r3 finding 1).
            Ok(NewBuilding::Made(files::opened_folder_identity(&building)?))
        })
        .await
    }

    /// Every original the plan places, snapshotted once: its identity and
    /// SHA-256 against the basis it was chosen or pinned with (D19).
    async fn snapshot_sources(
        &self,
        plan: &Plan,
    ) -> Result<Result<BTreeMap<Uuid, EntryEvidence>, Vec<(PathBuf, ItemReason)>>, LibraryError>
    {
        type Job = (Uuid, PathBuf, PathBuf, crate::ObservationFingerprint, Option<String>, bool);
        let mut wanted: BTreeMap<Uuid, (PathBuf, PathBuf, &PlanEntry)> = BTreeMap::new();
        for entry in &plan.entries {
            if let Some((root, path)) =
                self.inputs.sources.get(&entry.source_id).and_then(|source| {
                    let root =
                        self.inputs.locations.get(&source.location_id)?.path.to_path_buf().ok()?;
                    Some((root, source.path.to_path_buf().ok()?))
                })
            {
                wanted.entry(entry.source_id).or_insert((root, path, entry));
            }
        }
        let jobs: Vec<Job> = wanted
            .into_iter()
            .map(|(id, (root, path, entry))| {
                let pin = !matches!(entry.source, EntrySource::Light { .. });
                (id, root, path, entry.basis.clone(), entry.sha256.clone(), pin)
            })
            .collect();
        blocking(move || {
            let mut snapshots = BTreeMap::new();
            let mut failures = Vec::new();
            for (id, root, path, basis, sha256, pin) in jobs {
                match files::snapshot(&root, &path, &basis, sha256.as_deref(), pin) {
                    Ok(snapshot) => {
                        snapshots.insert(id, snapshot);
                    }
                    Err(reason) => failures.push((path, reason)),
                }
            }
            Ok(if failures.is_empty() { Ok(snapshots) } else { Err(failures) })
        })
        .await
    }

    /// Every patched copy the plan places, with its snapshotted original,
    /// by entry path (PREP-FR-03).
    fn planned_patches(&self, plan: &Plan) -> BTreeMap<PathBuf, PlannedPatch> {
        plan.entries
            .iter()
            .filter_map(|entry| {
                let patch = entry.patch.as_ref()?;
                let snapshot = self.snapshots.get(&entry.source_id)?;
                let patch = PlannedPatch {
                    original: snapshot.path.to_path_buf().ok()?,
                    source_sha256: snapshot.sha256.clone()?,
                    patch: patch.clone(),
                };
                Some((entry.path.clone(), patch))
            })
            .collect()
    }

    /// Snapshot, build, verify, swap against `reserved` and settle.
    async fn build(
        &mut self,
        plan: Plan,
        ticked: &BTreeSet<PathBuf>,
        reserved: &Reserved,
    ) -> Result<ApplyReport, LibraryError> {
        if let Some(report) = self.interrupted() {
            return Ok(report);
        }
        match self.snapshot_sources(&plan).await? {
            Ok(snapshots) => self.snapshots = Arc::new(snapshots),
            Err(failures) => {
                let count = self.record(failures);
                return self.end(ApplyStop::OriginalsUnverified { count }).await;
            }
        }
        self.patches = Arc::new(self.planned_patches(&plan));
        self.advance(ApplyPhase::SourcesVerified, None).await?;
        if let Some(report) = self.interrupted() {
            return Ok(report);
        }

        let identity = match self.make_building().await? {
            NewBuilding::Made(identity) => identity,
            NewBuilding::Stopped(stop) => return self.end(stop).await,
            NewBuilding::Kept(failures) => {
                let count = self.record(failures);
                return self.end(ApplyStop::BuildingNotCleared { count }).await;
            }
        };
        self.building_made = true;
        let mut expected = self.journal.expected.clone();
        expected.building = Some(identity);
        self.advance(ApplyPhase::Building, Some(expected)).await?;
        if let Some(report) = self.interrupted() {
            return Ok(report);
        }

        for entry in plan.entries {
            if self.control.canceled() {
                return self.cancel().await;
            }
            let Some(snapshot) = self.snapshots.get(&entry.source_id).cloned() else { continue };
            if let Some(stop) = self.unbound().await? {
                return self.end(stop).await;
            }
            let placing = files::Placing {
                entry: entry.clone(),
                snapshot: snapshot.clone(),
                building: self.building(),
                operation: self.journal.operation_id,
            };
            match blocking(move || Ok(files::place(&placing))).await? {
                Ok(made) => {
                    self.built.push(ManifestEntry {
                        seq: entry.seq,
                        path: NativePath::from_path(&entry.path),
                        group_id: entry.group_id,
                        night: entry.night,
                        source: entry.source,
                        placement: made.placement,
                        source_sha256: snapshot.sha256.clone().unwrap_or_default(),
                        source_fingerprint: snapshot.fingerprint.clone(),
                        written: Some(made.identity),
                        header_patch: entry.patch.map(|patch| patch.changes).unwrap_or_default(),
                        patched_sha256: made.patched_sha256,
                    });
                }
                Err(reason) => {
                    self.record(vec![(entry.path, reason)]);
                    return self.end(ApplyStop::EntryNotPlaced).await;
                }
            }
        }

        // BuildVerified: the originals still hold their snapshots and every
        // entry is still the one written, immediately before the swap.
        let (building, built, snapshots) =
            (self.building(), self.built.clone(), Arc::clone(&self.snapshots));
        let failures =
            blocking(move || Ok(files::verify_built(&building, &built, &snapshots))).await?;
        if !failures.is_empty() {
            let count = self.record(failures);
            return self.end(ApplyStop::BuildUnverified { count }).await;
        }
        let foreign = match self.foreign_inventory(ticked).await? {
            Ok(foreign) => foreign,
            Err(unreadable) => {
                let count = self.record(unreadable);
                return self.end(ApplyStop::ViewUnreadable { count }).await;
            }
        };
        self.library.catalog().record_apply_build(&self.journal, &self.built, &foreign).await?;
        self.journal.phase = ApplyPhase::BuildVerified;
        if let Some(report) = self.interrupted() {
            return Ok(report);
        }
        self.swap(reserved).await
    }

    /// The current View's files `PlateVault` didn't place, with the user's
    /// ticks; or the entries that can't be read, never a partial inventory.
    async fn foreign_inventory(
        &self,
        ticked: &BTreeSet<PathBuf>,
    ) -> Result<Result<Vec<ForeignItem>, files::Unreadable>, LibraryError> {
        let Some(installed) = &self.inputs.installed else { return Ok(Ok(Vec::new())) };
        let placed = placed(installed);
        let view = self.project.join(VIEW_FOLDER);
        let found = match blocking(move || Ok(files::foreign_files(&view, &placed))).await? {
            Ok(found) => found,
            Err(unreadable) => return Ok(Err(unreadable)),
        };
        Ok(Ok((0_u32..)
            .zip(found)
            .map(|(seq, (path, mut evidence))| {
                self.unpin(&mut evidence);
                ForeignItem {
                    seq,
                    ticked: ticked.contains(&path),
                    path: NativePath::from_path(&path),
                    evidence,
                    state: ForeignItemState::Pending,
                    reason: None,
                }
            })
            .collect()))
    }

    /// Move the old View aside, waiting for a tool that holds a file in it,
    /// and install the new one; restore the old one if that fails. First the
    /// catalog is read again: an edit or a global change committed during
    /// the build fails Apply here, the old View kept (plan §3). Then the
    /// kept files leave `View (previous)/`, which retires the previous View,
    /// whether or not a current View is there to take its place: one the
    /// user deleted still installs over no previous manifest. The wait for
    /// a tool has no limit, so after one the catalog is read once more, and
    /// an edit committed meanwhile puts the old View back and fails Apply.
    async fn swap(&mut self, reserved: &Reserved) -> Result<ApplyReport, LibraryError> {
        if !self.still_reserved(reserved).await? {
            return self.end(ApplyStop::CatalogMoved).await;
        }
        let view = self.project.join(VIEW_FOLDER);
        let previous = self.project.join(VIEW_PREVIOUS_FOLDER);
        let building = self.building();
        let expected = self.journal.expected.clone();
        let old = expected.view.is_some();
        if self.control.canceled() {
            return self.cancel().await;
        }
        if let Some(stop) = self.unbound().await? {
            return self.end(stop).await;
        }
        if let Some(stop) = self.make_way(old).await? {
            return self.end(stop).await;
        }
        if old {
            let (pin, named, view_path, previous_path) =
                (self.pin.clone(), self.named.clone(), view.clone(), previous.clone());
            let expected = expected.clone();
            let ready = blocking(move || {
                let named = bound(pin.as_deref(), &named).is_none();
                Ok(swap_ready(named, &view_path, &previous_path, &expected))
            })
            .await?;
            if let Err(stop) = ready {
                return self.end(stop).await;
            }
            if let Some(report) = self.set_old_view_aside(reserved, &view, &previous).await? {
                return Ok(report);
            }
            if let Some(report) = self.interrupted() {
                return Ok(report);
            }
        }
        // The install goes through the pin, like every write. A Project path
        // that no longer names the pinned folder stops Apply here; the old
        // View, if aside, goes back in the pinned folder, never at the path
        // (`3zacf-write-states.md` 12, 13).
        if let Some(stop) = self.unbound().await? {
            return self.stop_with_old_view_back(old, stop).await;
        }
        if let Some(report) = self.install(old, &building, &view).await? {
            return Ok(report);
        }
        self.advance(ApplyPhase::NewInstalled, None).await?;
        if let Some(report) = self.interrupted() {
            return Ok(report);
        }
        self.finish_installed().await
    }

    /// Rename the verified build to `View/`, only while `View (building)/`
    /// is the build this Apply verified and `View/` is it after
    /// ([`files::rename_held`], review r3 finding 2); else the report Apply
    /// ends with, the manifest not committed and the old View, if aside
    /// (`old`), put back.
    async fn install(
        &mut self,
        old: bool,
        building: &Path,
        view: &Path,
    ) -> Result<Option<ApplyReport>, LibraryError> {
        let Some(expected) = self.journal.expected.building.clone() else {
            return Err(LibraryError::InvalidInput("no build is recorded to install".into()));
        };
        let (rename, from, to) = (self.os.rename, building.to_path_buf(), view.to_path_buf());
        let installed =
            blocking(move || Ok(files::rename_held(rename, &from, &to, &expected))).await?;
        let (stop, failure) = match installed {
            files::HeldRename::Renamed => return Ok(None),
            files::HeldRename::Refused(error) => {
                not_installed(view, &error);
                (ApplyStop::NotInstalled, None)
            }
            files::HeldRename::NotHeld => (
                ApplyStop::BuildUnverified { count: 1 },
                Some(format!(
                    "{VIEW_BUILDING_FOLDER} is not the build this Apply verified; it is kept, and \
                     nothing is installed"
                )),
            ),
            // What is at `View/` now may be another tool's: nothing moves,
            // and the Apply stops unresolved, for the next start to settle
            // once the folders are proven (review r4 finding 3).
            files::HeldRename::Unproven(detail) => {
                return Err(LibraryError::IdentityConflict(self.unanchored(&detail)));
            }
        };
        if let Some(detail) = failure {
            let failure = ItemReason::new(ReasonCode::DestinationChanged, detail);
            self.record(vec![(building.to_path_buf(), failure)]);
        }
        if old {
            if let Err(restore) = self.restore_old_view().await? {
                return Err(restore.error("installing the new View failed"));
            }
        }
        self.end(stop).await.map(Some)
    }

    /// `text` with the pin's anchor named by the Project's own path.
    fn unanchored(&self, text: &str) -> String {
        let anchor = self.project.display().to_string();
        text.replace(&anchor, &self.named.display().to_string())
    }

    /// Move the old View aside (PREP-FR-18), recording the phase it reached;
    /// the report when Apply ended there instead: canceled while it waited,
    /// refused by the OS, or the catalog moved while it waited.
    async fn set_old_view_aside(
        &mut self,
        reserved: &Reserved,
        view: &Path,
        previous: &Path,
    ) -> Result<Option<ApplyReport>, LibraryError> {
        let (aside, waited) = self.move_old_view_aside(view, previous).await?;
        let stopped = match aside {
            Aside::Moved if waited => self.after_wait(reserved).await,
            Aside::Moved => self.advance(ApplyPhase::OldMoved, None).await.map(|()| None),
            Aside::Canceled => self.cancel().await.map(Some),
            Aside::Failed => self.end(ApplyStop::AsideFailed).await.map(Some),
            Aside::Replaced => self.end(ApplyStop::ViewReplaced).await.map(Some),
            // Nothing moves back, and the Apply stops unresolved, for the
            // next start to settle once the folders are proven (review r4
            // finding 3).
            Aside::Unproven(detail) => {
                Err(LibraryError::IdentityConflict(self.unanchored(&detail)))
            }
        };
        // The write above ended the recorded wait, whichever way it went.
        if waited {
            self.control.waiting(None);
        }
        stopped
    }

    /// One attempt to move the old View aside; while a tool holds a file in
    /// it, the journal records the wait, the control hears of it, and Apply
    /// retries until the file is released or Cancel. Whether it waited.
    /// Only the old View this Apply recorded moves: `View/` must be it
    /// before every attempt, and `View (previous)/` must be it after; else
    /// nothing moves back and Apply stops unresolved
    /// ([`files::confirm_held`], review r4 finding 3).
    async fn move_old_view_aside(
        &self,
        view: &Path,
        previous: &Path,
    ) -> Result<(Aside, bool), LibraryError> {
        let Some(expected) = self.journal.expected.view.clone() else {
            return Ok((Aside::Replaced, false));
        };
        let attempt = files::move_aside(self.os.rename, view, previous, &expected).await;
        let (aside, waited) = match attempt {
            Attempt::Ended(aside) => (aside, false),
            Attempt::Held => {
                let held = self.unpinned(&NativePath::from_path(view));
                self.library.catalog().record_apply_wait(self.journal.operation_id, &held).await?;
                self.control.waiting(Some(&self.named.join(VIEW_FOLDER)));
                let aside = files::wait_aside(
                    self.os.rename,
                    self.os.poll,
                    view,
                    previous,
                    &expected,
                    self.control,
                )
                .await;
                (aside, true)
            }
        };
        if !matches!(aside, Aside::Moved) {
            return Ok((aside, waited));
        }
        let (from, to) = (view.to_path_buf(), previous.to_path_buf());
        let confirmed = blocking(move || Ok(files::confirm_held(&from, &to, &expected))).await?;
        let aside = match confirmed {
            files::HeldRename::Renamed => Aside::Moved,
            files::HeldRename::Unproven(detail) => Aside::Unproven(detail),
            _ => Aside::Replaced,
        };
        Ok((aside, waited))
    }

    /// After waiting for a tool, with the old View aside: record the wait's
    /// end and the phase in one write, then, when the catalog moved
    /// meanwhile, put the old View back and end Failed.
    async fn after_wait(
        &mut self,
        reserved: &Reserved,
    ) -> Result<Option<ApplyReport>, LibraryError> {
        self.advance(ApplyPhase::WaitingForRelease, None).await?;
        if self.still_reserved(reserved).await? {
            self.advance(ApplyPhase::OldMoved, None).await?;
            return Ok(None);
        }
        if let Err(restore) = self.restore_old_view().await? {
            return Err(
                restore.error("the Project or the Library changed while Apply waited for a tool")
            );
        }
        self.end(ApplyStop::CatalogMoved).await.map(Some)
    }

    /// Whether the catalog, read now, still holds what this Apply reserved.
    async fn still_reserved(&self, reserved: &Reserved) -> Result<bool, LibraryError> {
        let now = self.library.catalog().apply_inputs(self.journal.project_id).await?;
        Ok(reserved.holds(&now, self.journal.operation_id))
    }

    /// End Apply with `stop` before the install, the old View first moved
    /// back when it is aside (`old`): through the pin, so in the Project's
    /// own folder, never at a path that now names another
    /// (`3zacf-write-states.md` 13).
    async fn stop_with_old_view_back(
        &mut self,
        old: bool,
        stop: ApplyStop,
    ) -> Result<ApplyReport, LibraryError> {
        if old {
            if let Err(restore) = self.restore_old_view().await? {
                return Err(restore.error("the Project folder moved during Apply"));
            }
        }
        self.end(stop).await
    }

    /// Move the old View back from `View (previous)/`, only while that is
    /// the old View this Apply moved aside and `View/` is it after
    /// ([`files::rename_held`], review r3 finding 2); why not, when it isn't
    /// put back.
    async fn restore_old_view(&self) -> Result<Result<(), NotRestored>, LibraryError> {
        let Some(expected) = self.journal.expected.view.clone() else {
            return Ok(Err(NotRestored::Replaced));
        };
        let rename = self.os.rename;
        let (from, to) = (self.project.join(VIEW_PREVIOUS_FOLDER), self.project.join(VIEW_FOLDER));
        let named = self.named.clone();
        blocking(move || {
            Ok(match files::rename_held(rename, &from, &to, &expected) {
                files::HeldRename::Renamed => Ok(()),
                files::HeldRename::Refused(error) => Err(NotRestored::Failed(error)),
                files::HeldRename::NotHeld => Err(NotRestored::Replaced),
                files::HeldRename::Unproven(detail) => Err(NotRestored::Unproven(detail.replace(
                    &from.parent().unwrap_or(&from).display().to_string(),
                    &named.display().to_string(),
                ))),
            })
        })
        .await
    }

    /// Clear `View (previous)/` for the swap: the kept files leave it
    /// ([`Run::move_kept`]), which retires its manifest. With no current
    /// View to move aside (`old` false), it must then be gone, since the
    /// commit makes the installed manifest previous: why not, if so.
    async fn make_way(&mut self, old: bool) -> Result<Option<ApplyStop>, LibraryError> {
        if let Some(stop) = self.move_kept().await? {
            return Ok(Some(stop));
        }
        if old {
            // `swap_ready` checks the name is free right before the swap.
            return Ok(None);
        }
        let previous = self.project.join(VIEW_PREVIOUS_FOLDER);
        let there = blocking(move || Ok(fs::symlink_metadata(&previous).is_ok())).await?;
        Ok(there.then_some(ApplyStop::PreviousAppeared))
    }

    /// Move what the user kept in `View (previous)/` to `View (kept)/`, so
    /// the old View can take its place (D-W110), one file at a time: each
    /// move is claimed in the journal before it starts and recorded as it
    /// ends, its kept leftover then Moved, so an interruption leaves no move
    /// unaccounted for ([`Run::settle_kept_claims`]). A kept file a Move
    /// review's interruption left moved aside is put back first
    /// ([`Run::put_back_kept`]). One gone from disk is named in the report
    /// (D-W137). Once the folder is gone its manifest retires. A file that
    /// can't move fails Apply with the old View in place: why, if so.
    async fn move_kept(&mut self) -> Result<Option<ApplyStop>, LibraryError> {
        if let Some(stop) = self.put_back_kept().await? {
            return Ok(Some(stop));
        }
        let project = self.project.clone();
        let kept = match blocking(move || Ok(files::kept_files(&project))).await? {
            Ok(kept) => kept,
            Err(unreadable) => {
                let count = self.record(unreadable);
                return Ok(Some(ApplyStop::PreviousUnreadable { count }));
            }
        };
        let catalog = self.library.catalog();
        let (project_id, operation_id) = (self.journal.project_id, self.journal.operation_id);
        let mut failed = Vec::new();
        for relative in kept {
            if let Some(stop) = self.unbound().await? {
                return Ok(Some(stop));
            }
            let path = NativePath::from_path(&Path::new(VIEW_PREVIOUS_FOLDER).join(&relative));
            let left = match self.move_one_kept(&relative, &path).await? {
                files::Kept::Moved => true,
                files::Kept::Unproven(to, reason) => {
                    failed.push((to, reason));
                    true
                }
                files::Kept::Missing => {
                    if !self.kept_missing.contains(&path) {
                        self.kept_missing.push(path.clone());
                    }
                    true
                }
                files::Kept::Failed(reason) => {
                    failed.push((self.project.join(VIEW_PREVIOUS_FOLDER).join(&relative), reason));
                    false
                }
            };
            catalog.record_kept_move(project_id, operation_id, &path, left).await?;
        }
        // The kept files the sheet found gone are named once (D-W137).
        for path in &self.kept_missing {
            catalog.record_kept_move(project_id, operation_id, path, true).await?;
        }
        let Some(pin) = self.pin.clone() else { return Ok(Some(ApplyStop::ProjectFolderReplaced)) };
        let cleared =
            blocking(move || Ok(files::clear_previous(&pin, removal_hook(pin.path())))).await?;
        // A folder found in place of an emptied one that couldn't go back
        // under its name is named in the report (`3zacf-write-states.md`).
        for kept in &cleared.obstructed {
            failed.extend(kept.failures(&self.project));
        }
        let gone = cleared.gone;
        if !failed.is_empty() {
            let count = self.record(failed);
            return Ok(Some(ApplyStop::KeptNotMoved { count }));
        }
        if gone {
            catalog.retire_previous_view(project_id).await?;
        }
        Ok(None)
    }

    /// Put back each kept file the sheet found gone from its name that an
    /// interrupted Move review left moved aside beside it, where the volume
    /// has no no-replace rename ([`files::restore_leftover`]), so it is kept
    /// under its own name and never moves into `View (kept)/` hidden. One
    /// whose name another entry took meanwhile is kept under the visible
    /// name beside it, and named in the report. Either is no longer gone.
    /// One that can't be put back fails Apply before anything moves.
    async fn put_back_kept(&mut self) -> Result<Option<ApplyStop>, LibraryError> {
        let gone: Vec<PreviousItem> = self
            .inputs
            .leftovers
            .iter()
            .filter(|item| self.kept_missing.contains(&item.path))
            .cloned()
            .collect();
        let project = self.project.clone();
        let restored = blocking(move || {
            Ok(gone
                .into_iter()
                .filter_map(|item| {
                    let relative = files::in_previous(&item.path)?;
                    Some((item.path, files::restore_leftover(&project, &relative, &item.evidence)))
                })
                .collect::<Vec<_>>())
        })
        .await?;
        let mut failed = Vec::new();
        for (path, outcome) in restored {
            let at = self.project.join(path.relative_path().unwrap_or_default());
            match outcome {
                Ok(files::Restored::Untouched) => continue,
                Ok(files::Restored::Back(mut evidence)) => {
                    self.unpin(&mut evidence);
                    let project_id = self.journal.project_id;
                    let catalog = self.library.catalog();
                    catalog.record_previous_item_evidence(project_id, &path, &evidence).await?;
                }
                Ok(files::Restored::Renamed(visible)) => {
                    let detail = format!(
                        "{} was taken; the file is kept as {}",
                        at.display(),
                        visible.display()
                    );
                    let renamed = (
                        self.project.join(visible),
                        ItemReason::new(ReasonCode::DestinationOccupied, detail),
                    );
                    self.record(vec![renamed]);
                }
                Err(error) => {
                    failed.push((at, ItemReason::new(ReasonCode::WriteFailed, error.to_string())));
                    continue;
                }
            }
            self.kept_missing.retain(|missing| *missing != path);
        }
        if failed.is_empty() {
            return Ok(None);
        }
        let count = self.record(failed);
        Ok(Some(ApplyStop::KeptNotMoved { count }))
    }

    /// Move the kept file at `relative` in `View (previous)/` (`path` from
    /// the Project folder) to the first free name in `View (kept)/`, claimed
    /// before the move starts; a name taken meanwhile is claimed afresh with
    /// the next number.
    async fn move_one_kept(
        &self,
        relative: &Path,
        path: &NativePath,
    ) -> Result<files::Kept, LibraryError> {
        let mut number = 1;
        loop {
            let (project, at) = (self.project.clone(), relative.to_path_buf());
            let ready =
                match blocking(move || Ok(files::prepare_kept(&project, &at, number))).await? {
                    Ok(ready) => ready,
                    Err(ended) => return Ok(ended),
                };
            let claim = KeptMove {
                path: path.clone(),
                kept: NativePath::from_path(&Path::new(VIEW_KEPT_FOLDER).join(&ready.kept)),
                evidence: {
                    let mut evidence = ready.evidence.clone();
                    self.unpin(&mut evidence);
                    evidence
                },
            };
            self.library.catalog().claim_kept_move(self.journal.operation_id, &claim).await?;
            let tried = ready.number;
            let project = self.project.clone();
            if let Ok(ended) = blocking(move || Ok(files::move_one_kept(&project, &ready))).await? {
                return Ok(ended);
            }
            // The kept name was taken meanwhile: claim the next one.
            let Some(next) = tried.checked_add(1) else {
                let reason =
                    ItemReason::new(ReasonCode::DestinationOccupied, "no kept name is left");
                return Ok(files::Kept::Failed(reason));
            };
            number = next;
        }
    }

    /// Settle the kept moves this Apply claimed and an interruption left
    /// unrecorded, before its recovery ends it: a file that left with its
    /// kept name holding it is recorded Moved; one that left without is
    /// gone from disk, and its kept leftover stays for the next Apply to
    /// name (D-W137); one still in `View (previous)/` stays there, the
    /// unfinished copy an interrupted copy left under its claimed kept name
    /// removed ([`files::settle_kept_claim`]). One put back under a visible
    /// name, its own being taken, stays too and is named in the report.
    async fn settle_kept_claims(&mut self) -> Result<(), LibraryError> {
        let catalog = self.library.catalog();
        let (project_id, operation_id) = (self.journal.project_id, self.journal.operation_id);
        for claim in catalog.kept_move_claims(operation_id).await? {
            let (project, claimed) = (self.project.clone(), claim.clone());
            let settled =
                blocking(move || Ok(files::settle_kept_claim(&project, &claimed))).await?;
            let left = match settled {
                Ok(files::ClaimedKept::Moved) => true,
                Ok(files::ClaimedKept::Gone | files::ClaimedKept::Stayed) => false,
                Ok(files::ClaimedKept::Renamed(at)) => {
                    let detail = format!(
                        "{} was taken; the file stays as {}",
                        claim.path.display(),
                        at.display()
                    );
                    self.record(vec![(
                        at,
                        ItemReason::new(ReasonCode::DestinationOccupied, detail),
                    )]);
                    false
                }
                Err(detail) => return Err(LibraryError::IdentityConflict(detail)),
            };
            catalog.record_kept_move(project_id, operation_id, &claim.path, left).await?;
        }
        Ok(())
    }

    /// Move each pending ticked foreign file into the new View, recording
    /// its outcome right after (e6tgr). Its destination is claimed before
    /// the move starts, and only when it is free, as `begin()` does: a file
    /// already there is never claimed, so a resumed move can't take it for
    /// its own unfinished copy, and the name is taken.
    async fn move_foreign_items(
        &self,
        foreign: &mut [ForeignItem],
        placed: BTreeSet<PathBuf>,
    ) -> Result<(), LibraryError> {
        let catalog = self.library.catalog();
        let operation_id = self.journal.operation_id;
        let (view, previous) =
            (self.project.join(VIEW_FOLDER), self.project.join(VIEW_PREVIOUS_FOLDER));
        let placed = Arc::new(placed);
        let claimed = catalog.apply_foreign_claims(operation_id).await?;
        // An item an earlier attempt at this Apply recorded stays as it is.
        for item in foreign.iter_mut().filter(|item| item.state == ForeignItemState::Pending) {
            let journaled = claimed.contains(&item.seq);
            if item.ticked && !journaled {
                let (into, pending) = (view.clone(), item.clone());
                if blocking(move || Ok(files::foreign_destination_taken(&into, &pending))).await? {
                    item.state = ForeignItemState::Failed;
                    item.reason = Some(ForeignItemFailure::NameTaken);
                    catalog.record_apply_foreign(operation_id, item).await?;
                    continue;
                }
                catalog.claim_apply_foreign(operation_id, item.seq).await?;
            }
            let (from, into, placed, pending) =
                (previous.clone(), view.clone(), Arc::clone(&placed), item.clone());
            *item = blocking(move || {
                Ok(files::move_foreign(&from, &into, &placed, &pending, journaled))
            })
            .await?;
            catalog.record_apply_foreign(operation_id, item).await?;
        }
        Ok(())
    }

    /// From `NewInstalled` on Apply ends Applied: commit the manifest, move
    /// the ticked foreign files and retire the old View.
    async fn finish_installed(&mut self) -> Result<ApplyReport, LibraryError> {
        let library = self.library;
        let catalog = library.catalog();
        if before(self.journal.phase, ApplyPhase::ManifestCommitted) {
            catalog.commit_apply(&self.journal).await?;
            self.journal.phase = ApplyPhase::ManifestCommitted;
            if let Some(report) = self.interrupted() {
                return Ok(report);
            }
        }
        let inputs = catalog.apply_inputs(self.journal.project_id).await?;
        let mut foreign = catalog.apply_foreign_items(self.journal.operation_id).await?;
        if before(self.journal.phase, ApplyPhase::ForeignTransferred) {
            self.still_root().await?;
            let placed = inputs.installed.as_ref().map(placed).unwrap_or_default();
            self.move_foreign_items(&mut foreign, placed).await?;
            self.advance(ApplyPhase::ForeignTransferred, None).await?;
            if let Some(report) = self.interrupted() {
                return Ok(report);
            }
        }
        let applied = inputs
            .installed
            .as_ref()
            .filter(|manifest| manifest.generation == self.journal.generation);
        if let Some(manifest) = applied.filter(|_| for_siril(&inputs)) {
            self.still_root().await?;
            self.install_siril(&inputs, manifest).await?;
        }
        let delivered = applied.map(Delivered::of).unwrap_or_default();
        let Some(old) = inputs.previous.clone() else {
            let report = self.report(Some(ApplyOutcome::Applied), foreign, Vec::new(), delivered);
            catalog.settle_apply(&self.journal, &[], true, &report).await?;
            return Ok(report);
        };
        if before(self.journal.phase, ApplyPhase::RetiringPrevious) {
            self.advance(ApplyPhase::RetiringPrevious, None).await?;
            if let Some(report) = self.interrupted() {
                return Ok(report);
            }
        }
        let sources = files::Original::all(&inputs);
        self.still_root().await?;
        let Some(pin) = self.pin.clone() else {
            return Err(LibraryError::IdentityConflict(format!(
                "{} isn't held as the Project folder, so its old View isn't retired",
                self.named.display()
            )));
        };
        let retired = blocking(move || {
            Ok(files::retire(&pin, &old.entries, &sources, removal_hook(pin.path())))
        })
        .await?;
        // An entry found in place of an old one that couldn't go back is
        // named, and `View (previous)/` stays (review r3 findings 3 and 4).
        let project = self.project.clone();
        self.record(retired.obstructed.iter().flat_map(|kept| kept.failures(&project)).collect());
        let mut leftovers = retired.leftovers;
        for item in &mut leftovers {
            self.unpin(&mut item.evidence);
        }
        let report = self.report(Some(ApplyOutcome::Applied), foreign, leftovers, delivered);
        catalog.settle_apply(&self.journal, &report.leftovers, retired.gone, &report).await?;
        Ok(report)
    }
}

impl Run<'_> {
    /// Link Siril's working sets to the installed View (PREP-FR-17,
    /// PREP-AC-37), only to files the View holds.
    async fn install_siril(
        &self,
        inputs: &ApplyInputs,
        manifest: &ViewManifest,
    ) -> Result<(), LibraryError> {
        let sets = plan::siril_sets(&inputs.basis, &inputs.metadata)
            .map_err(|blocker| refusal(&[blocker]))?;
        let view: Vec<(PathBuf, crate::EntrySource)> = manifest
            .entries
            .iter()
            .filter_map(|entry| Some((entry.path.to_path_buf().ok()?, entry.source)))
            .collect();
        let project = self.project.clone();
        blocking(move || {
            Ok(siril::install(&project, &sets, &view)
                .map_err(|(path, error)| LibraryError::from_io(&path, &error)))
        })
        .await?
    }
}

/// The OS refused to install the new View: its error goes to the log; the
/// report carries [`ApplyStop::NotInstalled`].
fn not_installed(view: &Path, error: &std::io::Error) {
    tracing::warn!(view = %view.display(), %error, "the new View couldn't be installed");
}

/// Why the old View didn't go back from `View (previous)/`.
enum NotRestored {
    /// The OS refused the rename; the next start tries again.
    Failed(std::io::Error),
    /// `View (previous)/` is not the old View this Apply moved aside: it is
    /// kept there, and nothing is put at `View/`.
    Replaced,
    /// After the rename, `View/` is not the old View: nothing moves back,
    /// and the account names both folders (review r4 finding 3).
    Unproven(String),
}

impl NotRestored {
    /// The error Apply breaks off with after `context`, naming both folders.
    fn error(&self, context: &str) -> LibraryError {
        LibraryError::IdentityConflict(match self {
            Self::Failed(error) => format!(
                "{context}; restoring the old View failed ({error}); PlateVault restores it at \
                 the next start"
            ),
            Self::Replaced => format!(
                "{context}; {VIEW_PREVIOUS_FOLDER} is not the old View this Apply moved aside, \
                 so it is kept there and nothing is put at {VIEW_FOLDER}"
            ),
            Self::Unproven(detail) => format!("{context}; {detail}"),
        })
    }
}

/// Whether Apply goes on to its next write step: only while it holds the
/// pinned Project folder and the Project path `named` still names it; else
/// the stop that ends Apply there (PREP-FR-06, PREP-AC-02, review r1 and r2
/// finding 1).
///
/// Design (`3zacf-write-states.md`): no write depends on this check. Every
/// write and removal goes through the pin ([`files::Pin::path`]), which
/// resolves to the folder the check proved whatever the path names now, so
/// a folder put at the path is never written in. This check only keeps
/// Apply from installing a View, or settling one, in a folder the Project's
/// path no longer names.
fn bound(pin: Option<&files::Pin>, named: &Path) -> Option<ApplyStop> {
    if pin.is_some_and(|pin| pin.named(named)) {
        return None;
    }
    tracing::warn!(folder = %named.display(), "the Project folder moved since Apply's check");
    Some(ApplyStop::ProjectFolderReplaced)
}

/// The Project path still names the pinned folder (`named`), `View/` is
/// still the one this Apply recorded, and `View (previous)/` is free, right
/// before the swap; else why not, with the folder logged.
fn swap_ready(
    named: bool,
    view: &Path,
    previous: &Path,
    expected: &ExpectedTree,
) -> Result<(), ApplyStop> {
    let is = files::is_folder;
    let refuse = |folder: &Path, stop: ApplyStop| {
        tracing::warn!(folder = %folder.display(), ?stop, "Apply won't swap the View");
        Err(stop)
    };
    if !named {
        return refuse(view, ApplyStop::ProjectFolderReplaced);
    }
    if !expected.view.as_ref().is_some_and(|identity| is(view, identity)) {
        return refuse(view, ApplyStop::ViewReplaced);
    }
    if fs::symlink_metadata(previous).is_ok() {
        return refuse(previous, ApplyStop::PreviousAppeared);
    }
    Ok(())
}

/// Whether a Move review of the leftover `item` already ended, though an
/// interruption kept it from being recorded: `View/` holds the file's
/// bytes and nothing of it stays in `View (previous)/`
/// ([`files::leftover_moved`]).
fn leftover_moved(project: &Path, item: &PreviousItem) -> bool {
    files::in_previous(&item.path)
        .is_some_and(|relative| files::leftover_moved(project, &relative, &item.evidence))
}

/// Move one reviewed leftover from `View (previous)/` into `View/` at the
/// same place, once it is still the recorded file, never over an entry.
/// Its review first puts back a file an interrupted move left moved aside
/// ([`put_back_leftover`]).
fn move_leftover(project: &Path, item: &PreviousItem) -> Result<(), LibraryError> {
    let relative = files::in_previous(&item.path).ok_or_else(|| {
        LibraryError::InvalidInput(format!("{} is not in View (previous)/", item.path.display()))
    })?;
    let from = project.join(VIEW_PREVIOUS_FOLDER).join(&relative);
    let to_root = project.join(VIEW_FOLDER);
    let now = observe_entry(&from)?;
    if !same_identity(&now.fingerprint.identity, &item.evidence.fingerprint.identity)
        || now.sha256 != item.evidence.sha256
        || now.kind != item.evidence.kind
    {
        return Err(LibraryError::InvalidInput(format!(
            "{} changed since it was left in View (previous)/",
            from.display()
        )));
    }
    let folder = relative.parent().unwrap_or_else(|| Path::new(""));
    transfer::ensure_folder(&to_root, folder)
        .map_err(|reason| LibraryError::InvalidInput(reason.detail))?;
    transfer::rename_noreplace(&from, &to_root.join(&relative)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            LibraryError::InvalidInput(format!("View/ already holds {}", relative.display()))
        } else {
            LibraryError::from_io(&from, &error)
        }
    })
}

/// Put the leftover `item` back at its name where an interrupted move into
/// `View/` left it moved aside beside it ([`files::restore_leftover`]), so
/// its review acts on it there and no later Apply keeps it hidden. Returns
/// the file's evidence once put back, which its record then takes: on a
/// volume without a no-replace rename it is a copy with an identity of its
/// own; `None` when nothing was moved aside.
///
/// # Errors
/// `InvalidInput` for a path outside `View (previous)/`, or when its name
/// was taken meanwhile, so it stays under the visible name beside it the
/// error names; the put-back's I/O error.
fn put_back_leftover(
    project: &Path,
    item: &PreviousItem,
) -> Result<Option<EntryEvidence>, LibraryError> {
    let relative = files::in_previous(&item.path).ok_or_else(|| {
        LibraryError::InvalidInput(format!("{} is not in View (previous)/", item.path.display()))
    })?;
    match files::restore_leftover(project, &relative, &item.evidence) {
        Ok(files::Restored::Untouched) => Ok(None),
        Ok(files::Restored::Back(evidence)) => Ok(Some(*evidence)),
        Ok(files::Restored::Renamed(at)) => Err(LibraryError::InvalidInput(format!(
            "{} was taken while it was moved aside; it stays as {}",
            item.path.display(),
            at.display()
        ))),
        Err(error) => {
            Err(LibraryError::from_io(&project.join(VIEW_PREVIOUS_FOLDER).join(&relative), &error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Capability, CapabilityEvidence, CapabilityProof, GroupKeywords, InputBehavior, ProfileKind,
        ProjectBasis, ProjectLifecycle,
    };

    /// PREP-FR-03 (D-W122): one patched copy carrying three corrected fields
    /// reports three corrected values and one patched copy, so swapping the
    /// two counts fails.
    #[test]
    fn one_copy_with_three_corrected_fields_lists_three_values() {
        let basis = ProjectBasis {
            mode: ViewMode::Copies,
            keywords: GroupKeywords::default(),
            groups: Vec::new(),
        };
        let field = |name: &str, header: &str, catalog: &str| CorrectedField {
            field: name.into(),
            keywords: Vec::new(),
            header: Some(header.into()),
            catalog: Some(catalog.into()),
        };
        let patch = [
            field("object", "M 1", "NGC 7000"),
            field("telescope", "A", "RedCat 51"),
            field("filter", "Ha", "H-alpha"),
        ];
        let source = EntrySource::Light { capture_key: Uuid::nil(), asset_id: Uuid::nil() };
        let entry = |seq: u32, header_patch: Vec<CorrectedField>| ManifestEntry {
            seq,
            path: NativePath::from_path(Path::new(&format!("frame-{seq}.fits"))),
            group_id: None,
            night: None,
            source,
            placement: EntryPlacement::Copy,
            source_sha256: String::new(),
            source_fingerprint: crate::ObservationFingerprint {
                identity: FileIdentity {
                    volume: crate::VolumeIdentity {
                        filesystem: "apfs".into(),
                        stable_id: None,
                        file_ids_stable: true,
                        case: crate::PathSensitivity::Sensitive,
                        normalization: crate::PathSensitivity::Sensitive,
                    },
                    file_id: None,
                },
                size_bytes: 0,
                modified_ns: 0,
                content_sha256: None,
            },
            written: None,
            header_patch,
            patched_sha256: None,
        };
        let manifest = ViewManifest {
            project_id: Uuid::nil(),
            generation: 1,
            state: crate::ManifestState::Installed,
            operation_id: Uuid::nil(),
            desired_revision: 1,
            basis,
            entries: vec![entry(1, patch.to_vec()), entry(2, Vec::new())],
        };
        let delivered = Delivered::of(&manifest);
        assert_eq!(
            (delivered.corrected_values, delivered.patched_copies),
            (3, 1),
            "{:#?}",
            delivered.corrected
        );
        let fields: Vec<&str> =
            delivered.corrected.iter().map(|value| value.field.as_str()).collect();
        assert_eq!(fields, ["equipment", "filter", "object"]);
    }

    #[allow(clippy::unnecessary_wraps)]
    fn developer_mode_off(_folder: &Path) -> std::io::Result<SymlinkCapability> {
        Ok(SymlinkCapability::DeveloperModeOff)
    }

    #[allow(clippy::unnecessary_wraps)]
    fn no_links(_folder: &Path) -> std::io::Result<SymlinkCapability> {
        Ok(SymlinkCapability::Unsupported)
    }

    #[allow(clippy::unnecessary_wraps)]
    fn links_available(_folder: &Path) -> std::io::Result<SymlinkCapability> {
        Ok(SymlinkCapability::Available)
    }

    /// A generic application profile whose input behaviour is `behavior`,
    /// with an `Input` proof recorded when `proven`.
    fn profile(behavior: InputBehavior, proven: bool) -> Profile {
        let proofs = if proven {
            vec![CapabilityProof {
                capability: Capability::Input,
                evidence: "opens View/ read-only".into(),
            }]
        } else {
            Vec::new()
        };
        Profile {
            id: Uuid::new_v4(),
            name: "Generic".into(),
            kind: ProfileKind::Generic,
            executable: None,
            args: Vec::new(),
            correction_route: crate::CorrectionRoute::default(),
            capability_evidence: CapabilityEvidence { input_behavior: behavior, proofs },
            revision: 1,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// The blockers of a Project in `mode` whose View opens in `profile`,
    /// where symlinks can be made.
    fn blockers_with(parent: &Path, mode: ViewMode, profile: Option<Profile>) -> Vec<ApplyBlocker> {
        let os = Os { symlinks: links_available, ..Os::SYSTEM };
        check(&ApplyInputs { profile, ..inputs(parent, mode) }, os).blockers
    }

    /// PREP-AC-11 for `behavior`: Symlinks is refused naming the input-write
    /// risk, with the profile and its behaviour for the sheet's Use copies
    /// offer, and its own stable code concerning the profile. The refusal
    /// changes neither the mode nor any file.
    fn assert_input_write_risk_refused(behavior: InputBehavior) {
        let temp = tempfile::tempdir().unwrap();
        let profile = profile(behavior, false);
        let blockers = blockers_with(temp.path(), ViewMode::Symlinks, Some(profile.clone()));
        assert_eq!(
            blockers,
            [ApplyBlocker::InputWriteRisk { profile_id: profile.id, input_behavior: behavior }]
        );
        let error = refusal(&blockers);
        assert_eq!(error.code().as_str(), "input_write_risk");
        assert_eq!(error.response(None, None).identity, Some(profile.id));
        assert!(fs::read_dir(temp.path()).unwrap().next().is_none(), "nothing was built");
    }

    #[test]
    fn symlinks_mode_refuses_a_profile_whose_input_behaviour_is_unknown() {
        assert_input_write_risk_refused(InputBehavior::Unknown);
    }

    #[test]
    fn symlinks_mode_refuses_a_write_prone_profile() {
        assert_input_write_risk_refused(InputBehavior::WriteProne);
    }

    /// Only read-only input with its recorded proof lets Symlinks through;
    /// a read-only claim without one is still the risk (D04).
    #[test]
    fn symlinks_mode_takes_a_profile_evidenced_read_only() {
        let temp = tempfile::tempdir().unwrap();
        let proven = profile(InputBehavior::ReadOnly, true);
        assert_eq!(blockers_with(temp.path(), ViewMode::Symlinks, Some(proven)), Vec::new());
        let unproven = profile(InputBehavior::ReadOnly, false);
        assert_eq!(
            blockers_with(temp.path(), ViewMode::Symlinks, Some(unproven.clone())),
            [ApplyBlocker::InputWriteRisk {
                profile_id: unproven.id,
                input_behavior: InputBehavior::ReadOnly
            }]
        );
    }

    /// Copies never hands the application an original, so the profile's
    /// input behaviour doesn't refuse it.
    #[test]
    fn copies_mode_takes_a_profile_whose_input_behaviour_is_unknown() {
        let temp = tempfile::tempdir().unwrap();
        let unknown = profile(InputBehavior::Unknown, false);
        assert_eq!(blockers_with(temp.path(), ViewMode::Copies, Some(unknown)), Vec::new());
    }

    /// PREP-AC-11's precondition is a profile: a Project with none set
    /// meets no input-write refusal.
    #[test]
    fn symlinks_mode_without_a_profile_meets_no_input_write_refusal() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(blockers_with(temp.path(), ViewMode::Symlinks, None), Vec::new());
    }

    /// Apply delivers corrections by the Project's profile's
    /// `correction_route`, the field the Applications page shows, and by
    /// the default route only when the Project has no profile.
    #[test]
    fn apply_takes_the_correction_route_of_the_projects_profile() {
        let temp = tempfile::tempdir().unwrap();
        let profile = profile(InputBehavior::ReadOnly, true);
        let shown = profile.correction_route;
        let with = ApplyInputs { profile: Some(profile), ..inputs(temp.path(), ViewMode::Copies) };
        assert_eq!(correction_route(&with), shown);
        let without = inputs(temp.path(), ViewMode::Copies);
        assert_eq!(correction_route(&without), crate::CorrectionRoute::default());
    }

    fn inputs(parent: &Path, mode: ViewMode) -> ApplyInputs {
        ApplyInputs {
            project_id: Uuid::new_v4(),
            name: "NGC 7000".into(),
            lifecycle: ProjectLifecycle::Open,
            desired_revision: 1,
            subjects: 1,
            rigs: 1,
            parent: Some(NativePath::from_path(parent)),
            basis: ProjectBasis { mode, keywords: GroupKeywords::default(), groups: Vec::new() },
            basis_digest: String::new(),
            unsettled: Vec::new(),
            not_ready: Vec::new(),
            metadata: BTreeMap::new(),
            corrected: BTreeMap::new(),
            sources: BTreeMap::new(),
            locations: BTreeMap::new(),
            names: BTreeMap::new(),
            installed: None,
            previous: None,
            leftovers: Vec::new(),
            running: None,
            profile: None,
            failed_building: None,
            installed_view: None,
            owned_root: None,
        }
    }

    /// Windows with Developer Mode off: a Symlinks Project is refused with
    /// its own error and no other link kind is tried; Copies isn't.
    #[test]
    fn symlinks_mode_without_developer_mode_refuses_with_its_own_error() {
        let temp = tempfile::tempdir().unwrap();
        let os = Os { symlinks: developer_mode_off, ..Os::SYSTEM };
        let checked = check(&inputs(temp.path(), ViewMode::Symlinks), os);
        assert_eq!(checked.blockers, [ApplyBlocker::SymlinksUnavailable]);
        let error = refusal(&checked.blockers);
        assert!(matches!(error, LibraryError::SymlinksUnavailable(_)));
        assert_eq!(error.code().as_str(), "symlinks_unavailable");
        assert!(error.to_string().contains("Developer Mode"));
        assert_eq!(check(&inputs(temp.path(), ViewMode::Copies), os).blockers, Vec::new());
        assert!(fs::read_dir(temp.path()).unwrap().next().is_none(), "nothing was built");
    }

    /// PREP-AC-03, distinct from PREP-AC-08: a processing location whose
    /// filesystem holds no links is its own blocker and code, naming the
    /// folder and never Developer Mode; Copies is still offered there.
    #[test]
    fn symlinks_mode_on_a_volume_without_links_refuses_naming_the_folder() {
        let temp = tempfile::tempdir().unwrap();
        let os = Os { symlinks: no_links, ..Os::SYSTEM };
        let checked = check(&inputs(temp.path(), ViewMode::Symlinks), os);
        let parent = NativePath::from_path(temp.path());
        assert_eq!(checked.blockers, [ApplyBlocker::LinksUnsupported { path: parent.clone() }]);
        assert!(!checked.blockers[0].describe().contains("Developer Mode"));
        let error = refusal(&checked.blockers);
        assert_eq!(error.code().as_str(), "links_unsupported");
        assert_eq!(error.response(None, None).scope, Some(parent));
        assert_eq!(check(&inputs(temp.path(), ViewMode::Copies), os).blockers, Vec::new());
    }

    /// A Siril profile whose input behaviour is unknown.
    fn siril() -> Profile {
        Profile { kind: ProfileKind::Siril, ..profile(InputBehavior::Unknown, false) }
    }

    /// PREP-FR-17, PREP-AC-03/08: Siril's sets are symlinks in either View
    /// mode, so a Siril Project in Copies mode is refused wherever symlinks
    /// can't be made, with the same blocker a Symlinks Project meets.
    #[test]
    fn a_siril_project_in_copies_mode_needs_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let copies =
            || ApplyInputs { profile: Some(siril()), ..inputs(temp.path(), ViewMode::Copies) };
        let off = Os { symlinks: developer_mode_off, ..Os::SYSTEM };
        assert_eq!(check(&copies(), off).blockers, [ApplyBlocker::SymlinksUnavailable]);
        let none = Os { symlinks: no_links, ..Os::SYSTEM };
        assert_eq!(
            check(&copies(), none).blockers,
            [ApplyBlocker::LinksUnsupported { path: NativePath::from_path(temp.path()) }]
        );
        let able = Os { symlinks: links_available, ..Os::SYSTEM };
        assert_eq!(check(&copies(), able).blockers, Vec::new());
    }

    /// A folder in `Processing/Siril/` where a set's link goes refuses
    /// Apply naming it; Apply never replaces what it didn't make.
    #[test]
    fn a_siril_folder_apply_didnt_make_refuses_apply() {
        let temp = tempfile::tempdir().unwrap();
        let inputs =
            ApplyInputs { profile: Some(siril()), ..inputs(temp.path(), ViewMode::Copies) };
        let siril_root = siril::root(&project_folder(&inputs).unwrap());
        fs::create_dir_all(siril_root.parent().unwrap()).unwrap();
        fs::write(&siril_root, b"not a folder").unwrap();
        let os = Os { symlinks: links_available, ..Os::SYSTEM };
        assert!(check(&inputs, os).blockers.contains(&ApplyBlocker::ProjectFolderOccupied {
            path: NativePath::from_path(&siril_root),
        }));
    }

    /// A blocker's wire tag is its refusal's code, so the sheet words the
    /// symlink and input-write blockers by their `err_library_<code>`
    /// messages.
    #[test]
    fn each_symlink_blocker_is_tagged_as_its_refusal_code() {
        let path = NativePath::from_path(Path::new("/Volumes/EXFAT/Processing"));
        let risk = ApplyBlocker::InputWriteRisk {
            profile_id: Uuid::new_v4(),
            input_behavior: InputBehavior::Unknown,
        };
        for blocker in
            [ApplyBlocker::SymlinksUnavailable, ApplyBlocker::LinksUnsupported { path }, risk]
        {
            let tag = serde_json::to_value(&blocker).unwrap()["blocker"].clone();
            let code = refusal(std::slice::from_ref(&blocker)).code();
            assert_eq!(tag, code.as_str());
        }
    }

    #[test]
    fn a_folder_that_holds_no_file_is_an_unavailable_location_without_os_text() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing");
        let blocker = symlink_blocker(&missing, files::probe_symlinks(&missing)).unwrap();
        let ApplyBlocker::ProcessingLocationUnavailable { detail, .. } = blocker else {
            panic!("{blocker:?}")
        };
        assert!(!detail.contains("os error"), "{detail}");
    }

    #[test]
    fn the_footprint_counts_clones_apart_from_copies() {
        let footprint = ViewFootprint::of([
            (EntryPlacement::Symlink, 7),
            (EntryPlacement::Clone, 10),
            (EntryPlacement::Copy, 5),
        ]);
        assert_eq!(footprint, ViewFootprint { frames: 2, bytes: 15, cloned: 1 });
    }

    /// PREP-AC-25: a Copies entry is a clone in the sheet only where its
    /// original's volume clones into the processing location; a second
    /// volume, or a Symlinks entry, is never one. One probe per volume.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn the_sheet_counts_a_copy_as_a_clone_only_where_its_volume_clones() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static PROBES: AtomicUsize = AtomicUsize::new(0);
        fn same_volume(_original: &Path, _folder: &Path) -> bool {
            PROBES.fetch_add(1, Ordering::SeqCst);
            true
        }
        fn other_volume(_original: &Path, _folder: &Path) -> bool {
            false
        }
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("Light_001.fits");
        fs::write(&original, b"light").unwrap();
        let asset = Uuid::new_v4();
        let sources = BTreeMap::from([(
            asset,
            persistence_library::SourcePath {
                location_id: Uuid::new_v4(),
                path: NativePath::from_path(&original),
            },
        )]);
        let entry = |placement| PlanEntry {
            seq: 0,
            path: PathBuf::from("Lights/Light_001.fits"),
            group_id: None,
            night: None,
            source: crate::EntrySource::Light { capture_key: asset, asset_id: asset },
            source_id: asset,
            placement,
            basis: inventory::probe_fingerprint(&original).unwrap(),
            sha256: None,
            patch: None,
        };
        let clones = |probe: fn(&Path, &Path) -> bool, folder| Clones {
            folder,
            probe,
            volumes: BTreeMap::new(),
        };
        let mut same = clones(same_volume, Some(temp.path()));
        assert_eq!(same.placement(&entry(EntryPlacement::Copy), &sources), EntryPlacement::Clone);
        assert_eq!(same.placement(&entry(EntryPlacement::Copy), &sources), EntryPlacement::Clone);
        assert_eq!(PROBES.load(Ordering::SeqCst), 1, "one probe per volume");
        let symlink = same.placement(&entry(EntryPlacement::Symlink), &sources);
        assert_eq!(symlink, EntryPlacement::Symlink);
        let mut other = clones(other_volume, Some(temp.path()));
        assert_eq!(other.placement(&entry(EntryPlacement::Copy), &sources), EntryPlacement::Copy);
        let mut unchosen = clones(same_volume, None);
        let unplaced = unchosen.placement(&entry(EntryPlacement::Copy), &sources);
        assert_eq!(unplaced, EntryPlacement::Copy);
    }

    /// A chosen location whose free space can't be read is an error, not
    /// "no location".
    #[test]
    fn an_unreadable_free_space_is_reported_apart_from_no_location() {
        let folder = Path::new("/processing");
        let failing = |_: &Path| Err(std::io::Error::other("volume gone"));
        assert_eq!(free_space(Some(folder), failing), (None, true));
        assert_eq!(free_space(None, failing), (None, false));
        assert_eq!(free_space(Some(folder), |_| Ok(7)), (Some(7), false));
    }

    #[test]
    fn other_blockers_refuse_as_invalid_input() {
        assert!(matches!(
            refusal(&[ApplyBlocker::NoProcessingLocation]),
            LibraryError::InvalidInput(_)
        ));
    }

    /// J23 S10: a frame's rig fields list as one Equipment value; any other
    /// field lists as is.
    #[test]
    fn a_frame_lists_its_rig_fields_as_one_equipment_value() {
        let change = |field: &str, header: Option<&str>, catalog: &str| CorrectedField {
            field: field.into(),
            keywords: Vec::new(),
            header: header.map(Into::into),
            catalog: Some(catalog.into()),
        };
        let row = |field: &str, header: Option<&str>, corrected: &str| {
            (field.to_owned(), header.map(Into::into), Some(corrected.to_owned()))
        };
        let cases = [
            (vec![change("object", None, "NGC 7000")], vec![row("object", None, "NGC 7000")]),
            (
                vec![
                    change("telescope", None, "RedCat 51"),
                    change("camera", None, "ZWO ASI2600MM Pro"),
                    change("focalLengthMm", None, "250.0"),
                ],
                vec![row("equipment", None, "RedCat 51")],
            ),
            (
                vec![
                    change("camera", Some("ASI"), "ZWO ASI2600MM Pro"),
                    change("filter", None, "Ha"),
                ],
                vec![row("filter", None, "Ha"), row("equipment", Some("ASI"), "ZWO ASI2600MM Pro")],
            ),
            (vec![change("focalLengthMm", None, "250.0")], vec![row("equipment", None, "250.0")]),
            (Vec::new(), Vec::new()),
        ];
        for (changes, expected) in cases {
            assert_eq!(listed(&changes), expected, "{changes:#?}");
        }
    }

    /// PREP-FR-06: a drive whose folders have no stable ID (FAT, `exFAT`)
    /// can't tell the Project's own folder from another at its path, so a
    /// volume-only identity never proves it and the check refuses Apply.
    #[test]
    fn a_volume_only_identity_never_proves_the_projects_folder() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("NGC 7000");
        fs::create_dir(&folder).unwrap();
        let now = observe_folder_identity(&folder).unwrap();
        let volume_only = FileIdentity {
            volume: crate::VolumeIdentity { file_ids_stable: false, ..now.volume.clone() },
            file_id: None,
        };
        assert!(same_identity(&volume_only, &volume_only), "the volume alone matches");
        assert!(!proves_folder(&volume_only, &volume_only));
        assert!(proves_folder(&now, &now));
        let mut inputs = inputs(temp.path(), ViewMode::Copies);
        inputs.owned_root = Some((NativePath::from_path(&folder), volume_only));
        let checked = check(&inputs, Os::SYSTEM);
        assert_eq!(checked.root, Some(ProjectRoot::Unrelated));
        assert!(checked.blockers.contains(&ApplyBlocker::ProjectFolderOccupied {
            path: NativePath::from_path(&folder)
        }));
    }

    /// PREP-FR-06, PREP-AC-02: a folder put at the path after the check
    /// proved the Project's own is neither adopted nor cleared, not even of
    /// its empty folders; the proven folder is cleared after its identity
    /// is recorded.
    #[test]
    fn a_folder_swapped_in_after_the_check_is_left_untouched() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("NGC 7000");
        let empty = folder.join(VIEW_PREVIOUS_FOLDER).join("a/b");
        fs::create_dir_all(&empty).unwrap();
        let other = temp.path().join("other");
        fs::create_dir(&other).unwrap();
        let proven_other = observe_folder_identity(&other).unwrap();

        let refused = prepare_tree(&folder, true, ProjectRoot::Owned, Some(&proven_other));
        assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
        assert!(empty.is_dir(), "the swapped-in folder kept its empty folders");
        let refused = prepare_tree(&folder, true, ProjectRoot::Owned, None);
        assert!(refused.is_err() && empty.is_dir());

        let proven = observe_folder_identity(&folder).unwrap();
        let (expected, _pin) =
            prepare_tree(&folder, true, ProjectRoot::Owned, Some(&proven)).unwrap();
        assert!(proves_folder(&expected.root_identity, &proven));
        // Review r1 finding 3: only where a held handle binds the removal
        // (Linux, macOS) is the proven folder's empty `View (previous)/`
        // cleared; elsewhere it is kept, failing closed.
        let cleared = cfg!(any(target_os = "linux", target_os = "macos"));
        assert_eq!(!folder.join(VIEW_PREVIOUS_FOLDER).exists(), cleared);
        assert_eq!(empty.is_dir(), !cleared);
    }

    /// PREP-AC-02: the Project folder `root`, holding `View (previous)/a/b`
    /// empty, pinned as the proven one.
    fn emptied_previous(root: &Path) -> files::Pin {
        fs::create_dir_all(root.join(VIEW_PREVIOUS_FOLDER).join("a/b")).unwrap();
        let proven = observe_folder_identity(root).unwrap();
        files::Pin::prove(root, &proven).expect("a temp folder pins")
    }

    /// PREP-FR-06, PREP-AC-02 (review r2 finding 1): a write through the pin
    /// lands in the folder the check proved, even after that folder was
    /// renamed and another put at its path; the pin says the path no longer
    /// names it, and the folder at the path gets nothing.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_write_through_the_pin_never_reaches_a_folder_put_at_the_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("NGC 7000");
        let pin = emptied_previous(&root);
        assert!(pin.named(&root));
        let renamed = temp.path().join("renamed");
        fs::rename(&root, &renamed).unwrap();
        fs::create_dir(&root).unwrap();
        fs::create_dir(pin.path().join(VIEW_BUILDING_FOLDER)).unwrap();
        fs::write(pin.path().join(VIEW_BUILDING_FOLDER).join("Light.fits"), b"ours").unwrap();
        assert!(!pin.named(&root), "the path names another folder now");
        assert!(renamed.join(VIEW_BUILDING_FOLDER).join("Light.fits").is_file());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0, "the folder at the path got nothing");
    }

    /// PREP-FR-06: a folder made for a New Project is pinned only while it
    /// is still empty; one already holding anything is never taken for it.
    #[test]
    fn only_an_empty_new_folder_is_pinned() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("NGC 7000");
        fs::create_dir_all(folder.join("Processing")).unwrap();
        assert!(files::Pin::made(&folder).is_none());
        fs::remove_dir(folder.join("Processing")).unwrap();
        assert_eq!(files::Pin::made(&folder).is_some(), cfg!(any(unix, windows)));
    }

    /// PREP-FR-06, PREP-AC-02: the Project folder renamed during cleanup,
    /// and an unrelated folder put at its path, leaves that folder and its
    /// empty folders untouched; the cleanup stays in the Project's own.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_project_folder_renamed_during_cleanup_leaves_the_folder_at_its_path_untouched() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("NGC 7000");
        let pin = emptied_previous(&root);
        let renamed = temp.path().join("renamed");
        let unrelated = root.join(VIEW_PREVIOUS_FOLDER).join("a/b");
        let mut swapped = false;
        let cleared = files::remove_empty_folders_in_with(&pin, VIEW_PREVIOUS_FOLDER, |_, _| {
            if !std::mem::replace(&mut swapped, true) {
                fs::rename(&root, &renamed).unwrap();
                fs::create_dir_all(&unrelated).unwrap();
            }
        });
        assert!(swapped);
        assert!(cleared.obstructed.is_empty(), "{cleared:?}");
        assert!(unrelated.is_dir(), "the unrelated folder kept its empty folders");
        assert!(!renamed.join(VIEW_PREVIOUS_FOLDER).exists(), "the Project's own was cleared");
    }

    /// PREP-FR-06, PREP-AC-02: a folder above the Project folder renamed
    /// during cleanup, and another put at its path, is left untouched.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_parent_renamed_during_cleanup_leaves_the_folder_at_its_path_untouched() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().join("Processing");
        let root = parent.join("NGC 7000");
        let pin = emptied_previous(&root);
        let unrelated = root.join(VIEW_PREVIOUS_FOLDER).join("a/b");
        let mut swapped = false;
        let cleared = files::remove_empty_folders_in_with(&pin, VIEW_PREVIOUS_FOLDER, |_, _| {
            if !std::mem::replace(&mut swapped, true) {
                fs::rename(&parent, temp.path().join("old")).unwrap();
                fs::create_dir_all(&unrelated).unwrap();
            }
        });
        assert!(swapped);
        assert!(cleared.obstructed.is_empty(), "{cleared:?}");
        assert!(unrelated.is_dir(), "the unrelated folder kept its empty folders");
    }

    /// PREP-AC-02 (review r4 finding 5): a folder holding a file put inside
    /// `View (previous)/` during cleanup, in place of one the cleanup found
    /// empty, is kept at its name, untouched, and returned; the found empty
    /// folder, moved away, is not chased.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_folder_holding_a_file_moved_in_during_cleanup_is_kept_and_reported() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("NGC 7000");
        let pin = emptied_previous(&root);
        let theirs = temp.path().join("theirs");
        fs::create_dir(&theirs).unwrap();
        fs::write(theirs.join("notes.txt"), b"theirs").unwrap();
        let inner = root.join(VIEW_PREVIOUS_FOLDER).join("a");
        let mut swapped = false;
        let cleared = files::remove_empty_folders_in_with(&pin, VIEW_PREVIOUS_FOLDER, |_, _| {
            if !std::mem::replace(&mut swapped, true) {
                fs::rename(&inner, temp.path().join("aside")).unwrap();
                fs::rename(&theirs, &inner).unwrap();
            }
        });
        assert!(swapped);
        assert_eq!(fs::read(inner.join("notes.txt")).unwrap(), b"theirs", "it stays");
        assert!(!cleared.gone, "{cleared:?}");
        assert_eq!(
            cleared.obstructed,
            [files::Obstruction {
                original: Path::new(VIEW_PREVIOUS_FOLDER).join("a"),
                kept_as: None
            }]
        );
    }

    /// PREP-AC-02 (review r4 finding 5): a folder holding a file put in
    /// place of one the cleanup found empty, after its last check of the
    /// name and before the removal, is never removed: the kernel refuses to
    /// remove a folder that holds anything, and it is returned, at its name.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_folder_holding_a_file_swapped_in_after_the_last_check_is_never_removed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("NGC 7000");
        let pin = emptied_previous(&root);
        let leaf = root.join(VIEW_PREVIOUS_FOLDER).join("a/b");
        let theirs = temp.path().join("theirs");
        fs::create_dir(&theirs).unwrap();
        fs::write(theirs.join("notes.txt"), b"theirs").unwrap();
        let mut swapped = false;
        let cleared = files::remove_empty_folders_in_with(&pin, VIEW_PREVIOUS_FOLDER, |step, _| {
            if step == files::Removal::Checked && !std::mem::replace(&mut swapped, true) {
                fs::rename(&leaf, temp.path().join("found")).unwrap();
                fs::rename(&theirs, &leaf).unwrap();
            }
        });
        assert!(swapped);
        assert_eq!(fs::read(leaf.join("notes.txt")).unwrap(), b"theirs", "it stays at its name");
        assert!(temp.path().join("found").is_dir(), "the found folder, moved away, is not chased");
        assert_eq!(
            cleared.obstructed,
            [files::Obstruction {
                original: Path::new(VIEW_PREVIOUS_FOLDER).join("a/b"),
                kept_as: None
            }]
        );
    }

    /// Nothing is pinned, so nothing is cleared, unless the folder is the
    /// proven one.
    #[test]
    fn cleanup_removes_nothing_in_a_folder_not_proven() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("NGC 7000");
        emptied_previous(&root);
        let other = temp.path().join("other");
        fs::create_dir(&other).unwrap();
        let other = observe_folder_identity(&other).unwrap();
        assert!(files::Pin::prove(&root, &other).is_none());
        assert!(root.join(VIEW_PREVIOUS_FOLDER).join("a/b").is_dir());
    }

    /// PREP-FR-06, B3 (review r3 finding 1): the identity a New root's
    /// journal records is the folder Apply pinned, read from the pin, so a
    /// folder put at the path after `mkdir` is never pinned under another
    /// folder's identity.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_new_root_records_the_folder_it_pinned() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("NGC 7000");
        let made = temp.path().join("made");
        let swap = || {
            fs::rename(&folder, &made).unwrap();
            fs::create_dir(&folder).unwrap();
        };
        let (expected, pin) =
            prepare_tree_with(&folder, true, ProjectRoot::New, None, swap, |_, _| {}).unwrap();
        assert!(pin.named(&folder), "the folder now at the path is the one pinned");
        let pinned = observe_folder_identity(&folder).unwrap();
        assert!(
            same_identity(&pinned, &expected.root_identity),
            "the journal records the pinned folder: {:?} is not {:?}",
            expected.root_identity,
            pinned
        );
        let moved = observe_folder_identity(&made).unwrap();
        assert!(!same_identity(&moved, &expected.root_identity), "not the one moved away");
    }

    /// Whether any entry below `root` has a removal's hidden name.
    fn holds_an_aside(root: &Path) -> bool {
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
                if entry.file_name().to_string_lossy().starts_with(".pv-clearing-") {
                    return true;
                }
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    folders.push(entry.path());
                }
            }
        }
        false
    }

    /// PREP-AC-02 (review r4 finding 5): clearing empty folders never moves
    /// a folder to a hidden name, so a stop at any step leaves every folder
    /// under the name it had.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_cleared_folder_is_never_moved_aside() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("NGC 7000");
        let pin = emptied_previous(&root);
        let mut hidden = Vec::new();
        let cleared =
            files::remove_empty_folders_in_with(&pin, VIEW_PREVIOUS_FOLDER, |step, at| {
                if holds_an_aside(&root) {
                    hidden.push((step, at.to_path_buf()));
                }
            });
        assert!(hidden.is_empty(), "a folder was under a hidden name at {hidden:?}");
        assert!(cleared.gone && cleared.obstructed.is_empty(), "{cleared:?}");
    }

    /// PREP-AC-02 (review r4 finding 5): a folder found holding a file in
    /// place of each of two emptied ones, while an empty `View (previous)/`
    /// is cleared, is kept at its name, and the refusal names both.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn every_blocked_folder_is_named_in_the_refusal() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("NGC 7000");
        let leaves = ["a/b", "c/d"].map(|leaf| Path::new(VIEW_PREVIOUS_FOLDER).join(leaf));
        for leaf in &leaves {
            fs::create_dir_all(root.join(leaf)).unwrap();
        }
        let proven = observe_folder_identity(&root).unwrap();
        let mut swapped = Vec::new();
        let refused = prepare_tree_with(
            &root,
            true,
            ProjectRoot::Owned,
            Some(&proven),
            || {},
            |step, at| {
                if step != files::Removal::Checked
                    || !leaves.iter().any(|leaf| leaf == at)
                    || swapped.contains(&at.to_path_buf())
                {
                    return;
                }
                swapped.push(at.to_path_buf());
                let name = root.join(at);
                fs::rename(&name, temp.path().join(format!("found {}", swapped.len()))).unwrap();
                fs::create_dir(&name).unwrap();
                fs::write(name.join("notes.txt"), b"theirs").unwrap();
            },
        );
        let message = format!("{:?}", refused.expect_err("two folders were kept"));
        for leaf in &leaves {
            let name = root.join(leaf);
            assert!(message.contains(&name.display().to_string()), "{leaf:?}: {message}");
            assert_eq!(fs::read(name.join("notes.txt")).unwrap(), b"theirs");
        }
    }

    /// A rename that, once a marker is in its folder, lets another tool put
    /// a folder of its own at the destination right after renaming.
    fn rename_then_replaced(from: &Path, to: &Path) -> std::io::Result<()> {
        crate::custody::transfer::rename_noreplace(from, to)?;
        let parent = to.parent().unwrap();
        if fs::remove_file(parent.join("replace after rename")).is_ok() {
            fs::rename(to, parent.join("moved by the tool")).unwrap();
            fs::create_dir(to).unwrap();
            fs::write(to.join("theirs.txt"), b"theirs").unwrap();
        }
        Ok(())
    }

    /// PREP-FR-06 (review r4 finding 3): when the destination of a checked
    /// rename is found to be another folder after it, that folder is never
    /// renamed back: it may be one another tool put at its chosen name.
    #[test]
    fn a_destination_replaced_after_a_rename_is_never_moved_back() {
        let temp = tempfile::tempdir().unwrap();
        let (from, to) = (temp.path().join("View"), temp.path().join("View (previous)"));
        fs::create_dir(&from).unwrap();
        let expected = observe_folder_identity(&from).unwrap();
        fs::write(temp.path().join("replace after rename"), b"").unwrap();
        let held = files::rename_held(rename_then_replaced, &from, &to, &expected);
        assert!(!matches!(held, files::HeldRename::Renamed), "{held:?}");
        assert_eq!(
            fs::read(to.join("theirs.txt")).unwrap(),
            b"theirs",
            "the folder put at the destination stays there"
        );
        assert!(!from.exists(), "nothing was moved to the source name");
    }
}
