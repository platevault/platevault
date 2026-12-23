// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use metadata_core::{v1_normalization_table, FrameType};
use std::fs;
use std::io::Write;

fn tmpdir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn write_file(dir: &Path, name: &str, content: &[u8]) {
    let path = dir.join(name);
    let mut f = fs::File::create(path).unwrap();
    f.write_all(content).unwrap();
}

fn write_realistic_fits(
    dir: &Path,
    name: &str,
    imagetyp: Option<&str>,
    stack_count: Option<(&str, u32)>,
) {
    let mut cards = vec![
        "SIMPLE  =                    T".to_owned(),
        "BITPIX  =                    8".to_owned(),
        "NAXIS   =                    2".to_owned(),
        "NAXIS1  =                    1".to_owned(),
        "NAXIS2  =                    1".to_owned(),
        "INSTRUME= 'ZWO ASI2600MM Pro'".to_owned(),
        "TELESCOP= 'Esprit 100ED'".to_owned(),
        "DATE-OBS= '2026-07-09T22:14:31.125'".to_owned(),
        "EXPTIME =                300.0".to_owned(),
        "GAIN    =                  100".to_owned(),
        "OFFSET  =                   50".to_owned(),
        "FILTER  = 'Ha'".to_owned(),
        "OBJECT  = 'M42'".to_owned(),
        "XBINNING=                    1".to_owned(),
        "YBINNING=                    1".to_owned(),
    ];
    if let Some(value) = imagetyp {
        cards.push(format!("IMAGETYP= '{value}'"));
    }
    if let Some((key, value)) = stack_count {
        cards.push(format!("{key:<8}= {value:>20}"));
    }

    let mut block = vec![b' '; 2880];
    for (idx, card) in cards.iter().enumerate() {
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
    }
    let end = cards.len() * 80;
    block[end..end + 3].copy_from_slice(b"END");
    block.extend_from_slice(&[0; 2880]);
    write_file(dir, name, &block);
}

struct PipelineCase {
    name: String,
    imagetyp: Option<&'static str>,
    stack_count: Option<(&'static str, u32)>,
    expected_type: Option<FrameType>,
    expected_master: bool,
    expected_detector: Option<&'static str>,
}

#[allow(clippy::too_many_lines)] // Keep each type's precedence cases adjacent for review.
fn master_pipeline_cases() -> Vec<PipelineCase> {
    let types = [
        ("light", "LIGHT", "Master Light", FrameType::Light, "flat"),
        ("dark", "DARK", "Master Dark", FrameType::Dark, "flat"),
        ("flat", "FLAT", "Master Flat", FrameType::Flat, "dark"),
        ("bias", "BIAS", "Master Bias", FrameType::Bias, "light"),
        ("darkflat", "DARKFLAT", "Master DarkFlat", FrameType::DarkFlat, "bias"),
    ];
    let mut cases = Vec::with_capacity(types.len() * 8 + 4);

    for (idx, (token, imagetyp, master_imagetyp, frame_type, conflicting_token)) in
        types.into_iter().enumerate()
    {
        cases.push(PipelineCase {
            name: format!("capture_{token}_001.fits"),
            imagetyp: Some(imagetyp),
            stack_count: None,
            expected_type: Some(frame_type),
            expected_master: false,
            expected_detector: None,
        });
        cases.push(PipelineCase {
            name: format!("integration_{token}_030.fits"),
            imagetyp: Some(imagetyp),
            stack_count: Some((if idx % 2 == 0 { "STACKCNT" } else { "NCOMBINE" }, 30)),
            expected_type: Some(frame_type),
            expected_master: true,
            expected_detector: Some("siril"),
        });
        cases.push(PipelineCase {
            name: format!("master_{token}.fits"),
            imagetyp: None,
            stack_count: None,
            expected_type: Some(frame_type),
            expected_master: true,
            expected_detector: Some("pixinsight"),
        });
        cases.push(PipelineCase {
            name: format!("master_{conflicting_token}_header_{token}.fits"),
            imagetyp: Some(imagetyp),
            stack_count: None,
            expected_type: Some(frame_type),
            expected_master: true,
            expected_detector: Some("pixinsight"),
        });
        cases.push(PipelineCase {
            name: format!("{token}_sub_0001.fits"),
            imagetyp: None,
            stack_count: None,
            expected_type: None,
            expected_master: false,
            expected_detector: None,
        });
        cases.push(PipelineCase {
            name: format!("master_{token}_stackcnt_one.fits"),
            imagetyp: Some(imagetyp),
            stack_count: Some(("STACKCNT", 1)),
            expected_type: Some(frame_type),
            expected_master: false,
            expected_detector: Some("siril"),
        });
        cases.push(PipelineCase {
            name: format!("combined_header_{token}.fits"),
            imagetyp: Some(master_imagetyp),
            stack_count: None,
            expected_type: Some(frame_type),
            expected_master: true,
            expected_detector: Some("pixinsight"),
        });
        cases.push(PipelineCase {
            name: format!("{token}_LUM_stacked.fits"),
            imagetyp: None,
            stack_count: None,
            expected_type: Some(frame_type),
            expected_master: true,
            expected_detector: Some("pixinsight"),
        });
    }

    cases.extend([
        PipelineCase {
            name: "integration_stackcnt_only.fits".to_owned(),
            imagetyp: None,
            stack_count: Some(("STACKCNT", 30)),
            expected_type: None,
            expected_master: false,
            expected_detector: None,
        },
        PipelineCase {
            name: "integration_ncombine_only.fits".to_owned(),
            imagetyp: None,
            stack_count: Some(("NCOMBINE", 30)),
            expected_type: None,
            expected_master: false,
            expected_detector: None,
        },
        PipelineCase {
            name: "unknown_header_neutral_name.fits".to_owned(),
            imagetyp: Some("JUNKTYPE"),
            stack_count: None,
            expected_type: None,
            expected_master: false,
            expected_detector: None,
        },
        PipelineCase {
            name: "neutral_no_header.fits".to_owned(),
            imagetyp: None,
            stack_count: None,
            expected_type: None,
            expected_master: false,
            expected_detector: None,
        },
    ]);

    cases
}

#[test]
fn realistic_headers_cover_master_permutations_through_scan_and_classify() {
    let cases = master_pipeline_cases();
    assert_eq!(
        cases.len(),
        44,
        "five frame types must exercise eight evidence paths plus four global negatives"
    );

    for case in cases {
        let tmp = tmpdir();
        write_realistic_fits(tmp.path(), &case.name, case.imagetyp, case.stack_count);
        let path = tmp.path().join(&case.name);

        let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
        assert_eq!(items.len(), 1, "{}: scan must return its FITS folder", case.name);
        assert_eq!(
            items[0].masters.len(),
            usize::from(case.expected_master),
            "{}: scan-time master result",
            case.name
        );
        if let Some(master) = items[0].masters.first() {
            assert_eq!(Some(master.detection.frame_type), case.expected_type, "{}", case.name);
            assert_eq!(master.detection.detector, case.expected_detector.unwrap(), "{}", case.name);
        }

        let classified =
            crate::classify::classify_one_file(&path, tmp.path(), &v1_normalization_table());
        assert_eq!(classified.frame_type, case.expected_type, "{}", case.name);
        assert_eq!(classified.is_master, case.expected_master, "{}", case.name);
        if let Some(detector) = case.expected_detector {
            assert_eq!(classified.master_detector, Some(detector), "{}", case.name);
        }
    }
}

#[test]
fn single_light_folder() {
    let tmp = tmpdir();
    write_file(tmp.path(), "light_001.fits", b"dummy fits content");
    write_file(tmp.path(), "light_002.fits", b"dummy fits content 2");

    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].fits_files.len(), 2);
    assert_eq!(items[0].lane, Lane::Fits);
}

