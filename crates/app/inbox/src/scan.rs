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
mod tests;
