// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Recursive inbox folder scan (spec 005, T-RecursiveScanImpl).
//! Each leaf directory containing at least one FITS or XISF file becomes one
//! `ScannedInboxItem`. Intermediate folders containing only sub-folders are
//! not items. Video-only folders produce items with `lane = "video"`.
//!
//! Spec 040 Phase 2a: detected calibration masters in a leaf folder are
//! extracted from the folder group and represented as individual
//! `ScannedMasterFile` entries within the same `ScannedInboxItem`. The
//! persist layer (inbox_scan_folder command) then creates individual
//! `inbox_items` rows for each master and a single grouped row for the
//! remaining sub-frames.
//!
//! Constitution §I: symlinks/junctions are NOT followed unless explicitly
//! enabled (default: false). Hashing is lazy — only the 64 KB partial read
//! used for content signatures.
#![allow(clippy::doc_markdown)]

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use app_core_targets::metadata_cache::cached_extract;
use calibration_master_detect::{detect_master, DetectInput, MasterDetection};
use camino::Utf8Path;
use metadata_video::is_video_extension;

use super::signature::compute_content_signature;

// ── FileFormat ────────────────────────────────────────────────────────────────

/// The actual file format detected during scan.
///
/// Distinct from `Lane` — a FITS lane may contain either FITS or XISF files,
/// or a mix. This enum carries the real format so the UI can display it
/// accurately instead of always showing "FITS".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileFormat {
    /// `.fits` / `.fit` / `.fts`
    Fits,
    /// `.xisf`
    Xisf,
    /// Video files (`.ser`, `.avi`, etc.)
    Video,
    /// Folder contains both FITS and XISF files.
    Mixed,
}

impl FileFormat {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fits => "fits",
            Self::Xisf => "xisf",
            Self::Video => "video",
            Self::Mixed => "mixed",
        }
    }
}

/// Derive the folder-level format from the file lists.
fn folder_format(
    fits_files: &[PathBuf],
    xisf_files: &[PathBuf],
    video_files: &[PathBuf],
) -> FileFormat {
    let has_fits = !fits_files.is_empty();
    let has_xisf = !xisf_files.is_empty();
    let has_video = !video_files.is_empty();

    match (has_fits || has_xisf, has_video) {
        (true, _) if has_fits && has_xisf => FileFormat::Mixed,
        (true, _) if has_xisf => FileFormat::Xisf,
        (false, true) => FileFormat::Video,
        // (true, _) FITS-only, plus the (false, false) fallback.
        _ => FileFormat::Fits,
    }
}

/// Derive per-file format from extension.
fn file_format_from_ext(ext: &str) -> FileFormat {
    match ext {
        "xisf" => FileFormat::Xisf,
        "fits" | "fit" | "fts" => FileFormat::Fits,
        _ => FileFormat::Video,
    }
}

// ── ScannedMasterFile ─────────────────────────────────────────────────────────

/// A single calibration master file detected during scan within a leaf folder.
///
/// Each master becomes its own `inbox_items` row (spec 040 FR-005, FR-006).
#[derive(Clone, Debug)]
pub struct ScannedMasterFile {
    /// Absolute path to the master file.
    pub abs_path: PathBuf,
    /// Relative path from the scan root (= the key for the inbox_items row).
    pub relative_path: String,
    /// File format (Fits or Xisf).
    pub format: FileFormat,
    /// Master detection result (frame type, detector provenance).
    pub detection: MasterDetection,
    /// Filter extracted from metadata, if available.
    pub filter: Option<String>,
    /// Exposure in seconds extracted from metadata, if available.
    pub exposure_s: Option<f64>,
}

// ── ScannedInboxItem ──────────────────────────────────────────────────────────

