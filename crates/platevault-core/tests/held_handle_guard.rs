// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `src/inventory/held.rs` reads every fact about an entry through the one
//! no-follow handle it opened (astro_plan-pu85p, spec 066 T066-06). This
//! guard is an allowlist; it fails the build when that file reaches anything
//! outside it:
//!
//! - a `use` other than the listed ones;
//! - a qualified path (`std::fs`, `rustix`, `libc`, `windows_sys`, an
//!   identity helper, …) other than the listed ones, so a path, dirfd-plus-
//!   name or mount lookup cannot be added without changing this list;
//! - an open, or an open-only name, outside `open_no_follow`;
//! - a function other than an opener that takes a path or a path string;
//! - the entry's name (the opener's `path` or `name`, the stored `shown`)
//!   used for anything but the one open, keeping it, and building an error.

const HELD: &str = include_str!("../src/inventory/held.rs");

/// The `use` statements held.rs may have.
const USES: &[&str] = &[
    "use std::fs::{self, Metadata};",
    "use std::path::{Path, PathBuf};",
    "use super::{fingerprint as fingerprint_of, identity, nanos_since_epoch};",
    "use crate::{LibraryError, ObservationFingerprint, VolumeIdentity};",
    "use std::os::unix::fs::MetadataExt;",
    "use rustix::fs::{open, Mode, OFlags};",
    "use std::os::windows::fs::OpenOptionsExt;",
];

/// The qualified paths held.rs may name anywhere. None of them looks a path
/// up: each reads a handle, reads what a handle reported, or builds an
/// error or a type.
const PATHS: &[&str] = &[
    "LibraryError::from_io",
    "LibraryError::InvalidInput",
    "LibraryError::SourceUnavailable",
    "identity::held_volume",
    "identity::held_mac_volume",
    "identity::windows_identity",
    "identity::held_file_id",
    "identity::file_id_error",
    "identity::scoped",
    "identity::unqualified",
    "rustix::fs::fstatfs",
    "fs_volume_windows::handle_volume",
    "fs_pathsafe::is_link_or_junction_metadata",
    "std::io::Read::read",
    "std::io::Result",
    "std::io::ErrorKind::Unsupported",
    "fs::File",
    "u64::from",
];

/// The qualified paths only `open_no_follow` may name: the one open.
const OPEN_PATHS: &[&str] = &[
    "fs::File::from",
    "fs::OpenOptions::new",
    "Mode::empty",
    "OFlags::RDONLY",
    "OFlags::NOFOLLOW",
    "OFlags::CLOEXEC",
    "OFlags::NONBLOCK",
];

/// The functions that may take a path: the one open, and the adoption of a
/// handle another holder opened (which only keeps the name for errors).
const OPENERS: &[&str] = &["open", "adopt", "open_no_follow"];

/// Parameter types that carry a path or a path string.
const PATH_TYPES: &[&str] =
    &["Path", "PathBuf", "OsStr", "OsString", "CStr", "CString", "str", "String", "u8"];

/// The calls that may take the entry's name, by the function they are in:
/// building an error anywhere, the one open in the openers. `identity::held_volume`
/// takes the name only for the `test-volumes` fake, which picks a test's volume
/// override by it; it never looks the name up (the real read uses the handle's
/// device and `fstatfs` magic).
const ERROR_BUILDERS: &[&str] = &[
    "identity::held_volume",
    "LibraryError::from_io",
    "identity::unqualified",
    "identity::scoped",
    "identity::file_id_error",
];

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

/// Every maximal `a::b::…` path in `line`, with where it starts.
fn qualified_paths(line: &str) -> Vec<(usize, String)> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (start, c) = chars[i];
        let after_ident = i > 0 && (is_ident(chars[i - 1].1) || chars[i - 1].1 == ':');
        if !is_ident(c) || after_ident {
            i += 1;
            continue;
        }
        let mut end = i;
        let mut segments = 0;
        loop {
            while end < chars.len() && is_ident(chars[end].1) {
                end += 1;
            }
            segments += 1;
            let more = end + 2 < chars.len()
                && chars[end].1 == ':'
                && chars[end + 1].1 == ':'
                && is_ident(chars[end + 2].1);
            if !more {
                break;
            }
            end += 2;
        }
        if segments > 1 {
            let stop = chars.get(end).map_or(line.len(), |(at, _)| *at);
            found.push((start, line[start..stop].to_owned()));
        }
        i = end.max(i + 1);
    }
    found
}

/// The parameter list of the signature `text`: what its first parentheses
/// hold.
fn params_of(text: &str) -> &str {
    let Some(open) = text.find('(') else { return "" };
    let mut depth = 0_usize;
    for (index, c) in text[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return &text[open + 1..open + index];
                }
            }
            _ => {}
        }
    }
    &text[open + 1..]
}

