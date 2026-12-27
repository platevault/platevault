// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// An editor saves by renaming a new file over the old one between the
/// probe's open and its fingerprint: the probe describes the file it
/// opened, not the one saved over it.
#[test]
fn a_file_saved_over_after_the_open_does_not_change_which_file_is_described() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("Ha_001.fits");
    let saved = dir.path().join("saved.fits");
    fs::write(&original, vec![1_u8; 100]).unwrap();
    fs::write(&saved, b"short").unwrap();
    let before = probe_fingerprint(&original).unwrap();

    let (path, moved) = (original.clone(), dir.path().join("moved.fits"));
    AFTER_OPEN_HOOK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            fs::rename(&path, &moved).unwrap();
            fs::rename(&saved, &path).unwrap();
        }));
    });
    let probed = probe_readable_fingerprint_in(&original, None, &VolumeMemo::default()).unwrap();

    assert_eq!(probed.size_bytes, before.size_bytes, "the file opened, not the one saved over");
    assert_eq!(probed.modified_ns, before.modified_ns);
    assert_eq!(probed.identity, before.identity);
    assert_eq!(fs::metadata(&original).unwrap().len(), 5, "the save did happen");
}
