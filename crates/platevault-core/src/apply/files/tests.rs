// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;
use crate::inventory::OsVolumes;

static BUSY: AtomicUsize = AtomicUsize::new(0);

/// A tool holds a file in the View for the first two attempts.
fn busy_twice(from: &Path, to: &Path) -> io::Result<()> {
    if BUSY.fetch_add(1, Ordering::SeqCst) < 2 {
        return Err(io::ErrorKind::ResourceBusy.into());
    }
    transfer::rename_noreplace(from, to)
}

fn always_busy(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::ErrorKind::ResourceBusy.into())
}

/// Cancel, as the user asks it.
#[derive(Default)]
struct Control {
    cancel: AtomicBool,
}

impl ApplyControl for Control {
    fn canceled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

fn view_in(temp: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    let view = temp.path().join("View");
    fs::create_dir(&view).unwrap();
    fs::write(view.join("Light_001.fits"), b"held by a tool").unwrap();
    (view, temp.path().join(VIEW_PREVIOUS_FOLDER))
}

#[tokio::test]
async fn apply_waits_for_a_tool_to_release_a_file_and_continues_by_itself() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    let first = move_aside(busy_twice, &view, &previous).await;
    assert!(matches!(first, Attempt::Held), "{first:?}");
    let moved =
        wait_aside(busy_twice, Duration::from_millis(1), &view, &previous, &Control::default())
            .await;
    assert!(matches!(moved, Aside::Moved), "{moved:?}");
    assert!(!view.exists());
    assert_eq!(fs::read(previous.join("Light_001.fits")).unwrap(), b"held by a tool");
}

#[tokio::test]
async fn cancel_while_waiting_keeps_the_old_view() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    let control = Control::default();
    control.cancel.store(true, Ordering::SeqCst);
    let moved = wait_aside(always_busy, Duration::from_millis(1), &view, &previous, &control).await;
    assert!(matches!(moved, Aside::Canceled), "{moved:?}");
    assert!(view.join("Light_001.fits").exists());
    assert!(!previous.exists());
}

#[test]
fn only_a_held_file_waits() {
    assert!(held_by_a_tool(&io::ErrorKind::ResourceBusy.into()));
    assert!(!held_by_a_tool(&io::ErrorKind::NotFound.into()));
    assert_eq!(held_by_a_tool(&io::Error::from_raw_os_error(32)), cfg!(windows));
}

/// PREP-AC-08 against PREP-AC-03: only Windows' missing symlink right is
/// Developer Mode; every other refusal is a filesystem without links.
#[test]
fn a_refused_symlink_names_its_real_cause() {
    let privilege = io::Error::from_raw_os_error(1314);
    assert_eq!(link_refusal(&privilege, true), SymlinkCapability::DeveloperModeOff);
    assert_eq!(link_refusal(&privilege, false), SymlinkCapability::Unsupported);
    let unsupported = io::Error::from_raw_os_error(50);
    assert_eq!(link_refusal(&unsupported, true), SymlinkCapability::Unsupported);
    let eperm = io::Error::from(io::ErrorKind::PermissionDenied);
    assert_eq!(link_refusal(&eperm, false), SymlinkCapability::Unsupported);
}

#[test]
fn the_symlink_and_clone_probes_leave_nothing_behind() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Processing");
    fs::create_dir(&folder).unwrap();
    assert_eq!(probe_symlinks(&folder).unwrap(), SymlinkCapability::Available);
    let original = temp.path().join("Light_001.fits");
    fs::write(&original, b"light").unwrap();
    let cloned = probe_clone(&original, &folder);
    assert!(cloned || !cfg!(target_os = "macos"), "a macOS temp folder is on APFS");
    assert!(fs::read_dir(&folder).unwrap().next().is_none());
    assert!(probe_symlinks(&folder.join("missing")).is_err());
    assert!(!probe_clone(&temp.path().join("missing"), &folder));
}

/// CT3: a reported reason keeps its code and drops its producer's text.
#[test]
fn a_reported_reason_carries_no_os_text() {
    let error = io::Error::from_raw_os_error(13);
    let produced = failed(Path::new("/SENTINEL/View (building)/Light_001.fits"), &error);
    assert!(!produced.detail.contains("os error"), "{produced:?}");
    let raw = reason(ReasonCode::SourceUnavailable, format!("/SENTINEL: {error}"));
    let reported = reported(&NativePath::from_path(Path::new("Light_001.fits")), &raw);
    assert_eq!(reported.code, ReasonCode::SourceUnavailable);
    assert!(!reported.detail.contains("SENTINEL") && !reported.detail.contains("os error"));
}

