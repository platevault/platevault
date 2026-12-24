// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Pattern resolver (spec 015 T3.4 + T3.6).
//!
//! `resolve(pattern, metadata, config) -> Result<ResolveResult, ResolveError>`
//!
//! Steps:
//! 1. Validate the pattern (returns `ResolveError` on hard structural failure).
//! 2. For each part:
//!    - Token: look up source_field in metadata, sanitize, apply transform,
//!      fall back on absent/empty, accumulate missing_tokens.
//!    - Separator: emit the literal (separators are not sanitized beyond
//!      what the validator already checked).
//! 3. Assemble the relative path as a forward-slash string.
//! 4. Post-resolution checks:
//!    - Assembled path must not contain `..` segments (traversal guard).
//!    - Every segment must be ≤ 200 UTF-8 bytes.
//!    - Total relative path must be ≤ 200 chars.

use std::collections::HashMap;

use safe_filename::{sanitize_token_value, step4_reserved_name_check, SanitizeError};

use crate::registry::{TokenRegistry, TokenTransform};
use crate::validator::{validate, ValidationWarning};
use crate::V1_REGISTRY;

// ── MetadataBundle ─────────────────────────────────────────────────────────

/// A flat map of source-field name → string value (data-model.md §MetadataBundle).
///
/// Keys correspond to `TokenDefinition.source_field`. Absent keys trigger
/// fallback substitution.
pub type MetadataBundle = HashMap<String, String>;

// ── ResolverConfig ─────────────────────────────────────────────────────────

/// Configuration for the resolver.
#[derive(Clone, Debug, Default)]
pub struct ResolverConfig {
    /// Maximum UTF-8 byte length for a single path segment. Default: 200.
    pub max_segment_bytes: Option<usize>,
    /// Maximum total path character length. Default: 200.
    pub max_path_chars: Option<usize>,
}

impl ResolverConfig {
    #[must_use]
    pub fn max_segment_bytes(&self) -> usize {
        self.max_segment_bytes.unwrap_or(200)
    }

    #[must_use]
    pub fn max_path_chars(&self) -> usize {
        self.max_path_chars.unwrap_or(200)
    }
}

// ── ResolveResult ─────────────────────────────────────────────────────────

/// Successful resolution output (data-model.md §ResolveResult).
#[derive(Clone, Debug)]
pub struct ResolveResult {
    /// Forward-slash relative path; never starts with `/` or a drive letter.
    pub relative_path: String,
    /// Token names that were resolved via fallback (including `"date"` when
    /// the caller supplied the UTC date instead of the local date).
    pub missing_tokens: Vec<String>,
    /// Non-fatal structural warnings forwarded from the validator.
    pub warnings: Vec<ValidationWarning>,
}

// ── ResolveError ──────────────────────────────────────────────────────────

/// Errors that prevent a successful resolution (data-model.md §Errors).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    /// Pattern is empty (data-model.md `pattern.empty`).
    #[error("pattern is empty")]
    Empty,
    /// Pattern references an unregistered token name (data-model.md `token.unknown`).
    #[error("unknown token: {token}")]
    UnknownToken { token: String },
    /// A resolved token value contains `.` or `..`, or the path contains
    /// a `..` segment (data-model.md `path.traversal`).
    #[error("path traversal in segment: {segment}")]
    PathTraversal { segment: String },
    /// A path segment matches a Windows reserved device name
    /// (data-model.md `path.reserved_name`).
    #[error("Windows reserved device name: {segment}")]
    ReservedName { segment: String },
    /// A resolved token value contains Unicode confusables or disallowed chars
    /// (data-model.md `pattern.invalid.unicode`).
    #[error("Unicode confusable in token {token}: {value}")]
    UnicodeConfusable { token: String, value: String },
    /// The resolved path violates length limits
    /// (data-model.md `pattern.invalid`).
    #[error("path length violated: resolved_length={resolved_length}, segment_length_bytes={segment_length_bytes}")]
    PathTooLong { resolved_length: usize, segment_length_bytes: usize },
    /// A literal pattern segment sanitized to nothing, so the pattern names a
    /// path level that cannot be rendered (data-model.md `pattern.invalid`).
    #[error("pattern segment is empty after sanitization: {value}")]
    EmptySegment { value: String },
}

// ── resolve ───────────────────────────────────────────────────────────────

