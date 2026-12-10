// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Boot reconciliation of filesystem-mutation intents against filesystem
//! reality (constitution v1.1.0 §V, unclean-shutdown recovery).
//!
//! After an unclean shutdown, a plan item may hold a committed *intent*
//! (the plan is `applying`/`paused`) whose *outcome* was rewound under
//! `synchronous = NORMAL`. This module classifies each such item by probing
//! the filesystem for the effect the executor's operation would have left.
//! It performs **no mutation** and touches no database — the caller resolves
//! paths and persists the verdict.

use std::fs::Metadata;
use std::io::{ErrorKind, Read};

use camino::Utf8Path;
use domain_core::source_view::Materialization;

/// The filesystem effect a plan item's action produces, abstracted away from
/// the persistence-layer action string so this DB-free crate need not parse it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MutationShape {
    /// Source is relocated to a destination (`move`, `archive`).
    Relocate,
    /// Source is removed (`delete`, `trash`).
    Remove,
    /// A directory is created at the destination (`mkdir`).
    CreateDir,
    /// The destination is made to materialize the source (`link`), in the
    /// recorded way. Only an entry that IS that materialization proves the
    /// link was made (astro-plan-2k9bh): an unrelated file is not.
    CreateLink(Materialization),
    /// A file whose expected bytes only the executor can render
    /// (`write_manifest`). Its write is idempotent, so an occupied destination
    /// is left to the executor to judge rather than counted as done.
    WriteFile,
    /// No filesystem effect (`catalogue`, record-only).
    None,
}

/// The reconciliation verdict for one intent-without-confirmed-outcome item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileVerdict {
    /// The filesystem shows the mutation completed; heal the record to
    /// `succeeded` — re-derivable state, unambiguous (auto-heal permitted).
    Completed,
    /// The filesystem shows the mutation never started; leave the item for the
    /// user-approved resume path to re-run.
    NotStarted,
    /// The filesystem state is inconsistent (both endpoints present/absent, or
    /// the destination holds something the action does not create) or a
    /// required path could not be resolved; the item MUST be surfaced for an
    /// explicit user resume/repair decision — never auto-healed.
    Ambiguous,
    /// A probe failed with an error other than "not found" (such as permission
    /// denied), so the state could not be read. Nothing may be recorded: the
    /// item stays retryable (astro-plan-2k9bh).
    Unreadable,
}

/// What a probe of one path found.
enum Probe {
    Absent,
    Present(Metadata),
}

/// Classify a single intent by probing the filesystem.
///
/// `source` and `destination` are the resolved absolute paths the executor
/// would have operated on, or `None` when the caller could not resolve them
/// (e.g. an unregistered root) — an unresolvable required path yields
/// [`ReconcileVerdict::Ambiguous`] so custody defers to the user.
///
/// The truth tables are the inverse of each operation's post-condition:
/// a relocate leaves the source gone and the destination present; a remove
/// leaves the source gone; a create leaves the destination holding what it
/// creates.
///
/// Presence means *an entry occupies the path*, not *the path resolves to a
/// reachable target*: a dangling symlink is present. `Path::exists()` follows
/// links and would report such an entry absent, healing a mutation that never
/// completed. Only "not found" is absence: any other probe error is
/// [`ReconcileVerdict::Unreadable`], never proof that a source is gone.
#[must_use]
pub fn classify(
    shape: MutationShape,
    source: Option<&Utf8Path>,
    destination: Option<&Utf8Path>,
) -> ReconcileVerdict {
    match classify_probed(shape, source, destination) {
        Ok(verdict) => verdict,
        Err(_) => ReconcileVerdict::Unreadable,
    }
}