#[test]
fn recursive_subfolders_produce_leaf_items() {
    let tmp = tmpdir();
    let lights = tmp.path().join("lights");
    let darks = tmp.path().join("darks");
    fs::create_dir_all(&lights).unwrap();
    fs::create_dir_all(&darks).unwrap();

    write_file(&lights, "light_001.fits", b"l1");
    write_file(&darks, "dark_001.fits", b"d1");

    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items.len(), 2, "each leaf folder is one item");
}

#[test]
fn intermediate_folder_without_files_is_not_an_item() {
    let tmp = tmpdir();
    let sub = tmp.path().join("date").join("target").join("lights");
    fs::create_dir_all(&sub).unwrap();
    write_file(&sub, "frame.fits", b"f");

    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items.len(), 1, "only the leaf with fits file is an item");
    assert!(items[0].folder_path.ends_with("lights"));
}

#[test]
fn video_files_routed_to_video_lane() {
    let tmp = tmpdir();
    let planetary = tmp.path().join("planetary");
    fs::create_dir_all(&planetary).unwrap();
    write_file(&planetary, "jupiter.ser", b"SER data");

    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].lane, Lane::Video);
    assert_eq!(items[0].video_files.len(), 1);
}

#[test]
fn empty_root_returns_no_items() {
    let tmp = tmpdir();
    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert!(items.is_empty());
}

#[test]
fn xisf_files_included_in_fits_lane() {
    let tmp = tmpdir();
    write_file(tmp.path(), "frame.xisf", b"XISF0100 data");

    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].lane, Lane::Fits);
    // xisf_files list populated, fits_files empty
    assert_eq!(items[0].xisf_files.len(), 1);
    assert_eq!(items[0].fits_files.len(), 0);
}

#[test]
fn non_directory_root_returns_error() {
    let tmp = tmpdir();
    let file_path = tmp.path().join("not_a_dir.fits");
    write_file(tmp.path(), "not_a_dir.fits", b"x");
    let err = scan_root(&file_path, &ScanOptions::default());
    assert!(err.is_err());
}

#[test]
fn format_fits_for_fits_only_folder() {
    let tmp = tmpdir();
    write_file(tmp.path(), "dark_001.fits", b"f1");
    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items[0].format, FileFormat::Fits);
}

#[test]
fn format_xisf_for_xisf_only_folder() {
    let tmp = tmpdir();
    write_file(tmp.path(), "dark_001.xisf", b"f1");
    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items[0].format, FileFormat::Xisf);
}

#[test]
fn format_mixed_for_folder_with_fits_and_xisf() {
    let tmp = tmpdir();
    write_file(tmp.path(), "dark_001.fits", b"f1");
    write_file(tmp.path(), "dark_002.xisf", b"f2");
    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items[0].format, FileFormat::Mixed);
}

#[test]
fn format_video_for_video_only_folder() {
    let tmp = tmpdir();
    let planetary = tmp.path().join("p");
    fs::create_dir_all(&planetary).unwrap();
    write_file(&planetary, "jupiter.ser", b"SER");
    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items[0].format, FileFormat::Video);
}

