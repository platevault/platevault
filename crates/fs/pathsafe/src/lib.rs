// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Reparse-aware link/junction detection + safe directory/file walking,
//! shared by `fs_inventory` and `fs_executor` (duplication-and-abstraction
//! audit T1-a).
//!
//! Constitution product constraint: "The product MUST avoid following
//! symlinks or junctions during scans unless the user explicitly enables that
//! behavior for a root". This crate is the single place that decides whether
//! a filesystem entry is a link that should be skipped, and provides
//! link-aware directory/file walkers plus a reparse-aware `create_symlink`
//! dispatch.
//!
//! Detection combines `symlink_metadata().file_type().is_symlink()` with an
//! explicit Windows `FILE_ATTRIBUTE_REPARSE_POINT` check. Modern Rust
//! reports NTFS junctions as symlinks via `is_symlink()` because both are
//! surfaced as reparse points, but the explicit attribute check is defence
//! in depth for reparse-point kinds `is_symlink()` might not classify as a
//! symlink — callers should treat any doubt as "skip".

pub mod contain;
pub mod export_dest;
pub mod sync;
#[cfg(any(test, feature = "test-fixture"))]
pub mod test_support;

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

use camino::Utf8Path;

/// Returns `true` when `path` is a symlink or (on Windows) a junction /
/// reparse-point entry, as reported by `symlink_metadata`.
///
/// Uses `symlink_metadata` (not `metadata`) so the check inspects the entry
/// itself rather than following it — inspecting a link's target would defeat
/// the purpose of the gate.
///
/// Fails closed. `NotFound` answers `false`, because a path that does not
/// exist is determinately not a link. Every other stat failure (permission
/// denied, stale mount, I/O error) answers `true`: the result feeds a refusal
/// decision, so "cannot determine" must refuse rather than let the caller
/// descend or traverse. Callers that must distinguish the cases should stat
/// the path themselves and call [`is_link_or_junction_metadata`].
#[must_use]
pub fn is_link_or_junction(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => is_link_or_junction_metadata(&meta),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// Classify already-fetched [`Metadata`] (from `symlink_metadata`, never
/// `metadata`) as a symlink or junction/reparse-point.
///
/// Split out from [`is_link_or_junction`] so callers that already hold a
/// `symlink_metadata()` result (e.g. a per-component path walk that also
/// needs to distinguish "not found" from "other stat error") can classify it
/// without a second stat syscall.
#[must_use]
pub fn is_link_or_junction_metadata(meta: &Metadata) -> bool {
    let is_symlink = meta.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        is_symlink || has_reparse_attribute(meta.file_attributes())
    }
    #[cfg(not(windows))]
    {
        is_symlink
    }
}

/// Whether Windows file attributes carry the reparse-point bit, whatever the
/// reparse tag. Rust's `is_symlink` is true only for name-surrogate tags (a
/// symlink or junction); a cloud placeholder or a deduplicated file has
/// another tag and is caught here alone.
#[cfg(any(windows, test))]
fn has_reparse_attribute(attributes: u32) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Why a root cannot be walked by [`real_files_under_reporting`] /
/// [`real_dirs_under`].
///
/// Callers need this because both walkers return no files for a root they
/// refuse to descend, which is indistinguishable from a genuinely empty root.
/// Treating the two as the same thing lets an unmounted drive read as "every
/// file was deleted".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootUnavailable {
    /// The path does not exist (unmounted drive, deleted root).
    Missing,
    /// The path exists but is not a directory.
    NotADirectory,
    /// The root itself is a symlink/junction and `follow_symlinks` is off, so
    /// the walkers will not descend it.
    GatedLink,
    /// The path exists as a directory but cannot be stat'd or listed
    /// (permission denied, I/O error, stale network mount).
    Unreadable,
}

impl std::fmt::Display for RootUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "root path does not exist",
            Self::NotADirectory => "root path is not a directory",
            Self::GatedLink => "root path is a symlink or junction and follow_symlinks is disabled",
            Self::Unreadable => "root path could not be read",
        })
    }
}

