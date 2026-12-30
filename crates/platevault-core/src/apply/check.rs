// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// What the preflight found.
pub(super) struct Checked {
    pub(super) blockers: Vec<ApplyBlocker>,
    pub(super) plan: Option<Plan>,
    pub(super) project: Option<PathBuf>,
    /// Held, included captures the build can't place (VSEL-FR-15).
    pub(super) unresolved: Vec<crate::UnresolvedInput>,
    /// What `project` is to the Project (PREP-FR-06).
    pub(super) root: Option<ProjectRoot>,
    /// The folder ID that proved `project` the Project's own.
    pub(super) root_identity: Option<FileIdentity>,
    /// `View (previous)/` is absent or holds nothing.
    pub(super) previous_gone: bool,
    /// The kept files of `View (previous)/` gone from disk (D-W137).
    pub(super) kept_missing: Vec<NativePath>,
    /// The current View's files `PlateVault` didn't place (VSEL-FR-20).
    pub(super) foreign: Vec<(PathBuf, EntryEvidence)>,
}

pub(super) fn preview(inputs: &ApplyInputs, os: Os) -> ApplyPreview {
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
    let plan_entries: &[PlanEntry] = checked.plan.as_ref().map_or(&[], |plan| &plan.entries);
    let other_mode_footprint = other_mode_footprint(inputs.basis.mode, plan_entries, &entries);
    let mode_incompatible = mode_incompatible(inputs.basis.mode, &entries);
    let (unsupported, mut blockers) = unsupported_capabilities(inputs);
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
        layout: checked.project.as_deref().zip(inputs.profile.as_ref()).map_or_default(
            |(project, profile)| {
                layout_preview(project, &layout::tool_folder(profile.kind, &profile.name))
            },
        ),
        mode: inputs.basis.mode,
        application: inputs.profile.as_ref().map(|profile| crate::ApplyApplication {
            name: profile.name.clone(),
            kind: profile.kind,
        }),
        excluded_count: excluded_count(&inputs.basis),
        calibration: calibration_placed(plan_entries),
        operation_count: entries.len() as u64,
        mode_incompatible,
        other_mode_footprint,
        unsupported,
        entries,
        footprint,
        installed_footprint: inputs.installed.as_ref().map_or_default(manifest_footprint),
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
        blockers: {
            let mut all = checked.blockers;
            all.append(&mut blockers);
            all
        },
        unresolved: checked.unresolved,
    }
}

/// Captures the Project holds that the View leaves out (PREP-FR-08).
pub(super) fn excluded_count(basis: &crate::ProjectBasis) -> u64 {
    basis
        .groups
        .iter()
        .flat_map(|group| &group.sessions)
        .flat_map(|session| &session.captures)
        .filter(|capture| !capture.included)
        .count() as u64
}

/// The calibration entries each group and night takes, by kind (PREP-FR-08).
pub(super) fn calibration_placed(entries: &[PlanEntry]) -> Vec<crate::CalibrationPlaced> {
    let mut by_set: BTreeMap<_, (u64, bool)> = BTreeMap::new();
    for entry in entries {
        let Some(kind) = entry.source.calibration_kind() else { continue };
        let master = matches!(entry.source, crate::EntrySource::Master { .. });
        let slot = by_set.entry((entry.group_id, entry.night, kind)).or_default();
        slot.0 += 1;
        slot.1 |= master;
    }
    by_set
        .into_iter()
        .map(|((group_id, night, kind), (entries, master))| crate::CalibrationPlaced {
            group_id,
            night,
            kind,
            entries,
            master,
        })
        .collect()
}

/// The entries of a Symlinks View that are files of their own (patched
/// copies) and so can't be links; none in Copies mode (PREP-FR-08).
pub(super) fn mode_incompatible(
    mode: ViewMode,
    entries: &[ViewPlanEntry],
) -> Vec<crate::ModeIncompatible> {
    if mode != ViewMode::Symlinks {
        return Vec::new();
    }
    entries
        .iter()
        .filter(|entry| entry.placement != EntryPlacement::Symlink)
        .map(|entry| crate::ModeIncompatible {
            path: entry.path.clone(),
            size_bytes: entry.size_bytes,
        })
        .collect()
}