fn classify_probed(
    shape: MutationShape,
    source: Option<&Utf8Path>,
    destination: Option<&Utf8Path>,
) -> std::io::Result<ReconcileVerdict> {
    Ok(match shape {
        MutationShape::None => ReconcileVerdict::Completed,
        MutationShape::Relocate => match (source, destination) {
            (Some(src), Some(dst)) => {
                match (probe(src)?, probe(dst)?) {
                    (Probe::Absent, Probe::Present(_)) => ReconcileVerdict::Completed,
                    (Probe::Present(_), Probe::Absent) => ReconcileVerdict::NotStarted,
                    // Both present: a cross-volume copy that completed but whose
                    // source delete did not, or an unrelated pre-existing dst —
                    // either way the executor's own CAS gate must re-judge it.
                    // Both absent: the source vanished with no destination — lost.
                    _ => ReconcileVerdict::Ambiguous,
                }
            }
            _ => ReconcileVerdict::Ambiguous,
        },
        MutationShape::Remove => match source {
            Some(src) => match probe(src)? {
                Probe::Absent => ReconcileVerdict::Completed,
                Probe::Present(_) => ReconcileVerdict::NotStarted,
            },
            None => ReconcileVerdict::Ambiguous,
        },
        MutationShape::CreateDir => match destination {
            Some(dst) => match probe(dst)? {
                Probe::Absent => ReconcileVerdict::NotStarted,
                Probe::Present(meta)
                    if meta.is_dir() && !fs_pathsafe::is_link_or_junction_metadata(&meta) =>
                {
                    ReconcileVerdict::Completed
                }
                Probe::Present(_) => ReconcileVerdict::Ambiguous,
            },
            None => ReconcileVerdict::Ambiguous,
        },
        MutationShape::WriteFile => match destination {
            // Present or not, the executor's idempotent write decides: it
            // succeeds on identical bytes and refuses anything else.
            Some(dst) => {
                probe(dst)?;
                ReconcileVerdict::NotStarted
            }
            None => ReconcileVerdict::Ambiguous,
        },
        MutationShape::CreateLink(kind) => match (source, destination) {
            (Some(src), Some(dst)) => match probe(dst)? {
                Probe::Absent => ReconcileVerdict::NotStarted,
                Probe::Present(meta) => {
                    if materializes(kind, src, dst, &meta)? {
                        ReconcileVerdict::Completed
                    } else {
                        ReconcileVerdict::Ambiguous
                    }
                }
            },
            _ => ReconcileVerdict::Ambiguous,
        },
    })
}

/// Probe `path` without resolving it. Only "not found" is absence: a
/// dangling symlink or junction is an entry, so overwriting or re-running
/// the mutation would still collide with it, and an error such as permission
/// denied says nothing about whether the entry exists.
fn probe(path: &Utf8Path) -> std::io::Result<Probe> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Probe::Present(meta)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Probe::Absent),
        Err(e) => Err(e),
    }
}

/// Whether the entry at `dst` (with metadata `meta`) is the materialization
/// of `src` that `create_link` makes for `kind`.
fn materializes(
    kind: Materialization,
    src: &Utf8Path,
    dst: &Utf8Path,
    meta: &Metadata,
) -> std::io::Result<bool> {
    Ok(match kind {
        Materialization::Symlink => {
            meta.file_type().is_symlink()
                && fs_pathsafe::link_reads(&std::fs::read_link(dst)?, src.as_std_path())
        }
        Materialization::Hardlink => same_file(src, meta)?,
        Materialization::Copy => {
            !fs_pathsafe::is_link_or_junction_metadata(meta)
                && meta.is_file()
                && same_bytes(src, dst, meta.len())?
        }
        // The executor refuses to make junctions, so none can be its work.
        Materialization::Junction => false,
    })
}

/// Whether `meta` (of the destination) is the same file as `src`.
#[cfg(unix)]
fn same_file(src: &Utf8Path, meta: &Metadata) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let src_meta = match probe(src)? {
        Probe::Present(m) => m,
        Probe::Absent => return Ok(false),
    };
    Ok((src_meta.dev(), src_meta.ino()) == (meta.dev(), meta.ino()))
}

/// shortcut: stable Rust exposes no file identity on Windows, so a hardlink
/// is never proven there and goes to the user as ambiguous; upgrade when
/// `MetadataExt::file_index` stabilises.
#[cfg(not(unix))]
fn same_file(_src: &Utf8Path, _meta: &Metadata) -> std::io::Result<bool> {
    Ok(false)
}