/// Non-FITS dummy files yield no masters (metadata unreadable → None).
#[test]
fn no_masters_for_dummy_fits_content() {
    let tmp = tmpdir();
    write_file(tmp.path(), "dark_001.fits", b"not a real fits file");
    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items.len(), 1);
    assert!(items[0].masters.is_empty(), "dummy file cannot be a master");
}

/// A master-shaped file name never outranks an unreadable header: the
/// extractor rejects a header with no recognisable keyword, so no
/// path-only inference runs (astro-plan-z7997).
#[test]
fn corrupt_master_named_fits_is_not_detected_as_a_master() {
    let tmp = tmpdir();
    let folder = tmp.path().join("calibration");
    fs::create_dir_all(&folder).unwrap();
    write_file(&folder, "masterDark.fits", &[0xffu8; 2880]);

    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items.len(), 1);
    assert!(
        items[0].masters.is_empty(),
        "a corrupt header carries no evidence for master detection"
    );
}

/// The neighbouring case the z7997 rejection must not swallow: a valid
/// header without `IMAGETYP` still reaches path inference.
#[test]
fn keywordless_imagetyp_master_still_infers_frame_type_from_path() {
    let tmp = tmpdir();
    let folder = tmp.path().join("calibration");
    fs::create_dir_all(&folder).unwrap();
    write_realistic_fits(&folder, "masterDark.fits", None, None);

    let items = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items.len(), 1);
    let master = items[0].masters.first().expect("path inference must still detect a master");
    assert_eq!(master.detection.frame_type, FrameType::Dark);
    assert!(!master.detection.stack_count_evidence, "no header integration count present");
}

/// On macOS and Linux `\` is an ordinary name character. A file named
/// `a\b.fits` beside the folder `a` holding `b.fits`, and a folder named
/// `c\d` beside the nested `c/d`, must reach scan and classification under
/// distinct wire paths, each joining back onto the root as the entry it
/// came from (bd astro-plan-3pvvc).
#[cfg(unix)]
#[test]
fn backslash_names_stay_apart_from_nested_paths_through_scan_and_classify() {
    let tmp = tmpdir();
    let root = tmp.path();
    let nested_dir = root.join("a");
    fs::create_dir_all(&nested_dir).unwrap();
    // An integration count makes each file a master, so scan reports its path.
    write_realistic_fits(root, "a\\b.fits", Some("DARK"), Some(("STACKCNT", 30)));
    write_realistic_fits(&nested_dir, "b.fits", Some("DARK"), Some(("STACKCNT", 30)));
    for folder in [root.join("c\\d"), root.join("c").join("d")] {
        fs::create_dir_all(&folder).unwrap();
        write_realistic_fits(&folder, "x.fits", Some("LIGHT"), None);
    }

    let items = scan_root(root, &ScanOptions::default()).unwrap().items;
    let folders: Vec<&str> = items.iter().map(|item| item.relative_path.as_str()).collect();
    assert_eq!(folders, ["", "a", "c/d", "c\\d"]);
    for item in &items {
        assert_eq!(root.join(&item.relative_path), item.folder_path, "{}", item.relative_path);
    }

    let masters: Vec<&ScannedMasterFile> = items.iter().flat_map(|item| &item.masters).collect();
    let master_paths: Vec<&str> = masters.iter().map(|m| m.relative_path.as_str()).collect();
    assert_eq!(master_paths, ["a\\b.fits", "a/b.fits"]);
    for master in &masters {
        assert_eq!(root.join(&master.relative_path), master.abs_path, "{}", master.relative_path);
    }

    let norm_table = v1_normalization_table();
    let files: Vec<&PathBuf> = items.iter().flat_map(|item| &item.fits_files).collect();
    let classified: Vec<String> = files
        .iter()
        .map(|file| crate::classify::classify_one_file(file, root, &norm_table).relative_path)
        .collect();
    assert_eq!(classified, ["a\\b.fits", "a/b.fits", "c/d/x.fits", "c\\d/x.fits"]);
    for (relative_path, file) in classified.iter().zip(files) {
        assert_eq!(&root.join(relative_path), file, "{relative_path} must name its own file");
    }
}

