use super::*;
use crate::SymlinkCapability;

/// PREP-FR-23: the probe reports what it found in a folder and leaves
/// nothing in it (PREP-AC-45), and a folder that holds nothing is an error.
#[test]
fn the_probe_leaves_no_file_behind() {
    let temp = tempfile::tempdir().unwrap();
    let report = probe(temp.path(), &[]).unwrap();
    assert_eq!(report.symlink, SymlinkCapability::Available);
    assert!(report.hard_link, "a hard link can be made on a temp folder");
    assert!(!report.other_volume && report.same_kind_as_sources, "no sources, none apart");
    assert_eq!(report.junction.is_some(), cfg!(windows));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0, "no probe folder is left");
    assert!(probe(&temp.path().join("missing"), &[]).is_err());
}

/// The probe folder is the only thing it makes, and it is named for
/// `PlateVault`, so a user finds nothing else of theirs touched.
#[test]
fn the_probe_touches_no_other_file_of_the_folder() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("mine.txt"), b"keep").unwrap();
    probe(temp.path(), &[]).unwrap();
    let names: Vec<_> = fs::read_dir(temp.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["mine.txt"]);
    assert_eq!(fs::read(temp.path().join("mine.txt")).unwrap(), b"keep");
}
