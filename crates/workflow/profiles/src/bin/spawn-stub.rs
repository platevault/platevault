// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `spawn-stub` — child process used by the real-spawn integration test
//! (spec 011 T022). Not part of the shipped application.
//!
//! Spawns are detached, so the parent cannot read the child's state directly:
//! the stub instead records what the OS actually handed it — its working
//! directory and its full argv — into the file named by `argv[1]`.
//!
//! The record is written to a `.partial` sibling and renamed into place so a
//! polling reader never observes a half-written record.
//!
//! On Unix the record carries the raw bytes the OS handed over, so a path that
//! is not valid UTF-8 can be compared byte for byte.

use std::ffi::OsStr;

#[cfg(unix)]
fn bytes(s: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt as _;
    s.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn bytes(s: &OsStr) -> Vec<u8> {
    s.to_str().expect("the Windows fixture paths are text").as_bytes().to_vec()
}

fn main() {
    let mut args = std::env::args_os();
    args.next(); // argv[0]: this executable's own path
    let record = args.next().expect("spawn-stub requires a record path as argv[1]");
    let cwd = std::env::current_dir().expect("child has no readable working directory");

    let mut out = b"cwd\t".to_vec();
    out.extend(bytes(cwd.as_os_str()));
    out.push(b'\n');
    for arg in args {
        out.extend_from_slice(b"arg\t");
        out.extend(bytes(&arg));
        out.push(b'\n');
    }

    let mut partial = record.clone();
    partial.push(".partial");
    std::fs::write(&partial, out).expect("write partial record");
    std::fs::rename(&partial, &record).expect("publish record");
}