/// A leaf folder discovered during an inbox scan.
#[derive(Clone, Debug)]
pub struct ScannedInboxItem {
    /// Absolute path to the leaf folder.
    pub folder_path: PathBuf,
    /// Relative path from the scan root.
    pub relative_path: String,
    /// FITS (.fits/.fit/.fts) files inside this folder (direct children only).
    ///
    /// Does NOT include XISF files (those are in `xisf_files`).
    pub fits_files: Vec<PathBuf>,
    /// XISF files inside this folder (direct children only).
    pub xisf_files: Vec<PathBuf>,
    /// Video files in this folder.
    pub video_files: Vec<PathBuf>,
    /// Content signature of the folder (computed from FITS/XISF files only).
    pub content_signature: String,
    /// Classification lane.
    pub lane: Lane,
    /// Folder-level format (Fits | Xisf | Mixed | Video).
    pub format: FileFormat,
    /// Calibration masters detected within this folder.
    ///
    /// Each entry becomes its own `inbox_items` row. The remaining non-master
    /// FITS/XISF files are grouped into the folder-level row.
    pub masters: Vec<ScannedMasterFile>,
    /// FITS/XISF files in this folder whose header this scan could not read,
    /// so whether they are masters is unknown. They are not in `masters`, and
    /// they are no proof that a file is not a master either (bd
    /// astro-plan-3pvvc): the next scan that reads them decides.
    pub unread_files: Vec<PathBuf>,
}

impl ScannedInboxItem {
    /// Files in this folder that classification still has to split, i.e. every
    /// file except the detected calibration masters, which become their own
    /// `inbox_items` rows.
    ///
    /// Carries the spec 058 FR-015 master carve-out: a masters-only folder must
    /// score 0 so `list_unclassified_source_groups` does not surface it as a
    /// scanned-but-unclassified row *in addition to* its master rows. The
    /// subtraction is sound only because `masters` is built by filtering
    /// `fits_files ∪ xisf_files` (see `scan_dir`); it is saturating so a
    /// future violation of that subset relation degrades to 0 rather than
    /// panicking.
    #[must_use]
    pub fn sub_frame_count(&self) -> usize {
        (self.fits_files.len() + self.xisf_files.len()).saturating_sub(self.masters.len())
            + self.video_files.len()
    }
}

/// Whether this item should be classified as FITS or routed to the video lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    Fits,
    Video,
}

impl Lane {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fits => "fits",
            Self::Video => "video",
        }
    }
}

// ── ScanOptions ───────────────────────────────────────────────────────────────

/// Options controlling the scan behaviour.
#[derive(Clone, Debug, Default)]
pub struct ScanOptions {
    /// Follow symlinks/junctions. Default `false` per constitution §I.
    pub follow_symlinks: bool,
    /// Number of worker threads for per-file I/O during a scan.
    ///
    /// `None` (the default) uses the sequential path — one thread, no spawn
    /// overhead. Measured to be at SSD parity vs the multi-threaded variants
    /// (see `crates/tools/perf-bench`).
    ///
    /// `Some(N)` where N > 1 enables the parallel path capped at
    /// `MAX_SCAN_WORKERS`. Intended for rotational HDD libraries where
    /// per-file seek latency amortises across threads.
    pub workers: Option<usize>,
}

// ── FITS / XISF extensions ────────────────────────────────────────────────────

const FITS_ONLY_EXTENSIONS: &[&str] = &["fits", "fit", "fts"];
const XISF_EXTENSIONS: &[&str] = &["xisf"];

fn is_fits_extension(ext: &str) -> bool {
    FITS_ONLY_EXTENSIONS.contains(&ext)
}

fn is_xisf_extension(ext: &str) -> bool {
    XISF_EXTENSIONS.contains(&ext)
}

// ── Master detection at scan time ─────────────────────────────────────────────

/// What the scan learned from one FITS/XISF file's header.
enum MasterRead {
    /// The file is a calibration master.
    Master(ScannedMasterFile),
    /// The header was read, and it is not a master.
    NotMaster,
    /// The header could not be read, so whether it is a master is unknown.
    Unread,
}

