// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Handoff: the application a Project's View opens in (spec 069 PREP-FR-01,
//! PREP-FR-02, PREP-FR-10, PREP-AC-10, PREP-AC-15; RES-FR-07; D19).
//!
//! [`Library::profile_check`] says whether a profile's executable can run.
//! [`detect_applications`] finds installed applications in standard places.
//! [`Library::open_view`] re-verifies every entry of the applied View against
//! its Apply snapshot and only then hands the View to the profile's
//! application. A launch is never a success signal for processing and changes
//! no Project state, so a failed launch leaves the Project as it was.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use persistence_library::ApplyInputs;
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;
use workflow_profiles::{validate_executable, ExecutablePath};

use crate::apply::files;
use crate::custody::{link_reads, observe_entry, observe_source, same_identity};
use crate::inventory::observe_folder_identity;
use crate::layout::{self, VIEW_FOLDER};
use crate::library::{blocking, Library};
use crate::{
    DetectedApplication, EntryKind, EntryPlacement, EntrySource, ExecutableStatus, FileIdentity,
    LibraryError, NativePath, Profile, ProfileCheck, ProfileKind, ViewDrift, ViewStatus,
};

/// What an application is started with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewLaunch {
    pub profile_id: Uuid,
    /// Only [`workflow_profiles::validate_executable`] makes one: a stored
    /// path is checked where it is read, never handed to the OS raw.
    pub executable: ExecutablePath,
    /// One entry per launch argument, `{view}` already replaced. Native
    /// strings, so a path that isn't valid text reaches the application as is.
    pub args: Vec<OsString>,
    pub view: PathBuf,
    /// The folder the application starts in: Siril's working sets in
    /// `Processing/Siril/`, so it never writes into `View/` (PREP-FR-07);
    /// the View for every other application.
    pub working: PathBuf,
}

/// The OS launch the shells supply; tests supply a fake.
pub trait ViewLauncher: Send + Sync {
    /// Start the application and return once it is started, not when it ends.
    ///
    /// # Errors
    /// The OS failure message.
    fn launch(&self, launch: &ViewLaunch) -> Result<(), String>;
}

/// One lock per Project that an Open holds from its verification through the
/// start of the application's process, and that an Apply holds while it
/// reserves the Project: an Apply can't swap `View/` under a verified Open,
/// and an Open that starts later sees the reservation.
static VIEW_SWAPS: LazyLock<Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Mutex::default);

/// Wait for the Project's View to be free of an Open or an Apply's reservation.
pub(crate) async fn view_swap_guard(project_id: Uuid) -> OwnedMutexGuard<()> {
    let lock = Arc::clone(
        VIEW_SWAPS.lock().unwrap_or_else(PoisonError::into_inner).entry(project_id).or_default(),
    );
    lock.lock_owned().await
}

/// What an Open's verification stands on; a launch is made only while the
/// catalog still says the same.
#[derive(Debug, Eq, PartialEq)]
struct Stamp {
    desired_revision: crate::Revision,
    generation: Option<crate::Revision>,
    installed_view: Option<FileIdentity>,
    profile: Option<(Uuid, crate::Revision)>,
}

impl Stamp {
    fn of(inputs: &ApplyInputs) -> Self {
        Self {
            desired_revision: inputs.desired_revision,
            generation: inputs.installed.as_ref().map(|manifest| manifest.generation),
            installed_view: inputs.installed_view.clone(),
            profile: inputs.profile.as_ref().map(|profile| (profile.id, profile.revision)),
        }
    }
}

/// How many changed entries a refusal names; the rest are counted.
const NAMED: usize = 5;

/// A profile's stored executable as the launcher takes it: its native path,
/// through the one executable-path rule.
///
/// # Errors
/// `InvalidField` on `profile` for a path that is not valid here or not a full
/// path.
pub(crate) fn launch_executable(stored: &NativePath) -> Result<ExecutablePath, LibraryError> {
    validate_executable(stored.to_path_buf()?).map_err(|error| {
        LibraryError::invalid_field("profile", format!("{}: {error}", error.code()))
    })
}

fn executable_status(executable: Option<&NativePath>) -> ExecutableStatus {
    let Some(executable) = executable else { return ExecutableStatus::NotConfigured };
    let Ok(path) = executable.to_path_buf() else { return ExecutableStatus::Missing };
    // A relative name would resolve against whatever directory the caller
    // happens to be in, and the launcher starts in the View: check and launch
    // must name one program, so only a full path counts.
    if validate_executable(&path).is_err() {
        return ExecutableStatus::Missing;
    }
    match fs::metadata(&path) {
        Err(_) => ExecutableStatus::Missing,
        Ok(meta) if !meta.is_file() => ExecutableStatus::NotAFile,
        Ok(meta) if !runnable(&path, &meta) => ExecutableStatus::NotExecutable,
        Ok(_) => ExecutableStatus::Ready,
    }
}