#[test]
fn a_rename_never_replaces_what_is_there() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = (temp.path().join("View (building)"), temp.path().join("View"));
    fs::create_dir(&from).unwrap();
    fs::create_dir(&to).unwrap();
    let error = transfer::rename_noreplace(&from, &to).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert!(from.exists() && to.exists());
}

/// C3: a root that is a link is refused unread; nothing below it is
/// listed, cleared or removed.
#[cfg(unix)]
#[test]
fn a_linked_root_is_refused_and_never_walked() {
    let temp = tempfile::tempdir().unwrap();
    let elsewhere = temp.path().join("elsewhere");
    fs::create_dir_all(elsewhere.join("empty")).unwrap();
    fs::write(elsewhere.join("notes.txt"), b"not ours").unwrap();
    let root = temp.path().join("View (previous)");
    std::os::unix::fs::symlink(&elsewhere, &root).unwrap();

    let refused = files_below(&root).unwrap_err();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].0, root);
    assert_eq!(refused[0].1.code, ReasonCode::SourceUnavailable);
    assert!(!holds_nothing(&root));
    assert!(foreign_files(&root, &BTreeSet::new()).is_err());
    let ours = Ours { digests: BTreeSet::new(), patches: Arc::default() };
    assert_eq!(clear_building(&root, &ours), std::slice::from_ref(&root));
    remove_empty_folders(&root);
    assert!(elsewhere.join("empty").is_dir(), "nothing below the link is removed");
    assert!(elsewhere.join("notes.txt").exists());
}

/// C10: a folder that can't be read is named, and `files_below` gives
/// no partial list; an absent root holds nothing.
#[cfg(unix)]
#[test]
fn an_unreadable_entry_is_named_never_omitted() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Processing");
    fs::create_dir_all(root.join("WBPP")).unwrap();
    fs::write(root.join("WBPP/registered.xisf"), b"registered").unwrap();
    let hidden = root.join("Siril");
    fs::create_dir(&hidden).unwrap();
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o000)).unwrap();

    let refused = files_below(&root);
    let held = holds_nothing(&root);
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o755)).unwrap();
    let refused = refused.unwrap_err();
    assert_eq!(refused.iter().map(|(path, _)| path).collect::<Vec<_>>(), [&hidden]);
    assert!(!held);
    assert_eq!(files_below(&root).unwrap(), [PathBuf::from("WBPP/registered.xisf")]);
    assert_eq!(files_below(&temp.path().join("absent")).unwrap(), [] as [PathBuf; 0]);
}

/// cyqdo: an `AppleDouble` companion `._X` beside an entry `X` is part of
/// it and never listed; a `._` file with no entry beside it, or without
/// the `AppleDouble` header, is listed like any file.
#[test]
fn an_apple_double_companion_is_part_of_its_entry() {
    let temp = tempfile::tempdir().unwrap();
    let view = temp.path().join("View");
    fs::create_dir_all(view.join("Darks")).unwrap();
    let mut companion = vec![0x00_u8, 0x05, 0x16, 0x07];
    companion.resize(4096, 0);
    fs::write(view.join("Darks/Dark_001.fits"), b"placed").unwrap();
    fs::write(view.join("Darks/._Dark_001.fits"), &companion).unwrap();
    fs::write(view.join("._Darks"), &companion).unwrap();
    fs::write(view.join("._Orphan.fits"), &companion).unwrap();
    fs::write(view.join("notes.txt"), b"the user's").unwrap();
    fs::write(view.join("._notes.txt"), b"not AppleDouble").unwrap();
    let placed = BTreeSet::from([PathBuf::from("Darks/Dark_001.fits")]);
    let foreign: Vec<PathBuf> =
        foreign_files(&view, &placed).unwrap().into_iter().map(|(path, _)| path).collect();
    assert_eq!(
        foreign,
        [PathBuf::from("._Orphan.fits"), PathBuf::from("._notes.txt"), PathBuf::from("notes.txt")]
    );
}

/// The walk asks the classifier before it descends: an entry it calls a
/// link is not a folder even though the filesystem says it is one. This is
/// the guard for a Windows reparse point that Rust does not classify as a
/// symlink (a cloud placeholder).
#[test]
fn list_never_reports_a_classified_link_as_a_folder() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("placeholder")).unwrap();

    let real = list(temp.path(), |_| false).unwrap();
    assert_eq!(real, [(std::ffi::OsString::from("placeholder"), true)]);
    let classified = list(temp.path(), |_| true).unwrap();
    assert_eq!(classified, [(std::ffi::OsString::from("placeholder"), false)]);
}