/// An earlier scan stored a macOS or Linux name containing `\` with the
/// `\` turned into `/` (bd astro-plan-3pvvc). The next scan lists the old
/// rows that name nothing, or that would make a master row classify a
/// different frame. It leaves out a nested entry's own row, and any old
/// text whose path runs through a link, which may be a drive that is not
/// mounted. A nested master's own row is listed for a refresh of its
/// master fields when a master with the backslash text is beside it. The
/// old texts of the frames in the folders are listed as master rows when
/// they name a path outside the root (`/v/x.fits`, `./w/x.fits`,
/// `../z/x.fits`) or a frame that is not a master (`t/u/x.fits`).
/// Deleting the listed rows is covered by `persistence_inbox`'s
/// `deleting_unconfirmed_old_rows_*` tests and by `desktop_shell`'s
/// `inbox_scan_legacy_rows` test.
#[cfg(unix)]
#[test]
fn scan_lists_rows_stored_under_the_old_backslash_text() {
    let tmp = tmpdir();
    let root = tmp.path();
    let folder = |relative: &str| {
        let dir = relative.split('/').fold(root.to_path_buf(), |dir, name| dir.join(name));
        fs::create_dir_all(&dir).unwrap();
        dir
    };
    let master = Some(("STACKCNT", 30));
    // Folders: `c\d` has no nested twin and `t\u` has one. The old text of
    // `\v`, `.\w` and `..\z` has an empty, `.` or `..` name. `g\h`'s old
    // text runs through `g`, a link to a drive that is not mounted.
    for name in ["c\\d", "t\\u", "t/u", "\\v", ".\\w", "..\\z", "g\\h"] {
        write_realistic_fits(&folder(name), "x.fits", Some("LIGHT"), None);
    }
    std::os::unix::fs::symlink(root.join("unmounted-drive"), root.join("g")).unwrap();
    // Masters at the root: nothing nested for `n\o`, a frame that is not a
    // master at `a/b.fits`, a master at `k/m.fits`.
    for name in ["a\\b.fits", "k\\m.fits", "n\\o.fits"] {
        write_realistic_fits(root, name, Some("DARK"), master);
    }
    write_realistic_fits(&folder("a"), "b.fits", Some("LIGHT"), None);
    write_realistic_fits(&folder("k"), "m.fits", Some("DARK"), master);

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows {
            folders: ["../z", "./w", "/v", "c/d"].map(str::to_owned).to_vec(),
            masters: [
                "../z/x.fits",
                "./w/x.fits",
                "/v/x.fits",
                "a/b.fits",
                "n/o.fits",
                "t/u/x.fits"
            ]
            .map(str::to_owned)
            .to_vec(),
            masters_to_refresh: vec!["k/m.fits".to_owned()],
            ..Default::default()
        }
    );
}

/// A backslash name next to a regular file named after its first part:
/// the master `a\b.fits` beside the file `a`, and the folder `c\d` beside
/// the file `c`. The old text `a/b.fits` and `c/d` runs through a file,
/// so nothing can be there, and both old rows are listed.
#[cfg(unix)]
#[test]
fn scan_lists_old_rows_whose_path_runs_through_a_file() {
    let tmp = tmpdir();
    let root = tmp.path();
    write_realistic_fits(root, "a\\b.fits", Some("DARK"), Some(("STACKCNT", 30)));
    write_file(root, "a", b"a regular file");
    let folder = root.join("c\\d");
    fs::create_dir_all(&folder).unwrap();
    write_realistic_fits(&folder, "x.fits", Some("LIGHT"), None);
    write_file(root, "c", b"another regular file");

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows {
            folders: vec!["c/d".to_owned()],
            masters: vec!["a/b.fits".to_owned()],
            ..Default::default()
        }
    );
}

/// A backslash folder name next to something that is not a folder at its
/// old text: the folder `c\d` beside the regular file `d` in the folder
/// `c`, and the folder `g\h.fits` beside the master `h.fits` in the
/// folder `g`. A folder row stored for `c/d` or `g/h.fits` could only plan
/// sources below a file, so both are listed; deleting the `g/h.fits`
/// folder rows keeps the master row stored there. Kept: `e/f`, where a
/// link sits (a link is never proof of anything).
#[cfg(unix)]
#[test]
fn scan_lists_an_old_folder_row_whose_path_names_a_file() {
    let tmp = tmpdir();
    let root = tmp.path();
    for name in ["c\\d", "e\\f", "g\\h.fits"] {
        let folder = root.join(name);
        fs::create_dir_all(&folder).unwrap();
        write_realistic_fits(&folder, "x.fits", Some("LIGHT"), None);
    }
    fs::create_dir_all(root.join("c")).unwrap();
    write_file(&root.join("c"), "d", b"a regular file");
    fs::create_dir_all(root.join("e")).unwrap();
    std::os::unix::fs::symlink(root.join("c").join("d"), root.join("e").join("f")).unwrap();
    fs::create_dir_all(root.join("g")).unwrap();
    write_realistic_fits(&root.join("g"), "h.fits", Some("DARK"), Some(("STACKCNT", 30)));

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows {
            folders: ["c/d", "g/h.fits"].map(str::to_owned).to_vec(),
            ..Default::default()
        }
    );
}

/// A backslash folder name next to a folder at its old text that holds no
/// frame directly. Listed, as rows whose items name files that are not
/// there: `c/d`, an empty folder beside `c\d`, and `e/f` beside `e\f`,
/// which holds only the folder `g` with a frame (the scan stores `e/f/g`).
/// Kept: `h/i`, which holds only a link to a frame (a link the scan skips
/// may be such a file), and `k/l`, which the scan cannot read (when the
/// test does not run as root).
#[cfg(unix)]
#[test]
fn scan_lists_an_old_folder_row_whose_path_names_a_bare_folder() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tmpdir();
    let root = tmp.path();
    for name in ["c\\d", "e\\f", "h\\i", "k\\l"] {
        let folder = root.join(name);
        fs::create_dir_all(&folder).unwrap();
        write_realistic_fits(&folder, "x.fits", Some("LIGHT"), None);
    }
    fs::create_dir_all(root.join("c").join("d")).unwrap();
    let deep = root.join("e").join("f").join("g");
    fs::create_dir_all(&deep).unwrap();
    write_realistic_fits(&deep, "x.fits", Some("LIGHT"), None);
    fs::create_dir_all(root.join("h").join("i")).unwrap();
    std::os::unix::fs::symlink(deep.join("x.fits"), root.join("h").join("i").join("x.fits"))
        .unwrap();
    let locked = root.join("k").join("l");
    fs::create_dir_all(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let locked_is_unreadable = fs::read_dir(&locked).is_err();

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    let mut folders = vec!["c/d".to_owned(), "e/f".to_owned()];
    if !locked_is_unreadable {
        // As root the folder is read, and it is empty.
        folders.push("k/l".to_owned());
    }
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows { folders, ..Default::default() }
    );
}