/// The callee of the innermost call whose parentheses hold `code[at]`, or
/// `None` when it is in no call.
fn enclosing_callee(code: &str, at: usize) -> Option<String> {
    let mut depth = 0_usize;
    for (index, c) in code[..at].char_indices().rev() {
        match c {
            ')' | ']' => depth += 1,
            '(' | '[' if depth > 0 => depth -= 1,
            '(' => {
                let callee: String = code[..index]
                    .chars()
                    .rev()
                    .take_while(|c| is_ident(*c) || *c == ':' || *c == '.')
                    .collect();
                return Some(callee.chars().rev().collect::<String>().replace("Self::", ""));
            }
            '{' | '}' | ';' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Whether `code[at..]`, after `len` bytes, ends an argument (`,` or `)`).
fn ends_argument(code: &str, at: usize, len: usize) -> bool {
    matches!(code[at + len..].trim_start().chars().next(), Some(',' | ')'))
}

/// Every word `word` in `code`, with no identifier character on either side.
fn words<'a>(code: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    code.match_indices(word).map(|(at, _)| at).filter(move |at| {
        let before = code[..*at].chars().next_back().is_some_and(is_ident);
        let after = code[at + word.len()..].chars().next().is_some_and(is_ident);
        !before && !after
    })
}

/// Why the name occurrence at `at` (the word `word` in `function`) is not
/// one of the allowed uses, if it is not.
fn misused_name(code: &str, at: usize, word: &str, function: Option<&str>) -> Option<String> {
    let rest = &code[at + word.len()..];
    let stored = |from: &str| rest.starts_with(".to_path_buf()") && code[..at].ends_with(from);
    if word == "shown" {
        if rest.starts_with(": PathBuf,") && function.is_none() {
            return None;
        }
        if rest.starts_with(": path.to_path_buf()") && function == Some("open")
            || rest.starts_with(": name.to_path_buf()") && function == Some("adopt")
        {
            return None;
        }
        if !code[..at].ends_with("&self.") || !ends_argument(code, at, word.len()) {
            return Some("the name kept for errors is used outside an error".into());
        }
    } else {
        if rest.starts_with(": &Path") {
            return None;
        }
        if stored("shown: ") {
            return None;
        }
        if !ends_argument(code, at, word.len()) {
            return Some(format!("`{word}` is used, not passed"));
        }
    }
    let callee = enclosing_callee(code, at).unwrap_or_default();
    let opens: &[&str] = match function {
        Some("open") => &["open_no_follow"],
        Some("open_no_follow") => &["open", ".open"],
        _ => &[],
    };
    if ERROR_BUILDERS.contains(&callee.as_str()) || opens.contains(&callee.as_str()) {
        None
    } else {
        Some(format!("the entry's name `{word}` is passed to `{callee}`"))
    }
}

/// Every way `source` (a held.rs) reaches beyond its handle.
fn violations(source: &str) -> Vec<String> {
    let code = code_of(source);
    let mut found = Vec::new();
    let mut current: Option<&str> = None;
    let mut fn_at: Vec<(usize, Option<&str>)> = Vec::new();
    let mut signature: Option<(String, String)> = None;
    let mut offset = 0;
    for (index, line) in code.lines().enumerate() {
        let at = index + 1;
        let trimmed = line.trim();
        if let Some(name) = declared_fn(line) {
            current = Some(name);
            signature = Some((name.to_owned(), String::new()));
        }
        if trimmed == "}" && !line.starts_with(' ') {
            current = None;
        }
        fn_at.push((offset, current));
        offset += line.len() + 1;
        if let Some((name, text)) = signature.as_mut() {
            text.push_str(line);
            if line.contains('{') || line.contains(';') {
                let params = params_of(text);
                let takes = PATH_TYPES.iter().find(|kind| words(params, kind).next().is_some());
                if let Some(kind) = takes.filter(|_| !OPENERS.contains(&name.as_str())) {
                    found.push(format!("line {at}: fn {name} takes a `{kind}`"));
                }
                signature = None;
            }
        }
        line_violations(at, line, current, &mut found);
    }
    name_violations(&code, &fn_at, &mut found);
    found
}

/// What `line` (number `at`, in `current`) reaches: a use, a qualified path
/// or an open outside the allowlist.
fn line_violations(at: usize, line: &str, current: Option<&str>, found: &mut Vec<String>) {
    let trimmed = line.trim();
    if trimmed.starts_with("#[") {
        return;
    }
    if trimmed.starts_with("use ") || trimmed.starts_with("pub use ") {
        if !USES.contains(&trimmed) {
            found.push(format!("line {at}: `{trimmed}` is not an allowed use"));
        }
        return;
    }
    for (_, path) in qualified_paths(line) {
        let open_only = OPEN_PATHS.contains(&path.as_str());
        if open_only && current != Some("open_no_follow") {
            found.push(format!("line {at}: `{path}` outside open_no_follow"));
        } else if !open_only && !PATHS.contains(&path.as_str()) {
            found.push(format!("line {at}: `{path}` is not allowed"));
        }
    }
    if current != Some("open_no_follow") {
        let opens = words(line, "open").filter(|start| line[start + 4..].starts_with('('));
        for start in opens {
            let declares = line[..start].trim_end().ends_with("fn");
            let named = line[..start].ends_with("open_no_follow") || line[..start].ends_with("::");
            if !declares && !named {
                found.push(format!("line {at}: an open outside open_no_follow"));
            }
        }
    }
}