/// The companion probe never opens an entry the classifier calls a link,
/// so a classified `._x` with the `AppleDouble` magic stays a file to keep.
#[test]
fn starts_with_never_opens_a_classified_link() {
    let temp = tempfile::tempdir().unwrap();
    let probe = temp.path().join("._x");
    fs::write(&probe, APPLE_DOUBLE).unwrap();

    assert!(starts_with(&probe, &APPLE_DOUBLE, |_| false));
    assert!(!starts_with(&probe, &APPLE_DOUBLE, |_| true));
}

/// STO-FR-04/05: a link the user made inside the folder is an entry of its
/// own; a walk never lists what it points at.
#[cfg(unix)]
#[test]
fn a_walk_lists_a_linked_folder_as_an_entry_and_never_follows_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("View (previous)");
    fs::create_dir_all(root.join("night")).unwrap();
    fs::write(root.join("night/Light_001.fits"), b"inside").unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("theirs.fits"), b"outside").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();

    let walked = walk(&root);
    assert_eq!(walked.files, [root.join("linked"), root.join("night/Light_001.fits")]);
    assert!(walked.unreadable.is_empty(), "nothing is unreadable");
}

/// STO-FR-04/05 on Windows: a junction the user made inside the folder
/// is an entry of its own, like a symlink; a walk never lists what it
/// points at. Rust already classifies a junction as no folder, so this
/// holds without the reparse-point guards; the non-name-surrogate case
/// they exist for (a cloud placeholder) cannot be built without unsafe
/// code, so the guards are tested with a classifier instead
/// (`list_never_reports_a_classified_link_as_a_folder`) and the attribute
/// mask in `fs_pathsafe`.
#[cfg(windows)]
#[test]
fn a_walk_lists_a_junction_as_an_entry_and_never_follows_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("View (previous)");
    fs::create_dir_all(root.join("night")).unwrap();
    fs::write(root.join("night/Light_001.fits"), b"inside").unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("theirs.fits"), b"outside").unwrap();
    let junction = root.join("linked");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J", junction.to_str().unwrap(), outside.to_str().unwrap()])
        .status()
        .expect("mklink invocation failed");
    assert!(status.success(), "mklink /J failed to create the test junction");

    let walked = walk(&root);
    assert_eq!(walked.files, [root.join("linked"), root.join("night/Light_001.fits")]);
    assert!(walked.unreadable.is_empty(), "nothing is unreadable");
}

/// 5u6x7 (3): a kept file below a folder that is a link is refused unread,
/// and nothing outside `View (previous)/` moves.
#[cfg(unix)]
#[test]
fn a_kept_file_below_a_linked_folder_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("NGC 7000");
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    fs::create_dir_all(&previous).unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("notes.txt"), b"not the Project's").unwrap();
    std::os::unix::fs::symlink(&outside, previous.join("night")).unwrap();

    let refused = prepare_kept(&project, Path::new("night/notes.txt"), 1);
    assert!(matches!(refused, Err(Kept::Failed(_))), "{refused:?}");
    assert_eq!(fs::read(outside.join("notes.txt")).unwrap(), b"not the Project's");
    assert!(walk(&project.join(VIEW_KEPT_FOLDER)).files.is_empty(), "nothing moved");
}

/// LIB-AC-33 and D19: an original replaced by an identical copy (new
/// file id and mtime, same bytes) after it was chosen still holds a
/// calibration pin, whose bytes decide, but not a light, which must
/// still be the very file it was chosen as.
#[test]
fn only_a_calibration_pin_accepts_its_bytes_in_a_new_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Lights");
    fs::create_dir(&root).unwrap();
    let path = root.join("Light_001.fits");
    fs::write(&path, b"the chosen bytes").unwrap();
    let chosen = observe_source(&root, &path).unwrap();
    let basis = chosen.fingerprint;
    let sha256 = chosen.sha256;
    assert!(sha256.is_some(), "the chosen file is hashed");

    let copy = root.join("copy.tmp");
    fs::write(&copy, b"the chosen bytes").unwrap();
    let later =
        fs::metadata(&path).unwrap().modified().unwrap() + std::time::Duration::from_secs(60);
    fs::File::options().write(true).open(&copy).unwrap().set_modified(later).unwrap();
    fs::rename(&copy, &path).unwrap();

    let light = snapshot(&root, &path, &basis, sha256.as_deref(), false, &OsVolumes);
    assert!(
        matches!(light, Err(ref why) if why.code == ReasonCode::SourceDrift),
        "a light must stay the file it was chosen as: {light:?}"
    );
    let pin = snapshot(&root, &path, &basis, sha256.as_deref(), true, &OsVolumes);
    assert!(pin.is_ok(), "a pin's recorded bytes hold it: {pin:?}");
}

