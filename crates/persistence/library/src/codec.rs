// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Row and JSON codecs, and the Undo-safe stored-document merge.

#[allow(clippy::wildcard_imports)]
use super::*;

pub fn now() -> Result<String> {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))
}

pub fn parse_uuid(text: &str) -> Result<Uuid> {
    Uuid::parse_str(text).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt identity {text}: {error}"))
    })
}

pub fn json_ids(ids: &BTreeSet<Uuid>) -> Result<String> {
    to_json(&ids.iter().map(ToString::to_string).collect::<Vec<_>>())
}

pub fn revision(value: i64) -> Result<Revision> {
    Revision::try_from(value)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt revision {value}")))
}

pub fn db_revision(value: Revision) -> Result<i64> {
    i64::try_from(value).map_err(|_| LibraryError::InvalidInput("revision out of range".into()))
}

pub fn db_size(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| LibraryError::InvalidInput("file size out of range".into()))
}

pub fn to_json<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    serde_json::to_string(value)
        .map_err(|error| LibraryError::PersistenceFailure(format!("encode catalog value: {error}")))
}

/// The one deep merge every Undo-able settings write goes through (063
/// FR-029): `next` is what this build writes, and every key of `old`, the
/// stored value, that `next` lacks is kept, at every depth, so a newer
/// build's fields survive this build's writes. An array element is matched
/// by its stable key ([`ELEMENT_KEYS`], e.g. a choice's `role`), never by
/// position; an element without one is an atomic value, written as it is.
/// A value of another type is replaced whole.
/// shortcut: a key this build leaves out when unset (`skip_serializing_if`)
/// keeps its stored value; write it as `null` before relying on that.
pub fn keep_unknown(old: &serde_json::Value, next: &mut serde_json::Value) {
    use serde_json::Value;
    match (old, next) {
        (Value::Object(old), Value::Object(next)) => {
            for (key, value) in old {
                match next.get_mut(key) {
                    Some(written) => keep_unknown(value, written),
                    None => {
                        next.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (Value::Array(old), Value::Array(next)) => {
            // The n-th element with a key meets the n-th stored one with it.
            let mut used = vec![false; old.len()];
            for written in next {
                let Some(key) = element_key(written) else { continue };
                let stored = old
                    .iter()
                    .enumerate()
                    .find(|(at, stored)| !used[*at] && element_key(stored) == Some(key));
                if let Some((at, stored)) = stored {
                    used[at] = true;
                    keep_unknown(stored, written);
                }
            }
        }
        _ => {}
    }
}

/// The fields that identify an array element across writes.
pub const ELEMENT_KEYS: &[&str] = &["role"];

/// An array element's stable key: its first [`ELEMENT_KEYS`] field.
pub fn element_key(
    element: &serde_json::Value,
) -> Option<(&'static str, &serde_json::Value)> {
    let element = element.as_object()?;
    ELEMENT_KEYS.iter().find_map(|&name| element.get(name).map(|value| (name, value)))
}

/// The one writer of every stored JSON document (063 FR-029): `value`
/// patched over `stored`, the raw recorded text ([`patch_text`]), after the
/// [`keep_unknown`] merge, so every key and value the edit leaves alone keeps
/// its stored bytes. `retired` top-level keys are dropped. A `stored` that
/// isn't JSON, or none, is replaced with `value`.
///
/// # Errors
/// `PersistenceFailure` when `value` cannot be encoded.
pub fn patch_stored<T: Serialize + ?Sized>(
    stored: Option<&str>,
    value: &T,
    retired: &[&str],
) -> Result<String> {
    let mut next = serde_json::to_value(value).map_err(|error| {
        LibraryError::PersistenceFailure(format!("encode catalog value: {error}"))
    })?;
    let Some((text, Ok(mut old))) =
        stored.map(|text| (text, serde_json::from_str::<serde_json::Value>(text)))
    else {
        return to_json(&next);
    };
    if let serde_json::Value::Object(old) = &mut old {
        for key in retired {
            old.remove(*key);
        }
    }
    keep_unknown(&old, &mut next);
    Ok(patch_text(text, &next))
}

pub fn from_json<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt catalog record: {error}"))
    })
}

pub fn to_text<T: Serialize>(value: &T) -> Result<String> {
    match serde_json::to_value(value).map_err(|error| {
        LibraryError::PersistenceFailure(format!("encode catalog value: {error}"))
    })? {
        serde_json::Value::String(text) => Ok(text),
        other => Ok(other.to_string()),
    }
}

pub fn from_text<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).map_err(|error| {
        LibraryError::PersistenceFailure(format!("corrupt catalog value {text}: {error}"))
    })
}