/// Extract metadata and detect whether `path` is a calibration master.
/// Called only for FITS/XISF files in leaf folders.
fn read_master(abs_path: &Path, rel_path: &str, ext: &str) -> MasterRead {
    // Cached extract (F0): memoized by (path, mtime, size). Unsupported
    // extensions and headers in which no keyword is readable surface as `Err`
    // here, so such a file is declined outright rather than path-inferred. A
    // readable header that merely lacks `IMAGETYP` still reaches
    // `detect_master` below and may be classified from its path.
    let Ok(bundle) = cached_extract(abs_path) else { return MasterRead::Unread };

    let image_typ_raw = bundle.image_typ.as_deref();
    let stack_count = bundle.stack_count;
    let file_name = abs_path.file_name().and_then(|n| n.to_str()).unwrap_or("");

    let detect_input = DetectInput { imagetyp: image_typ_raw, stack_count, file_name, rel_path };

    let Some(detection) = detect_master(&detect_input) else { return MasterRead::NotMaster };

    if !detection.is_master {
        return MasterRead::NotMaster;
    }

    let format = file_format_from_ext(ext);
    let filter = bundle.filter.clone();
    let exposure_s = bundle.exposure.as_deref().and_then(|v| v.parse::<f64>().ok());

    MasterRead::Master(ScannedMasterFile {
        abs_path: abs_path.to_owned(),
        relative_path: rel_path.to_owned(),
        format,
        detection,
        filter,
        exposure_s,
    })
}

/// Compute the root-relative path as a `/`-separated UTF-8 string for the wire.
///
/// Delegates to `fs_pathsafe::relative_wire_path` (canonical single home
/// for the wire separator rule, bd astro-plan-kyo7.88 and astro-plan-3pvvc).
fn relative_utf8(root: &Path, path: &Path) -> String {
    fs_pathsafe::relative_wire_path(root, path)
}

// ── scan_root ────────────────────────────────────────────────────────────────

/// Maximum worker threads for per-leaf I/O during a scan.
///
/// Scan is I/O-bound (64 KB reads + FITS header parse). Staying at or below
/// 8 avoids thrashing a rotational HDD while still saturating an SSD.
const MAX_SCAN_WORKERS: usize = 8;

/// A non-fatal directory-access problem collected during phase 1.
///
/// These are returned in [`ScanOutput::warnings`] so callers can surface them
/// without aborting the scan. The root directory itself is still fatal — only
/// subdirs are demoted to warnings.
#[derive(Clone, Debug)]
pub struct ScanWarning {
    /// Absolute path of the directory that could not be read.
    pub path: PathBuf,
    /// OS error description (e.g. "Permission denied (os error 13)").
    pub reason: String,
}

/// Output of a successful [`scan_root`] call.
///
/// `items` contains every [`ScannedInboxItem`] found in reachable leaf
/// directories. `warnings` contains one entry for each sub-directory that
/// could not be read (EACCES, ENOENT, etc.) but did not abort the scan.
#[derive(Debug, Default)]
pub struct ScanOutput {
    pub items: Vec<ScannedInboxItem>,
    /// Per-directory access errors collected during the phase-1 walk.
    pub warnings: Vec<ScanWarning>,
    /// Rows an earlier scan stored under the old backslash text that this scan
    /// proves stale; pass them to [`crate::legacy_rows::retire`].
    pub legacy_rows: crate::legacy_rows::LegacyRows,
}

/// Leaf-folder inventory collected by the pure directory walk (phase 1).
///
/// Holds only paths — no per-file I/O yet. The expensive work (signature
/// reads, master-detection header parses) is deferred to the parallel phase.
struct LeafDir {
    dir_path: PathBuf,
    fits_files: Vec<PathBuf>,
    xisf_files: Vec<PathBuf>,
    video_files: Vec<PathBuf>,
}

