//! The state model of slot-00yon-r5.md, cell by cell: operation state x how
//! the record names the reviewed file x whether the volume's file IDs are
//! stable. Every cell that does not prove a camera refuses.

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
    /// reselected root. Proof only where the volume's IDs are stable.
    Exact,
    /// A path that differs only in case, another inode.
    CaseOnly,
    /// The same path, another inode: a replaced file.
    Replaced,
    /// The same path below another root (a reselected root), another inode.
    SameTail,
    /// Another path and another file, the same bytes.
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

/// What a settled record that wrote, or an indexed landing, decides: bind
/// through a stable exact identity, refuse where it may be the file without
/// proof (`None`), and otherwise prove nothing; the bytes' `history` then
/// refuses, since this record handled them.
fn settled_outcome(names: Names, stable: bool) -> Option<Decision> {
    match names {
        Names::Exact if stable => Some(Decision::Bind(A)),
        _ if may_be(names, stable) => None,
        _ => Some(Decision::NoProof),
    }
}

/// The file the import landed: inode 9 at `/cal/masters/m.fits`, stable.
fn origin() -> FileRef {
    at("/cal", "masters/m.fits", identity(true, 9))
}

fn write(open: bool, wrote: bool, source: FileRef, destination: FileRef) -> Write {
    Write {
        op_id: "s".into(),
        state: if open { OpState::Running } else { OpState::Settled },
        wrote,
        same_bytes: true,
        source,
        destination: Some(destination),
    }
}

fn landing(in_flight: bool, camera: Option<Uuid>, landed: FileRef) -> Landing {
    Landing {
        op_id: "i".into(),
        in_flight,
        camera,
        same_bytes: true,
        source: at("/card", "x.fits", identity(true, 77)),
        landed: Some(landed),
    }
}

fn refused(decision: &Decision) -> bool {
    matches!(decision, Decision::Refuse(_) | Decision::Wait(_))
}

fn check(decision: &Decision, expected: Option<Decision>, cell: &str) {
    match expected {
        Some(expected) => assert_eq!(*decision, expected, "{cell}"),
        None => assert!(refused(decision), "{cell}: {decision:?}"),
    }
}

#[test]
fn an_unsettled_operation_on_these_bytes_refuses_in_every_cell() {
    for stable in [true, false] {
        let file = file(stable);
        for names in ALL {
            let record = named(names, stable);
            let open = [write(true, false, origin(), record.clone())];
            let decision = decide(&file, &BTreeSet::new(), &open, &[]);
            assert!(refused(&decision), "open write {names:?} stable={stable}");
            let moving = [landing(true, None, record)];
            let decision = decide(&file, &BTreeSet::new(), &[], &moving);
            assert!(refused(&decision), "import in flight {names:?} stable={stable}");
            let decision = decide(&file, &BTreeSet::from([A]), &[], &moving);
            assert!(refused(&decision), "asset answer under flight {names:?} stable={stable}");
        }
    }
}

#[test]
fn an_unsettled_operation_of_other_bytes_refuses_only_where_it_may_be_the_file() {
    for stable in [true, false] {
        let file = file(stable);
        for names in ALL {
            let elsewhere = at("/x", "y.fits", identity(true, 50));
            let mut open = write(true, false, elsewhere, named(names, stable));
            open.same_bytes = false;
            let mut moving = landing(true, None, named(names, stable));
            moving.same_bytes = false;
            // The asset answer proves A, so only the wait can refuse.
            let writes = decide(&file, &BTreeSet::from([A]), &[open], &[]);
            let imports = decide(&file, &BTreeSet::from([A]), &[], &[moving]);
            let cell = format!("{names:?} stable={stable}");
            assert_eq!(refused(&writes), may_be(names, stable), "write {cell}");
            assert_eq!(refused(&imports), may_be(names, stable), "import {cell}");
        }
    }
}