/// Whether this process may execute `path`: the kernel's answer for its
/// effective user and groups, not just whether any execute bit is set.
#[cfg(unix)]
fn runnable(path: &Path, meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
        && rustix::fs::accessat(
            rustix::fs::CWD,
            path,
            rustix::fs::Access::EXEC_OK,
            rustix::fs::AtFlags::EACCESS,
        )
        .is_ok()
}

// shortcut: Windows has no execute bit; a file there is taken as runnable and
// a failed start surfaces at launch. Upgrade when Open needs a pre-flight.
#[cfg(not(unix))]
fn runnable(_path: &Path, _meta: &fs::Metadata) -> bool {
    true
}

/// The id a manifest entry's original is found by in the catalog's sources.
fn source_id(source: &EntrySource) -> Uuid {
    match source {
        EntrySource::Light { asset_id, .. } | EntrySource::CalibrationFrame { asset_id, .. } => {
            *asset_id
        }
        EntrySource::Master { master_id, .. } => *master_id,
    }
}

impl Library {
    /// Every profile by name, once each application in `detected` is a
    /// profile too (PREP-FR-01). Every read of the list goes through this, so
    /// what a page shows never depends on which page was opened first.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be written or read.
    pub async fn profiles_after_detection(
        &self,
        detected: &[DetectedApplication],
    ) -> Result<Vec<Profile>, LibraryError> {
        self.catalog().record_detected_applications(detected).await?;
        self.catalog().profiles().await
    }

    /// Whether profile `id`'s executable can be started (PREP-AC-10).
    ///
    /// # Errors
    /// `NotFound` for an unknown profile.
    pub async fn profile_check(&self, id: Uuid) -> Result<ProfileCheck, LibraryError> {
        let profile = self.catalog().profile(id).await?;
        let executable = profile.executable;
        let status = blocking(move || Ok(executable_status(executable.as_ref()))).await?;
        Ok(ProfileCheck { profile_id: id, executable: status })
    }

    /// The launch Open would make, once it has proven what the application
    /// will read: each symlink is still the one Apply wrote and its original
    /// still holds its snapshot, each copy still holds the bytes it was
    /// proven to hold, by digest (PREP-FR-10, PREP-AC-15, D19).
    ///
    /// # Errors
    /// `NotFound` without an applied View; `InvalidInput` on field `profile`
    /// with no application chosen; `SourceUnavailable` for an executable that
    /// can't run; `IdentityConflict` naming the entries that changed or whose
    /// original is offline, with nothing launched.
    pub async fn verify_view_launch(&self, project_id: Uuid) -> Result<ViewLaunch, LibraryError> {
        self.verified(project_id).await.map(|(launch, _)| launch)
    }

    async fn verified(&self, project_id: Uuid) -> Result<(ViewLaunch, Stamp), LibraryError> {
        let inputs = self.catalog().apply_inputs(project_id).await?;
        if inputs.running.is_some() {
            return Err(LibraryError::IdentityConflict(
                "an Apply is changing the View; open it when that has finished".into(),
            )
            .concerning(project_id));
        }
        let stamp = Stamp::of(&inputs);
        let Some(installed) = inputs.installed.clone() else {
            return Err(LibraryError::NotFound("the Project has no applied View".into())
                .concerning(project_id));
        };
        let Some(profile) = inputs.profile.clone() else {
            return Err(LibraryError::invalid_field("profile", "no application is chosen")
                .concerning(project_id));
        };
        let project = layout::project_folder(
            &inputs
                .parent
                .as_ref()
                .ok_or_else(|| {
                    LibraryError::InvalidInput("no processing location is chosen".into())
                })?
                .to_path_buf()?,
            &inputs.name,
        )?;
        let view = project.join(VIEW_FOLDER);
        // Every tool works in `Processing/<Tool>/`, never in `View/`
        // (PREP-FR-07); a Project applied before that folder existed gets it
        // here, unless a link or file is in the way.
        let tool = layout::tool_folder(profile.kind, &profile.name);
        let working = project.join(layout::PROCESSING_FOLDER).join(&tool);
        installed_view_proven(project_id, &view, inputs.installed_view.as_ref()).await?;
        let status = executable_status(profile.executable.as_ref());
        let Some(executable) =
            profile.executable.as_ref().filter(|_| status == ExecutableStatus::Ready)
        else {
            return Err(LibraryError::SourceUnavailable(format!(
                "{} can't be started: its executable is {}",
                profile.name,
                match status {
                    ExecutableStatus::NotConfigured => "not chosen",
                    ExecutableStatus::Missing
                        if profile
                            .executable
                            .as_ref()
                            .and_then(|path| path.to_path_buf().ok())
                            .is_some_and(|path| !path.is_absolute()) =>
                    {
                        "not a full path"
                    }
                    ExecutableStatus::Missing => "missing",
                    ExecutableStatus::NotAFile => "not a file",
                    ExecutableStatus::NotExecutable => "not executable",
                    ExecutableStatus::Ready => "ready",
                }
            ))
            .concerning(profile.id));
        };
        let executable = launch_executable(executable)?;

        let originals = self.originals(project_id, &inputs, &installed).await?;
        let entries = installed.entries.clone();
        let check_view = view.clone();
        let drift = blocking(move || Ok(drift(&check_view, &entries, &originals))).await?;
        if !drift.is_empty() {
            let total = drift.len();
            let named = drift.iter().take(NAMED).map(Drifted::describe).collect::<Vec<_>>();
            let more = drift.len().saturating_sub(NAMED);
            let tail = if more > 0 { format!(" and {more} more") } else { String::new() };
            let changed = ViewDrift {
                entries: drift.into_iter().take(NAMED).map(|entry| entry.path).collect(),
                more: u32::try_from(more).unwrap_or(u32::MAX),
            };
            // The View reads unverified until a later Open finds the bytes
            // back or a new Apply replaces it (PREP-FR-10).
            self.catalog().record_view_drift(project_id, installed.generation, &changed).await?;
            return Err(LibraryError::ViewDrift {
                drift: Box::new(changed),
                detail: format!("{total} entries changed since Apply: {}{tail}", named.join(", ")),
            }
            .concerning(project_id));
        }
        self.catalog().clear_view_drift(project_id, installed.generation).await?;
        let made = project.clone();
        blocking(move || crate::apply::make_tool_folders(&made, &tool)).await?;
        let args = view_args(&profile, &view);
        Ok((ViewLaunch { profile_id: profile.id, executable, args, view, working }, stamp))
    }