/// A backslash folder with no image or video file directly inside: the
/// scan stores nothing for it, but the old row of its old text may still
/// be there. Listed: `c/d` for the empty folder `c\d`, in a root that holds
/// no leaf folder at all; in a second root, `e/f` for `e\f`, which holds
/// only the folder `g` with a frame (the old text `e/f/g` of the stored
/// `e\f/g` is listed too), and `k/l` for the empty `k\l` beside an empty
/// folder `k/l`. Kept: `h/i`, the own row of the folder `h/i` with a frame
/// beside the empty `h\i`.
#[cfg(unix)]
#[test]
fn scan_lists_the_old_row_of_a_bare_backslash_folder() {
    let tmp = tmpdir();
    let root = tmp.path();
    fs::create_dir_all(root.join("c\\d")).unwrap();

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert!(scanned.items.is_empty(), "no leaf folder");
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows { folders: vec!["c/d".to_owned()], ..Default::default() }
    );

    let tmp = tmpdir();
    let root = tmp.path();
    let deep = root.join("e\\f").join("g");
    fs::create_dir_all(&deep).unwrap();
    write_realistic_fits(&deep, "x.fits", Some("LIGHT"), None);
    for name in ["h\\i", "k\\l"] {
        fs::create_dir_all(root.join(name)).unwrap();
    }
    let nested = root.join("h").join("i");
    fs::create_dir_all(&nested).unwrap();
    write_realistic_fits(&nested, "x.fits", Some("LIGHT"), None);
    fs::create_dir_all(root.join("k").join("l")).unwrap();

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows {
            folders: ["e/f", "e/f/g", "k/l"].map(str::to_owned).to_vec(),
            ..Default::default()
        }
    );
}

/// The old scan read `a\b.fits`, `c\d.fits` and `e\f.fits` as masters and
/// filled the rows at their old text, which the nested masters `a/b.fits`,
/// `c/d.fits` and `e/f.fits` share, from them. This scan cannot read
/// `a\b.fits` (its bytes are not a header), reads `c\d.fits` as a frame
/// that is not a master, and reads `e\f.fits` as a master. All three
/// nested masters' rows are listed for a refresh.
#[cfg(unix)]
#[test]
fn scan_refreshes_a_shared_master_row_whatever_it_reads_in_the_backslash_file() {
    let tmp = tmpdir();
    let root = tmp.path();
    let master = Some(("STACKCNT", 30));
    write_file(root, "a\\b.fits", b"not a FITS header");
    write_realistic_fits(root, "c\\d.fits", Some("LIGHT"), None);
    write_realistic_fits(root, "e\\f.fits", Some("DARK"), master);
    for (dir, name) in [("a", "b.fits"), ("c", "d.fits"), ("e", "f.fits")] {
        let dir = root.join(dir);
        fs::create_dir_all(&dir).unwrap();
        write_realistic_fits(&dir, name, Some("DARK"), master);
    }

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows {
            masters_to_refresh: ["a/b.fits", "c/d.fits", "e/f.fits"].map(str::to_owned).to_vec(),
            ..Default::default()
        }
    );
}

/// The old scan read `a\b.fits` as a master and stored its master row at
/// `a/b.fits`. This scan reads it as a light frame, and the nested
/// `a/b.fits` too, so a master row there would plan that light frame as a
/// master: `a/b.fits` is listed. So is `/c.fits`, the old text of the light
/// frame `\c.fits`, which names a path outside the root. Kept: `d/e.fits`,
/// the old text of the light frame `d\e.fits`, where nothing is. A master
/// row there cannot be classified, and the scan looks there only for a
/// file it reads as a master.
#[cfg(unix)]
#[test]
fn scan_lists_the_old_master_row_of_a_backslash_file_that_is_no_longer_a_master() {
    let tmp = tmpdir();
    let root = tmp.path();
    for name in ["a\\b.fits", "\\c.fits", "d\\e.fits"] {
        write_realistic_fits(root, name, Some("LIGHT"), None);
    }
    let nested = root.join("a");
    fs::create_dir_all(&nested).unwrap();
    write_realistic_fits(&nested, "b.fits", Some("LIGHT"), None);

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows {
            masters: ["/c.fits", "a/b.fits"].map(str::to_owned).to_vec(),
            ..Default::default()
        }
    );
}

/// On Windows `\` is a separator, so no wire text holds one and nothing
/// has old text: a bare nested folder `c\d`, a nested master `a\b.fits`
/// and a nested light frame `a\x.fits` list nothing. Without the
/// `cfg!(windows)` guard in `legacy_rows::old_text_under`, the walk's own
/// paths would give the old texts `c/d`, `a/b.fits` and `a/x.fits`, and
/// the rows of the real folder `c/d` and of the masters there would be
/// retired or rewritten.
#[cfg(windows)]
#[test]
fn scan_lists_no_old_rows_on_windows() {
    let tmp = tmpdir();
    let root = tmp.path();
    fs::create_dir_all(root.join("c").join("d")).unwrap();
    let folder = root.join("a");
    fs::create_dir_all(&folder).unwrap();
    write_realistic_fits(&folder, "b.fits", Some("DARK"), Some(("STACKCNT", 30)));
    write_realistic_fits(&folder, "x.fits", Some("LIGHT"), None);

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert_eq!(scanned.items.len(), 1, "the folder `a` is stored");
    assert_eq!(scanned.legacy_rows, crate::legacy_rows::LegacyRows::default());
}