#[test]
fn a_settled_write_binds_only_through_a_stable_exact_hop() {
    for stable in [true, false] {
        let file = file(stable);
        for names in ALL {
            let writes = [write(false, true, origin(), named(names, stable))];
            let landings = [landing(false, Some(A), origin())];
            let decision = decide(&file, &BTreeSet::new(), &writes, &landings);
            check(&decision, settled_outcome(names, stable), &format!("{names:?} {stable}"));
        }
    }
}

#[test]
fn a_settled_item_that_wrote_nothing_proves_nothing() {
    for stable in [true, false] {
        let file = file(stable);
        for names in ALL {
            let writes = [write(false, false, origin(), named(names, stable))];
            let landings = [landing(false, Some(A), origin())];
            let decision = decide(&file, &BTreeSet::new(), &writes, &landings);
            assert_eq!(decision, Decision::NoProof, "{names:?} stable={stable}");
        }
    }
}

#[test]
fn an_indexed_landing_binds_only_its_own_stable_identity() {
    for stable in [true, false] {
        let file = file(stable);
        for names in ALL {
            let landings = [landing(false, Some(A), named(names, stable))];
            let decision = decide(&file, &BTreeSet::new(), &[], &landings);
            check(&decision, settled_outcome(names, stable), &format!("{names:?} {stable}"));
        }
    }
}

#[test]
fn the_asset_answer_binds_and_disagreeing_cameras_refuse() {
    let file = file(true);
    assert_eq!(decide(&file, &BTreeSet::from([A]), &[], &[]), Decision::Bind(A));
    assert!(refused(&decide(&file, &BTreeSet::from([A, B]), &[], &[])));
    let landings =
        [landing(false, Some(A), origin()), landing(false, Some(B), named(Names::Exact, true))];
    let writes = [write(false, true, origin(), named(Names::Exact, true))];
    assert!(refused(&decide(&file, &BTreeSet::new(), &writes, &landings)));
    assert_eq!(decide(&file, &BTreeSet::new(), &[], &[]), Decision::NoProof, "no record");
    let elsewhere = [landing(false, Some(B), at("/cal", "other/n.fits", identity(true, 6)))];
    assert!(
        refused(&decide(&file, &BTreeSet::from([A]), &[], &elsewhere)),
        "the same bytes imported on another camera"
    );
}

/// r3 finding 2: X written from A's import on a volume with no stable IDs,
/// replaced by another file at X, then X copied to Y. Y inherits no lineage:
/// adoption refuses.
#[test]
fn a_reused_path_on_an_unstable_volume_hands_down_no_camera() {
    let x_written = at("/shm", "x.fits", identity(false, 20));
    let x_replacement = at("/shm", "x.fits", identity(false, 21));
    let writes = [
        write(false, true, origin(), x_written),
        write(false, true, x_replacement, named(Names::Exact, true)),
    ];
    let landings = [landing(false, Some(A), origin())];
    assert!(refused(&decide(&file(true), &BTreeSet::new(), &writes, &landings)));
}

/// r3 finding 1: a hard link to an Import's landed copy, at another path,
/// while the Import is unindexed, is refused even where the item's digest is
/// unknown; once indexed, the link is the landed file and binds A.
#[test]
fn a_hard_link_to_an_unindexed_landing_waits_then_binds() {
    let link = file(true);
    let mut moving = landing(true, None, named(Names::Exact, true));
    moving.same_bytes = false;
    assert!(refused(&decide(&link, &BTreeSet::new(), &[], &[moving])));
    let indexed = landing(false, Some(A), named(Names::Exact, true));
    assert_eq!(decide(&link, &BTreeSet::new(), &[], &[indexed]), Decision::Bind(A));
}

/// r2 finding 1: a root reselected between two settled Copies. Each hop is
/// the same stable identity under the old and the new root; A is bound.
#[test]
fn a_copy_of_a_copy_binds_through_stable_hops_across_a_reselect() {
    let hop1 = at("/moved", "hop1/m.fits", identity(true, 30));
    let hop1_recorded = at("/cal", "hop1/m.fits", identity(true, 30));
    let writes = [
        write(false, true, origin(), hop1_recorded),
        write(false, true, hop1, named(Names::Exact, true)),
    ];
    let landings = [landing(false, Some(A), origin())];
    assert_eq!(decide(&file(true), &BTreeSet::new(), &writes, &landings), Decision::Bind(A));
}