/// Recursively scan `root` and return one `ScannedInboxItem` per leaf folder
/// that directly contains FITS/XISF or video files.
///
/// For FITS-lane folders, master detection is run per-file so that detected
/// masters can be split into individual `inbox_items` rows by the caller.
///
/// Intermediate folders are not items. Symlinks are not followed unless
/// `options.follow_symlinks = true`.
///
/// Two-phase design: phase 1 is a fast sequential `readdir` walk that builds
/// a list of leaf directories (no per-file I/O). Phase 2 processes each leaf
/// — 64 KB signature reads + FITS header parses for master detection — using
/// either the sequential path (`options.workers == None` or `Some(1)`) or a
/// bounded parallel pool (`options.workers == Some(N > 1)`).
///
/// The default is sequential. On SSD the read channel saturates at one
/// reader and extra threads contend rather than help. Set `workers` to a
/// value > 1 for rotational HDD libraries where parallelism amortises seek
/// latency.
///
/// Results are sorted by `relative_path` for deterministic output regardless
/// of OS `readdir` order.
///
/// # Errors
///
/// Returns an error string if `root` is not a directory the walker will
/// descend under `options.follow_symlinks` — including a symlinked or junction
/// root while following is disabled — or cannot be read.
/// Unreadable *sub*-directories are non-fatal: they are collected in
/// [`ScanOutput::warnings`] and the scan continues with whatever it can reach.
///
/// # Panics
///
/// Panics only if a scan worker thread panics due to an internal bug
/// (e.g. a logic error in `process_leaf`). Per-file I/O failures
/// (unreadable files, parse errors) are silently skipped and do not panic.
pub fn scan_root(root: &Path, options: &ScanOptions) -> Result<ScanOutput, String> {
    fs_pathsafe::probe_root(root, options.follow_symlinks)
        .map_err(|reason| format!("scan root is unusable: {reason} ({})", root.display()))?;

    // Phase 1: collect leaf dirs via fast directory walk (no per-file I/O).
    let mut leaf_dirs: Vec<LeafDir> = Vec::new();
    let mut warnings: Vec<ScanWarning> = Vec::new();
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut bare_dirs: HashSet<PathBuf> = HashSet::new();
    collect_leaf_dirs(root, options, &mut leaf_dirs, &mut warnings, &mut visited, &mut bare_dirs)?;

    // Phase 2: process per-file I/O.
    //
    // Default is sequential (worker_count == 1): no thread spawn overhead,
    // SSD-friendly (a single reader saturates the read channel; extra threads
    // contend rather than help), and correct for all measured configurations.
    //
    // Set options.workers to Some(N > 1) to enable the parallel path. Useful
    // on rotational HDDs where per-file seek latency (~10 ms) amortises well
    // across multiple threads. The parallel path caps at MAX_SCAN_WORKERS.
    let worker_count = options.workers.unwrap_or(1).clamp(1, MAX_SCAN_WORKERS);

    let mut items: Vec<ScannedInboxItem> = Vec::with_capacity(leaf_dirs.len());

    if worker_count == 1 {
        // Sequential path: no thread spawn, no join overhead.
        items.extend(leaf_dirs.iter().map(|leaf| process_leaf(root, leaf)));
    } else {
        // Parallel path: ceiling-divide leaf dirs across workers.
        let chunk_size = leaf_dirs.len().div_ceil(worker_count).max(1);

        std::thread::scope(|s| {
            let handles: Vec<_> = leaf_dirs
                .chunks(chunk_size)
                .map(|chunk| {
                    s.spawn(|| {
                        chunk.iter().map(|leaf| process_leaf(root, leaf)).collect::<Vec<_>>()
                    })
                })
                .collect();

            for handle in handles {
                // Worker panics only on internal bugs; per-file I/O errors are
                // handled inside process_leaf (bad file → skipped, not fatal).
                items.extend(handle.join().expect("scan worker panicked"));
            }
        });
    }

    // Sort by relative_path for deterministic output.
    items.sort_unstable_by(|a, b| a.relative_path.cmp(&b.relative_path));

    let legacy_rows = crate::legacy_rows::find(root, &items, &bare_dirs);
    Ok(ScanOutput { items, warnings, legacy_rows })
}