/// A readable master `a\b.fits` beside the nested `a/b.fits` whose header
/// this scan cannot read: its bytes are not a header, or (when the test
/// does not run as root) it cannot be opened, as for the nested `n/o.fits`
/// beside `n\o.fits`. Whether the nested file is a master is unknown, so
/// the old rows `a/b.fits` and `n/o.fits`, which may be those masters' own,
/// are kept for a later scan to decide.
#[cfg(unix)]
#[test]
fn scan_keeps_an_old_master_row_whose_nested_file_it_cannot_read() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tmpdir();
    let root = tmp.path();
    let master = Some(("STACKCNT", 30));
    write_realistic_fits(root, "a\\b.fits", Some("DARK"), master);
    write_realistic_fits(root, "n\\o.fits", Some("DARK"), master);
    fs::create_dir_all(root.join("a")).unwrap();
    write_file(&root.join("a"), "b.fits", b"not a FITS header");
    let locked = root.join("n").join("o.fits");
    fs::create_dir_all(root.join("n")).unwrap();
    write_realistic_fits(&root.join("n"), "o.fits", Some("LIGHT"), None);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let locked_is_unreadable = fs::File::open(&locked).is_err();

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();

    let unread: Vec<String> = scanned
        .items
        .iter()
        .flat_map(|item| &item.unread_files)
        .map(|file| relative_utf8(root, file))
        .collect();
    let expected: &[&str] =
        if locked_is_unreadable { &["a/b.fits", "n/o.fits"] } else { &["a/b.fits"] };
    assert_eq!(unread, expected, "the scan reports the headers it could not read");
    if locked_is_unreadable {
        assert_eq!(scanned.legacy_rows, crate::legacy_rows::LegacyRows::default());
    } else {
        assert_eq!(
            scanned.legacy_rows.masters,
            ["n/o.fits"],
            "running as root, the light frame at n/o.fits is read"
        );
    }
}

/// A master file whose name holds a backslash beside a folder at its old
/// text. A master row names a file, so every such old row is listed:
/// - `a/b.fits`, a folder holding a light frame, which this scan stores:
///   the row is listed as one whose path names a stored folder, so the
///   folder's groups stay;
/// - `c/d.fits`, an empty folder, and `g/h.fits`, a folder holding only a
///   subfolder with a light frame: this scan stores neither, so the rows
///   are listed as plain stale masters, which go with their groups.
///
/// Kept: `e/f.fits`, where a link to a folder sits.
#[cfg(unix)]
#[test]
fn scan_lists_an_old_master_row_whose_path_names_a_folder() {
    let tmp = tmpdir();
    let root = tmp.path();
    let master = Some(("STACKCNT", 30));
    for name in ["a\\b.fits", "c\\d.fits", "e\\f.fits", "g\\h.fits"] {
        write_realistic_fits(root, name, Some("DARK"), master);
    }
    let nested = root.join("a").join("b.fits");
    fs::create_dir_all(&nested).unwrap();
    write_realistic_fits(&nested, "x.fits", Some("LIGHT"), None);
    fs::create_dir_all(root.join("c").join("d.fits")).unwrap();
    fs::create_dir_all(root.join("e")).unwrap();
    std::os::unix::fs::symlink(root.join("c").join("d.fits"), root.join("e").join("f.fits"))
        .unwrap();
    let deep = root.join("g").join("h.fits").join("sub");
    fs::create_dir_all(&deep).unwrap();
    write_realistic_fits(&deep, "x.fits", Some("LIGHT"), None);

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows {
            masters: ["c/d.fits", "g/h.fits"].map(str::to_owned).to_vec(),
            masters_at_folders: vec!["a/b.fits".to_owned()],
            ..Default::default()
        }
    );
}

/// The old scan read `a\b.fits` as a master and stored a row at
/// `a/b.fits`. The file is now an ordinary frame (no stack count) and
/// `a/b.fits` is a folder this scan stores, so the old master row is
/// listed as one at a folder (astro-plan-8dlkn).
#[cfg(unix)]
#[test]
fn scan_lists_an_old_master_row_of_a_file_that_is_no_longer_a_master() {
    let tmp = tmpdir();
    let root = tmp.path();
    write_realistic_fits(root, "a\\b.fits", Some("LIGHT"), None);
    let nested = root.join("a").join("b.fits");
    fs::create_dir_all(&nested).unwrap();
    write_realistic_fits(&nested, "x.fits", Some("LIGHT"), None);

    let scanned = scan_root(root, &ScanOptions::default()).unwrap();
    assert_eq!(
        scanned.legacy_rows,
        crate::legacy_rows::LegacyRows {
            masters_at_folders: vec!["a/b.fits".to_owned()],
            ..Default::default()
        }
    );
}

/// Constitution §I regression: a symlinked subdirectory reachable from the
/// scan root must not be traversed unless `follow_symlinks` is enabled.
#[cfg(unix)]
#[test]
fn symlinked_subdir_not_traversed_by_default() {
    use std::os::unix::fs::symlink;

    let tmp = tmpdir();
    let real_target = tmp.path().join("real_target");
    fs::create_dir_all(&real_target).unwrap();
    write_file(&real_target, "hidden.fits", b"hidden");

    let scan_root_dir = tmp.path().join("scan_root");
    fs::create_dir_all(&scan_root_dir).unwrap();
    symlink(&real_target, scan_root_dir.join("linked")).unwrap();

    let items = scan_root(&scan_root_dir, &ScanOptions::default()).unwrap().items;
    assert!(items.is_empty(), "must not see files behind an un-enabled symlink");
}