/// Review of PR 2396 round 9: an original that changed before the swap
/// is reported by its exact native path, never its display text, so a
/// name holding byte `FE` is not read as one holding U+FFFD.
#[cfg(unix)]
#[test]
fn a_changed_original_is_reported_by_its_native_path() {
    use std::os::unix::ffi::OsStrExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Lights");
    fs::create_dir(&root).unwrap();
    let mut name = b"Light_".to_vec();
    name.push(0xfe);
    name.extend_from_slice(b".fits");
    let path = root.join(std::ffi::OsStr::from_bytes(&name));
    fs::write(&path, b"the chosen bytes").unwrap();
    let evidence = observe_source(&root, &path).unwrap();
    fs::write(&path, b"other bytes, a longer file").unwrap();

    let snapshots = BTreeMap::from([(Uuid::nil(), evidence)]);
    let failures = verify_built(&temp.path().join("View (building)"), &[], &snapshots);

    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].0, NativePath::from_path(&path));
}

/// Windows twin of the test above (astro_plan-0l2j1): a name holding an
/// unpaired surrogate is reported by its wide units, never as the text
/// with U+FFFD in its place.
#[cfg(windows)]
#[test]
fn a_changed_original_with_a_lone_surrogate_is_reported_by_its_native_path() {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Lights");
    fs::create_dir(&root).unwrap();
    let mut name: Vec<u16> = "Light_".encode_utf16().collect();
    name.push(0xD800);
    name.extend(".fits".encode_utf16());
    let path = root.join(std::ffi::OsString::from_wide(&name));
    fs::write(&path, b"the chosen bytes").unwrap();
    let evidence = observe_source(&root, &path).unwrap();
    fs::write(&path, b"other bytes, a longer file").unwrap();

    let snapshots = BTreeMap::from([(Uuid::nil(), evidence)]);
    let failures = verify_built(&temp.path().join("View (building)"), &[], &snapshots);

    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].0, NativePath::from_path(&path));
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    assert_eq!(failures[0].0, NativePath::WindowsUtf16(units));
}

/// Paths as the sheet sends the ticked ones back: the wire's `display` is
/// replaced by one string, so only the native payload tells them apart.
fn through_the_wire(paths: &[NativePath]) -> Vec<NativePath> {
    let mut wire = serde_json::to_value(paths).unwrap();
    for path in wire.as_array_mut().unwrap() {
        path["display"] = "same".into();
    }
    serde_json::from_value(wire).unwrap()
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

    /// Review of PR 2396 round 8: any two native paths, Unix bytes or
    /// Windows units, stay two through the IPC wire and back, whatever
    /// their display text.
    #[test]
    fn distinct_native_paths_stay_distinct_on_the_wire(
        unix in proptest::collection::btree_set(proptest::collection::vec(proptest::prelude::any::<u8>(), 0..6), 1..6),
        windows in proptest::collection::btree_set(proptest::collection::vec(proptest::prelude::any::<u16>(), 0..6), 1..6),
    ) {
        let found: Vec<NativePath> = unix
            .iter()
            .map(|bytes| NativePath::UnixBytes(bytes.clone()))
            .chain(windows.iter().map(|units| NativePath::WindowsUtf16(units.clone())))
            .collect();
        let back = through_the_wire(&found);
        proptest::prop_assert_eq!(&back, &found);
        let distinct: BTreeSet<_> = back.into_iter().collect();
        proptest::prop_assert_eq!(distinct.len(), unix.len() + windows.len());
    }
}