    /// Verify the applied View, then hand it to the profile's application.
    /// Success means the application started; it is never a statement about
    /// processing (RES-FR-07), and no Project state changes either way.
    ///
    /// # Errors
    /// As [`Self::verify_view_launch`]; `SourceUnavailable` when the OS
    /// refuses the launch.
    pub async fn open_view(
        &self,
        project_id: Uuid,
        launcher: &dyn ViewLauncher,
    ) -> Result<(), LibraryError> {
        // Held until the process has started: no Apply swaps the View between
        // what was verified and what the application is handed.
        let _swaps = view_swap_guard(project_id).await;
        let (launch, stamp) = self.verified(project_id).await?;
        let now = self.catalog().apply_inputs(project_id).await?;
        if now.running.is_some() || Stamp::of(&now) != stamp {
            return Err(LibraryError::IdentityConflict(
                "the View or its application changed while it was being checked; open it again"
                    .into(),
            )
            .concerning(project_id));
        }
        launcher.launch(&launch).map_err(|error| {
            LibraryError::SourceUnavailable(format!(
                "{} did not start: {error}",
                launch.executable.as_path().display()
            ))
            .concerning(launch.profile_id)
        })
    }

    /// Whether the Project's applied View is verified or unverified after a
    /// refused Open (PREP-FR-10).
    ///
    /// # Errors
    /// `NotFound` without an applied View.
    pub async fn view_status(&self, project_id: Uuid) -> Result<ViewStatus, LibraryError> {
        self.catalog().view_status(project_id).await
    }

    /// The Project's `View/` folder, for Reveal View.
    ///
    /// # Errors
    /// `NotFound` when the Project has no View on disk.
    pub async fn view_folder(&self, project_id: Uuid) -> Result<NativePath, LibraryError> {
        let inputs = self.catalog().apply_inputs(project_id).await?;
        // A folder named `View` the user made is not the Project's View.
        if inputs.installed.is_none() {
            return Err(LibraryError::NotFound("the Project has no applied View".into())
                .concerning(project_id));
        }
        let parent = inputs
            .parent
            .as_ref()
            .ok_or_else(|| LibraryError::NotFound("no processing location is chosen".into()))?;
        let view = layout::project_folder(&parent.to_path_buf()?, &inputs.name)?.join(VIEW_FOLDER);
        // The folder Apply installed, not whatever is at its name now.
        let (folder, installed_view) = (view.clone(), inputs.installed_view.clone());
        let installed =
            blocking(move || Ok(installed_root(&folder, installed_view.as_ref()).is_ok())).await?;
        if !installed {
            return Err(LibraryError::NotFound("the Project has no View on disk".into())
                .concerning(project_id));
        }
        Ok(NativePath::from_path(&view))
    }
}

