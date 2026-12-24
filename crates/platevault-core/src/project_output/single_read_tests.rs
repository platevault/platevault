use std::fs;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::{
    classify, classify_with, read_hashed, verified_capture_date, verified_capture_date_with,
    MasterCandidate, DATE,
};
use crate::inventory;

/// A FITS master dark whose DATE-OBS is `date` (same length for every date).
fn dark(date: &str) -> Vec<u8> {
    let mut header = Vec::new();
    for text in [
        "SIMPLE  =                    T".to_owned(),
        "BITPIX  =                   16".to_owned(),
        "NAXIS   =                    0".to_owned(),
        "IMAGETYP= 'Dark'".to_owned(),
        "STACKCNT= 20".to_owned(),
        format!("DATE-OBS= '{date}T22:00:00'"),
        "END".to_owned(),
    ] {
        let mut card = [b' '; 80];
        card[..text.len()].copy_from_slice(text.as_bytes());
        header.extend_from_slice(&card);
    }
    header.resize(2880, b' ');
    header
}

/// A reader that, right after the real read, rewrites the file in place
/// with `other` (same size) and puts its modification time back, so no
/// later metadata probe can tell.
fn swapping_after_read(
    other: &[u8],
) -> impl Fn(&Path, &Path) -> Result<(crate::EntryEvidence, Vec<u8>), crate::LibraryError> + '_ {
    move |root, path| {
        let read = read_hashed(root, path)?;
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        fs::write(path, other).unwrap();
        fs::File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
        Ok(read)
    }
}

/// A reader that, right before the real read, rewrites the file in place
/// with `other` (same size) and puts its modification time back, so the
/// fingerprint still matches and only a read after the first look differs.
fn swapping_before_read(
    other: &[u8],
) -> impl Fn(&Path, &Path) -> Result<(crate::EntryEvidence, Vec<u8>), crate::LibraryError> + '_ {
    move |root, path| {
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        fs::write(path, other).unwrap();
        fs::File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
        read_hashed(root, path)
    }
}

fn day(text: &str) -> time::Date {
    time::Date::parse(text, DATE).unwrap()
}

#[test]
fn a_legacy_offer_is_dated_from_the_bytes_its_digest_matched() {
    let place = tempfile::tempdir().unwrap();
    let processing = place.path();
    let file = processing.join("master_dark.fits");
    let first = dark("2026-09-01");
    let second = dark("2025-01-01");
    assert_eq!(first.len(), second.len());
    fs::write(&file, &first).unwrap();
    let sha256 = hex::encode(Sha256::digest(&first));

    let read = swapping_after_read(&second);
    assert_eq!(
        verified_capture_date_with(&read, processing, &file, &sha256),
        Some(day("2026-09-01")),
        "the date is of the hashed bytes, not of the file that replaced them"
    );
    assert_eq!(verified_capture_date(processing, &file, &sha256), None, "digest now differs");
}

#[test]
fn a_new_offer_is_dated_from_the_bytes_it_hashed() {
    let place = tempfile::tempdir().unwrap();
    let processing = place.path();
    let file = processing.join("master_dark.fits");
    let first = dark("2026-09-01");
    fs::write(&file, &first).unwrap();
    let fingerprint = inventory::probe_fingerprint(&file).unwrap();
    let candidate =
        MasterCandidate { path: file, relative: "master_dark.fits".into(), fingerprint };

    let second = dark("2025-01-01");
    let read = swapping_before_read(&second);
    let classified = classify_with(&read, processing, vec![candidate]);
    let (_, sha256, captured) =
        classified[0].master.as_ref().expect("the hashed bytes are a master dark");
    // Dating from a read before the hash would pair B's digest with A's date.
    assert_eq!(*sha256, hex::encode(Sha256::digest(&second)));
    assert_eq!(captured.as_deref(), Some("2025-01-01"));
}

#[test]
fn a_master_edited_after_it_was_listed_is_left_for_the_next_pass() {
    let place = tempfile::tempdir().unwrap();
    let processing = place.path();
    let file = processing.join("master_dark.fits");
    fs::write(&file, dark("2026-09-01")).unwrap();
    let fingerprint = inventory::probe_fingerprint(&file).unwrap();
    let candidate =
        MasterCandidate { path: file.clone(), relative: "master_dark.fits".into(), fingerprint };
    let mut edited = dark("2025-01-01");
    edited.extend_from_slice(&[0; 2880]);
    fs::write(&file, edited).unwrap();

    assert!(classify(processing, vec![candidate]).is_empty());
}
