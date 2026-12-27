// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The F4 Project folder layout (spec 069 PREP-FR-06/16/19, D-W98 to D-W100,
//! D-W108, D-W114): pure paths, no filesystem access.
//!
//! The Project folder is `<Processing location>/<Project>/` with `View/`,
//! `Processing/<Tool>/` and `Output/`. Apply builds `View (building)/` beside
//! `View/` and keeps the replaced View as `View (previous)/` until it is
//! empty; the next Apply moves the files the user kept there to
//! `View (kept)/` at their paths from inside the View (D-W110). Folder
//! tokens keep only what WBPP reads in a keyword value, and
//! every generated folder and entry name fits one path component of the
//! platform, shortened with a deterministic suffix when it would not.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::{EntryInput, EntryName, GroupKeywords, GroupName, LibraryError};

/// The inputs Apply places.
pub const VIEW_FOLDER: &str = "View";
/// The View Apply is building, beside `View/`.
pub const VIEW_BUILDING_FOLDER: &str = "View (building)";
/// The View an Apply replaced, until everything it holds is retired.
pub const VIEW_PREVIOUS_FOLDER: &str = "View (previous)";
/// The files the user kept from a replaced View (D-W110), each at its path
/// from inside the View.
pub const VIEW_KEPT_FOLDER: &str = "View (kept)";
/// Each tool's working and output folder, `Processing/<Tool>/`.
pub const PROCESSING_FOLDER: &str = "Processing";
/// The Project's Results; tools never write here.
pub const OUTPUT_FOLDER: &str = "Output";

/// The longest name of one path component: 255 bytes on Linux and macOS,
/// 255 UTF-16 units on Windows.
pub const COMPONENT_LIMIT: usize = 255;

/// The length of `name` as the platform measures one path component.
#[must_use]
pub fn component_len(name: &str) -> usize {
    if cfg!(windows) {
        name.encode_utf16().count()
    } else {
        name.len()
    }
}

/// The `number`-th name a kept file tries in `View (kept)/` (D-W110): its
/// own name first, then `-2`, `-3` … before its extension, so
/// `notes.txt` becomes `notes-2.txt`.
#[must_use]
pub fn kept_name(name: &OsStr, number: u32) -> OsString {
    if number <= 1 {
        return name.to_owned();
    }
    let path = Path::new(name);
    let mut numbered = path.file_stem().unwrap_or(name).to_owned();
    numbered.push(format!("-{number}"));
    if let Some(extension) = path.extension() {
        numbered.push(".");
        numbered.push(extension);
    }
    numbered
}

/// `<parent>/<Project>/`, the Project folder Apply, Copy to Output and Wrap
/// up work in.
///
/// # Errors
/// `InvalidInput` for a relative `parent` ([`require_absolute_processing_location`])
/// or a Project name [`segment`] refuses.
pub fn project_folder(parent: &Path, project: &str) -> Result<PathBuf, LibraryError> {
    require_absolute_processing_location(parent)?;
    Ok(parent.join(segment("Project", project)?))
}

/// A processing location the Project folder can be made in: an absolute
/// path, since there is no assumed root to resolve a relative one against.
///
/// # Errors
/// `InvalidInput` naming the processing location when it is relative.
pub fn require_absolute_processing_location(parent: &Path) -> Result<(), LibraryError> {
    if parent.is_absolute() {
        Ok(())
    } else {
        Err(LibraryError::InvalidInput(format!(
            "the processing location {} is not an absolute path",
            parent.display()
        )))
    }
}

/// A group name's folder token (decision record §2 and §8): spaces become
/// hyphens, and only what WBPP accepts in a keyword value stays: ASCII
/// letters and digits and `- ( ) .`, with accents dropped from their
/// letters. An underscore would end the WBPP value and Windows refuses `:`,
/// so both become hyphens. Runs of hyphens collapse, and leading or trailing
/// hyphens and dots go. A token too long for one path component keeps its
/// start and ends with a suffix taken from the name's digest.
///
/// # Errors
/// `InvalidInput` when nothing usable remains or the token is a Windows
/// device name.
pub fn folder_token(name: &GroupName) -> Result<String, LibraryError> {
    token("group", name.as_str(), COMPONENT_LIMIT)
}

/// What two group names of one Project are compared by: the name itself and
/// the folder it becomes.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type))]
pub struct GroupNameKeys {
    /// [`GroupName::key`], the key the Library refuses a duplicate name by.
    pub name_key: String,
    /// The lowercased [`folder_token`], the key two folders on a
    /// case-insensitive volume clash by.
    pub folder_key: String,
}

