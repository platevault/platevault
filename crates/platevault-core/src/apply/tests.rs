// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::{
    Capability, CapabilityEvidence, CapabilityProof, GroupKeywords, InputBehavior, Profile,
    ProfileKind, ProjectBasis, ProjectLifecycle,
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
    let fields: Vec<&str> = delivered.corrected.iter().map(|value| value.field.as_str()).collect();
    assert_eq!(fields, ["equipment", "filter", "object"]);
}

/// The host's Apply probes without the Project folder guard. A macOS temp
/// folder sits under `/var`, a system folder, so the guard would refuse every
/// `tempdir()` here; the guard has its own tests below and in `project_folder`.
const UNGUARDED: Os = Os { parent_guard: |_, _| None, ..Os::SYSTEM };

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
        capability_evidence: CapabilityEvidence {
            input_behavior: behavior,
            proofs,
            ..CapabilityEvidence::default()
        },
        revision: 1,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

/// The blockers of a Project in `mode` whose View opens in `profile`,
/// where symlinks can be made.
fn blockers_with(parent: &Path, mode: ViewMode, profile: Option<Profile>) -> Vec<ApplyBlocker> {
    let os = Os { symlinks: links_available, ..UNGUARDED };
    check(&ApplyInputs { profile, ..inputs(parent, mode) }, os).blockers
}

/// PREP-AC-07: an unsupported capability blocks Apply only when the
/// corrections route needs it; any other stays a named warning.
#[test]
fn an_unsupported_capability_blocks_only_when_the_route_needs_it() {
    use crate::{Capability, CorrectionRoute};
    let unsupported = [Capability::Configuration, Capability::Layout];
    assert_eq!(
        needed_unsupported(&unsupported, CorrectionRoute::Configuration),
        [ApplyBlocker::UnsupportedCapability { capability: Capability::Configuration }]
    );
    assert_eq!(needed_unsupported(&unsupported, CorrectionRoute::PatchedCopies), Vec::new());
    assert_eq!(
        needed_unsupported(&[Capability::Layout], CorrectionRoute::Configuration),
        Vec::new()
    );
}

/// PREP-AC-11 (owner ruling, 2026-12-18): the application the user chose
/// opens the originals, so no profile's input behaviour, recorded or not,
/// refuses either mode.
#[test]
fn any_profile_takes_either_mode() {
    let temp = tempfile::tempdir().unwrap();
    for behavior in [InputBehavior::Unknown, InputBehavior::WriteProne, InputBehavior::ReadOnly] {
        for proven in [false, true] {
            for mode in [ViewMode::Symlinks, ViewMode::Copies] {
                let chosen = profile(behavior, proven);
                assert_eq!(blockers_with(temp.path(), mode, Some(chosen)), Vec::new());
            }
        }
    }
    assert_eq!(blockers_with(temp.path(), ViewMode::Symlinks, None), Vec::new());
}

/// Apply delivers corrections by the route the Project's profile's
/// evidence resolves to, the resolver behind the route the Applications
/// page shows, even when the profile claims `Configuration`, which has
/// no delivery; with no profile it takes the default route.
#[test]
fn apply_takes_the_correction_route_of_the_projects_profile() {
    let temp = tempfile::tempdir().unwrap();
    let mut profile = profile(InputBehavior::ReadOnly, true);
    profile.capability_evidence.correction_route = crate::CorrectionRoute::Configuration;
    profile.capability_evidence.proofs.push(CapabilityProof {
        capability: Capability::Configuration,
        evidence: "observed".into(),
    });
    profile.correction_route = profile.capability_evidence.delivered_route();
    let shown = profile.correction_route;
    let with = ApplyInputs { profile: Some(profile), ..inputs(temp.path(), ViewMode::Copies) };
    assert_eq!(correction_route(&with), shown);
    assert_eq!(correction_route(&with), crate::CorrectionRoute::PatchedCopies);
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
        parent_overlap: None,
        basis: ProjectBasis { mode, keywords: GroupKeywords::default(), groups: Vec::new() },
        basis_digest: String::new(),
        unsettled: Vec::new(),
        unsettled_captures: Vec::new(),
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
        unresolved: Vec::new(),
        owned_root: None,
    }
}