/// Red-team finding 3: an operation of these bytes that was only reviewed
/// and never started (a Trash of the card originals on another volume)
/// waits only where it may be the file, so it cannot hold adoption forever.
#[test]
fn a_reviewed_operation_of_these_bytes_waits_only_where_it_may_be_the_file() {
    for stable in [true, false] {
        let file = file(stable);
        for names in ALL {
            let mut reviewed = write(true, false, origin(), named(names, stable));
            reviewed.state = OpState::Reviewed;
            let decision = decide(&file, &BTreeSet::from([A]), &[reviewed], &[]);
            assert_eq!(refused(&decision), may_be(names, stable), "{names:?} stable={stable}");
        }
    }
}

/// Red-team finding 1: a landing that recorded the copy it wrote but was
/// never indexed (failed or uncertain after landing) still names its camera
/// for that exact file; it never leaves the file unbound.
#[test]
fn an_unindexed_settled_landing_binds_its_exact_copy() {
    let landings = [landing(false, Some(A), named(Names::Exact, true))];
    assert_eq!(decide(&file(true), &BTreeSet::new(), &[], &landings), Decision::Bind(A));
}

/// r4 finding: A's import landed a stable copy; a managed Copy wrote it to X
/// on a volume without stable IDs; X was hard-linked (same inode) or renamed
/// (same inode, new path) to Z; a second managed Copy wrote Z to Y on a
/// stable volume. Z cannot be proven to be X, so nothing proves A: the
/// bytes' `history` (an import and two copies of them) then refuses, so Y is
/// never stored without a camera and never bound to A by its digest.
#[test]
fn a_link_or_rename_on_an_unstable_volume_between_two_copies_proves_nothing() {
    let x = at("/shm", "x.fits", identity(false, 20));
    let z = at("/shm", "z.fits", identity(false, 20));
    let renamed = at("/shm", "sub/renamed.fits", identity(false, 20));
    for intermediate in [z, renamed] {
        let writes = [
            write(false, true, origin(), x.clone()),
            write(false, true, intermediate, named(Names::Exact, true)),
        ];
        let landings = [landing(false, Some(A), origin())];
        let decision = decide(&file(true), &BTreeSet::new(), &writes, &landings);
        assert_eq!(decision, Decision::NoProof);
    }
    // The control: the same chain with stable IDs at every hop binds A.
    let x = at("/shm", "x.fits", identity(true, 20));
    let z = at("/shm", "z.fits", identity(true, 20));
    let writes =
        [write(false, true, origin(), x), write(false, true, z, named(Names::Exact, true))];
    let landings = [landing(false, Some(A), origin())];
    assert_eq!(decide(&file(true), &BTreeSet::new(), &writes, &landings), Decision::Bind(A));
}

/// Red-team r5 m1: an unindexed Import of other bytes still landing a file
/// this master was copied from waits, so its camera is never bound through
/// that origin.
#[test]
fn an_import_still_landing_an_origin_waits() {
    let writes = [write(false, true, origin(), named(Names::Exact, true))];
    let mut moving = landing(true, Some(B), origin());
    moving.same_bytes = false;
    let decision = decide(&file(true), &BTreeSet::new(), &writes, &[moving]);
    assert!(refused(&decision), "{decision:?}");
}

/// A copy the library never recorded (an external copy of an imported master)
/// shares only the digest: it proves nothing, so `history` refuses it.
#[test]
fn the_digest_alone_binds_no_camera() {
    let landings = [landing(false, Some(A), origin())];
    assert_eq!(decide(&file(true), &BTreeSet::new(), &[], &landings), Decision::NoProof);
}

#[test]
fn a_master_with_no_chosen_camera_stores_none_and_only_for_its_file() {
    let source = |sha: &str| ReviewedSource {
        asset_id: None,
        location_id: None,
        offer: None,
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
    assert!(none.columns(&other).is_err(), "a proof for another file");
}
