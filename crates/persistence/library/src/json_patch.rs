// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The pass-through rule for every stored JSON document (063 FR-029): an
//! edit is a patch over the raw stored text. Every value the edit leaves
//! equal keeps its stored bytes (a newer build's keys, its number spelling,
//! its whitespace); only the values that change, and the keys added or
//! dropped, are written anew.

use serde_json::Value;

/// `next` written over `stored`, the raw text as recorded. A value of
/// `next` equal to the one stored at the same place keeps the stored bytes;
/// an object key `next` lacks is dropped; an array element is matched to a
/// stored one by its stable key ([`crate::ELEMENT_KEYS`]), or else by its
/// position. A `stored` that is not JSON is replaced with `next`.
///
/// Callers merge first ([`crate::keep_unknown`]), so `next` already holds
/// every stored key the edit does not drop.
#[must_use]
pub fn patch_text(stored: &str, next: &Value) -> String {
    let Ok(old) = serde_json::from_str::<Value>(stored) else {
        return next.to_string();
    };
    let bytes = stored.as_bytes();
    let start = skip_ws(bytes, 0);
    let end = value_end(bytes, start);
    let mut out = String::with_capacity(stored.len());
    out.push_str(&stored[..start]);
    patch_value(stored, start, end, &old, next, &mut out);
    out.push_str(&stored[end..]);
    out
}

// Write `next` over the stored value `text[start..end]`, which parses as `old`.
fn patch_value(text: &str, start: usize, end: usize, old: &Value, next: &Value, out: &mut String) {
    if same(old, next) {
        out.push_str(&text[start..end]);
        return;
    }
    match (old, next) {
        (Value::Object(old), Value::Object(next)) => {
            let entries = object_entries(text, start, end);
            // A key held twice reads as its last value; no span is patched then.
            let mut keys: Vec<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
            keys.sort_unstable();
            if keys.windows(2).any(|pair| pair[0] == pair[1]) {
                out.push_str(&Value::Object(next.clone()).to_string());
                return;
            }
            // `keep` holds the stored entries the edit keeps, in stored order.
            let keep: Vec<&Entry> = entries.iter().filter(|e| next.contains_key(&e.key)).collect();
            let added: Vec<(&String, &Value)> = next
                .iter()
                .filter(|(key, _)| !entries.iter().any(|entry| &entry.key == *key))
                .collect();
            let close = end - 1;
            let Some(first) = entries.first() else {
                out.push('{');
                push_added(&added, ",", out);
                out.push('}');
                return;
            };
            let separator =
                entries.get(1).map_or(",", |second| &text[first.value_end..second.key_start]);
            let last = entries.last().map_or(first.value_end, |entry| entry.value_end);
            out.push_str(&text[start..first.key_start]);
            for (at, entry) in keep.iter().enumerate() {
                if at > 0 {
                    out.push_str(separator_after(text, &entries, keep[at - 1], separator));
                }
                out.push_str(&text[entry.key_start..entry.value_start]);
                let stored = old.get(&entry.key).unwrap_or(&Value::Null);
                let written = &next[&entry.key];
                patch_value(text, entry.value_start, entry.value_end, stored, written, out);
            }
            if !keep.is_empty() && !added.is_empty() {
                out.push_str(separator);
            }
            push_added(&added, separator, out);
            out.push_str(&text[last..close]);
            out.push('}');
        }
        (Value::Array(old), Value::Array(next)) => {
            let spans = array_elements(text, start, end);
            let Some(&(first, _)) = spans.first() else {
                out.push_str(&Value::Array(next.clone()).to_string());
                return;
            };
            let separator = spans.get(1).map_or(",", |&(second, _)| &text[spans[0].1..second]);
            let last = spans[spans.len() - 1].1;
            let mut used = vec![false; old.len()];
            out.push_str(&text[start..first]);
            for (at, written) in next.iter().enumerate() {
                if at > 0 {
                    let sep = spans
                        .get(at)
                        .map_or(separator, |&(element, _)| &text[spans[at - 1].1..element]);
                    out.push_str(sep);
                }
                match stored_element(old, &used, at, written) {
                    Some(from) => {
                        used[from] = true;
                        let (s, e) = spans[from];
                        patch_value(text, s, e, &old[from], written, out);
                    }
                    None => out.push_str(&written.to_string()),
                }
            }
            if next.is_empty() {
                out.truncate(out.len() - (first - start));
                out.push_str("[]");
                return;
            }
            out.push_str(&text[last..end - 1]);
            out.push(']');
        }
        _ => out.push_str(&next.to_string()),
    }
}