/// Resolve `pattern` against `metadata` using `registry` and `config`.
///
/// Uses [`V1_REGISTRY`] when you pass `registry = &V1_REGISTRY`.
///
/// # Errors
///
/// Returns [`ResolveError`] when the pattern is empty, references an unknown
/// token, produces a traversal path, hits a reserved name, contains Unicode
/// confusables, or violates length limits.
pub fn resolve(
    pattern: &[crate::PatternPart],
    metadata: &MetadataBundle,
    registry: &TokenRegistry,
    config: &ResolverConfig,
) -> Result<ResolveResult, ResolveError> {
    // 1. Structural validation (hard errors only).
    let validation = validate(pattern, registry);
    if !validation.valid {
        // Map the first hard error.
        if let Some(e) = validation.errors.first() {
            return Err(map_validate_error(e));
        }
    }

    let mut parts: Vec<String> = Vec::with_capacity(pattern.len());
    let mut missing_tokens: Vec<String> = Vec::new();

    // 2. Resolve each part.
    for part in pattern {
        match part.kind.as_str() {
            "token" => {
                parts.push(resolve_one_token(
                    &part.value,
                    metadata,
                    registry,
                    &mut missing_tokens,
                )?);
            }
            "separator" => {
                // Separators are already validated; emit as-is.
                parts.push(part.value.clone());
            }
            _ => {}
        }
    }

    // 3. Assemble relative path.
    let relative_path: String = parts.concat();

    // 4. Traversal guard and length caps on the assembled path.
    check_assembled_path(&relative_path, config)?;

    Ok(ResolveResult { relative_path, missing_tokens, warnings: validation.warnings })
}

/// Convenience wrapper that uses [`V1_REGISTRY`] and default config.
///
/// # Errors
/// See [`resolve`].
pub fn resolve_v1(
    pattern: &[crate::PatternPart],
    metadata: &MetadataBundle,
) -> Result<ResolveResult, ResolveError> {
    resolve(pattern, metadata, &V1_REGISTRY, &ResolverConfig::default())
}

// ── Path-string resolver (spec 041 FR-026a) ───────────────────────────────

/// Resolve a per-type destination pattern expressed as a **path string** with
/// interleaved `{token}` placeholders and literal directory segments.
///
/// Unlike [`resolve`]/[`resolve_v1`] (which operate on the `PatternPart`
/// token/separator model), this handles the per-type defaults from spec 041
/// that contain literal segments, e.g. `flats/{filter}/{date}/`,
/// `masters/darks/{exposure}/`, or the literal `light` in
/// `{target}/{filter}/{date}/light/`.
///
/// Resolution rules:
/// - The pattern is split on `/` into segments. Each segment is walked
///   left-to-right; `{token}` placeholders and surrounding literal text are
///   resolved in place (multi-token / mixed segments are supported).
/// - A `{token}` resolves exactly as in [`resolve`]: look up the token in
///   [`V1_REGISTRY`], read its `source_field` from `bundle`, apply the token's
///   [`TokenTransform`], then [`sanitize_token_value`]. When the value is absent
///   (or sanitizes to empty), the registry `fallback` is used and the token name
///   is pushed onto `missing_tokens`.
/// - Literal text is sanitized for filesystem safety (same pipeline as token
///   values) and emitted verbatim; literals are **never** added to
///   `missing_tokens`. A literal the sanitizer empties is a hard error, since a
///   literal has no fallback and a dropped segment loses a named path level.
///
/// `relative_path` follows the same convention as [`resolve`]: forward-slash
/// joined, no leading slash, and no empty trailing segment (a trailing `/` in
/// the pattern is dropped). Empty interior segments (from `//`) are skipped.
///
/// `missing_tokens` lists every token that fell back to its default — callers
/// (spec 041 confirm) gate plan generation on this list.
///
/// # Errors
///
/// Returns [`ResolveError::Empty`] when the pattern is blank, [`ResolveError::UnknownToken`]
/// for an unregistered token, [`ResolveError::PathTraversal`]/[`ResolveError::ReservedName`]/[`ResolveError::UnicodeConfusable`]
/// when a literal or resolved value is unsafe, or [`ResolveError::PathTooLong`]
/// when length caps are exceeded.
pub fn resolve_pattern_str(
    pattern: &str,
    bundle: &MetadataBundle,
) -> Result<ResolveResult, ResolveError> {
    resolve_pattern_str_with(pattern, bundle, &V1_REGISTRY, &ResolverConfig::default())
}