#[cfg(unix)]
#[test]
fn symlinked_subdir_traversed_when_follow_symlinks_enabled() {
    use std::os::unix::fs::symlink;

    let tmp = tmpdir();
    let real_target = tmp.path().join("real_target");
    fs::create_dir_all(&real_target).unwrap();
    write_file(&real_target, "visible.fits", b"visible");

    let scan_root_dir = tmp.path().join("scan_root");
    fs::create_dir_all(&scan_root_dir).unwrap();
    symlink(&real_target, scan_root_dir.join("linked")).unwrap();

    let options = ScanOptions { follow_symlinks: true, workers: None };
    let items = scan_root(&scan_root_dir, &options).unwrap().items;
    assert_eq!(items.len(), 1, "symlinked subdir is traversed when explicitly enabled");
}

/// Create a directory junction, the reparse-point kind `is_symlink()` does
/// **not** report. Uses the `mklink /J` shell builtin (junctions need no
/// admin privilege, unlike symlinks) rather than adding a dependency for
/// two tests — the same approach as `fs_pathsafe`'s junction test.
#[cfg(windows)]
fn make_junction(link: &std::path::Path, target: &std::path::Path) {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J", link.to_str().unwrap(), target.to_str().unwrap()])
        .status()
        .expect("mklink invocation failed");
    assert!(status.success(), "mklink /J failed to create the test junction");
}

/// Windows-only counterpart to the two `cfg(unix)` symlink tests above.
///
/// The Unix tests give no evidence about Windows: a followed junction can
/// walk the scan into a loop or onto an unrelated drive and produce inbox
/// items the user never pointed at (constitution product constraints).
#[cfg(windows)]
#[test]
fn junction_subdir_not_traversed_by_default() {
    let tmp = tmpdir();
    let real_target = tmp.path().join("real_target");
    fs::create_dir_all(&real_target).unwrap();
    write_file(&real_target, "hidden.fits", b"hidden");

    let scan_root_dir = tmp.path().join("scan_root");
    fs::create_dir_all(&scan_root_dir).unwrap();
    make_junction(&scan_root_dir.join("junction_to_target"), &real_target);

    let items = scan_root(&scan_root_dir, &ScanOptions::default()).unwrap().items;
    assert!(items.is_empty(), "must not see files behind an un-enabled junction");
}

/// The opt-in direction, mirroring
/// `symlinked_subdir_traversed_when_follow_symlinks_enabled`.
#[cfg(windows)]
#[test]
fn junction_subdir_traversed_when_follow_symlinks_enabled() {
    let tmp = tmpdir();
    let real_target = tmp.path().join("real_target");
    fs::create_dir_all(&real_target).unwrap();
    write_file(&real_target, "visible.fits", b"visible");

    let scan_root_dir = tmp.path().join("scan_root");
    fs::create_dir_all(&scan_root_dir).unwrap();
    make_junction(&scan_root_dir.join("junction_to_target"), &real_target);

    let options = ScanOptions { follow_symlinks: true, workers: None };
    let items = scan_root(&scan_root_dir, &options).unwrap().items;
    assert_eq!(items.len(), 1, "junction is traversed when explicitly enabled");
}

/// Directory link usable on both lanes: a symlink on Unix, a junction on
/// Windows, where `is_symlink()` does not report the reparse point.
fn link_dir(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    make_junction(link, target);
}

/// A link back to an ancestor is re-entered without a visited set, so the
/// one real directory is inventoried once per re-entry — 16 items where one
/// is expected. The walk still ends, because each re-entry adds a link
/// component and the OS caps symlink resolution (`ELOOP`), so the bound
/// comes from the platform rather than from the walker.
#[test]
fn opt_in_traversal_terminates_on_a_directory_cycle() {
    let tmp = tmpdir();
    let root = tmp.path().join("library");
    let frames = root.join("frames");
    fs::create_dir_all(&frames).unwrap();
    write_file(&frames, "light_001.fits", b"light");
    link_dir(&frames.join("back_to_root"), &root);

    let options = ScanOptions { follow_symlinks: true, workers: None };
    let items = scan_root(&root, &options).unwrap().items;
    assert_eq!(items.len(), 1, "the one real frame is inventoried exactly once");
}

/// Constitution §I: the root itself is a link, and `is_dir()` follows it, so
/// the default scan walked into it. The gate applies to the root on the same
/// terms as to any entry below it.
#[test]
fn symlinked_scan_root_rejected_by_default() {
    let tmp = tmpdir();
    let real_root = tmp.path().join("real_root");
    fs::create_dir_all(&real_root).unwrap();
    write_file(&real_root, "hidden.fits", b"hidden");

    let linked_root = tmp.path().join("linked_root");
    link_dir(&linked_root, &real_root);

    let error = scan_root(&linked_root, &ScanOptions::default())
        .expect_err("a symlinked root must be refused while following is disabled");
    assert!(
        error.contains("scan root is unusable"),
        "error must name the root as unusable, got: {error}"
    );
}