impl Library {
    /// Each symlink entry of `installed` with what the catalog and the latest
    /// archive repoint say it must read.
    async fn originals(
        &self,
        project_id: Uuid,
        inputs: &ApplyInputs,
        installed: &crate::ViewManifest,
    ) -> Result<Vec<Original>, LibraryError> {
        // Links installed or repointed since Apply (archive): the latest
        // repoint, not the Apply snapshot, says what each link reads now.
        let linked: BTreeSet<Uuid> = installed
            .entries
            .iter()
            .filter(|entry| entry.placement == EntryPlacement::Symlink)
            .map(|entry| source_id(&entry.source))
            .collect();
        let repoints: BTreeMap<u32, (Repointed, String)> = self
            .catalog()
            .kept_view_links(Some(project_id), &linked)
            .await?
            .into_iter()
            .filter(|record| record.link.generation == installed.generation)
            .filter_map(|record| {
                let digest = record.repointed_sha256?;
                record.repointed.map(|r| (record.link.seq, (r, digest)))
            })
            .collect();
        let originals: Vec<_> = installed
            .entries
            .iter()
            .filter(|entry| entry.placement == EntryPlacement::Symlink)
            .map(|entry| {
                let id = source_id(&entry.source);
                let source = inputs.sources.get(&id);
                let root = source
                    .and_then(|source| inputs.locations.get(&source.location_id))
                    .and_then(|location| location.path.to_path_buf().ok());
                let path = source.and_then(|source| source.path.to_path_buf().ok());
                // A repoint names where the link reads now; the catalog must
                // agree with it, or the record and the link have diverged.
                let (repoint, repoint_sha256) = match repoints.get(&entry.seq).cloned() {
                    Some((repoint, digest)) => (Some(repoint), Some(digest)),
                    None => (None, None),
                };
                let agrees = repoint.as_ref().is_none_or(|(location, target, _)| {
                    let (Some(source), Some(root)) = (source, &root) else { return false };
                    let (Ok(now), Ok(target)) = (source.path.to_path_buf(), target.to_path_buf())
                    else {
                        return false;
                    };
                    source.location_id == *location && root.join(now) == root.join(target)
                });
                Original { id, root, path, entry: entry.clone(), repoint, repoint_sha256, agrees }
            })
            .collect();
        Ok(originals)
    }
}

/// The latest archive repoint of a kept link: the location and path it reads
/// and its identity.
type Repointed = (Uuid, NativePath, FileIdentity);

/// One symlink entry with what the catalog says it must read.
struct Original {
    id: Uuid,
    root: Option<PathBuf>,
    /// Below `root`.
    path: Option<PathBuf>,
    entry: crate::ManifestEntry,
    repoint: Option<Repointed>,
    /// What the archive recorded the repoint's target to hold.
    repoint_sha256: Option<String>,
    /// The catalog's path is the repoint's target, if there is a repoint.
    agrees: bool,
}

impl Original {
    fn target(&self) -> Option<PathBuf> {
        Some(self.root.as_ref()?.join(self.path.as_ref()?))
    }

    /// The link at `link` is the one written (or repointed) and reads the
    /// catalog's original, checked without following it (PREP-FR-10).
    fn link_holds(&self, link: &Path) -> bool {
        let identity = match &self.repoint {
            Some((_, _, identity)) => Some(identity),
            None => self.entry.written.as_ref(),
        };
        let (Some(identity), Some(target)) = (identity, self.target()) else { return false };
        self.agrees
            && observe_entry(link).is_ok_and(|now| {
                matches!(now.kind, EntryKind::Link { .. })
                    && same_identity(&now.fingerprint.identity, identity)
                    && link_reads(&now, &target)
            })
    }

    /// The digest the link's target must hold: the archive's record for a
    /// repointed link, else what Apply proved.
    fn expected_sha256(&self) -> &str {
        self.repoint_sha256.as_deref().unwrap_or(&self.entry.source_sha256)
    }

    /// The original still holds what Apply proved. A repointed link reads
    /// the archive's copy, which must hold the digest the archive recorded
    /// for it (STO-FR-06), in its own file and time.
    fn original_holds(&self) -> bool {
        let (Some(root), Some(path)) = (&self.root, &self.path) else { return false };
        if self.repoint.is_some() {
            return observe_source(root, path).is_ok_and(|now| {
                now.kind == EntryKind::File && now.sha256.as_deref() == Some(self.expected_sha256())
            });
        }
        // The file Apply snapshotted must still be there, a pin's included.
        // Content identity decides, not the modification time: bytes restored
        // in place keep the file and read the recorded digest (PREP-FR-10), so a
        // changed stat with the same bytes is accepted after the re-hash.
        let (fingerprint, sha256) = (&self.entry.source_fingerprint, &self.entry.source_sha256);
        observe_source(root, path).is_ok_and(|now| {
            now.kind == EntryKind::File
                && same_identity(&now.fingerprint.identity, &fingerprint.identity)
                && now.fingerprint.size_bytes == fingerprint.size_bytes
                && now.sha256.as_deref() == Some(sha256.as_str())
        })
    }
}