/// What the View would take in the other mode: Symlinks to Copies makes
/// every entry a file of its own; Copies to Symlinks leaves only the patched
/// copies (PREP-FR-08). Clones are not probed for the other mode.
pub(super) fn other_mode_footprint(
    mode: ViewMode,
    plan: &[PlanEntry],
    entries: &[ViewPlanEntry],
) -> ViewFootprint {
    match mode {
        ViewMode::Symlinks => {
            ViewFootprint::of(entries.iter().map(|entry| (EntryPlacement::Copy, entry.size_bytes)))
        }
        ViewMode::Copies => ViewFootprint::of(plan.iter().map(|entry| {
            let placement =
                if entry.patch.is_some() { EntryPlacement::Copy } else { EntryPlacement::Symlink };
            (placement, entry.basis.size_bytes)
        })),
    }
}

/// The capabilities the application is recorded as not supporting, and the
/// blockers among them: only one the corrections route needs blocks Apply
/// (PREP-AC-07). No mode needs a capability: input behaviour refuses no
/// mode (PREP-AC-11), so a generic profile keeps a valid Copies route.
pub(super) fn unsupported_capabilities(
    inputs: &ApplyInputs,
) -> (Vec<crate::Capability>, Vec<ApplyBlocker>) {
    let Some(profile) = &inputs.profile else { return (Vec::new(), Vec::new()) };
    let unsupported = profile.capability_evidence.unsupported.clone();
    let blockers = needed_unsupported(&unsupported, correction_route(inputs));
    (unsupported, blockers)
}

/// The unsupported capabilities the corrections `route` needs, as blockers.
pub(super) fn needed_unsupported(
    unsupported: &[crate::Capability],
    route: crate::CorrectionRoute,
) -> Vec<ApplyBlocker> {
    unsupported
        .iter()
        .filter(|capability| {
            **capability == crate::Capability::Configuration
                && route == crate::CorrectionRoute::Configuration
        })
        .map(|capability| ApplyBlocker::UnsupportedCapability { capability: *capability })
        .collect()
}

/// Which Copies entries the build makes as copy-on-write clones
/// (PREP-FR-04, PREP-AC-25): those whose original clones into the
/// processing location, probed once per volume the originals are on.
pub(super) struct Clones<'a> {
    pub(super) folder: Option<&'a Path>,
    pub(super) probe: fn(&Path, &Path) -> bool,
    pub(super) volumes: BTreeMap<u64, bool>,
}