/// PREP-AC-43: Apply refuses a Project whose saved parent no longer passes
/// the Project folder guard, with the guard's reason, and builds nothing.
#[test]
fn apply_refuses_a_saved_parent_that_no_longer_passes_the_guard() {
    let temp = tempfile::tempdir().unwrap();
    let overlapped = ApplyInputs {
        parent_overlap: Some("Captures".into()),
        ..inputs(temp.path(), ViewMode::Copies)
    };
    let os = Os { symlinks: links_available, ..Os::SYSTEM };
    let refused =
        |refusal: crate::ProjectFolderRefusal| ApplyBlocker::ProcessingLocationUnavailable {
            path: NativePath::from_path(temp.path()),
            detail: refusal.describe(),
        };
    let overlap = crate::ProjectFolderRefusal::OverlapsLocation { location: "Captures".into() };
    assert_eq!(check(&overlapped, os).blockers, [refused(overlap)]);
    let read_only =
        Os { parent_guard: |_, _| Some(crate::ProjectFolderRefusal::NotWritable), ..os };
    assert_eq!(
        check(&inputs(temp.path(), ViewMode::Copies), read_only).blockers,
        [refused(crate::ProjectFolderRefusal::NotWritable)]
    );
    assert!(fs::read_dir(temp.path()).unwrap().next().is_none(), "nothing was built");
}

/// Windows with Developer Mode off: a Symlinks Project is refused with
/// its own error and no other link kind is tried; Copies isn't.
#[test]
fn symlinks_mode_without_developer_mode_refuses_with_its_own_error() {
    let temp = tempfile::tempdir().unwrap();
    let os = Os { symlinks: developer_mode_off, ..UNGUARDED };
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
    let os = Os { symlinks: no_links, ..UNGUARDED };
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
    let copies = || ApplyInputs { profile: Some(siril()), ..inputs(temp.path(), ViewMode::Copies) };
    let off = Os { symlinks: developer_mode_off, ..UNGUARDED };
    assert_eq!(check(&copies(), off).blockers, [ApplyBlocker::SymlinksUnavailable]);
    let none = Os { symlinks: no_links, ..UNGUARDED };
    assert_eq!(
        check(&copies(), none).blockers,
        [ApplyBlocker::LinksUnsupported { path: NativePath::from_path(temp.path()) }]
    );
    let able = Os { symlinks: links_available, ..UNGUARDED };
    assert_eq!(check(&copies(), able).blockers, Vec::new());
}

/// A folder in `Processing/Siril/` where a set's link goes refuses
/// Apply naming it; Apply never replaces what it didn't make.
#[test]
fn a_siril_folder_apply_didnt_make_refuses_apply() {
    let temp = tempfile::tempdir().unwrap();
    let inputs = ApplyInputs { profile: Some(siril()), ..inputs(temp.path(), ViewMode::Copies) };
    let siril_root = siril::root(&project_folder(&inputs).unwrap());
    fs::create_dir_all(siril_root.parent().unwrap()).unwrap();
    fs::write(&siril_root, b"not a folder").unwrap();
    let os = Os { symlinks: links_available, ..Os::SYSTEM };
    assert!(check(&inputs, os).blockers.contains(&ApplyBlocker::ProjectFolderOccupied {
        path: NativePath::from_path(&siril_root),
    }));
}

/// A blocker's wire tag is its refusal's code, so the sheet words the
/// symlink blockers by their `err_library_<code>` messages.
#[test]
fn each_symlink_blocker_is_tagged_as_its_refusal_code() {
    let path = NativePath::from_path(Path::new("/Volumes/EXFAT/Processing"));
    for blocker in [ApplyBlocker::SymlinksUnavailable, ApplyBlocker::LinksUnsupported { path }] {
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
    assert_eq!(footprint, ViewFootprint { frames: 2, bytes: 15, cloned: 1, linked: 1 });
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
            vec![change("camera", Some("ASI"), "ZWO ASI2600MM Pro"), change("filter", None, "Ha")],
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
    assert!(checked
        .blockers
        .contains(&ApplyBlocker::ProjectFolderOccupied { path: NativePath::from_path(&folder) }));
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
    let expected = prepare_tree(&folder, true, ProjectRoot::Owned, Some(&proven)).unwrap();
    assert!(proves_folder(&expected.root_identity, &proven));
    assert!(!folder.join(VIEW_PREVIOUS_FOLDER).exists());
}

/// Cleanup stops at the first removal its guard refuses.
#[test]
fn cleanup_removes_nothing_once_its_guard_refuses() {
    let temp = tempfile::tempdir().unwrap();
    let empty = temp.path().join("previous/a/b");
    fs::create_dir_all(&empty).unwrap();
    files::remove_empty_folders_while(&temp.path().join("previous"), || false);
    assert!(empty.is_dir());
}