/// The keys a candidate group name is compared by, so a client offering a
/// default name asks the Library instead of porting the rule (PRJ-FR-27).
///
/// # Errors
/// `InvalidInput` for a blank name or a control character (as
/// [`GroupName::new`]), and as [`folder_token`] when no folder name remains,
/// the name is a Windows device name, or it is too long for one component.
pub fn group_name_keys(candidate: &str) -> Result<GroupNameKeys, LibraryError> {
    let name = GroupName::new(candidate)?;
    Ok(GroupNameKeys { name_key: name.key(), folder_key: name_key(&folder_token(&name)?) })
}

/// A group's folder, `GROUP_<token>` or, for a mosaic panel, `PANEL_<token>`
/// with the Project's keyword names (PREP-FR-16). The View has group folders
/// only when the Project has several groups.
///
/// # Errors
/// As [`folder_token`].
pub fn group_folder(
    keywords: &GroupKeywords,
    name: &GroupName,
    panel: bool,
) -> Result<String, LibraryError> {
    let keyword = if panel { keywords.panel() } else { keywords.group() };
    let prefix = format!("{}_", keyword.as_str());
    let token = token("group", name.as_str(), COMPONENT_LIMIT - component_len(&prefix))?;
    Ok(prefix + &token)
}

/// The WBPP-safe token of `raw` within `limit`, named `label` in errors.
pub(crate) fn token(label: &str, raw: &str, limit: usize) -> Result<String, LibraryError> {
    let cleaned = safe_filename::step1_normalize_and_strip(raw);
    let mut token = String::with_capacity(cleaned.len());
    for c in cleaned.nfkd() {
        let mapped = match c {
            c if c.is_ascii_alphanumeric() || matches!(c, '(' | ')' | '.') => c,
            c if c.is_whitespace() || matches!(c, '-' | '_' | ':') => '-',
            _ => continue,
        };
        if !(mapped == '-' && token.ends_with('-')) {
            token.push(mapped);
        }
    }
    let token = token.trim_matches(|c| c == '-' || c == '.');
    if token.is_empty() {
        return Err(LibraryError::InvalidInput(format!(
            "the {label} name '{raw}' leaves no folder name"
        )));
    }
    safe_filename::step4_reserved_name_check(token).map_err(|error| {
        LibraryError::InvalidInput(format!("the {label} name '{raw}' is no folder name: {error}"))
    })?;
    Ok(capped(token, limit, &digest_suffix(raw)))
}

/// [`token`] that always ends with the suffix from `raw`'s digest: the
/// deterministic name of a value whose plain token another value took.
///
/// # Errors
/// As [`token`].
pub(crate) fn token_suffixed(label: &str, raw: &str, limit: usize) -> Result<String, LibraryError> {
    let suffix = digest_suffix(raw);
    let plain = token(label, raw, limit)?;
    let room = limit.saturating_sub(component_len(&suffix));
    Ok(capped(&plain, room, "") + &suffix)
}

/// `-` and the first eight hex digits of `text`'s SHA-256.
fn digest_suffix(text: &str) -> String {
    format!("-{}", &hex::encode(Sha256::digest(text.as_bytes()))[..8])
}

/// `name` as one path component: itself when it fits, else its start with
/// the suffix of its digest.
pub(crate) fn fitted(name: &str) -> String {
    capped(name, COMPONENT_LIMIT, &digest_suffix(name))
}

/// `name` when it fits `limit`, else its start, without a trailing hyphen
/// or dot, followed by `suffix`. Cuts fall on character boundaries.
fn capped(name: &str, limit: usize, suffix: &str) -> String {
    if component_len(name) <= limit {
        return name.to_owned();
    }
    let room = limit.saturating_sub(component_len(suffix));
    let (mut used, mut end) = (0, 0);
    for (at, c) in name.char_indices() {
        let width = if cfg!(windows) { c.len_utf16() } else { c.len_utf8() };
        if used + width > room {
            break;
        }
        used += width;
        end = at + c.len_utf8();
    }
    format!("{}{suffix}", name[..end].trim_end_matches(['-', '.']))
}