/// Compute the [`ScannedInboxItem`] for one leaf directory.
///
/// This is the I/O-heavy step: reads up to 64 KB per file for the content
/// signature and parses FITS/XISF headers for master detection.
///
/// Per-file failures (unreadable file, parse error) are silently skipped —
/// callers rely on partial results rather than an all-or-nothing scan.
fn process_leaf(root: &Path, leaf: &LeafDir) -> ScannedInboxItem {
    let relative_path = relative_utf8(root, &leaf.dir_path);
    let all_image_files: Vec<&PathBuf> =
        leaf.fits_files.iter().chain(leaf.xisf_files.iter()).collect();

    let (lane, content_signature) = if all_image_files.is_empty() {
        let sig_refs: Vec<&Path> = leaf.video_files.iter().map(PathBuf::as_path).collect();
        (Lane::Video, compute_content_signature(&sig_refs))
    } else {
        let sig_refs: Vec<&Path> = all_image_files.iter().map(|p| p.as_path()).collect();
        (Lane::Fits, compute_content_signature(&sig_refs))
    };

    let format = folder_format(&leaf.fits_files, &leaf.xisf_files, &leaf.video_files);

    // Master detection: FITS-lane folders only.
    let mut masters: Vec<ScannedMasterFile> = Vec::new();
    let mut unread_files: Vec<PathBuf> = Vec::new();
    if lane == Lane::Fits {
        for abs_path in &all_image_files {
            let ext =
                abs_path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            let rel = relative_utf8(root, abs_path);
            match read_master(abs_path, &rel, &ext) {
                MasterRead::Master(master) => masters.push(master),
                MasterRead::NotMaster => {}
                MasterRead::Unread => unread_files.push((*abs_path).clone()),
            }
        }
    }

    ScannedInboxItem {
        folder_path: leaf.dir_path.clone(),
        relative_path,
        fits_files: leaf.fits_files.clone(),
        xisf_files: leaf.xisf_files.clone(),
        video_files: leaf.video_files.clone(),
        content_signature,
        lane,
        format,
        masters,
        unread_files,
    }
}