/// `View/` is the folder Apply installed, told apart from any other folder.
///
/// # Errors
/// `NotFound` when the installed folder is not proven.
async fn installed_view_proven(
    project_id: Uuid,
    view: &Path,
    installed_view: Option<&FileIdentity>,
) -> Result<(), LibraryError> {
    let (root, installed_view) = (view.to_path_buf(), installed_view.cloned());
    if let Err(why) = blocking(move || Ok(installed_root(&root, installed_view.as_ref()))).await? {
        return Err(LibraryError::NotFound(format!(
            "the View at {} {why}; apply the View again to open it",
            view.display()
        ))
        .concerning(project_id));
    }
    Ok(())
}

/// Whether `root` is the folder Apply installed as `View/`: a real folder, not
/// a link or a replacement, whose folder ID matches the one Apply recorded.
/// A volume whose folders have no stable ID (FAT, `exFAT`) can't tell two
/// folders on one drive apart, so a volume-only match proves nothing.
///
/// # Errors
/// Why the folder is not proven, as words that follow "the View at ...".
fn installed_root(root: &Path, installed: Option<&FileIdentity>) -> Result<(), &'static str> {
    let Some(installed) = installed else { return Err("has no record of what Apply installed") };
    let Ok(meta) = fs::symlink_metadata(root) else { return Err("can't be read") };
    if fs_pathsafe::is_link_or_junction_metadata(&meta) || !meta.is_dir() {
        return Err("is not the folder Apply installed");
    }
    if !installed.volume.file_ids_stable || installed.file_id.is_none() {
        return Err("is on a drive whose folders can't be told apart (such as FAT or exFAT)");
    }
    let Ok(now) = observe_folder_identity(root) else { return Err("can't be read") };
    if !same_identity(&now, installed) {
        return Err("is not the folder Apply installed");
    }
    Ok(())
}

/// `{view}` is spliced into its argument as the OS holds the path, so a View
/// whose path isn't valid text still launches unaltered.
fn view_args(profile: &crate::Profile, view: &Path) -> Vec<OsString> {
    profile.launch_args(view.as_os_str())
}

/// A View entry that no longer matches its Apply snapshot.
struct Drifted {
    /// View-relative, or as recorded when it isn't a path inside the View.
    path: NativePath,
    inside: bool,
}

impl Drifted {
    fn describe(&self) -> String {
        if self.inside {
            self.path.display()
        } else {
            format!("{} (not a path inside the View)", self.path.display())
        }
    }
}

/// The entries the application would read that no longer match their Apply
/// snapshot, by View-relative path.
fn drift(view: &Path, entries: &[crate::ManifestEntry], originals: &[Original]) -> Vec<Drifted> {
    let mut changed = Vec::new();
    let mut proven: BTreeMap<(Uuid, String), bool> = BTreeMap::new();
    for entry in entries {
        // An entry that can't be read as a path inside the View can't be
        // checked, so the View isn't proven: refuse, don't skip it.
        let Ok(relative) = entry.path.relative_path() else {
            changed.push(Drifted { path: entry.path.clone(), inside: false });
            continue;
        };
        let path = view.join(&relative);
        let holds = match entry.placement {
            EntryPlacement::Symlink => {
                originals.iter().find(|o| o.entry.seq == entry.seq).is_some_and(|original| {
                    original.link_holds(&path)
                        && *proven
                            .entry((original.id, original.expected_sha256().to_owned()))
                            .or_insert_with(|| original.original_holds())
                })
            }
            EntryPlacement::Copy | EntryPlacement::Clone => files::holds_placed_copy(&path, entry),
        };
        if !holds {
            changed.push(Drifted { path: NativePath::from_path(&relative), inside: true });
        }
    }
    changed
}

/// An application and where it may be found (PREP-FR-01).
// The registry and bundle names are read on Windows and macOS only.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
struct Known {
    name: &'static str,
    kind: ProfileKind,
    /// Standard install places on this operating system.
    fixed: Vec<PathBuf>,
    /// The program's file name, searched for on `PATH`.
    program: &'static str,
    /// The `App Paths` registry key (Windows) and the bundle's program and
    /// display name (macOS).
    #[cfg_attr(not(windows), allow(dead_code))]
    registry: &'static str,
    #[cfg(not(windows))]
    bundle: &'static str,
}