/// Check that `root` is a directory the link-aware walkers will actually
/// descend, under the same `follow_symlinks` rule they apply.
///
/// This is the availability precondition for [`real_files_under_reporting`] and
/// [`real_dirs_under`]: it must be checked with the same `follow_symlinks`
/// value, because a symlinked root is walkable with `true` and gated with
/// `false`. Note that `Path::is_dir()` alone is not a substitute — it follows
/// links, so it accepts a symlinked root the gated walkers then refuse.
///
/// # Errors
///
/// Returns the [`RootUnavailable`] reason; `Ok(())` means the walkers will
/// traverse this root.
pub fn probe_root(root: &Path, follow_symlinks: bool) -> Result<(), RootUnavailable> {
    let meta = fs::symlink_metadata(root).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => RootUnavailable::Missing,
        _ => RootUnavailable::Unreadable,
    })?;

    if is_link_or_junction_metadata(&meta) {
        if !follow_symlinks {
            return Err(RootUnavailable::GatedLink);
        }
        // Following is enabled: classify the link's target instead.
        let target = fs::metadata(root).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => RootUnavailable::Missing,
            _ => RootUnavailable::Unreadable,
        })?;
        if !target.is_dir() {
            return Err(RootUnavailable::NotADirectory);
        }
    } else if !meta.is_dir() {
        return Err(RootUnavailable::NotADirectory);
    }

    fs::read_dir(root).map(|_| ()).map_err(|_| RootUnavailable::Unreadable)
}

/// Recursively collect every real (non-link) directory under `root`,
/// including `root` itself when it is not a link.
///
/// When `follow_symlinks` is `true`, this simply returns `[root]` — the
/// caller is expected to use a recursive watch/walk from there instead
/// (matching the pre-gate behaviour). When `false` (the default), the
/// returned list never includes a symlinked/junction directory or descends
/// through one, satisfying the constitution's "MUST NOT follow symlinks or
/// junctions ... unless explicitly enabled" requirement.
///
/// Unreadable directories are skipped rather than failing the whole walk —
/// a single permission-denied subtree should not abort discovery of the rest
/// of the root.
#[must_use]
pub fn real_dirs_under(root: &Path, follow_symlinks: bool) -> Vec<PathBuf> {
    if follow_symlinks {
        return vec![root.to_path_buf()];
    }
    real_dirs(root, |_| true)
}

/// [`real_dirs_under`] without following links that also stays on `root`'s
/// volume: a folder another volume is mounted on is left out, with
/// everything below it, as a scan never enters a nested foreign volume.
///
/// On Unix a mount point is an ordinary folder, told apart by its device id.
/// On Windows a volume mounted in a folder is a reparse point, which no walk
/// enters anyway. An unreadable root yields nothing.
#[must_use]
pub fn real_dirs_on_volume(root: &Path) -> Vec<PathBuf> {
    let Ok(volume) = fs::symlink_metadata(root) else {
        return Vec::new();
    };
    real_dirs(root, |folder| same_volume(folder, &volume))
}

/// Whether `folder` is on the volume `root` is on, from their no-follow
/// metadata.
fn same_volume(folder: &Metadata, root: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        folder.dev() == root.dev()
    }
    #[cfg(not(unix))]
    {
        let _ = (folder, root);
        true
    }
}

/// Every real folder below a real `root`, the root first, entering only the
/// folders `enters` accepts from their no-follow metadata. An entry that
/// cannot be `stat`ed is refused, as [`is_link_or_junction`] refuses it, and
/// an unreadable folder is listed without its contents.
fn real_dirs(root: &Path, mut enters: impl FnMut(&Metadata) -> bool) -> Vec<PathBuf> {
    match fs::symlink_metadata(root) {
        Ok(meta) if !is_link_or_junction_metadata(&meta) => {}
        // A missing root is listed alone; a link, a junction or any other
        // failure refuses it.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return vec![root.to_path_buf()],
        Ok(_) | Err(_) => return Vec::new(),
    }
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        // A folder renamed, removed or replaced by a file since it was queued
        // is not in the tree any more.
        let is_root = dirs.is_empty();
        if !is_root
            && !fs::symlink_metadata(&dir)
                .is_ok_and(|now| !is_link_or_junction_metadata(&now) && now.is_dir())
        {
            continue;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            // Gone between the check and the listing.
            Err(error) if !is_root && error.kind() == io::ErrorKind::NotFound => continue,
            // Unreadable: listed without its contents.
            Err(_) => {
                dirs.push(dir);
                continue;
            }
        };
        let mut children = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_link_or_junction_metadata(&meta) || !meta.is_dir() || !enters(&meta) {
                continue;
            }
            children.push(path);
        }
        // The open listing outlives a rename of the folder, so its entries
        // are named under a path that no longer exists: check again before
        // committing the folder and what was found in it.
        if !is_root
            && !fs::symlink_metadata(&dir)
                .is_ok_and(|now| !is_link_or_junction_metadata(&now) && now.is_dir())
        {
            continue;
        }
        dirs.push(dir);
        stack.extend(children);
    }

    dirs
}