#[test]
fn symlinked_scan_root_accepted_when_follow_symlinks_enabled() {
    let tmp = tmpdir();
    let real_root = tmp.path().join("real_root");
    fs::create_dir_all(&real_root).unwrap();
    write_file(&real_root, "visible.fits", b"visible");

    let linked_root = tmp.path().join("linked_root");
    link_dir(&linked_root, &real_root);

    let options = ScanOptions { follow_symlinks: true, workers: None };
    let items = scan_root(&linked_root, &options).unwrap().items;
    assert_eq!(items.len(), 1, "a symlinked root is walkable when explicitly enabled");
}

/// Multi-leaf sort-order is deterministic regardless of OS readdir ordering
/// and regardless of whether the sequential or parallel code path is used.
///
/// Three sibling leaf directories are compared: the expected order is
/// ascending by relative path, which is what the sort at the end of
/// `scan_root` guarantees.
#[test]
fn multi_leaf_relative_path_sort_order() {
    let tmp = tmpdir();
    for name in &["zz_folder", "aa_folder", "mm_folder"] {
        let dir = tmp.path().join(name);
        fs::create_dir_all(&dir).unwrap();
        write_file(&dir, "frame.fits", b"dummy");
    }

    let expected = ["aa_folder", "mm_folder", "zz_folder"];

    // Sequential path (production default).
    let items_seq = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items_seq.len(), 3);
    for (item, exp) in items_seq.iter().zip(expected.iter()) {
        assert!(
            item.folder_path.ends_with(exp),
            "sequential: expected suffix {exp}, got {:?}",
            item.folder_path
        );
    }

    // Parallel path (workers=2 exercises the thread-scope branch).
    let opts_par = ScanOptions { follow_symlinks: false, workers: Some(2) };
    let items_par = scan_root(tmp.path(), &opts_par).unwrap().items;
    assert_eq!(items_par.len(), 3);
    for (item, exp) in items_par.iter().zip(expected.iter()) {
        assert!(
            item.folder_path.ends_with(exp),
            "parallel: expected suffix {exp}, got {:?}",
            item.folder_path
        );
    }
}

/// An unreadable / corrupt file in one leaf must not abort the scan;
/// the other leaves must still be returned. Exercises the PARALLEL path
/// (sequential coverage lives in `no_masters_for_dummy_fits_content`).
#[test]
fn bad_file_does_not_abort_parallel_scan() {
    let tmp = tmpdir();

    // Leaf A: good files.
    let good = tmp.path().join("good");
    fs::create_dir_all(&good).unwrap();
    write_file(&good, "frame_001.fits", b"dummy fits");
    write_file(&good, "frame_002.fits", b"dummy fits");

    // Leaf B: a file whose content is not valid FITS/XISF (unreadable
    // header) — must not propagate an error that kills the scan.
    let bad = tmp.path().join("bad");
    fs::create_dir_all(&bad).unwrap();
    write_file(&bad, "corrupt.fits", b"this is not a fits header at all");

    let opts = ScanOptions { follow_symlinks: false, workers: Some(2) };
    let items = scan_root(tmp.path(), &opts).unwrap().items;

    // Both leaves must appear (bad content is tolerated, not fatal).
    assert_eq!(items.len(), 2, "corrupt file in one leaf must not drop the other leaf");

    // The corrupt leaf still produces an item (the file is listed), but
    // master detection silently returns nothing for unreadable headers.
    let bad_item = items.iter().find(|i| i.folder_path.ends_with("bad")).unwrap();
    assert_eq!(bad_item.fits_files.len(), 1);
    assert!(bad_item.masters.is_empty(), "corrupt file must not be reported as a master");
}

/// An unreadable subdir (chmod 000) must not abort the scan.
///
/// The readable sibling must still be returned as an item, and the
/// unreadable dir must appear exactly once in `warnings`. The root itself
/// remains readable, so `scan_root` returns `Ok`.
///
/// Permission changes are Unix-only; the test is gated on `cfg(unix)` and
/// skipped automatically when chmod had no effect (e.g. running as root).
#[cfg(unix)]
#[test]
fn unreadable_subdir_produces_warning_not_error() {
    use std::os::unix::fs::PermissionsExt;

    // Defined before any statements so `clippy::items_after_statements` is satisfied.
    struct RestorePerms(std::path::PathBuf);
    impl Drop for RestorePerms {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let tmp = tmpdir();

    // Readable leaf with real files.
    let good = tmp.path().join("good");
    fs::create_dir_all(&good).unwrap();
    write_file(&good, "frame.fits", b"dummy fits");

    // Subdir made unreadable.
    let locked = tmp.path().join("locked");
    fs::create_dir_all(&locked).unwrap();
    write_file(&locked, "hidden.fits", b"hidden");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    // Restore permissions on drop so tempdir cleanup succeeds.
    let _restore = RestorePerms(locked.clone());

    // Skip when chmod had no effect (running as root bypasses permission bits).
    if fs::read_dir(&locked).is_ok() {
        return;
    }

    let out = scan_root(tmp.path(), &ScanOptions::default()).unwrap();

    assert_eq!(out.items.len(), 1, "readable leaf must still be found");
    assert!(out.items[0].folder_path.ends_with("good"), "only the good folder is an item");

    assert_eq!(out.warnings.len(), 1, "exactly one warning for the locked dir");
    assert_eq!(out.warnings[0].path, locked, "warning path must match the locked dir");
    assert!(!out.warnings[0].reason.is_empty(), "warning must carry a non-empty reason");
}