fn resolve_pattern_str_with(
    pattern: &str,
    bundle: &MetadataBundle,
    registry: &TokenRegistry,
    config: &ResolverConfig,
) -> Result<ResolveResult, ResolveError> {
    if pattern.trim().is_empty() {
        return Err(ResolveError::Empty);
    }

    let mut missing_tokens: Vec<String> = Vec::new();
    let mut segments: Vec<String> = Vec::new();

    for raw_segment in pattern.split('/') {
        if raw_segment.is_empty() {
            // Leading/trailing/double slash → empty segment; skip so the
            // joined path has no empty components (matches resolve()).
            continue;
        }
        segments.push(resolve_segment(raw_segment, bundle, registry, &mut missing_tokens)?);
    }

    let relative_path = segments.join("/");

    check_assembled_path(&relative_path, config)?;

    Ok(ResolveResult { relative_path, missing_tokens, warnings: Vec::new() })
}

/// Traversal, reserved-name, and length checks applied to an assembled relative
/// path.
///
/// Per-piece sanitization cannot see what only appears once the pieces are
/// joined: a segment built as literal `CO` plus a token resolving to `N` is the
/// device name `CON`, and no per-piece step-4 call sees it. Both resolvers
/// therefore re-check the assembled string, and they must apply the same policy
/// -- a resolver that skips this hands its caller a destination that escapes the
/// root it was resolved against.
fn check_assembled_path(relative_path: &str, config: &ResolverConfig) -> Result<(), ResolveError> {
    for segment in relative_path.split('/') {
        if segment == ".." || segment == "." {
            return Err(ResolveError::PathTraversal { segment: segment.to_owned() });
        }
        if segment.is_empty() {
            continue; // Leading/trailing slash produces empty segments — skip.
        }
        step4_reserved_name_check(segment).map_err(map_sanitize_error)?;
        let byte_len = segment.len();
        if byte_len > config.max_segment_bytes() {
            return Err(ResolveError::PathTooLong {
                resolved_length: relative_path.chars().count(),
                segment_length_bytes: byte_len,
            });
        }
    }

    let total_chars = relative_path.chars().count();
    if total_chars > config.max_path_chars() {
        return Err(ResolveError::PathTooLong {
            resolved_length: total_chars,
            segment_length_bytes: 0,
        });
    }

    Ok(())
}

/// Resolve one `/`-delimited segment that may interleave `{token}` placeholders
/// with literal text. Tokens append their resolved value; literal runs are
/// sanitized and appended verbatim. The result is the concatenation of the
/// pieces, and never contains an internal `/` — step 2 of the sanitize pipeline
/// substitutes one, so no resolved value can introduce a path level.
fn resolve_segment(
    segment: &str,
    bundle: &MetadataBundle,
    registry: &TokenRegistry,
    missing_tokens: &mut Vec<String>,
) -> Result<String, ResolveError> {
    let mut out = String::new();
    let mut rest = segment;

    while !rest.is_empty() {
        match rest.find('{') {
            None => {
                // Trailing literal run.
                out.push_str(&sanitize_literal(rest)?);
                break;
            }
            Some(open) => {
                // Literal text before the brace.
                if open > 0 {
                    out.push_str(&sanitize_literal(&rest[..open])?);
                }
                let after = &rest[open + 1..];
                match after.find('}') {
                    None => {
                        // Unterminated `{` — treat the remainder as a literal
                        // (including the brace) so nothing is silently dropped.
                        out.push_str(&sanitize_literal(&rest[open..])?);
                        break;
                    }
                    Some(close) => {
                        let token_name = &after[..close];
                        out.push_str(&resolve_one_token(
                            token_name,
                            bundle,
                            registry,
                            missing_tokens,
                        )?);
                        rest = &after[close + 1..];
                    }
                }
            }
        }
    }

    // Literals keep their edge spaces (see `sanitize_literal`); the segment as
    // a whole may not start or end with whitespace or a dot.
    let trimmed = out.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        return Err(ResolveError::EmptySegment { value: segment.to_owned() });
    }
    Ok(trimmed.to_owned())
}