/// One input's entry name for life (PREP-FR-19, D-W114): the source's own
/// name while no other input of the Project holds it, compared without case
/// as the case-insensitive volumes do, else `<stem>-<id>.<ext>` with the
/// first 8 hex digits of the input's id, extended one digit at a time while
/// that is taken too. A name too long for one path component keeps its
/// extension, shortens its stem and always takes the id suffix.
///
/// # Errors
/// `InvalidInput` when the name is no entry name on every platform
/// ([`EntryName::new`]), as a source named after a Windows device such as
/// `CON.fits` is (STO-IMP-AC-08).
pub fn entry_name(
    input: EntryInput,
    source: &str,
    taken: impl Fn(&str) -> bool,
) -> Result<EntryName, LibraryError> {
    EntryName::new(input, &entry_basename(source, input.id(), taken))
}

/// The basename [`entry_name`] picks, before it is validated.
fn entry_basename(source: &str, id: Uuid, taken: impl Fn(&str) -> bool) -> String {
    let source = source.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let source = if source.is_empty() { "entry" } else { source };
    if component_len(source) <= COMPONENT_LIMIT && !taken(source) {
        return source.to_owned();
    }
    let (stem, extension) = match source.rsplit_once('.') {
        Some((stem, extension))
            if !stem.is_empty() && component_len(extension) + 1 < COMPONENT_LIMIT / 2 =>
        {
            (stem, format!(".{extension}"))
        }
        _ => (source, String::new()),
    };
    let id = id.simple().to_string();
    let mut digits = 8;
    loop {
        let suffix = format!("-{}{extension}", &id[..digits]);
        let name = capped(stem, COMPONENT_LIMIT - component_len(&suffix), "") + &suffix;
        if digits == id.len() || !taken(&name) {
            return name;
        }
        digits += 1;
    }
}

/// The key two names of one folder are compared by: NFC and lowercase, as
/// the case-insensitive volumes of macOS and Windows compare them.
#[must_use]
pub fn name_key(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

/// One folder name from a Project name: exactly one safe path segment.
///
/// # Errors
/// `InvalidInput` naming `label` when nothing usable remains or the text is a
/// traversal, a reserved device name or confusable.
pub fn segment(label: &str, raw: &str) -> Result<String, LibraryError> {
    safe_filename::sanitize_token_value(label, raw).map_err(|error| {
        LibraryError::InvalidInput(format!("the {label} name '{raw}' is no folder name: {error}"))
    })
}

/// The folder below `Processing/` that an application works in (PREP-FR-07):
/// Siril's is `Siril`, every other one is named for its profile.
// shortcut: a profile name that is no folder name falls back to
// `Application`; upgrade when profiles are validated as folder names.
#[must_use]
pub fn tool_folder(kind: crate::ProfileKind, profile_name: &str) -> String {
    if kind == crate::ProfileKind::Siril {
        return crate::apply::siril::SIRIL_FOLDER.to_owned();
    }
    segment("application", profile_name).unwrap_or_else(|_| "Application".to_owned())
}

/// Whether `path` is `folder` or lies below it, compared by components.
#[must_use]
pub fn inside(path: &Path, folder: &Path) -> bool {
    path.starts_with(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_name_keys_fold_case_unicode_and_punctuation() {
        let keys = |name: &str| group_name_keys(name).unwrap();
        // NFC and NFD of the same name share both keys.
        assert_eq!(keys("Caf\u{e9} \u{b7} Framing 2"), keys("Cafe\u{301} \u{b7} Framing 2"));
        assert_eq!(keys("Rig A: Framing_2").folder_key, "rig-a-framing-2");
        assert_eq!(keys("RIG A").name_key, "rig a");
        // The folder key drops what WBPP does not accept; the name key keeps it.
        assert_ne!(keys("Rig +").name_key, keys("Rig").name_key);
        assert_eq!(keys("Rig +").folder_key, keys("Rig").folder_key);
    }

    #[test]
    fn a_group_name_without_a_usable_folder_is_refused() {
        for name in ["", "   ", "+++", "CON", "a\u{7}b"] {
            assert!(group_name_keys(name).is_err(), "{name:?}");
        }
        assert!(group_name_keys(&"x".repeat(400)).is_ok(), "a long token is capped, not refused");
    }

    #[test]
    fn a_kept_name_is_numbered_before_its_extension_from_two_on() {
        let named = |name: &str, number| kept_name(OsStr::new(name), number);
        assert_eq!(named("notes.txt", 1), "notes.txt");
        assert_eq!(named("notes.txt", 2), "notes-2.txt");
        assert_eq!(named("notes.txt", 3), "notes-3.txt");
        assert_eq!(named("Light_001.Info.txt", 2), "Light_001.Info-2.txt");
        assert_eq!(named("README", 2), "README-2");
        assert_eq!(named(".DS_Store", 2), ".DS_Store-2");
    }
}