#[cfg(target_os = "linux")]
const FIXED: [&[&str]; 3] = [
    &["/opt/PixInsight/bin/PixInsight"],
    &["/usr/bin/siril", "/usr/local/bin/siril", "/snap/bin/siril"],
    &[],
];
#[cfg(target_os = "macos")]
const FIXED: [&[&str]; 3] = [
    &["/Applications/PixInsight.app/Contents/MacOS/PixInsight"],
    &["/Applications/Siril.app/Contents/MacOS/siril"],
    &["/Applications/SetiAstroSuitePro.app/Contents/MacOS/SetiAstroSuitePro"],
];
#[cfg(windows)]
const FIXED: [&[&str]; 3] = [
    &[r"C:\Program Files\PixInsight\bin\PixInsight.exe"],
    &[r"C:\Program Files\SiriL\bin\siril.exe"],
    &[r"C:\Program Files\SetiAstroSuitePro\SetiAstroSuitePro.exe"],
];
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
const FIXED: [&[&str]; 3] = [&[], &[], &[]];

fn paths(candidates: &[&str]) -> Vec<PathBuf> {
    candidates.iter().map(PathBuf::from).collect()
}

fn known() -> [Known; 3] {
    [
        Known {
            name: "PixInsight",
            kind: ProfileKind::Wbpp,
            fixed: paths(FIXED[0]),
            program: "PixInsight",
            registry: "PixInsight.exe",
            #[cfg(not(windows))]
            bundle: "PixInsight",
        },
        Known {
            name: "Siril",
            kind: ProfileKind::Siril,
            fixed: paths(FIXED[1]),
            program: "siril",
            registry: "siril.exe",
            #[cfg(not(windows))]
            bundle: "Siril",
        },
        Known {
            name: "SETI Astro Suite Pro",
            kind: ProfileKind::Seti,
            fixed: paths(FIXED[2]),
            program: "SetiAstroSuitePro",
            registry: "SetiAstroSuitePro.exe",
            #[cfg(not(windows))]
            bundle: "SetiAstroSuitePro",
        },
    ]
}

/// Installed applications (PREP-FR-01), one per name: the standard places of
/// this operating system, then where the system registered the install: the
/// `PATH`, the Windows `App Paths` registry, a macOS application bundle.
// shortcut: the Windows lookup reads the registry and the macOS one runs
// `mdfind`; each is tested only on its own system. Upgrade when a user
// reports a miss.
#[must_use]
pub fn detect_applications() -> Vec<DetectedApplication> {
    detect_in(&known(), &|app| registered(app))
}

fn detect_in(
    apps: &[Known],
    registered: &dyn Fn(&Known) -> Vec<PathBuf>,
) -> Vec<DetectedApplication> {
    let mut found = Vec::new();
    for app in apps {
        let usable = |path: &PathBuf| {
            path.is_absolute()
                && fs::metadata(path).is_ok_and(|meta| meta.is_file() && runnable(path, &meta))
        };
        // The system is asked only when no standard place works.
        let path = app
            .fixed
            .iter()
            .find(|path| usable(path))
            .cloned()
            .or_else(|| registered(app).into_iter().find(usable));
        if let Some(path) = path {
            found.push(DetectedApplication {
                name: app.name.to_owned(),
                kind: app.kind,
                executable: NativePath::from_path(&path),
            });
        }
    }
    found
}

/// Where this system says `app` is installed.
fn registered(app: &Known) -> Vec<PathBuf> {
    let mut paths = search_path(app.program, std::env::var_os("PATH").as_deref());
    paths.extend(system_registered(app));
    paths
}

/// `program` in each folder of `path_var`.
fn search_path(program: &str, path_var: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    let Some(path_var) = path_var else { return Vec::new() };
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    std::env::split_paths(path_var).map(|dir| dir.join(format!("{program}{suffix}"))).collect()
}

#[cfg(windows)]
fn system_registered(app: &Known) -> Vec<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;
    let key = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}", app.registry);
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
        .into_iter()
        .filter_map(|hive| {
            // A wide-character read: names outside the code page survive.
            let value: std::ffi::OsString =
                RegKey::predef(hive).open_subkey(&key).ok()?.get_value("").ok()?;
            let path = unquoted(&value);
            (!path.is_empty()).then(|| PathBuf::from(path))
        })
        .collect()
}

/// A registered path without surrounding white space and quotes, stripped
/// on the native UTF-16 units: a name that isn't valid Unicode keeps every
/// unit instead of being altered by a lossy conversion.
#[cfg(windows)]
fn unquoted(value: &std::ffi::OsStr) -> std::ffi::OsString {
    use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
    const QUOTE: u16 = b'"' as u16;
    let space = |unit: &u16| char::from_u32(u32::from(*unit)).is_some_and(char::is_whitespace);
    let units: Vec<u16> = value.encode_wide().collect();
    let start = units.iter().position(|unit| !space(unit)).unwrap_or(units.len());
    let end = units.iter().rposition(|unit| !space(unit)).map_or(start, |last| last + 1);
    let mut text = &units[start..end];
    while let [QUOTE, rest @ ..] = text {
        text = rest;
    }
    while let [rest @ .., QUOTE] = text {
        text = rest;
    }
    std::ffi::OsString::from_wide(text)
}