// Equal as JSON values, a number by its value: a stored `2` is the `2.0` a
// float field writes back.
fn same(old: &Value, next: &Value) -> bool {
    match (old, next) {
        (Value::Number(a), Value::Number(b)) if a.is_f64() || b.is_f64() => {
            a.as_f64() == b.as_f64()
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| same(a, b)))
        }
        _ => old == next,
    }
}

// The stored element `written` is patched over: the n-th stored element with
// its key for a keyed one, the element at its own position otherwise.
fn stored_element(old: &[Value], used: &[bool], at: usize, written: &Value) -> Option<usize> {
    match crate::element_key(written) {
        Some(key) => {
            (0..old.len()).find(|&from| !used[from] && crate::element_key(&old[from]) == Some(key))
        }
        None => {
            (at < old.len() && !used[at] && crate::element_key(&old[at]).is_none()).then_some(at)
        }
    }
}

// The text between `entry` and the stored entry after it, or `fallback`.
fn separator_after<'t>(
    text: &'t str,
    entries: &[Entry],
    entry: &Entry,
    fallback: &'t str,
) -> &'t str {
    entries
        .iter()
        .position(|e| std::ptr::eq(e, entry))
        .and_then(|at| entries.get(at + 1))
        .map_or(fallback, |after| &text[entry.value_end..after.key_start])
}

fn push_added(added: &[(&String, &Value)], separator: &str, out: &mut String) {
    for (at, (key, value)) in added.iter().enumerate() {
        if at > 0 {
            out.push_str(separator);
        }
        out.push_str(&Value::String((*key).clone()).to_string());
        out.push(':');
        out.push_str(&value.to_string());
    }
}

struct Entry {
    key: String,
    key_start: usize,
    value_start: usize,
    value_end: usize,
}

// The entries of the valid JSON object `text[start..end]`.
fn object_entries(text: &str, start: usize, end: usize) -> Vec<Entry> {
    let bytes = text.as_bytes();
    let mut entries = Vec::new();
    let mut at = skip_ws(bytes, start + 1);
    while at < end - 1 {
        let key_start = at;
        let key_end = value_end(bytes, key_start);
        let key = serde_json::from_str(&text[key_start..key_end]).unwrap_or_default();
        at = skip_ws(bytes, key_end);
        at = skip_ws(bytes, at + 1); // the ':'
        let value_start = at;
        let stop = value_end(bytes, value_start);
        entries.push(Entry { key, key_start, value_start, value_end: stop });
        at = skip_ws(bytes, stop);
        if bytes.get(at) == Some(&b',') {
            at = skip_ws(bytes, at + 1);
        }
    }
    entries
}

// The element spans of the valid JSON array `text[start..end]`.
fn array_elements(text: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut at = skip_ws(bytes, start + 1);
    while at < end - 1 {
        let element_end = value_end(bytes, at);
        spans.push((at, element_end));
        at = skip_ws(bytes, element_end);
        if bytes.get(at) == Some(&b',') {
            at = skip_ws(bytes, at + 1);
        }
    }
    spans
}

fn skip_ws(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r')) {
        at += 1;
    }
    at
}

// The end of the valid JSON value starting at `at`.
fn value_end(bytes: &[u8], mut at: usize) -> usize {
    match bytes.get(at) {
        Some(b'"') => string_end(bytes, at),
        Some(b'{' | b'[') => {
            let mut depth = 0usize;
            while at < bytes.len() {
                match bytes[at] {
                    b'"' => {
                        at = string_end(bytes, at);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return at + 1;
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
            at
        }
        _ => {
            while bytes
                .get(at)
                .is_some_and(|b| !matches!(b, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r'))
            {
                at += 1;
            }
            at
        }
    }
}

// The end of the JSON string starting at the quote `at`.
fn string_end(bytes: &[u8], mut at: usize) -> usize {
    at += 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    at
}