/// Resolve a single `{token}` to its string value, mirroring the token branch
/// of [`resolve`] (lookup → transform → sanitize → fallback + missing report).
///
/// Returns `None` when the token has no value: absent, empty, or consumed
/// entirely by sanitization. These are the same cases [`resolve_pattern_str`]
/// reports in `missing_tokens`; callers that leave a missing token out instead
/// of writing its fallback use this so both agree on what is missing.
///
/// # Errors
///
/// [`ResolveError::UnknownToken`] for an unregistered token, and the sanitizer's
/// errors for an unsafe value (path traversal, reserved name, confusable).
pub fn resolve_token_value(
    token_name: &str,
    bundle: &MetadataBundle,
) -> Result<Option<String>, ResolveError> {
    let mut missing_tokens = Vec::new();
    let value = resolve_one_token(token_name, bundle, &V1_REGISTRY, &mut missing_tokens)?;
    Ok(missing_tokens.is_empty().then_some(value))
}

/// Resolve a single `{token}` to its string value, mirroring the token branch
/// of [`resolve`] (lookup → transform → sanitize → fallback + missing report).
fn resolve_one_token(
    token_name: &str,
    bundle: &MetadataBundle,
    registry: &TokenRegistry,
    missing_tokens: &mut Vec<String>,
) -> Result<String, ResolveError> {
    let def = registry
        .get(token_name)
        .ok_or_else(|| ResolveError::UnknownToken { token: token_name.to_owned() })?;

    let raw_opt = bundle.get(def.source_field).filter(|s| !s.is_empty());
    let (raw, is_fallback) = match raw_opt {
        Some(v) => (v.as_str(), false),
        None => (def.fallback, true),
    };
    if is_fallback {
        missing_tokens.push(token_name.to_owned());
    }

    let transformed = apply_transform(raw, def.transform);
    match sanitize_token_value(token_name, &transformed) {
        Ok(sanitized) => Ok(sanitized),
        // A value the sanitizer consumed entirely takes the registry fallback,
        // so plan generation reports a missing token rather than failing.
        Err(SanitizeError::EmptyAfterSanitize { .. }) => {
            if !is_fallback {
                missing_tokens.push(token_name.to_owned());
            }
            Ok(def.fallback.to_owned())
        }
        Err(e) => Err(map_sanitize_error(e)),
    }
}

/// Sanitize a literal pattern run through the same filesystem-safety pipeline
/// used for token values (traversal/reserved-name/confusable rejection).
///
/// The sanitizer trims edge whitespace, which would erase a space between two
/// tokens (`{target} {filter}`). The literal's leading and trailing spaces are
/// therefore kept around its sanitized core; [`resolve_segment`] trims the
/// assembled segment, so a segment never starts or ends with a space.
///
/// A literal has no registry fallback, so a literal whose non-space core
/// empties is a hard error: the alternative is a pattern segment that silently
/// disappears from the rendered path.
fn sanitize_literal(literal: &str) -> Result<String, ResolveError> {
    let core = literal.trim_matches(' ');
    if core.is_empty() {
        return Ok(literal.to_owned());
    }
    let leading = &literal[..literal.len() - literal.trim_start_matches(' ').len()];
    let trailing = &literal[literal.trim_end_matches(' ').len()..];
    let core = sanitize_token_value("literal", core).map_err(map_sanitize_error)?;
    Ok(format!("{leading}{core}{trailing}"))
}

// ── Helpers ────────────────────────────────────────────────────────────────

fn apply_transform(value: &str, transform: TokenTransform) -> String {
    match transform {
        TokenTransform::SanitizeOnly => value.to_owned(),
        TokenTransform::DateIso => {
            // Accept YYYY-MM-DD; anything else passes through for sanitization.
            value.to_owned()
        }
        TokenTransform::Lower => value.to_lowercase(),
        TokenTransform::Upper => value.to_uppercase(),
    }
}

fn map_validate_error(e: &crate::validator::ValidateError) -> ResolveError {
    match e {
        crate::validator::ValidateError::Empty => ResolveError::Empty,
        crate::validator::ValidateError::UnknownToken { token } => {
            ResolveError::UnknownToken { token: token.clone() }
        }
        crate::validator::ValidateError::InvalidSeparator { .. } => {
            // Structural issue — treat as empty for resolve purposes.
            ResolveError::Empty
        }
    }
}

fn map_sanitize_error(e: SanitizeError) -> ResolveError {
    match e {
        SanitizeError::PathTraversal { segment } => ResolveError::PathTraversal { segment },
        SanitizeError::ReservedName { segment } => ResolveError::ReservedName { segment },
        SanitizeError::UnicodeConfusable { token, value } => {
            ResolveError::UnicodeConfusable { token, value }
        }
        SanitizeError::EmptyAfterSanitize { value, .. } => ResolveError::EmptySegment { value },
    }
}

// ── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests;