#[cfg(target_os = "macos")]
fn system_registered(app: &Known) -> Vec<PathBuf> {
    let query = format!(
        "kMDItemKind == 'Application' && kMDItemDisplayName == '{}'",
        app.bundle.replace('\'', "")
    );
    let Ok(out) = std::process::Command::new("mdfind").arg("-0").arg(query).output() else {
        return Vec::new();
    };
    bundle_programs(&out.stdout, app.program)
}

/// The program inside each application bundle of `mdfind -0` output: paths
/// separated by NUL, so a bundle path that holds a newline stays one path. They
/// come back as bytes the OS wrote; a name that isn't valid text stays the path
/// it is rather than a lossy copy.
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bundle_programs(stdout: &[u8], program: &str) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    stdout
        .split(|byte| *byte == 0)
        .filter(|bundle| !bundle.is_empty())
        .map(|bundle| {
            Path::new(std::ffi::OsStr::from_bytes(bundle)).join("Contents/MacOS").join(program)
        })
        .collect()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_registered(_app: &Known) -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(&path, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn a_view_path_that_is_not_text_reaches_the_application_unaltered() {
        use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
        let profile = |args: &[&str]| crate::Profile {
            id: Uuid::nil(),
            name: "Siril".into(),
            kind: ProfileKind::Siril,
            executable: None,
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            correction_route: crate::CorrectionRoute::default(),
            capability_evidence: crate::CapabilityEvidence::default(),
            revision: 1,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let odd = Path::new(std::ffi::OsStr::from_bytes(b"/work/Ast\xffro/View"));
        // Whole argument, embedded placeholder, and two placeholders: each stays
        // one argument with the raw bytes spliced in.
        assert_eq!(
            view_args(&profile(&["-d", "{view}", "--in={view}/x", "{view}:{view}"]), odd),
            [
                OsString::from("-d"),
                OsString::from_vec(b"/work/Ast\xffro/View".to_vec()),
                OsString::from_vec(b"--in=/work/Ast\xffro/View/x".to_vec()),
                OsString::from_vec(b"/work/Ast\xffro/View:/work/Ast\xffro/View".to_vec()),
            ]
        );
        assert_eq!(view_args(&profile(&["-d", "x"]), odd), ["-d", "x"]);
        assert_eq!(
            view_args(&profile(&["-d", "{view}"]), Path::new("/work/View")),
            ["-d", "/work/View"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_executable_is_ready_only_when_a_runnable_file() {
        let dir = tempfile::tempdir().unwrap();
        let native = |path: &Path| Some(NativePath::from_path(path));
        let ready = script(dir.path(), "siril", 0o755);
        let plain = script(dir.path(), "notes", 0o644);
        assert_eq!(executable_status(None), ExecutableStatus::NotConfigured);
        assert_eq!(executable_status(native(&ready).as_ref()), ExecutableStatus::Ready);
        assert_eq!(executable_status(native(&plain).as_ref()), ExecutableStatus::NotExecutable);
        assert_eq!(executable_status(native(dir.path()).as_ref()), ExecutableStatus::NotAFile);
        assert_eq!(
            executable_status(native(&dir.path().join("gone")).as_ref()),
            ExecutableStatus::Missing
        );
    }

    #[cfg(any(unix, windows))]
    fn app(name: &'static str, program: &'static str, fixed: &[&Path]) -> Known {
        Known {
            name,
            kind: ProfileKind::Siril,
            fixed: fixed.iter().map(|path| path.to_path_buf()).collect(),
            program,
            registry: "",
            #[cfg(not(windows))]
            bundle: "",
        }
    }

    #[cfg(unix)]
    #[test]
    fn detection_lists_each_present_runnable_application_once() {
        let dir = tempfile::tempdir().unwrap();
        let first = script(dir.path(), "siril-a", 0o755);
        let plain = script(dir.path(), "pi", 0o644);
        let (first, plain) = (first.as_path(), plain.as_path());
        let found = detect_in(
            &[
                app("PixInsight", "pi", &[plain]),
                app("Siril", "siril", &[first]),
                app("SETI", "seti", &[Path::new("/nowhere/seti")]),
            ],
            &|_| Vec::new(),
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].executable, NativePath::from_path(first));
    }

    /// A standard place whose name isn't valid text is probed as the path it is.
    #[cfg(target_os = "linux")] // APFS refuses non-UTF-8 names
    #[test]
    fn a_standard_place_that_is_not_text_is_detected_unaltered() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        let odd = script(dir.path(), "siril-src", 0o755);
        let odd_name = dir.path().join(std::ffi::OsStr::from_bytes(b"Ast\xffro-siril"));
        fs::rename(&odd, &odd_name).unwrap();
        assert!(odd_name.to_str().is_none());
        let found = detect_in(&[app("Siril", "siril", &[odd_name.as_path()])], &|_| Vec::new());
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].executable, NativePath::from_path(&odd_name));
    }

    /// `mdfind -0` output is split on NUL: a newline inside a bundle path is part
    /// of the name, and a name that isn't valid text is kept byte for byte.
    #[cfg(unix)]
    #[test]
    fn bundle_paths_are_split_on_nul_not_on_newline() {
        use std::os::unix::ffi::OsStrExt as _;
        let out = b"/Apps/Odd\nName.app\0/Apps/Ast\xffro.app\0\0";
        assert_eq!(
            bundle_programs(out, "siril"),
            [
                PathBuf::from("/Apps/Odd\nName.app/Contents/MacOS/siril"),
                Path::new(std::ffi::OsStr::from_bytes(b"/Apps/Ast\xffro.app"))
                    .join("Contents/MacOS/siril"),
            ]
        );
    }

    /// An install outside every standard place is found where the system
    /// registered it (PREP-FR-01): here its folder is on the `PATH`, and a
    /// registry or bundle answer takes the same road.
    #[cfg(unix)]
    #[test]
    fn an_install_outside_the_standard_places_is_found_where_it_is_registered() {
        let dir = tempfile::tempdir().unwrap();
        let program = script(dir.path(), "siril", 0o755);
        let path_var = std::env::join_paths([Path::new("/nowhere"), dir.path()]).unwrap();
        let on_path = |app: &Known| search_path(app.program, Some(&path_var));
        let siril = app("Siril", "siril", &[Path::new("/nowhere/siril")]);

        let found = detect_in(std::slice::from_ref(&siril), &on_path);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].executable, NativePath::from_path(&program));

        let elsewhere = |_: &Known| vec![program.clone(), PathBuf::from("relative/siril")];
        assert_eq!(detect_in(&[siril], &elsewhere).len(), 1);
    }

    /// Registry and bundle searches run only when the standard places miss.
    #[cfg(unix)]
    #[test]
    fn a_working_standard_place_skips_the_system_search() {
        let dir = tempfile::tempdir().unwrap();
        let program = script(dir.path(), "siril", 0o755);
        let siril = app("Siril", "siril", &[program.as_path()]);
        let asked = std::cell::Cell::new(0);
        let found = detect_in(&[siril], &|_| {
            asked.set(asked.get() + 1);
            Vec::new()
        });
        assert_eq!(found.len(), 1);
        assert_eq!(asked.get(), 0, "the system was searched although the fixed path works");
    }

    /// A registered path with characters outside the system code page is read
    /// whole (Windows `App Paths`, read as wide characters). The key is new to
    /// this run and only a key this run created is deleted.
    #[cfg(windows)]
    #[test]
    fn a_non_ascii_registered_path_is_read_from_the_registry() {
        use winreg::enums::{RegDisposition, HKEY_CURRENT_USER, KEY_WRITE};
        use winreg::RegKey;
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let name = format!("Üñï-platevault-test-{}-{stamp}.exe", std::process::id());
        let key = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{name}");
        let (created, disposition) =
            RegKey::predef(HKEY_CURRENT_USER).create_subkey_with_flags(&key, KEY_WRITE).unwrap();
        assert!(
            matches!(disposition, RegDisposition::REG_CREATED_NEW_KEY),
            "{key} already existed; it is left alone"
        );
        let path = r"C:\Programme\Ästro\App.exe";
        created.set_value("", &format!("  \"{path}\" ")).unwrap();
        let app = Known { registry: Box::leak(name.into_boxed_str()), ..app("X", "x", &[]) };
        let found = system_registered(&app);
        RegKey::predef(HKEY_CURRENT_USER).delete_subkey(&key).unwrap();
        assert_eq!(found, vec![PathBuf::from(path)]);
    }

    /// Quotes and white space are stripped on UTF-16 units: an unpaired
    /// surrogate in the name survives.
    #[cfg(windows)]
    #[test]
    fn a_registered_path_keeps_units_that_are_not_unicode() {
        use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
        let mut units: Vec<u16> = " \"C:\\a".encode_utf16().collect();
        units.push(0xD800);
        units.extend("b.exe\" ".encode_utf16());
        let value = std::ffi::OsString::from_wide(&units);

        let stripped: Vec<u16> = unquoted(&value).encode_wide().collect();

        let mut expected: Vec<u16> = "C:\\a".encode_utf16().collect();
        expected.push(0xD800);
        expected.extend("b.exe".encode_utf16());
        assert_eq!(stripped, expected);
    }
}
