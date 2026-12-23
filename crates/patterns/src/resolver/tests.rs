use super::*;
use crate::PatternPart;

fn tok(id: &str, value: &str) -> PatternPart {
    PatternPart { id: id.to_owned(), kind: "token".to_owned(), value: value.to_owned() }
}

fn sep(id: &str, value: &str) -> PatternPart {
    PatternPart { id: id.to_owned(), kind: "separator".to_owned(), value: value.to_owned() }
}

fn meta(pairs: &[(&str, &str)]) -> MetadataBundle {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

// ── T3.9: end-to-end canonical fixture ────────────────────────────────

#[test]
fn canonical_pattern_resolves_fully() {
    // {target}/{filter}/{date}/{frame_type}/ with full metadata.
    let pattern = vec![
        tok("t", "target"),
        sep("s0", "/"),
        tok("f", "filter"),
        sep("s1", "/"),
        tok("d", "date"),
        sep("s2", "/"),
        tok("ft", "frame_type"),
        sep("s3", "/"),
    ];
    let metadata = meta(&[
        ("target", "M101"),
        ("filter", "Ha"),
        ("date", "2026-04-12"),
        ("frame_type", "light"),
    ]);
    let result = resolve_v1(&pattern, &metadata).unwrap();
    assert_eq!(result.relative_path, "M101/Ha/2026-04-12/light/");
    assert_eq!(result.missing_tokens, [] as [String; 0]);
}

/// Every v1 token as a single-token pattern: a present value lands in the
/// path unreported, an absent one yields its fallback directory and is
/// reported in `missing_tokens`. The fallback is an on-disk directory name.
#[test]
fn each_v1_token_resolves_present_and_absent_metadata() {
    // (token, present value, expected path for it, fallback path when absent)
    let table = [
        ("target", "M101", "M101", "unclassified"),
        ("filter", "Ha", "Ha", "nofilter"),
        ("date", "2026-04-12", "2026-04-12", "undated"),
        ("frame_type", "Light", "light", "unknown"),
        ("camera", "ASI2600MM", "ASI2600MM", "unknown-camera"),
        ("exposure", "300", "300", "unknown-exposure"),
        ("gain", "100", "100", "unknown-gain"),
        ("binning", "2x2", "2x2", "1x1"),
        ("set_temp", "-10", "-10", "untempered"),
    ];
    assert_eq!(table.len(), 9, "every v1 token is in the table");
    for (token, value, present_path, fallback_path) in table {
        let pattern = [tok("t", token)];

        let present = resolve_v1(&pattern, &meta(&[(token, value)])).unwrap();
        assert_eq!(present.relative_path, present_path, "{token} present");
        assert!(present.missing_tokens.is_empty(), "{token} present: {present:?}");

        let absent = resolve_v1(&pattern, &meta(&[])).unwrap();
        assert_eq!(absent.relative_path, fallback_path, "{token} absent");
        assert_eq!(absent.missing_tokens, [token.to_owned()], "{token} absent");
    }
}

// ── Fallback substitution ──────────────────────────────────────────────

#[test]
fn missing_token_uses_fallback_and_reports_it() {
    let pattern = vec![tok("t", "target"), sep("s", "/"), tok("f", "filter")];
    // No "filter" in metadata.
    let metadata = meta(&[("target", "NGC7000")]);
    let result = resolve_v1(&pattern, &metadata).unwrap();
    assert_eq!(result.relative_path, "NGC7000/nofilter");
    assert!(result.missing_tokens.contains(&"filter".to_owned()));
}

#[test]
fn all_tokens_missing_uses_all_fallbacks() {
    let pattern = vec![tok("t", "target"), sep("s", "/"), tok("f", "filter")];
    let metadata = meta(&[]);
    let result = resolve_v1(&pattern, &metadata).unwrap();
    assert_eq!(result.relative_path, "unclassified/nofilter");
    assert!(result.missing_tokens.contains(&"target".to_owned()));
    assert!(result.missing_tokens.contains(&"filter".to_owned()));
}

// ── Empty pattern ──────────────────────────────────────────────────────

#[test]
fn empty_pattern_returns_error() {
    let result = resolve_v1(&[], &MetadataBundle::new());
    assert!(matches!(result, Err(ResolveError::Empty)));
}

// ── Unknown token ──────────────────────────────────────────────────────

#[test]
fn unknown_token_returns_error() {
    let pattern = vec![tok("x", "telescope")];
    let result = resolve_v1(&pattern, &MetadataBundle::new());
    assert!(matches!(result, Err(ResolveError::UnknownToken { token }) if token == "telescope"));
}

// ── Traversal rejection ────────────────────────────────────────────────

#[test]
fn dot_dot_token_value_rejected() {
    let pattern = vec![tok("t", "target")];
    let metadata = meta(&[("target", "..")]);
    let result = resolve_v1(&pattern, &metadata);
    assert!(matches!(result, Err(ResolveError::PathTraversal { .. })));
}

// ── Reserved name rejection ────────────────────────────────────────────

#[test]
fn reserved_name_token_value_rejected() {
    let pattern = vec![tok("t", "target")];
    let metadata = meta(&[("target", "CON")]);
    let result = resolve_v1(&pattern, &metadata);
    assert!(matches!(result, Err(ResolveError::ReservedName { .. })));
}

// ── OS character sanitization ──────────────────────────────────────────

#[test]
fn colon_in_token_value_sanitized() {
    let pattern = vec![tok("c", "camera")];
    let metadata = meta(&[("camera", "ZWO:ASI2600")]);
    let result = resolve_v1(&pattern, &metadata).unwrap();
    assert_eq!(result.relative_path, "ZWO_ASI2600");
}

// ── Frame type lower transform ─────────────────────────────────────────

#[test]
fn frame_type_lowercased() {
    let pattern = vec![tok("ft", "frame_type")];
    let metadata = meta(&[("frame_type", "Light")]);
    let result = resolve_v1(&pattern, &metadata).unwrap();
    assert_eq!(result.relative_path, "light");
}

// ── Length caps ────────────────────────────────────────────────────────

#[test]
fn segment_over_200_bytes_rejected() {
    let long_name: String = "A".repeat(201);
    let pattern = vec![tok("t", "target")];
    let metadata = meta(&[("target", &long_name)]);
    let result = resolve_v1(&pattern, &metadata);
    assert!(matches!(result, Err(ResolveError::PathTooLong { .. })));
}

#[test]
fn total_path_over_200_chars_rejected() {
    // Build a pattern and metadata that produces > 200 chars total.
    let long_val: String = "A".repeat(101);
    let pattern = vec![tok("t", "target"), sep("s", "/"), tok("f", "filter")];
    let metadata = meta(&[("target", &long_val), ("filter", &long_val)]);
    let result = resolve_v1(&pattern, &metadata);
    assert!(matches!(result, Err(ResolveError::PathTooLong { .. })));
}

#[test]
fn segment_of_exactly_200_bytes_accepted() {
    let name: String = "A".repeat(200);
    let result = resolve_v1(&[tok("t", "target")], &meta(&[("target", &name)])).unwrap();
    assert_eq!(result.relative_path, name);
}

#[test]
fn segment_cap_counts_bytes_not_characters() {
    // 100 two-byte characters are exactly 200 bytes; one more byte is 201
    // although the segment is only 101 characters long.
    let at_cap: String = "é".repeat(100);
    let over_cap = format!("{at_cap}A");
    let ok = resolve_v1(&[tok("t", "target")], &meta(&[("target", &at_cap)])).unwrap();
    assert_eq!(ok.relative_path, at_cap);
    let over = resolve_v1(&[tok("t", "target")], &meta(&[("target", &over_cap)]));
    assert!(matches!(over, Err(ResolveError::PathTooLong { .. })));
}

#[test]
fn path_cap_counts_characters_not_bytes() {
    // 100 + '/' + 99 characters is 200 characters but 300 bytes.
    let first: String = "é".repeat(100);
    let second: String = "B".repeat(99);
    let pattern = vec![tok("t", "target"), sep("s", "/"), tok("f", "filter")];
    let ok = resolve_v1(&pattern, &meta(&[("target", &first), ("filter", &second)])).unwrap();
    assert_eq!(ok.relative_path.chars().count(), 200);
    let second_long = format!("{second}B");
    let over = resolve_v1(&pattern, &meta(&[("target", &first), ("filter", &second_long)]));
    assert!(matches!(over, Err(ResolveError::PathTooLong { .. })));
}

#[test]
fn total_path_of_exactly_200_chars_accepted() {
    // 100 + '/' + 99 = 200 characters, each segment well under the byte cap.
    let first: String = "A".repeat(100);
    let second: String = "B".repeat(99);
    let pattern = vec![tok("t", "target"), sep("s", "/"), tok("f", "filter")];
    let result = resolve_v1(&pattern, &meta(&[("target", &first), ("filter", &second)])).unwrap();
    assert_eq!(result.relative_path.chars().count(), 200);
}

// ── resolve_token_value ────────────────────────────────────────────────

#[test]
fn resolve_token_value_returns_the_sanitized_value_of_a_present_token() {
    let bundle = meta(&[("camera", "ZWO:ASI2600")]);
    assert_eq!(resolve_token_value("camera", &bundle).unwrap(), Some("ZWO_ASI2600".to_owned()));
}

#[test]
fn resolve_token_value_reports_an_absent_token_as_none() {
    assert_eq!(resolve_token_value("camera", &meta(&[])).unwrap(), None);
}

// ── Date ISO transform pass-through ────────────────────────────────────

#[test]
fn date_iso_transform_passes_through_valid_date() {
    let pattern = vec![tok("d", "date")];
    let metadata = meta(&[("date", "2026-04-12")]);
    let result = resolve_v1(&pattern, &metadata).unwrap();
    assert_eq!(result.relative_path, "2026-04-12");
    assert_eq!(result.missing_tokens, [] as [String; 0]);
}

#[test]
fn date_missing_uses_fallback_and_reports() {
    let pattern = vec![tok("d", "date")];
    let metadata = meta(&[]);
    let result = resolve_v1(&pattern, &metadata).unwrap();
    assert_eq!(result.relative_path, "undated");
    assert!(result.missing_tokens.contains(&"date".to_owned()));
}

// ── Binning default fallback ───────────────────────────────────────────

#[test]
fn binning_fallback_is_1x1() {
    let pattern = vec![tok("b", "binning")];
    let metadata = meta(&[]);
    let result = resolve_v1(&pattern, &metadata).unwrap();
    assert_eq!(result.relative_path, "1x1");
    assert!(result.missing_tokens.contains(&"binning".to_owned()));
}

// ── set_temp with negative sign ────────────────────────────────────────

#[test]
fn set_temp_with_minus_passes() {
    let pattern = vec![tok("st", "set_temp")];
    let metadata = meta(&[("set_temp", "-10C")]);
    let result = resolve_v1(&pattern, &metadata).unwrap();
    assert_eq!(result.relative_path, "-10C");
}

// ── resolve_pattern_str (spec 041 FR-026a) ─────────────────────────────

#[test]
fn pattern_str_light_default_full_metadata() {
    let bundle = meta(&[("target", "M31"), ("filter", "Ha"), ("date", "2026-06-21")]);
    let r = resolve_pattern_str("{target}/{filter}/{date}/light/", &bundle).unwrap();
    assert_eq!(r.relative_path, "M31/Ha/2026-06-21/light");
    assert_eq!(r.missing_tokens, [] as [String; 0]);
}

#[test]
fn pattern_str_master_flat_default() {
    let bundle = meta(&[("filter", "Ha")]);
    let r = resolve_pattern_str("masters/flats/{filter}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "masters/flats/Ha");
    assert_eq!(r.missing_tokens, [] as [String; 0]);
}

#[test]
fn pattern_str_dark_default() {
    let bundle = meta(&[("exposure", "300s")]);
    let r = resolve_pattern_str("darks/{exposure}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "darks/300s");
    assert_eq!(r.missing_tokens, [] as [String; 0]);
}

#[test]
fn pattern_str_bias_literal_only() {
    let bundle = meta(&[]);
    let r = resolve_pattern_str("bias/", &bundle).unwrap();
    assert_eq!(r.relative_path, "bias");
    assert_eq!(r.missing_tokens, [] as [String; 0]);
}

#[test]
fn pattern_str_flat_missing_filter_falls_back_and_reports() {
    // Flat default `flats/{filter}/{date}/` with no filter in the bundle.
    let bundle = meta(&[("date", "2026-06-21")]);
    let r = resolve_pattern_str("flats/{filter}/{date}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "flats/nofilter/2026-06-21");
    assert!(r.missing_tokens.contains(&"filter".to_owned()));
    assert!(!r.missing_tokens.contains(&"date".to_owned()));
}

#[test]
fn pattern_str_dark_missing_exposure_falls_back_and_reports() {
    let bundle = meta(&[]);
    let r = resolve_pattern_str("darks/{exposure}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "darks/unknown-exposure");
    assert!(r.missing_tokens.contains(&"exposure".to_owned()));
}

#[test]
fn pattern_str_literal_not_reported_missing() {
    // Literal `masters`/`bias` segments must never appear in missing_tokens.
    let bundle = meta(&[]);
    let r = resolve_pattern_str("masters/bias/", &bundle).unwrap();
    assert_eq!(r.relative_path, "masters/bias");
    assert_eq!(r.missing_tokens, [] as [String; 0]);
}

#[test]
fn pattern_str_unknown_token_errors() {
    let bundle = meta(&[]);
    let err = resolve_pattern_str("{telescope}/x/", &bundle).unwrap_err();
    assert!(matches!(err, ResolveError::UnknownToken { token } if token == "telescope"));
}

#[test]
fn pattern_str_empty_errors() {
    assert!(matches!(resolve_pattern_str("", &meta(&[])), Err(ResolveError::Empty)));
    assert!(matches!(resolve_pattern_str("   ", &meta(&[])), Err(ResolveError::Empty)));
}

#[test]
fn pattern_str_mixed_token_and_literal_in_one_segment() {
    // A segment can interleave literal text and a token.
    let bundle = meta(&[("exposure", "300s")]);
    let r = resolve_pattern_str("darks/exp-{exposure}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "darks/exp-300s");
    assert_eq!(r.missing_tokens, [] as [String; 0]);
}

#[test]
fn pattern_str_date_iso_transform_applied() {
    // The DateIso transform, exercised through the resolve_pattern_str
    // string-pattern entry point (not resolve_v1/resolve() directly, and
    // not frame_type's Lower transform, which is already covered by
    // frame_type_lowercased above and pattern_str_light_default_full_metadata).
    let bundle = meta(&[("date", "2026-04-12")]);
    let r = resolve_pattern_str("{date}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "2026-04-12");
    assert_eq!(r.missing_tokens, [] as [String; 0]);
}

#[test]
fn pattern_str_literal_traversal_rejected() {
    let bundle = meta(&[]);
    let err = resolve_pattern_str("masters/../x/", &bundle).unwrap_err();
    assert!(matches!(err, ResolveError::PathTraversal { .. }));
}

// ── resolve_pattern_str: weird separators (spec 041 P11 hardening) ─────

#[test]
fn pattern_str_leading_slash_is_dropped() {
    // A leading `/` produces one empty leading segment, which is skipped
    // rather than emitting a leading slash in relative_path.
    let bundle = meta(&[("filter", "Ha")]);
    let r = resolve_pattern_str("/flats/{filter}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "flats/Ha");
    assert!(!r.relative_path.starts_with('/'));
}

#[test]
fn pattern_str_double_slash_collapses_empty_segment() {
    let bundle = meta(&[("filter", "Ha")]);
    let r = resolve_pattern_str("flats//{filter}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "flats/Ha");
}

#[test]
fn pattern_str_only_slashes_is_empty_path() {
    let bundle = meta(&[]);
    let r = resolve_pattern_str("///", &bundle).unwrap();
    assert_eq!(r.relative_path, "");
    assert_eq!(r.missing_tokens, [] as [String; 0]);
}

// ── resolve_pattern_str: invalid chars in literal segments ─────────────

#[test]
fn pattern_str_literal_windows_reserved_char_substituted() {
    // Colon in a literal segment goes through the same sanitize pipeline
    // as token values: substituted with `_`, not rejected.
    let bundle = meta(&[]);
    let r = resolve_pattern_str("weird:name/{exposure}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "weird_name/unknown-exposure");
}

#[test]
fn pattern_str_literal_reserved_device_name_rejected() {
    // A literal path segment matching a Windows reserved device name is
    // rejected exactly like a resolved token value would be.
    let bundle = meta(&[]);
    let err = resolve_pattern_str("masters/CON/", &bundle).unwrap_err();
    assert!(matches!(err, ResolveError::ReservedName { .. }));
}

#[test]
fn pattern_str_literal_unicode_confusable_rejected() {
    // A mixed-script literal segment (Latin + Cyrillic lookalike) is
    // rejected by the same confusables check used for token values.
    let bundle = meta(&[]);
    // "аbc" — Cyrillic а (U+0430) mixed with Latin "bc".
    let err = resolve_pattern_str("m\u{0430}sters/bc/", &bundle).unwrap_err();
    assert!(matches!(err, ResolveError::UnicodeConfusable { .. }));
}

/// A space between tokens is a separator (spec 071 STO-IMP-FR-07), not an
/// emptied literal; the segment's own edges are still trimmed.
#[test]
fn pattern_str_space_literal_between_tokens_is_kept() {
    let bundle = meta(&[("target", "M42"), ("filter", "Ha")]);
    let resolved = resolve_pattern_str("{target} {filter}/ x {target} ", &bundle).unwrap();
    assert_eq!(resolved.relative_path, "M42 Ha/x M42");
    let err = resolve_pattern_str("{target}/ /x", &bundle).unwrap_err();
    assert!(matches!(err, ResolveError::EmptySegment { .. }));
}

/// astro-plan-3v3r.1.23: a literal segment made entirely of dots is not
/// `.`/`..` (so it passes the traversal check) but step 2's dot-trim
/// collapses it to empty. A literal has no fallback, so the pattern names a
/// path level that cannot be rendered and the resolve is refused rather than
/// silently dropping the level.
#[test]
fn pattern_str_literal_all_dots_segment_rejected() {
    let bundle = meta(&[("exposure", "300s")]);
    let err = resolve_pattern_str("masters/.../{exposure}/", &bundle).unwrap_err();
    assert!(matches!(err, ResolveError::EmptySegment { .. }));
}

#[test]
fn pattern_str_literal_dot_or_dotdot_segment_rejected() {
    // Unlike a run of dots, an exact `.`/`..` literal segment IS caught
    // by the traversal check (run before the dot-trim so it cannot be
    // laundered into an empty, silently-dropped segment).
    let bundle = meta(&[]);
    let err = resolve_pattern_str("masters/./x/", &bundle).unwrap_err();
    assert!(matches!(err, ResolveError::PathTraversal { .. }));
}

/// astro-plan-3v3r.9.10 + .20.24: a token value carrying `../` used to reach
/// the assembled-path traversal check, because `safe-filename` deferred
/// separators to the resolver. Step 2 now substitutes `/`, so the value
/// cannot express a traversal or a second path level at all — it stays one
/// segment. `check_assembled_path` is kept as the guard for the length caps
/// and for any future composition that reintroduces a separator.
#[test]
fn pattern_str_token_value_cannot_add_a_level_or_traverse() {
    let bundle = meta(&[("filter", "Ha/../../etc")]);
    let r = resolve_pattern_str("flats/{filter}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "flats/Ha_.._.._etc");
    assert_eq!(r.relative_path.split('/').count(), 2);
}

/// The same value through `resolve`, pinning that both resolvers answer
/// alike -- the original defect was the divergence.
#[test]
fn token_value_separators_neutralized_alike_by_both_resolvers() {
    let bundle = meta(&[("filter", "Ha/../../etc")]);
    let via_parts = resolve_v1(&[tok("f", "filter")], &bundle).unwrap();
    let via_pattern_str = resolve_pattern_str("{filter}", &bundle).unwrap();
    assert_eq!(via_parts.relative_path, "Ha_.._.._etc");
    assert_eq!(via_pattern_str.relative_path, via_parts.relative_path);
}

/// astro-plan-3v3r.20.24 at the caller's level: the shipped pattern shape
/// with a dual-narrowband `FILTER` header must render the pattern's own
/// number of levels, not one more.
#[test]
fn pattern_str_slash_in_metadata_does_not_add_a_level() {
    let bundle = meta(&[("target", "M42"), ("filter", "Ha/OIII"), ("date", "2026-08-23")]);
    let r = resolve_pattern_str("{target}/{filter}/{date}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "M42/Ha_OIII/2026-08-23");
    assert_eq!(r.relative_path.split('/').count(), 3);
}

/// astro-plan-3v3r.20.24, the injectivity half: two different metadata
/// tuples used to render the same path, because the `/` inside a value was
/// indistinguishable from the pattern's own separator.
#[test]
fn pattern_str_distinct_metadata_tuples_render_distinct_paths() {
    let pattern = "{target}/{filter}/";
    let split_in_target = meta(&[("target", "M42/Trapezium"), ("filter", "Ha")]);
    let split_in_filter = meta(&[("target", "M42"), ("filter", "Trapezium/Ha")]);
    let a = resolve_pattern_str(pattern, &split_in_target).unwrap();
    let b = resolve_pattern_str(pattern, &split_in_filter).unwrap();
    assert_eq!(a.relative_path, "M42_Trapezium/Ha");
    assert_eq!(b.relative_path, "M42/Trapezium_Ha");
    assert_ne!(a.relative_path, b.relative_path);
}

/// astro-plan-3v3r.1.22 at the composition level: step 4 runs on each piece,
/// so a device name assembled from a literal plus a token was seen by no
/// per-piece check. `check_assembled_path` closes it.
#[test]
fn pattern_str_reserved_name_assembled_from_literal_and_token_rejected() {
    let bundle = meta(&[("filter", "N")]);
    let err = resolve_pattern_str("masters/CO{filter}/", &bundle).unwrap_err();
    assert!(matches!(err, ResolveError::ReservedName { .. }));
}

/// astro-plan-3v3r.1.23, token lane: an emptied token value keeps the
/// registry fallback and is reported, so plan generation does not fail.
#[test]
fn pattern_str_token_emptied_by_sanitize_falls_back_and_reports() {
    let bundle = meta(&[("target", "..."), ("filter", "Ha")]);
    let r = resolve_pattern_str("{target}/{filter}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "unclassified/Ha");
    assert!(r.missing_tokens.contains(&"target".to_owned()));
}

/// astro-plan-3v3r.8.39 at the caller's level: the pattern preview and
/// source-view lanes both go through here, and both refused this name.
#[test]
fn pattern_str_accepts_greek_bayer_target_name() {
    let bundle = meta(&[("target", "α Centauri"), ("filter", "Ha")]);
    let r = resolve_pattern_str("{target}/{filter}/", &bundle).unwrap();
    assert_eq!(r.relative_path, "α Centauri/Ha");
}

/// The spoof direction at the caller's level, so the relaxation cannot be
/// widened later without a failing test.
#[test]
fn pattern_str_still_rejects_cyrillic_homoglyph_target_name() {
    let bundle = meta(&[("target", "M\u{0430}sters"), ("filter", "Ha")]);
    let err = resolve_pattern_str("{target}/{filter}/", &bundle).unwrap_err();
    assert!(matches!(err, ResolveError::UnicodeConfusable { .. }));
}