/// Recursively collect every real (non-link) **file** under `root`, together
/// with the paths whose state the walk could not observe.
///
/// Mirrors [`real_dirs_under`]'s gating: a symlinked/junction directory is
/// never descended into, and a symlinked file is never yielded, unless
/// `follow_symlinks` is `true`. A root that is itself a link while
/// `follow_symlinks` is off yields nothing; check [`probe_root`] first.
///
/// The walk skips what it cannot read rather than aborting, which makes "no
/// file here" ambiguous between absent and unreadable. Each path in the
/// second list is unknown, together with everything below it; treat it as
/// unknown state, never as absence. It is one of:
///
/// - a directory whose `read_dir` failed;
/// - a directory whose listing failed part-way, so entries may be missing;
/// - an entry whose metadata could not be read, which may be a file or a
///   directory. A directory with read but no search permission (mode 644 on
///   Unix) lists its names but fails this for every entry;
/// - `root` itself when its metadata cannot be read, for example a network
///   share that went stale after [`probe_root`] passed.
///
/// When `follow_symlinks` is on, directories are deduplicated by their
/// canonical path so a link pointing at an ancestor terminates instead of
/// re-entering the subtree forever, and a link whose target cannot be read
/// (dangling, or on an unmounted drive) is unknown.
#[must_use]
pub fn real_files_under_reporting(
    root: &Path,
    follow_symlinks: bool,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    walk_files(root, follow_symlinks, |dir| {
        fs::read_dir(dir).map(|entries| entries.map(|entry| entry.map(|entry| entry.path())))
    })
}

/// The walk behind [`real_files_under_reporting`], with directory listing
/// passed in so a test can fail a listing part-way.
fn walk_files<Entries>(
    root: &Path,
    follow_symlinks: bool,
    list: impl Fn(&Path) -> io::Result<Entries>,
) -> (Vec<PathBuf>, Vec<PathBuf>)
where
    Entries: Iterator<Item = io::Result<PathBuf>>,
{
    let mut files = Vec::new();
    let mut unreadable = Vec::new();

    if !follow_symlinks {
        match fs::symlink_metadata(root) {
            Ok(meta) if is_link_or_junction_metadata(&meta) => return (files, unreadable),
            Ok(_) => {}
            Err(_) => {
                unreadable.push(root.to_path_buf());
                return (files, unreadable);
            }
        }
    }

    let mut visited = std::collections::HashSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if follow_symlinks
            && !visited.insert(fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone()))
        {
            continue;
        }
        let Ok(entries) = list(&dir) else {
            unreadable.push(dir);
            continue;
        };
        for entry in entries {
            // A listing error leaves the rest of `dir` unseen. Stop reading
            // it: a platform may repeat the same error forever.
            let Ok(path) = entry else {
                unreadable.push(dir);
                break;
            };
            match walk_kind(&path, follow_symlinks) {
                Ok(WalkKind::Dir) => stack.push(path),
                Ok(WalkKind::File) => files.push(path),
                Ok(WalkKind::Skip) => {}
                Err(_) => unreadable.push(path),
            }
        }
    }

    (files, unreadable)
}

/// What a file walk does with one listed entry.
enum WalkKind {
    Dir,
    File,
    /// A gated link, or neither a file nor a directory.
    Skip,
}

/// Classify `path` from its own metadata, or from its target's when it is a
/// link and `follow_symlinks` is on.
fn walk_kind(path: &Path, follow_symlinks: bool) -> io::Result<WalkKind> {
    let mut meta = fs::symlink_metadata(path)?;
    if is_link_or_junction_metadata(&meta) {
        if !follow_symlinks {
            return Ok(WalkKind::Skip);
        }
        meta = fs::metadata(path)?;
    }
    Ok(if meta.is_dir() {
        WalkKind::Dir
    } else if meta.is_file() {
        WalkKind::File
    } else {
        WalkKind::Skip
    })
}

/// Create a symlink from `source` to `destination`, pointing at a **file**
/// (`std::os::windows::fs::symlink_file` on Windows — this crate does not
/// yet materialize directory junctions; see `Materialization::Junction`
/// callers).
///
/// # Errors
///
/// Returns the underlying `io::Error` from the platform symlink call, or an
/// "unsupported platform" error on targets that are neither unix nor
/// windows.
pub fn create_symlink(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(source, destination)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(source, destination)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (source, destination);
        Err(io::Error::other("symlink not supported on this platform"))
    }
}