/// Whether `dst` holds exactly the bytes of `src`. `dst_len` is the
/// destination's length, compared first so a mismatch reads no data.
fn same_bytes(src: &Utf8Path, dst: &Utf8Path, dst_len: u64) -> std::io::Result<bool> {
    let src_meta = match probe(src)? {
        Probe::Present(m) => m,
        Probe::Absent => return Ok(false),
    };
    if src_meta.len() != dst_len {
        return Ok(false);
    }
    let (mut a, mut b) = (std::fs::File::open(src)?, std::fs::File::open(dst)?);
    let (mut buf_a, mut buf_b) = (vec![0_u8; 64 * 1024], vec![0_u8; 64 * 1024]);
    loop {
        let n = read_full(&mut a, &mut buf_a)?;
        if n != read_full(&mut b, &mut buf_b)? || buf_a[..n] != buf_b[..n] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

/// Fill `buf` as far as the reader allows; returns the bytes read (0 at end).
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    Ok(filled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn touch(dir: &std::path::Path, name: &str) -> Utf8PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, b"x").unwrap();
        Utf8PathBuf::from_path_buf(p).unwrap()
    }

    fn absent(dir: &std::path::Path, name: &str) -> Utf8PathBuf {
        Utf8PathBuf::from_path_buf(dir.join(name)).unwrap()
    }

    /// An entry that occupies its path while resolving to nothing: the state
    /// `Path::exists()` reports as absent.
    ///
    /// On Windows the reparse point is a junction created against a real
    /// directory that is then removed — `mklink /J` needs no privilege, while
    /// `symlink_file` does, and a junction cannot be created against a missing
    /// target.
    fn dangling_link(dir: &std::path::Path, name: &str) -> Utf8PathBuf {
        let link = dir.join(name);

        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("no_such_target"), &link).unwrap();

        #[cfg(windows)]
        {
            let target = dir.join(format!("{name}_target"));
            std::fs::create_dir(&target).unwrap();
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J", link.to_str().unwrap(), target.to_str().unwrap()])
                .status()
                .expect("mklink invocation failed");
            assert!(status.success(), "mklink /J failed to create the test junction");
            std::fs::remove_dir(&target).unwrap();
        }

        assert!(!link.exists(), "fixture must be dangling: exists() has to answer false");
        assert!(
            std::fs::symlink_metadata(&link).is_ok(),
            "fixture must still occupy its path as an entry"
        );
        Utf8PathBuf::from_path_buf(link).unwrap()
    }

    #[test]
    fn relocate_ambiguous_when_source_holds_a_dangling_link() {
        let d = tmp();
        let src = dangling_link(d.path(), "src");
        let dst = touch(d.path(), "dst");
        assert_eq!(
            classify(MutationShape::Relocate, Some(&src), Some(&dst)),
            ReconcileVerdict::Ambiguous
        );
    }

    #[test]
    fn remove_not_started_when_source_holds_a_dangling_link() {
        let d = tmp();
        let src = dangling_link(d.path(), "src");
        assert_eq!(classify(MutationShape::Remove, Some(&src), None), ReconcileVerdict::NotStarted);
    }

    #[test]
    fn create_dir_ambiguous_when_destination_is_a_dangling_link() {
        let d = tmp();
        let dst = dangling_link(d.path(), "dst");
        assert_eq!(
            classify(MutationShape::CreateDir, None, Some(&dst)),
            ReconcileVerdict::Ambiguous
        );
    }

    #[test]
    fn relocate_completed_when_src_gone_dst_present() {
        let d = tmp();
        let src = absent(d.path(), "src");
        let dst = touch(d.path(), "dst");
        assert_eq!(
            classify(MutationShape::Relocate, Some(&src), Some(&dst)),
            ReconcileVerdict::Completed
        );
    }

    #[test]
    fn relocate_not_started_when_src_present_dst_absent() {
        let d = tmp();
        let src = touch(d.path(), "src");
        let dst = absent(d.path(), "dst");
        assert_eq!(
            classify(MutationShape::Relocate, Some(&src), Some(&dst)),
            ReconcileVerdict::NotStarted
        );
    }

    #[test]
    fn relocate_ambiguous_when_both_present() {
        let d = tmp();
        let src = touch(d.path(), "src");
        let dst = touch(d.path(), "dst");
        assert_eq!(
            classify(MutationShape::Relocate, Some(&src), Some(&dst)),
            ReconcileVerdict::Ambiguous
        );
    }

    #[test]
    fn relocate_ambiguous_when_both_absent() {
        let d = tmp();
        let src = absent(d.path(), "src");
        let dst = absent(d.path(), "dst");
        assert_eq!(
            classify(MutationShape::Relocate, Some(&src), Some(&dst)),
            ReconcileVerdict::Ambiguous
        );
    }

    #[test]
    fn relocate_ambiguous_when_path_unresolvable() {
        let d = tmp();
        let src = touch(d.path(), "src");
        assert_eq!(
            classify(MutationShape::Relocate, Some(&src), None),
            ReconcileVerdict::Ambiguous
        );
    }

    #[test]
    fn remove_completed_when_src_gone() {
        let d = tmp();
        let src = absent(d.path(), "src");
        assert_eq!(classify(MutationShape::Remove, Some(&src), None), ReconcileVerdict::Completed);
    }

    #[test]
    fn remove_not_started_when_src_present() {
        let d = tmp();
        let src = touch(d.path(), "src");
        assert_eq!(classify(MutationShape::Remove, Some(&src), None), ReconcileVerdict::NotStarted);
    }

    #[test]
    fn create_dir_completed_when_dst_is_a_directory() {
        let d = tmp();
        let dst = absent(d.path(), "dst");
        std::fs::create_dir(&dst).unwrap();
        assert_eq!(
            classify(MutationShape::CreateDir, None, Some(&dst)),
            ReconcileVerdict::Completed
        );
    }

    #[test]
    fn create_dir_ambiguous_when_dst_is_a_file() {
        let d = tmp();
        let dst = touch(d.path(), "dst");
        assert_eq!(
            classify(MutationShape::CreateDir, None, Some(&dst)),
            ReconcileVerdict::Ambiguous
        );
    }

    #[test]
    fn create_dir_not_started_when_dst_absent() {
        let d = tmp();
        let dst = absent(d.path(), "dst");
        assert_eq!(
            classify(MutationShape::CreateDir, None, Some(&dst)),
            ReconcileVerdict::NotStarted
        );
    }

    #[test]
    fn write_file_is_left_to_the_executor_when_dst_present() {
        let d = tmp();
        let dst = touch(d.path(), "dst");
        assert_eq!(
            classify(MutationShape::WriteFile, None, Some(&dst)),
            ReconcileVerdict::NotStarted
        );
    }

    const SYMLINK: MutationShape = MutationShape::CreateLink(Materialization::Symlink);
    const COPY: MutationShape = MutationShape::CreateLink(Materialization::Copy);

    #[test]
    fn link_not_started_when_dst_absent() {
        let d = tmp();
        let src = touch(d.path(), "src");
        let dst = absent(d.path(), "dst");
        assert_eq!(classify(SYMLINK, Some(&src), Some(&dst)), ReconcileVerdict::NotStarted);
    }

    /// astro-plan-2k9bh: an unrelated file at the destination is not the link.
    #[test]
    fn link_ambiguous_when_an_unrelated_file_occupies_dst() {
        let d = tmp();
        let src = touch(d.path(), "src");
        let dst = absent(d.path(), "dst");
        std::fs::write(&dst, b"unrelated").unwrap();
        assert_eq!(classify(SYMLINK, Some(&src), Some(&dst)), ReconcileVerdict::Ambiguous);
        assert_eq!(classify(COPY, Some(&src), Some(&dst)), ReconcileVerdict::Ambiguous);
        assert_eq!(
            classify(MutationShape::CreateLink(Materialization::Hardlink), Some(&src), Some(&dst)),
            ReconcileVerdict::Ambiguous
        );
    }

    #[cfg(unix)]
    #[test]
    fn link_completed_when_dst_is_a_symlink_to_src() {
        let d = tmp();
        let src = touch(d.path(), "src");
        let dst = absent(d.path(), "dst");
        std::os::unix::fs::symlink(&src, &dst).unwrap();
        assert_eq!(classify(SYMLINK, Some(&src), Some(&dst)), ReconcileVerdict::Completed);
    }

    #[cfg(unix)]
    #[test]
    fn link_ambiguous_when_dst_is_a_symlink_elsewhere() {
        let d = tmp();
        let src = touch(d.path(), "src");
        let other = touch(d.path(), "other");
        let dst = absent(d.path(), "dst");
        std::os::unix::fs::symlink(&other, &dst).unwrap();
        assert_eq!(classify(SYMLINK, Some(&src), Some(&dst)), ReconcileVerdict::Ambiguous);
    }

    #[cfg(unix)]
    #[test]
    fn hardlink_completed_when_dst_is_the_same_file() {
        let d = tmp();
        let src = touch(d.path(), "src");
        let dst = absent(d.path(), "dst");
        std::fs::hard_link(&src, &dst).unwrap();
        assert_eq!(
            classify(MutationShape::CreateLink(Materialization::Hardlink), Some(&src), Some(&dst)),
            ReconcileVerdict::Completed
        );
    }

    #[test]
    fn copy_completed_only_when_bytes_match() {
        let d = tmp();
        let src = touch(d.path(), "src");
        let dst = absent(d.path(), "dst");
        std::fs::write(&dst, b"x").unwrap();
        assert_eq!(classify(COPY, Some(&src), Some(&dst)), ReconcileVerdict::Completed);
        std::fs::write(&dst, b"y").unwrap();
        assert_eq!(classify(COPY, Some(&src), Some(&dst)), ReconcileVerdict::Ambiguous);
    }

    /// astro-plan-2k9bh: permission denied is not absence. A source whose
    /// directory lost search permission must never read as removed.
    #[cfg(unix)]
    #[test]
    fn probe_error_is_unreadable_not_absent() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp();
        let dir = d.path().join("locked");
        std::fs::create_dir(&dir).unwrap();
        let src = touch(&dir, "src");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o600)).unwrap();
        let denied = std::fs::symlink_metadata(&src).is_err();
        let remove = classify(MutationShape::Remove, Some(&src), None);
        let relocate = classify(MutationShape::Relocate, Some(&src), Some(&absent(d.path(), "x")));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        if !denied {
            return; // running as root: permissions are not enforced
        }
        assert_eq!(remove, ReconcileVerdict::Unreadable);
        assert_eq!(relocate, ReconcileVerdict::Unreadable);
    }

    #[test]
    fn none_shape_always_completed() {
        assert_eq!(classify(MutationShape::None, None, None), ReconcileVerdict::Completed);
    }
}
