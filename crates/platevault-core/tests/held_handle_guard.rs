// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `src/inventory/held.rs` reads every fact about an entry through the one
//! no-follow handle it opened (astro_plan-pu85p, spec 066 T066-06). This
//! guard fails the build when that file looks a path up again:
//!
//! - a path-based metadata or volume API (`std::fs::metadata`,
//!   `symlink_metadata`, `canonicalize`, `statfs` on a path,
//!   `GetVolumeInformationW`, `GetVolumePathNameW`, the path-based volume
//!   probes, …);
//! - an identity helper that is not keyed by what the handle reported;
//! - a second open, outside `open_no_follow`;
//! - a function other than an opener that takes a `Path`, or a method call
//!   on the name kept for errors.

const HELD: &str = include_str!("../src/inventory/held.rs");

/// Calls that look a path up. Matched where no identifier character comes
/// before them, so `fstatfs(` is not `statfs(` and `held_information(` is not
/// `information(`.
const PATH_LOOKUPS: &[&str] = &[
    "fs::metadata",
    "metadata(&",
    "symlink_metadata",
    "canonicalize",
    "read_link",
    "read_dir",
    "try_exists",
    ".exists(",
    "stat(",
    "lstat(",
    "statfs(",
    "statvfs(",
    "statx(",
    "of_path(",
    "Command::new",
    "absolute(",
    "GetVolumeInformationW",
    "GetVolumePathNameW",
    "GetVolumeNameForVolumeMountPointW",
    "GetDriveTypeW",
    "GetFileAttributes",
    "fs_volume_windows::volume(",
    "drive_type(",
    "information(",
    "probe_volume",
    "volume_of(",
    "probe_fingerprint",
    "OsVolumes",
    "VolumeCache",
    "link_count(",
    "file_node(",
    "folder_id(",
];

/// The identity helpers held.rs may call: each takes what the handle
/// reported (a device number, `fstatfs` statistics, handle volume
/// information, the handle itself), or only builds an error.
const HANDLE_KEYED: &[&str] = &[
    "held_linux_volume",
    "held_mac_volume",
    "windows_identity",
    "held_file_id",
    "file_id_error",
    "scoped",
    "unqualified",
];

/// The functions that may take a `Path`: the one open, and the adoption of a
/// handle another holder opened (which only keeps the name for errors).
const OPENERS: &[&str] = &["open", "adopt", "open_no_follow"];

/// Opening calls, allowed only inside `open_no_follow`.
const OPENS: &[&str] = &["File::open", "OpenOptions", "fs::open", "openat", "open("];

/// `source` without comments and without the text of string literals.
fn code_of(source: &str) -> String {
    let mut code = String::with_capacity(source.len());
    for line in source.lines() {
        let mut in_string = false;
        let mut escaped = false;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    in_string = false;
                    code.push('"');
                }
                continue;
            }
            if c == '/' && chars.peek() == Some(&'/') {
                break;
            }
            if c == '"' {
                in_string = true;
            }
            code.push(c);
        }
        code.push('\n');
    }
    code
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where `token` starts in `line` with no identifier character before it.
fn finds(line: &str, token: &str) -> bool {
    line.match_indices(token).any(|(at, _)| {
        let first_is_ident = token.chars().next().is_some_and(is_ident);
        !first_is_ident || !line[..at].chars().next_back().is_some_and(is_ident)
    })
}

/// The name of the function `line` declares, if it declares one.
fn declared_fn(line: &str) -> Option<&str> {
    let after = line.trim_start().split_once("fn ")?;
    let before = after.0.trim();
    let qualifiers = ["", "pub", "pub(crate)", "pub(super)", "const", "pub(crate) const"];
    if !qualifiers.contains(&before) {
        return None;
    }
    after.1.split(|c: char| !is_ident(c)).next().filter(|name| !name.is_empty())
}

/// Every way `source` (a held.rs) looks a path up after its open.
fn violations(source: &str) -> Vec<String> {
    let code = code_of(source);
    let mut found = Vec::new();
    let mut current: Option<&str> = None;
    let mut signature: Option<(String, String)> = None;
    for (index, line) in code.lines().enumerate() {
        let at = index + 1;
        if let Some(name) = declared_fn(line) {
            current = Some(name);
            signature = Some((name.to_owned(), String::new()));
        }
        if let Some((name, text)) = signature.as_mut() {
            text.push_str(line);
            if line.contains('{') || line.contains(';') {
                let head = text.split('{').next().unwrap_or_default();
                if head.contains("Path") && !OPENERS.contains(&name.as_str()) {
                    found.push(format!("line {at}: fn {name} takes a path"));
                }
                signature = None;
            }
        }
        for token in PATH_LOOKUPS {
            if finds(line, token) {
                found.push(format!("line {at}: path lookup `{token}`"));
            }
        }
        if current != Some("open_no_follow") {
            for token in OPENS {
                if finds(line, token) && !line.contains("fn open(") {
                    found.push(format!("line {at}: `{token}` outside open_no_follow"));
                }
            }
        }
        if line.contains("shown.") {
            found.push(format!("line {at}: the name kept for errors is used"));
        }
        for (start, _) in line.match_indices("identity::") {
            let helper: String =
                line[start + "identity::".len()..].chars().take_while(|c| is_ident(*c)).collect();
            if !HANDLE_KEYED.contains(&helper.as_str()) {
                found.push(format!("line {at}: identity::{helper} is not handle-keyed"));
            }
        }
    }
    found
}

#[test]
fn the_held_file_looks_no_path_up_after_its_open() {
    let found = violations(HELD);
    assert!(found.is_empty(), "src/inventory/held.rs looks a path up:\n{}", found.join("\n"));
}

#[test]
fn the_guard_catches_each_kind_of_path_lookup() {
    let source = r"
fn open(path: &Path) -> Self { Self::open_no_follow(path) }
fn volume(&self, path: &Path) -> VolumeIdentity {
    let meta = std::fs::symlink_metadata(&self.shown).unwrap();
    let stat = rustix::fs::statfs(path).unwrap();
    let probed = identity::probe_volume(path, &meta).unwrap();
    let again = fs::File::open(path).unwrap();
    let _ = self.shown.exists();
    fs_volume_windows::volume(path).unwrap()
}
";
    let found = violations(source).join("\n");
    for expected in [
        "fn volume takes a path",
        "`symlink_metadata`",
        "`statfs(`",
        "identity::probe_volume is not handle-keyed",
        "`File::open` outside open_no_follow",
        "the name kept for errors is used",
        "`fs_volume_windows::volume(`",
    ] {
        assert!(found.contains(expected), "missed {expected}:\n{found}");
    }
    let clean = "fn fingerprint(&self) { rustix::fs::fstatfs(&self.handle); \
                 identity::held_file_id(&self.handle); }";
    assert!(violations(clean).is_empty(), "{:?}", violations(clean));
}