/// Whether the target text a link holds, as `fs::read_link` reports it,
/// names `path` (astro-plan-fmz44). On Windows `read_link` turns the
/// target's NT form back into its plain spelling (`C:\…`) wherever that
/// names the same entry, whichever spelling the link was made with, so a
/// link made to `\\?\C:\…` never reads back as that text. Both sides are
/// therefore compared, as text, in their [`long_path`] form, which names
/// one entry exactly. Elsewhere the target is the bytes the link holds,
/// compared byte for byte: `/a/./b`, `/a//b` and `/a/b/` are not `/a/b`.
#[must_use]
pub fn link_reads(target: &Path, path: &Path) -> bool {
    if cfg!(windows) {
        long_path(target).as_os_str() == long_path(path).as_os_str()
    } else {
        target.as_os_str() == path.as_os_str()
    }
}

/// `path` in the Windows `\\?\` form that lifts the `MAX_PATH` limit and
/// that Win32 passes on without normalizing: `\\?\C:\…` for a drive path,
/// `\\?\UNC\server\share\…` for a share. It is built only from an absolute
/// path of plain names, joined with `\`; any other path (relative, holding
/// `.` or `..`, already verbatim, or a device path) is returned as given,
/// as is every path on a platform without path prefixes.
#[must_use]
pub fn long_path(path: &Path) -> Cow<'_, Path> {
    let given = Cow::Borrowed(path);
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else { return given };
    let mut long = OsString::new();
    match prefix.kind() {
        Prefix::Disk(letter) => {
            long.push(r"\\?\");
            long.push(format!("{}:", char::from(letter)));
        }
        Prefix::UNC(server, share) => {
            long.push(r"\\?\UNC\");
            long.push(server);
            long.push(r"\");
            long.push(share);
        }
        _ => return given,
    }
    if components.next() != Some(Component::RootDir) {
        return given;
    }
    let mut named = false;
    for component in components {
        let Component::Normal(name) = component else { return given };
        long.push(r"\");
        long.push(name);
        named = true;
    }
    if !named {
        long.push(r"\");
    }
    Cow::Owned(PathBuf::from(long))
}

// ── Wire-path helpers ─────────────────────────────────────────────────────────

/// Convert `path` to the UTF-8 text wire and contract fields carry, with `/`
/// as the separator.
///
/// Only Windows needs a conversion: there `\` is a separator and never part
/// of a name, so it becomes `/` without loss. On macOS and Linux `/` is
/// already the separator and `\` is an ordinary name character, so the text
/// is kept as it is. A file named `a\b.fits` and the nested `a/b.fits` keep
/// distinct wire text, and `root.join(wire)` names the entry the text came
/// from on every platform (bd `astro-plan-3pvvc`).
///
/// Uses `camino::Utf8Path` for a lossless conversion when the path is valid
/// UTF-8, falling back to `to_string_lossy` (which replaces invalid sequences
/// with U+FFFD) for the rare non-UTF-8 path. The fallback is defensive only;
/// in production all paths pass the non-UTF-8 skip at the `read_dir` boundary
/// before reaching this function.
///
/// This is the canonical single home for the separator rule on a `Path` so
/// the wire format (`relative_file_path` contract field) cannot drift between
/// scan, classify, and confirm (bd `astro-plan-kyo7.88`).
#[must_use]
pub fn wire_path(path: &Path) -> String {
    let text =
        Utf8Path::from_path(path).map_or_else(|| path.to_string_lossy(), |u| u.as_str().into());
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

/// Compute the [`wire_path`] of `path` relative to `root`.
///
/// Strips the `root` prefix via `strip_prefix`; falls back to `wire_path(path)`
/// if `path` does not start with `root`. Callers must ensure `path` is a
/// descendant of `root` — the fallback is purely defensive.
#[must_use]
pub fn relative_wire_path(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    wire_path(rel)
}

/// The last name in `wire`, the text a [`wire_path`] call produced: what
/// follows its last separator, or all of it when it has none.
///
/// The separators follow [`wire_path`]. On macOS and Linux only `/`
/// separates, so `folder/a\b.fits` names `a\b.fits`. On Windows `\` never
/// belongs to a name, so it separates as well; wire text holds none, but text
/// written into a wire column without passing [`wire_path`] still splits
/// there (bd `astro-plan-3pvvc`).
///
/// Use it on wire text only. A native path splits by its own platform's
/// rules (`Path::file_name`).
#[must_use]
pub fn wire_file_name(wire: &str) -> &str {
    let last = if cfg!(windows) { wire.rfind(['/', '\\']) } else { wire.rfind('/') };
    last.map_or(wire, |idx| &wire[idx + 1..])
}

#[cfg(test)]
mod tests;