/// Phase 1: recurse into `dir`, classify entries as subdirs or image/video
/// files, and push a [`LeafDir`] for any folder that directly contains
/// FITS/XISF or video files.
///
/// No per-file I/O beyond `readdir` + `file_type`; content and header reads
/// are deferred to [`process_leaf`].
///
/// When called on the scan root (top-level), a read failure propagates as
/// `Err` — there is nothing to return. When called recursively on a subdir,
/// the same failure is pushed into `warnings` and the walk continues.
///
/// `visited` holds the canonical path of every directory already entered and is
/// consulted only when `options.follow_symlinks` is set. Without it a link back
/// to an ancestor re-enters the same real directory once per link component the
/// OS allows, duplicating every frame inside it; the same key shape as
/// `fs_pathsafe::real_files_under_reporting`.
///
/// Returns whether `dir` is bare: the walk read every entry of it and found
/// no image or video file directly inside, so no item stands for it. It may
/// hold subfolders and other files. A link it skipped, or an entry it could
/// not read, may be such a file, so `dir` is then not bare; neither is a
/// directory already entered under another path. The bare directories below
/// `dir` are added to `bare_dirs`, which tells a folder where nothing is to
/// classify from one the walk could not read (bd astro-plan-3pvvc).
fn collect_leaf_dirs(
    dir: &Path,
    options: &ScanOptions,
    leaf_dirs: &mut Vec<LeafDir>,
    warnings: &mut Vec<ScanWarning>,
    visited: &mut HashSet<PathBuf>,
    bare_dirs: &mut HashSet<PathBuf>,
) -> Result<bool, String> {
    if options.follow_symlinks
        && !visited.insert(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()))
    {
        return Ok(false);
    }

    let read_dir = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read directory {}: {e}", dir.display()))?;

    let mut fits_files: Vec<PathBuf> = Vec::new();
    let mut xisf_files: Vec<PathBuf> = Vec::new();
    let mut video_files: Vec<PathBuf> = Vec::new();
    let mut subdirs: Vec<PathBuf> = Vec::new();
    let mut read_whole = true;

    for entry in read_dir {
        let Ok(entry) = entry else {
            read_whole = false;
            continue;
        };
        let path = entry.path();

        // OS scan boundary: `read_dir` yields `std::path::PathBuf`, which can be
        // non-UTF-8 on a raw disk. We do not lossy-convert (that would corrupt the
        // path that later crosses the IPC boundary as a wire string). A non-UTF-8
        // entry is skipped explicitly with a diagnostic so the scan never panics
        // and never emits a mangled path. Constitution §I (Local-First custody).
        if Utf8Path::from_path(&path).is_none() {
            tracing::warn!(
                path = %path.to_string_lossy(),
                "inbox scan: skipping non-UTF-8 path (cannot represent as a faithful UTF-8 wire value)"
            );
            continue;
        }

        let Ok(file_type) = entry.file_type() else {
            read_whole = false;
            continue;
        };
        // Reparse-aware check (symlink + Windows junction) shared with
        // fs_inventory/fs_executor — see `fs_pathsafe` (duplication-and-
        // abstraction audit T1-a).
        let is_link = fs_pathsafe::is_link_or_junction(&path);

        if is_link && !options.follow_symlinks {
            // Constitution §I: skip symlinks/junctions unless explicitly enabled.
            read_whole = false;
            continue;
        }

        if file_type.is_dir() || (is_link && options.follow_symlinks && path.is_dir()) {
            subdirs.push(path);
        } else if file_type.is_file() || (is_link && options.follow_symlinks) {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();

            if is_fits_extension(&ext) {
                fits_files.push(path);
            } else if is_xisf_extension(&ext) {
                xisf_files.push(path);
            } else if is_video_extension(&ext) {
                video_files.push(path);
            }
        }
    }

    let has_files = !fits_files.is_empty() || !xisf_files.is_empty() || !video_files.is_empty();
    if has_files {
        leaf_dirs.push(LeafDir { dir_path: dir.to_owned(), fits_files, xisf_files, video_files });
    }

    // Always recurse into subdirs regardless of whether this dir has files.
    // A read failure on a subdir is non-fatal: record it in warnings and
    // continue so partial results reach the caller instead of nothing.
    for subdir in subdirs {
        match collect_leaf_dirs(&subdir, options, leaf_dirs, warnings, visited, bare_dirs) {
            Ok(true) => {
                bare_dirs.insert(subdir);
            }
            Ok(false) => {}
            Err(reason) => warnings.push(ScanWarning { path: subdir, reason }),
        }
    }

    Ok(read_whole && !has_files)
}

#[cfg(test)]
mod tests {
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
                assert_eq!(
                    master.detection.detector,
                    case.expected_detector.unwrap(),
                    "{}",
                    case.name
                );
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

        let masters: Vec<&ScannedMasterFile> =
            items.iter().flat_map(|item| &item.masters).collect();
        let master_paths: Vec<&str> = masters.iter().map(|m| m.relative_path.as_str()).collect();
        assert_eq!(master_paths, ["a\\b.fits", "a/b.fits"]);
        for master in &masters {
            assert_eq!(
                root.join(&master.relative_path),
                master.abs_path,
                "{}",
                master.relative_path
            );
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
            crate::legacy_rows::LegacyRows {
                folders: vec!["c/d".to_owned()],
                ..Default::default()
            }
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
                masters_to_refresh: ["a/b.fits", "c/d.fits", "e/f.fits"]
                    .map(str::to_owned)
                    .to_vec(),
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
}