impl Clones<'_> {
    /// `entry`'s placement as the build makes it: a Copies entry is a clone
    /// where its original's volume clones into the processing location; a
    /// patched copy never is.
    pub(super) fn placement(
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
pub(super) fn placed(installed: &ViewManifest) -> BTreeSet<PathBuf> {
    installed.entries.iter().filter_map(|entry| entry.path.relative_path().ok()).collect()
}

/// Each entry a walk couldn't read, as the sheet's blocker naming it.
pub(super) fn unreadable_blockers(
    unreadable: files::Unreadable,
) -> impl Iterator<Item = ApplyBlocker> {
    unreadable.into_iter().map(|(path, why)| ApplyBlocker::ViewUnreadable {
        path: NativePath::from_path(&path),
        reason: why.code,
    })
}

/// The current View's copies that differ from what `PlateVault` placed
/// (VSEL-AC-28, VSEL-AC-32): each re-read to the bytes it placed, a patched
/// copy's being the digest it was proven to hold. Only a size change shows
/// without reading; an equal time proves nothing (VSEL-FR-14).
pub(super) fn changed_copies(view: &Path, installed: &ViewManifest) -> Vec<NativePath> {
    // One volume probe for the folder: the subprocess on macOS, not per copy.
    let volumes = inventory::VolumeCache::default();
    inventory::warm_root(view, &volumes);
    installed
        .entries
        .iter()
        .filter(|entry| entry.placement != EntryPlacement::Symlink)
        .filter(|entry| {
            let Ok(relative) = entry.path.relative_path() else { return false };
            let path = view.join(relative);
            match inventory::probe_fingerprint_in(&path, &volumes) {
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
pub(super) fn check(inputs: &ApplyInputs, os: Os) -> Checked {
    let mut blockers = state_blockers(inputs);
    let mut project = None;
    let mut root = None;
    let mut root_identity = None;
    let mut found = Found::default();
    match &inputs.parent {
        None => blockers.push(ApplyBlocker::NoProcessingLocation),
        Some(chosen) => match location(chosen, &inputs.name) {
            Err(blocker) => blockers.push(blocker),
            Ok((parent, folder)) => {
                if let Some(refusal) = (os.parent_guard)(chosen, inputs.parent_overlap.as_deref()) {
                    blockers.push(ApplyBlocker::ProcessingLocationUnavailable {
                        path: chosen.clone(),
                        detail: refusal.describe(),
                    });
                }
                let (kind, identity) = project_root(inputs, &folder, &mut blockers);
                root = Some(kind);
                root_identity = identity;
                found = folder_blockers(inputs, &folder, &mut blockers);
                // Siril's sets are symlinks in either View mode (PREP-FR-17,
                // PREP-AC-08): no copy of the View gives Siril its sets.
                if inputs.basis.mode == ViewMode::Symlinks || for_siril(inputs) {
                    if let Some(blocker) = symlink_blocker(&parent, (os.symlinks)(&parent)) {
                        blockers.push(blocker);
                    }
                }
                if let Some(profile) = &inputs.profile {
                    let tool = layout::tool_folder(profile.kind, &profile.name);
                    if let Some(path) = layout_occupied(&folder, &tool) {
                        blockers.push(ApplyBlocker::ProjectFolderOccupied {
                            path: NativePath::from_path(&path),
                        });
                    }
                }
                if for_siril(inputs) {
                    let sets = plan::siril_sets(
                        &inputs.basis,
                        &inputs.metadata,
                        inputs.installed.as_ref(),
                    )
                    .unwrap_or_default();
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
    let mut unresolved: Vec<crate::UnresolvedInput> = Vec::new();
    unresolved_gone(inputs, &mut unresolved, &mut blockers);
    let chosen = choose_copies(inputs, &online, &mut blockers, &mut unresolved);
    pin_health(inputs, &online, &mut blockers);
    let mut plan = match plan::plan(&PlanInput {
        basis: &inputs.basis,
        metadata: &inputs.metadata,
        sources: &inputs.sources,
        names: &inputs.names,
        chosen: &chosen,
        installed: inputs.installed.as_ref(),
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
        unresolved,
        root,
        root_identity,
        previous_gone: found.previous_gone,
        kept_missing: found.kept_missing,
        foreign: found.foreign,
    }
}

/// The blockers read from the Project's own state: its lifecycle, a running
/// operation, pending leftovers and held sessions not yet ready.
pub(super) fn state_blockers(inputs: &ApplyInputs) -> Vec<ApplyBlocker> {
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
    blockers
}

/// Every held frame placed with a recorded correction is an isolated
/// patched copy carrying it (PREP-FR-03, PREP-FR-20; D-W122): its entry
/// takes the reviewed change, as a Copy also in a Symlinks View, which
/// holds symlinks beside such copies (PREP-FR-04), so the sheet's footprint
/// counts its bytes. A frame the patched-copy seam refuses, a value its
/// header can't hold or an input neither FITS nor XISF, is a named blocker,
/// so Apply refuses before it builds and the source value never reaches
/// the tool (D-W123).
pub(super) fn patch_corrections(
    inputs: &ApplyInputs,
    plan: &mut Plan,
    blockers: &mut Vec<ApplyBlocker>,
) {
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
                // shortcut: no configuration delivery is built, so a Configuration
                // route also plans patched copies; upgrade when an application's
                // settings can take corrected values.
                crate::CorrectionRoute::PatchedCopies | crate::CorrectionRoute::Configuration => {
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

/// The route Apply delivers corrected values by: the one the Project's
/// profile's evidence resolves to, the same resolver behind the route the
/// Applications page shows, or the default when the Project has no profile.
pub(super) fn correction_route(inputs: &ApplyInputs) -> crate::CorrectionRoute {
    inputs.profile.as_ref().map_or_else(crate::CorrectionRoute::default, |profile| {
        profile.capability_evidence.delivered_route()
    })
}

/// The processing location as a real folder, and the Project folder in it.
pub(super) fn location(
    parent: &NativePath,
    name: &str,
) -> Result<(PathBuf, PathBuf), ApplyBlocker> {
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
pub(super) fn for_siril(inputs: &ApplyInputs) -> bool {
    inputs.profile.as_ref().is_some_and(|profile| profile.kind == ProfileKind::Siril)
}

/// The folders of the Project layout below the Project folder, in the order
/// they are made: `Processing/`, the application's folder, `Output/`.
pub(super) fn tool_layout(tool: &str) -> [PathBuf; 3] {
    let processing = PathBuf::from(layout::PROCESSING_FOLDER);
    [processing.clone(), processing.join(tool), PathBuf::from(layout::OUTPUT_FOLDER)]
}

/// The first of those folders that is in the way: a link or not a folder.
pub(super) fn layout_occupied(project: &Path, tool: &str) -> Option<PathBuf> {
    tool_layout(tool).into_iter().map(|folder| project.join(folder)).find(|path| {
        fs::symlink_metadata(path).is_ok_and(|metadata| {
            !metadata.is_dir() || fs_pathsafe::is_link_or_junction_metadata(&metadata)
        })
    })
}

/// The layout the Apply sheet lists (PREP-AC-01): `View/`, `Processing/<Tool>/`
/// and `Output/`, each new or present.
pub(super) fn layout_preview(project: &Path, tool: &str) -> Vec<LayoutFolder> {
    [PathBuf::from(VIEW_FOLDER)]
        .into_iter()
        .chain(tool_layout(tool).into_iter().skip(1))
        .map(|folder| LayoutFolder {
            state: if fs::symlink_metadata(project.join(&folder)).is_ok() {
                LayoutState::Present
            } else {
                LayoutState::New
            },
            path: NativePath::from_path(&folder),
        })
        .collect()
}

/// The blocker a Symlinks View meets in `parent`, by what the probe found
/// there: Windows Developer Mode off (PREP-AC-08), a filesystem without
/// links (PREP-AC-03), or a folder that can't hold a file at all.
pub(super) fn symlink_blocker(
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

/// What the folder at the Project's path is to the Project (PREP-FR-06,
/// PREP-AC-02). Nothing there is new. It is the Project's own only when it
/// is, by path and folder ID, the folder an earlier Apply of this Project
/// recorded as its own: an installed View proves nothing about the folder
/// at the path today, which may have been renamed and replaced. Anything
/// else is unrelated, even an empty folder or one holding only Project
/// folder names, and refuses Apply. The Project's own comes with the
/// identity it was proven by, which binds the Apply's writes.
pub(super) fn project_root(
    inputs: &ApplyInputs,
    folder: &Path,
    blockers: &mut Vec<ApplyBlocker>,
) -> (ProjectRoot, Option<FileIdentity>) {
    let (root, identity) = root_of(inputs, folder);
    if root == ProjectRoot::Unrelated {
        blockers.push(ApplyBlocker::ProjectFolderOccupied { path: NativePath::from_path(folder) });
    }
    (root, identity)
}

pub(super) fn root_of(inputs: &ApplyInputs, folder: &Path) -> (ProjectRoot, Option<FileIdentity>) {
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
pub(super) fn proves_folder(now: &FileIdentity, recorded: &FileIdentity) -> bool {
    recorded.volume.file_ids_stable && recorded.file_id.is_some() && same_identity(now, recorded)
}

/// What the Project folder holds that the sheet reports.
pub(super) struct Found {
    /// `View (previous)/` is absent or holds nothing.
    pub(super) previous_gone: bool,
    /// The files the user kept in `View (previous)/` that are gone from
    /// disk (D-W137), relative to the Project folder.
    pub(super) kept_missing: Vec<NativePath>,
    /// The current View's files `PlateVault` didn't place.
    pub(super) foreign: Vec<(PathBuf, EntryEvidence)>,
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
pub(super) fn folder_blockers(
    inputs: &ApplyInputs,
    folder: &Path,
    blockers: &mut Vec<ApplyBlocker>,
) -> Found {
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
            // Matched on the native name: a name that is no text is never a reserved one.
            !entry.file_name().to_str().is_some_and(|name| {
                matches!(
                    name,
                    layout::PROCESSING_FOLDER
                        | layout::OUTPUT_FOLDER
                        | VIEW_BUILDING_FOLDER
                        | VIEW_PREVIOUS_FOLDER
                        | VIEW_KEPT_FOLDER
                )
            })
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
pub(super) fn kept_missing(inputs: &ApplyInputs, folder: &Path) -> Vec<NativePath> {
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

/// A held capture whose every copy is Trashed or retired reads as not
/// placed; naming it and refusing keeps it from vanishing (VSEL-FR-15).
pub(super) fn unresolved_gone(
    inputs: &ApplyInputs,
    unresolved: &mut Vec<crate::UnresolvedInput>,
    blockers: &mut Vec<ApplyBlocker>,
) {
    for gone in &inputs.unresolved {
        unresolved.push(gone.clone());
        blockers.push(ApplyBlocker::OriginalChanged {
            path: gone.path.clone(),
            change: match gone.reason {
                crate::UnresolvedReason::Trashed => OriginalChange::Trashed,
                _ => OriginalChange::Retired,
            },
        });
    }
}

/// An original's fingerprint, once it is known to open for reading: one
/// no-follow handle gives both, so a swap of the path in between can't make
/// them describe two files. A file the user can't read is refused here, with
/// the real error, not at the build. `recorded` is the volume its basis
/// recorded the file on.
pub(super) fn probe_original(
    path: &Path,
    recorded: &crate::VolumeIdentity,
    volumes: &inventory::VolumeMemo,
) -> Result<crate::ObservationFingerprint, crate::LibraryError> {
    inventory::probe_readable_fingerprint_in(path, Some(recorded), volumes)
}

/// The copy each included capture places: its first copy on an online
/// location, which must still be the file its basis recorded. A capture with
/// no online copy is offline (VSEL-AC-31).
pub(super) fn choose_copies(
    inputs: &ApplyInputs,
    online: &BTreeSet<Uuid>,
    blockers: &mut Vec<ApplyBlocker>,
    unresolved: &mut Vec<crate::UnresolvedInput>,
) -> BTreeMap<Uuid, Uuid> {
    let mut chosen = BTreeMap::new();
    // One memo per check: the volume query is a subprocess on macOS.
    let volumes = inventory::VolumeMemo::default();
    let held = inputs.basis.groups.iter().flat_map(|group| &group.sessions).flat_map(|session| {
        session.captures.iter().map(move |capture| (session.session_id, capture))
    });
    // A session whose calibration isn't settled is outside the basis; its
    // captures are still checked, so a lost file is named without first
    // settling the calibration.
    let unsettled = inputs.unsettled_captures.iter().flat_map(|(session_id, captures)| {
        captures.iter().map(move |capture| (*session_id, capture))
    });
    let captures = held.chain(unsettled).filter(|(_, capture)| capture.included);
    for (session_id, capture) in captures {
        let mut first_offline = None;
        let mut placed = false;
        for copy in &capture.copies {
            let Some(source) = inputs.sources.get(&copy.asset_id) else { continue };
            if !online.contains(&source.location_id) {
                first_offline.get_or_insert(source);
                continue;
            }
            let Ok(path) = source.path.to_path_buf() else { continue };
            let mut unavailable = |reason| {
                unresolved.push(crate::UnresolvedInput {
                    session_id,
                    capture_key: capture.capture_key,
                    path: source.path.clone(),
                    reason,
                });
            };
            match probe_original(&path, &copy.fingerprint.identity.volume, &volumes) {
                Ok(now) if files::same_file(&now, &copy.fingerprint) => {}
                Ok(_) => blockers.push(ApplyBlocker::OriginalChanged {
                    path: source.path.clone(),
                    change: OriginalChange::Changed,
                }),
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "an original can't be read");
                    unavailable(if error.code() == crate::LibraryErrorCode::NotFound {
                        crate::UnresolvedReason::Missing
                    } else {
                        crate::UnresolvedReason::Unreadable
                    });
                    blockers.push(ApplyBlocker::OriginalChanged {
                        path: source.path.clone(),
                        change: OriginalChange::Unreadable,
                    });
                }
            }
            chosen.insert(capture.capture_key, copy.asset_id);
            placed = true;
            break;
        }
        if let (false, Some(source)) = (placed, first_offline) {
            unresolved.push(crate::UnresolvedInput {
                session_id,
                capture_key: capture.capture_key,
                path: source.path.clone(),
                reason: crate::UnresolvedReason::Offline,
            });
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
pub(super) fn pin_health(
    inputs: &ApplyInputs,
    online: &BTreeSet<Uuid>,
    blockers: &mut Vec<ApplyBlocker>,
) {
    // One probe per location root for the whole check (the subprocess on
    // macOS); every file still reads its own native volume id.
    let volumes = inventory::VolumeCache::default();
    let mut warmed = BTreeSet::new();
    for location in inputs.locations.values() {
        if let Ok(root) = location.path.to_path_buf() {
            if warmed.insert(root.clone()) {
                inventory::warm_root(&root, &volumes);
            }
        }
    }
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
                    inventory::probe_fingerprint_in(&path, &volumes).ok().map(|now| (path, now))
                });
                match observed {
                    None => {
                        health = PinHealth::Missing;
                        drift_path.get_or_insert_with(|| source.path.clone());
                    }
                    Some((path, now))
                        if !platevault_model::pin_matches(file, &now, || {
                            root.as_deref()
                                .and_then(|root| pinned_digest(root, &path, &now, &volumes))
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
pub(super) fn pinned_digest(
    root: &Path,
    path: &Path,
    now: &crate::ObservationFingerprint,
    volumes: &dyn inventory::VolumeProbe,
) -> Option<String> {
    let evidence = observe_source_in(root, path, volumes).ok()?;
    if evidence.kind != crate::EntryKind::File || !files::same_file(&evidence.fingerprint, now) {
        return None;
    }
    evidence.sha256
}

/// Make a new Project folder, or prove the Project's own is still the
/// folder the check proved, then record the identities the swap expects
/// and only after that remove an empty `View (previous)/`. A folder that
/// appeared at a new Project's path since the check, or replaced the
/// Project's own, is never adopted or cleared (PREP-FR-06, PREP-AC-02).
pub(super) fn prepare_tree(
    project: &Path,
    previous_gone: bool,
    root: ProjectRoot,
    proven: Option<&FileIdentity>,
) -> Result<ExpectedTree, LibraryError> {
    let occupied =
        || refusal(&[ApplyBlocker::ProjectFolderOccupied { path: NativePath::from_path(project) }]);
    let root_identity = match root {
        ProjectRoot::New => match fs::create_dir(project) {
            Ok(()) => observe_folder_identity(project)?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(occupied());
            }
            Err(error) => return Err(LibraryError::from_io(project, &error)),
        },
        ProjectRoot::Owned => {
            let Some(proven) = proven else { return Err(occupied()) };
            match observe_folder_identity(project) {
                Ok(now) if proves_folder(&now, proven) => now,
                _ => return Err(occupied()),
            }
        }
        ProjectRoot::Unrelated => return Err(occupied()),
    };
    let view = project.join(VIEW_FOLDER);
    let expected = ExpectedTree {
        root: NativePath::from_path(project),
        root_identity,
        view: fs::symlink_metadata(&view)
            .is_ok()
            .then(|| observe_folder_identity(&view))
            .transpose()?,
        building: None,
        previous: None,
        root_owned: true,
    };
    if previous_gone {
        // shortcut: a swap between the re-check and one `rmdir` can still
        // redirect that removal of an empty folder; upgrade to removals
        // relative to an open handle of the root if that proves too weak.
        let still_root = || {
            observe_folder_identity(project)
                .is_ok_and(|now| proves_folder(&now, &expected.root_identity))
        };
        files::remove_empty_folders_while(&project.join(VIEW_PREVIOUS_FOLDER), still_root);
    }
    Ok(expected)
}