#[cfg(target_os = "linux")]
proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(128))]

    /// Review of PR 2396 round 8: folders whose names differ in any byte
    /// (`FE` against the literal `\xFE` among them) are each read as
    /// their own foreign file and stay so through the wire and back.
    #[test]
    fn distinct_unix_folders_stay_distinct_through_apply(
        names in proptest::collection::btree_set(
            proptest::collection::vec(
                proptest::sample::select(vec![b'\\', b'x', b'F', b'E', b'a', b'.', 0xfe, 0xff, 0xef, 0xbb, 0xbf]),
                1..5,
            ),
            1..5,
        ),
    ) {
        use std::os::unix::ffi::OsStrExt;
        let names: Vec<Vec<u8>> = names.into_iter().filter(|name| name != b"." && name != b"..").collect();
        let temp = tempfile::tempdir().unwrap();
        let view = temp.path().join("View");
        fs::create_dir(&view).unwrap();
        for name in &names {
            let folder = view.join(std::ffi::OsStr::from_bytes(name));
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("light.fits"), name).unwrap();
        }
        let found: Vec<crate::ForeignFile> = foreign_files(&view, &BTreeSet::new())
            .unwrap()
            .into_iter()
            .map(|(path, evidence)| crate::ForeignFile { path: NativePath::from_path(&path), evidence })
            .collect();
        let sheet: Vec<crate::ForeignFile> =
            serde_json::from_value(serde_json::to_value(&found).unwrap()).unwrap();
        proptest::prop_assert_eq!(&sheet, &found);
        let ticked: Vec<NativePath> = sheet.into_iter().map(|file| file.path).collect();
        let back: BTreeSet<NativePath> = through_the_wire(&ticked).into_iter().collect();
        let expected: BTreeSet<NativePath> = names
            .iter()
            .map(|name| NativePath::UnixBytes([name.as_slice(), b"/light.fits"].concat()))
            .collect();
        proptest::prop_assert_eq!(back, expected);
    }
}

/// This host's volume under a swappable stable id, counting the probes
/// (each one a `diskutil` spawn on macOS).
struct CountingVolume {
    mounted: std::sync::Arc<std::sync::Mutex<String>>,
    probes: std::sync::Arc<AtomicUsize>,
}

impl crate::inventory::VolumeProbe for CountingVolume {
    fn probe(
        &self,
        path: &Path,
        meta: &fs::Metadata,
    ) -> Result<crate::inventory::Probed, crate::LibraryError> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        let mut probed = OsVolumes.probe(path, meta)?;
        probed.volume.stable_id = Some(self.mounted.lock().unwrap().clone());
        Ok(probed)
    }

    fn handle_volume(
        &self,
        _path: &Path,
        _meta: &fs::Metadata,
    ) -> Option<crate::inventory::HandleVolume> {
        let id = self.mounted.lock().unwrap().clone();
        Some(crate::inventory::HandleVolume { id, mount: String::new() })
    }
}

/// F1: a run snapshotting many sources of one volume probes it once, not
/// once per file; a volume that reports another id mid-run misses the
/// cache, is probed afresh, and its files are refused.
#[test]
fn a_snapshot_run_probes_a_volume_once_and_refuses_a_swapped_one() {
    use crate::inventory::{warm_root, VolumeCache};
    const FILES: usize = 6;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Lights");
    fs::create_dir(&root).unwrap();
    // Windows compares the id against the entry's real volume serial, so the
    // first volume carries the real one; the swapped id is refused there too.
    #[cfg(windows)]
    let first_id = crate::inventory::VolumeProbe::probe(
        &OsVolumes,
        &root,
        &fs::symlink_metadata(&root).unwrap(),
    )
    .unwrap()
    .volume
    .stable_id
    .expect("the host volume has a serial");
    #[cfg(not(windows))]
    let first_id = "VOLUME-A".to_owned();
    let mounted = std::sync::Arc::new(std::sync::Mutex::new(first_id));
    let probes = std::sync::Arc::new(AtomicUsize::new(0));
    let counting = || CountingVolume {
        mounted: std::sync::Arc::clone(&mounted),
        probes: std::sync::Arc::clone(&probes),
    };
    let mut chosen = Vec::new();
    for n in 0..FILES {
        let path = root.join(format!("Light_{n:03}.fits"));
        fs::write(&path, format!("frame {n}")).unwrap();
        let evidence = observe_source_in(&root, &path, &counting()).unwrap();
        chosen.push((path, evidence));
    }
    probes.store(0, Ordering::SeqCst);

    let run = VolumeCache::over(counting());
    warm_root(&root, &run);
    for (path, evidence) in &chosen {
        let held =
            snapshot(&root, path, &evidence.fingerprint, evidence.sha256.as_deref(), false, &run);
        assert!(held.is_ok(), "{path:?}: {held:?}");
    }
    assert_eq!(probes.load(Ordering::SeqCst), 1, "{FILES} sources on one volume probe it once");

    *mounted.lock().unwrap() = "VOLUME-B".to_owned();
    let (path, evidence) = &chosen[0];
    let swapped =
        snapshot(&root, path, &evidence.fingerprint, evidence.sha256.as_deref(), false, &run);
    assert!(swapped.is_err(), "a volume that changed mid-run is refused: {swapped:?}");
    assert!(probes.load(Ordering::SeqCst) > 1, "the other volume id missed the cache");
}