/// Each use of the entry's name in `code` that is not one of the allowed
/// ones; `fn_at` gives the function each line offset is in.
fn name_violations(code: &str, fn_at: &[(usize, Option<&str>)], found: &mut Vec<String>) {
    let function_at = |at: usize| {
        fn_at.iter().rev().find(|(start, _)| *start <= at).and_then(|(_, function)| *function)
    };
    for word in ["shown", "path", "name"] {
        for at in words(code, word) {
            let function = function_at(at);
            let param = word != "shown";
            if param && !matches!(function, Some("open" | "adopt" | "open_no_follow")) {
                continue;
            }
            if let Some(why) = misused_name(code, at, word, function) {
                let line = code[..at].matches('\n').count() + 1;
                found.push(format!("line {line}: {why}"));
            }
        }
    }
}

#[test]
fn the_held_file_looks_no_path_up_after_its_open() {
    let found = violations(HELD);
    assert!(
        found.is_empty(),
        "src/inventory/held.rs reaches past its handle:\n{}",
        found.join("\n")
    );
}

/// held.rs with `line` added at the start of `check_readable`.
fn mutated(line: &str) -> String {
    let anchor = "pub fn check_readable(&self) -> Result<(), LibraryError> {";
    assert_eq!(HELD.matches(anchor).count(), 1, "the mutation anchor moved");
    HELD.replacen(anchor, &format!("{anchor}\n        {line}"), 1)
}

#[test]
fn the_guard_fails_on_each_lookup_a_reviewer_added() {
    for mutant in [
        // r5 review: a no-follow stat by the stored name, from the cwd.
        "let _ = rustix::fs::statat(rustix::fs::CWD, &self.shown, \
         rustix::fs::AtFlags::SYMLINK_NOFOLLOW);",
        // r5 review: the entry opened again by its name.
        "let _ = fs::read(&self.shown);",
        // The volume read from a mount path, with no name involved.
        "let _ = rustix::fs::statfs(\"/Volumes/Captures\");",
        // The name copied out, then looked up through an imported helper.
        "let copy = self.shown.clone(); let _ = libc::access(copy.as_ptr(), 0);",
        // A dirfd plus a name.
        "let _ = rustix::fs::openat(&self.handle, \"x\", OFlags::RDONLY, Mode::empty());",
        // Windows: the volume asked about by a path string.
        "let _ = windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(std::ptr::null());",
        // r8: smbutil asked about the mount by its name.
        "let _ = std::process::Command::new(\"/usr/bin/smbutil\").arg(\"/Volumes/x\");",
    ] {
        let found = violations(&mutated(mutant));
        assert!(!found.is_empty(), "the guard passed `{mutant}`");
    }
    let aliased = HELD.replacen(
        "use std::fs::{self, Metadata};",
        "use std::fs::{self, Metadata, read as slurp};",
        1,
    );
    assert!(!violations(&aliased).is_empty(), "an imported alias passed");
}

#[test]
fn the_guard_reports_each_kind_of_reach() {
    let source = r"
use std::fs::metadata;
fn open(path: &Path) -> Self { Self::open_no_follow(path) }
fn volume(&self, path: &Path) -> VolumeIdentity {
    let stat = rustix::fs::statfs(path).unwrap();
    let again = fs::OpenOptions::new().open(path).unwrap();
    identity::probe_volume(&self.shown).unwrap()
}
fn label(&self, text: &str) {}
";
    let found = violations(source).join("\n");
    for expected in [
        "`use std::fs::metadata;` is not an allowed use",
        "fn volume takes a `Path`",
        "fn label takes a `str`",
        "`rustix::fs::statfs` is not allowed",
        "`fs::OpenOptions::new` outside open_no_follow",
        "`identity::probe_volume` is not allowed",
        "the entry's name `shown` is passed to `identity::probe_volume`",
    ] {
        assert!(found.contains(expected), "missed {expected}:\n{found}");
    }
    let clean = "fn fingerprint(&self) { rustix::fs::fstatfs(&self.handle); \
                 identity::held_file_id(&self.handle); }";
    assert!(violations(clean).is_empty(), "{:?}", violations(clean));
}
