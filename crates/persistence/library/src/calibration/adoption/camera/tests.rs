//! The state model of slot-00yon-r7.md: the camera rule over the records of
//! one digest, and the waits, cell by cell (operation state x how the record
//! names the reviewed file x whether the volume's file IDs are stable).

use platevault_model::{PathSensitivity, VolumeIdentity};

use super::*;

const A: Uuid = Uuid::from_u128(0xA);
const B: Uuid = Uuid::from_u128(0xB);

fn identity(stable: bool, inode: u32) -> FileIdentity {
    FileIdentity {
        volume: VolumeIdentity {
            filesystem: if stable { "ext4" } else { "tmpfs" }.into(),
            stable_id: Some(if stable { "stable" } else { "unstable" }.into()),
            file_ids_stable: stable,
            case: PathSensitivity::Sensitive,
            normalization: PathSensitivity::Sensitive,
        },
        file_id: Some(inode.to_string()),
    }
}

fn at(root: &str, tail: &str, identity: FileIdentity) -> FileRef {
    FileRef {
        identity: Some(identity),
        path: Path::new(root).join(tail),
        tail: Some(PathBuf::from(tail)),
    }
}

/// The reviewed file: inode 1 at `/cal/hop/f.fits`.
fn file(stable: bool) -> FileRef {
    at("/cal", "hop/f.fits", identity(stable, 1))
}

/// How a record names a file, relative to the reviewed one.
#[derive(Clone, Copy, Debug)]
enum Names {
    /// The same identity at another path: a hard link, a rename, a
    /// reselected root.
    Exact,
    /// A path that differs only in case, another inode.
    CaseOnly,
    /// The same path, another inode: a replaced file.
    Replaced,
    /// The same path below another root (a reselected root), another inode.
    SameTail,
    /// Another path and another file.
    Unrelated,
}

const ALL: [Names; 5] =
    [Names::Exact, Names::CaseOnly, Names::Replaced, Names::SameTail, Names::Unrelated];

fn named(names: Names, stable: bool) -> FileRef {
    match names {
        Names::Exact => at("/cal", "alias/link.fits", identity(stable, 1)),
        Names::CaseOnly => at("/cal", "HOP/f.fits", identity(stable, 2)),
        Names::Replaced => at("/cal", "hop/f.fits", identity(stable, 3)),
        Names::SameTail => at("/old", "hop/f.fits", identity(stable, 5)),
        Names::Unrelated => at("/cal", "other/n.fits", identity(stable, 6)),
    }
}

/// The record may be the reviewed file: it touches it.
fn may_be(names: Names, stable: bool) -> bool {
    match names {
        Names::Exact => stable,
        Names::CaseOnly => true,
        Names::Replaced | Names::SameTail => !stable,
        Names::Unrelated => false,
    }
}

fn origin() -> FileRef {
    at("/cal", "masters/m.fits", identity(true, 9))
}

fn write(running: bool, same_bytes: bool, destination: FileRef) -> Write {
    Write {
        op_id: "s".into(),
        running,
        same_bytes,
        source: origin(),
        destination: Some(destination),
    }
}

fn landing(same_bytes: bool, landed: FileRef) -> Landing {
    Landing {
        op_id: "i".into(),
        same_bytes,
        source: at("/card", "x.fits", identity(true, 77)),
        landed: Some(landed),
    }
}

/// The 18:15Z rule: one camera, however many records chose it, is chosen;
/// two conflict; none is none. Only the set of choices counts.
#[test]
fn camera_for_folds_the_choices_of_one_digest() {
    assert_eq!(CameraFor::of([]), CameraFor::None);
    assert_eq!(CameraFor::of([A]), CameraFor::Chosen(A));
    assert_eq!(CameraFor::of([A, A, A]), CameraFor::Chosen(A));
    assert_eq!(CameraFor::of([A, B]), CameraFor::Conflict);
    assert_eq!(CameraFor::of([B, A, A]), CameraFor::Conflict);
}

#[test]
fn an_operation_running_on_these_bytes_waits_in_every_cell() {
    for stable in [true, false] {
        for names in ALL {
            let cell = format!("{names:?} stable={stable}");
            let running = [write(true, true, named(names, stable))];
            assert!(wait(&file(stable), &running, &[]).is_some(), "write {cell}");
            let landing = [landing(true, named(names, stable))];
            assert!(wait(&file(stable), &[], &landing).is_some(), "import {cell}");
        }
    }
}

/// An unsettled operation of other bytes, or a reviewed one of these bytes,
/// waits only where its record may name this very file.
#[test]
fn an_unsettled_operation_waits_only_where_it_may_be_the_file() {
    for stable in [true, false] {
        for names in ALL {
            let cell = format!("{names:?} stable={stable}");
            let expected = may_be(names, stable);
            let other = [write(true, false, named(names, stable))];
            assert_eq!(wait(&file(stable), &other, &[]).is_some(), expected, "other {cell}");
            let reviewed = [write(false, true, named(names, stable))];
            assert_eq!(wait(&file(stable), &reviewed, &[]).is_some(), expected, "review {cell}");
            let landing = [landing(false, named(names, stable))];
            assert_eq!(wait(&file(stable), &[], &landing).is_some(), expected, "import {cell}");
        }
    }
}

#[test]
fn nothing_unsettled_waits_for_nothing() {
    assert_eq!(wait(&file(true), &[], &[]), None);
}

#[test]
fn a_master_with_no_chosen_camera_stores_none_and_only_for_its_file() {
    let source = |sha: &str| ReviewedSource {
        asset_id: None,
        location_id: None,
        offer: None,
        import: None,
        relative_path: platevault_model::NativePath::from_path(Path::new("m.fits")),
        fingerprint: platevault_model::ObservationFingerprint {
            identity: identity(true, 1),
            size_bytes: 1,
            modified_ns: 0,
            content_sha256: None,
        },
        sha256: sha.into(),
    };
    let (mine, other) = (source("a"), source("b"));
    let confirmed = MasterCamera::for_source(Camera::Confirmed(A), &mine);
    assert_eq!(confirmed.columns(&mine).unwrap(), (Some(A.to_string()), Some("confirmed")));
    let none = MasterCamera::for_source(Camera::Unchosen(NoChoice(())), &mine);
    assert_eq!(none.columns(&mine).unwrap(), (None, None));
    assert!(none.columns(&other).is_err(), "a decision for another file");
}
