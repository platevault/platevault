// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Real-spawn integration tests (spec 011 T022).
//!
//! `FakeSpawner` only proves which `SpawnRequest` the launch path *intended*;
//! it cannot prove the OS actually started a process in the requested working
//! directory with the requested argv. These tests spawn the compiled
//! `spawn-stub` binary through [`RealSpawner`] and read back what the child
//! itself observed.
//!
//! Coverage boundary: `bundle_id` is `None` in every case, so the direct-exec
//! path is exercised on all three platforms. macOS `open -b <bundle_id>`
//! dispatch is deliberately not covered — it needs an installed `.app` bundle
//! and Launch Services ignores the caller's `current_dir`, so there is no
//! portable cwd/argv assertion to make against it.

use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, Instant};

use project_structure::resolve_working_folder;
use workflow_profiles::args::{render, RenderContext};
use workflow_profiles::launch::{ProcessSpawner, RealSpawner, SpawnRequest};
use workflow_profiles::{seed, ArgsToken};

/// What the child process reported about its own environment.
struct Observed {
    cwd: OsString,
    args: Vec<OsString>,
}

/// Spawn `executable` (the `spawn-stub` binary) detached with `tool_args`,
/// anchored at `working_dir`, and wait for the record it writes.
fn spawn_with(
    executable: &Path,
    working_dir: &Path,
    tool_args: &[OsString],
    record: &Path,
) -> Observed {
    let mut args = vec![record.as_os_str().to_owned()];
    args.extend(tool_args.iter().cloned());

    RealSpawner
        .spawn(SpawnRequest {
            executable: workflow_profiles::validate_executable(executable)
                .expect("the stub binary path is absolute"),
            args,
            working_dir: working_dir.to_path_buf(),
            bundle_id: None,
        })
        .expect("real spawn of the stub binary");

    read_record(record)
}

fn spawn_and_observe(working_dir: &Path, tool_args: &[OsString], record: &Path) -> Observed {
    spawn_with(Path::new(env!("CARGO_BIN_EXE_spawn-stub")), working_dir, tool_args, record)
}

/// The stub's record bytes as an OS string: raw bytes on Unix, UTF-8 text
/// elsewhere (see `spawn-stub`).
#[cfg(unix)]
fn os(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt as _;
    OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
fn os(bytes: &[u8]) -> OsString {
    String::from_utf8(bytes.to_vec()).expect("stub record is text off Unix").into()
}

/// Poll for the stub's record file. The stub is detached, so there is no child
/// handle to wait on.
fn read_record(record: &Path) -> Observed {
    let deadline = Instant::now() + Duration::from_secs(10);
    let raw = loop {
        if let Ok(bytes) = std::fs::read(record) {
            break bytes;
        }
        assert!(Instant::now() < deadline, "stub never wrote {}", record.display());
        std::thread::sleep(Duration::from_millis(20));
    };

    let mut cwd = None;
    let mut args = Vec::new();
    for line in raw.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let tab = line.iter().position(|b| *b == b'\t').expect("record line is key<TAB>value");
        let (key, value) = (&line[..tab], &line[tab + 1..]);
        match key {
            b"cwd" => cwd = Some(os(value)),
            b"arg" => args.push(os(value)),
            other => panic!("unexpected record key {}", String::from_utf8_lossy(other)),
        }
    }
    Observed { cwd: cwd.expect("record carries a cwd line"), args }
}

/// The child's reported cwd and the expected path may differ by symlink
/// resolution (`/tmp` → `/private/tmp` on macOS), so compare canonical forms.
fn assert_same_dir(observed: &OsString, expected: &Path) {
    let lhs = Path::new(observed).canonicalize().expect("canonicalize observed cwd");
    let rhs = expected.canonicalize().expect("canonicalize expected cwd");
    assert_eq!(lhs, rhs, "child cwd {} != {}", lhs.display(), rhs.display());
}

#[test]
fn real_spawn_anchors_cwd_to_project_root_when_no_source_view() {
    let tmp = tempfile::tempdir().unwrap();
    let project_root = tmp.path().join("my_project");
    std::fs::create_dir_all(&project_root).unwrap();

    // PixInsight: supports_open_folder = false, so argv carries no folder and
    // the project folder reaches the tool only as its cwd (R-CwdContain).
    let profile = seed::find("pixinsight").unwrap();
    assert!(!profile.supports_open_folder);
    let working_dir = resolve_working_folder(&project_root, None).unwrap();
    let rendered = render(&profile.args_template, &RenderContext::default()).unwrap();

    let observed = spawn_and_observe(&working_dir, &rendered, &tmp.path().join("pi.record"));

    assert_same_dir(&observed.cwd, &project_root);
    assert!(observed.args.is_empty(), "unexpected tool argv: {:?}", observed.args);
}

#[test]
fn real_spawn_anchors_cwd_and_argv_to_source_view_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let project_root = tmp.path().join("my_project");
    let source_view = project_root.join("_source_view");
    std::fs::create_dir_all(&source_view).unwrap();

    // Siril: supports_open_folder = true, so the resolved source-view folder
    // appears both as the cwd and as the rendered `{folder}` argument.
    let profile = seed::find("siril").unwrap();
    assert_eq!(profile.args_template, vec![ArgsToken::Folder]);
    let working_dir = resolve_working_folder(&project_root, Some("_source_view")).unwrap();
    let rendered =
        render(&profile.args_template, &RenderContext { folder: Some(&working_dir), file: None })
            .unwrap();

    let observed = spawn_and_observe(&working_dir, &rendered, &tmp.path().join("siril.record"));

    assert_same_dir(&observed.cwd, &source_view);
    assert_eq!(observed.args, vec![working_dir.into_os_string()]);
}

/// r10/r11: a non-UTF-8 executable, working directory and folder operand reach
/// the OS byte-identical. The executable is a symlink to the stub under a name
/// that is not text, so the record only appears if that exact path was started.
/// (A symlink, not a copy: a copy's write handle leaks into children that
/// parallel tests fork, and exec then fails with "text file busy".)
#[cfg(target_os = "linux")] // APFS refuses non-UTF-8 names
#[test]
fn real_spawn_passes_non_utf8_executable_cwd_and_folder_unchanged() {
    use std::os::unix::ffi::OsStrExt as _;
    let tmp = tempfile::tempdir().unwrap();
    let odd = |name: &[u8]| tmp.path().join(std::ffi::OsStr::from_bytes(name));

    let bin_dir = odd(b"bin-\xff");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let executable = bin_dir.join(std::ffi::OsStr::from_bytes(b"stub-\xfe"));
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_spawn-stub"), &executable).unwrap();

    let project_root = odd(b"proj-\xfd");
    std::fs::create_dir_all(&project_root).unwrap();
    let working_dir: std::path::PathBuf = project_root.canonicalize().unwrap();
    assert!(executable.to_str().is_none() && working_dir.to_str().is_none());

    let rendered =
        render(&[ArgsToken::Folder], &RenderContext { folder: Some(&working_dir), file: None })
            .unwrap();
    let observed = spawn_with(&executable, &working_dir, &rendered, &tmp.path().join("odd.record"));

    assert_eq!(observed.cwd, working_dir.as_os_str());
    assert_eq!(observed.args, vec![working_dir.into_os_string()]);
}
