// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Breakdown preview and cache-hit response building.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Enumerate FITS/XISF files directly inside a folder (non-recursive).
///
/// Skips symlinks and Windows junctions. `folder` is user-supplied, and
/// `is_file()` resolves links, so without this gate a link planted in an
/// inbox folder would pull an out-of-root file into classification — the
/// do-not-follow-links rule the scanner already enforces (issue #1233,
/// constitution product constraints).
pub(super) fn enumerate_fits_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(read_dir) = std::fs::read_dir(folder) else {
        return files;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if fs_pathsafe::is_link_or_junction(&path) {
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "fits" | "fit" | "fts" | "xisf") {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// The settings destination previews resolve against: the active Naming &
/// Structure pattern and the camera registry.
pub(super) struct PreviewContext {
    pub(super) pattern: Option<Vec<patterns::PatternPart>>,
    pub(super) cameras: Vec<contracts_core::equipment::Camera>,
}

/// Load the [`PreviewContext`]. An unset or invalid pattern makes every
/// preview `None` (the surface shows a dash).
pub(super) async fn load_preview_context(pool: &SqlitePool) -> PreviewContext {
    PreviewContext {
        pattern: super::confirm::load_active_pattern(pool).await.ok(),
        // The same registry confirm resolves against, so a preview shows the
        // directory a confirm would actually produce.
        cameras: app_core_calibration::equipment::list_cameras(pool).await.unwrap_or_default(),
    }
}

/// Build the breakdown entries, with no read, no write and no file I/O.
///
/// spec 041 US3/T018: each frame-type group gets a `destination_preview` —
/// the directory the active Naming & Structure pattern resolves to for that
/// group's first file. It reuses confirm's resolve path: `load_active_pattern`,
/// the metadata bundle and `resolve_v1`, so the inbox previews where a confirm
/// would move the files, but builds the bundle from `raw_by_rel`, the headers
/// classify's scan already read: a file changed since then cannot supply the
/// preview. When the pattern is unset/invalid or resolution fails, the
/// preview is `None` (the surface shows a dash).
pub(super) fn plan_breakdown(
    ctx: &PreviewContext,
    frame_type_files: &HashMap<FrameType, Vec<String>>,
    raw_by_rel: &HashMap<&str, Option<&metadata_core::RawFileMetadata>>,
) -> Vec<BreakdownEntry> {
    let active_pattern = ctx.pattern.as_ref();
    let cameras = &ctx.cameras;

    let mut entries: Vec<BreakdownEntry> = frame_type_files
        .iter()
        .map(|(ft, files)| {
            let kind = ft.as_str();
            let destination_preview = active_pattern.and_then(|pattern| {
                let first_rel = files.first()?;
                let raw = raw_by_rel.get(first_rel.as_str()).copied().flatten();
                let bundle = super::confirm::build_metadata_bundle_from_meta(raw, kind, cameras);
                patterns::resolve_v1(pattern, &bundle).ok().map(|r| r.relative_path)
            });
            BreakdownEntry {
                kind: kind.to_owned(),
                count: files.len(),
                destination_preview,
                sample_files: files.iter().take(10).cloned().collect(),
            }
        })
        .collect();
    entries.sort_by(|a, b| a.kind.cmp(&b.kind));
    entries
}

/// Whether every cached evidence row names a file this item classifies: the
/// master file itself, or a file directly inside the item's folder, because
/// classify enumerates one folder level.
///
/// Before bd astro-plan-3pvvc, `wire_path` turned a `\` inside a macOS or
/// Linux name into `/`, so the file `a\b.fits` was stored as `a/b.fits`: one
/// level deeper than its folder, and the name of a different file. A cached
/// classification holding such a row is recomputed rather than reused, so its
/// evidence, metadata and confirm paths name the file that was classified.
///
/// The check compares text. Both sides come from `wire_path`, which writes
/// `/` as the only separator on every platform, so a name is exactly the text
/// between two `/`. A `Path` comparison would skip the empty and `.`
/// components in old text such as `p//b.fits` (from `\b.fits`) and
/// `p/./b.fits` (from `.\b.fits`), and accept both.
pub(super) fn evidence_names_item_files(
    item: &persistence_inbox::repositories::inbox::InboxItemRow,
    evidence: &[persistence_inbox::repositories::inbox::InboxEvidenceRow],
) -> bool {
    let item_path = item.relative_path.as_str();
    evidence.iter().all(|ev| {
        let file = ev.relative_file_path.as_str();
        if item.is_master_item != 0 {
            return file == item_path;
        }
        let name = if item_path.is_empty() {
            Some(file)
        } else {
            file.strip_prefix(item_path).and_then(|rest| rest.strip_prefix('/'))
        };
        name.is_some_and(|name| !name.is_empty() && !name.contains('/'))
    })
}

/// Build a ClassifyResponse from cached DB rows.
pub(super) fn build_response_from_cache(
    item: &persistence_inbox::repositories::inbox::InboxItemRow,
    cached: &persistence_inbox::repositories::inbox::InboxClassificationRow,
    evidence_rows: &[persistence_inbox::repositories::inbox::InboxEvidenceRow],
    breakdown_rows: Vec<persistence_inbox::repositories::inbox::InboxBreakdownRow>,
) -> ClassifyResponse {
    let breakdown: Vec<BreakdownEntry> = breakdown_rows
        .into_iter()
        .map(|row| {
            let samples: Vec<String> = serde_json::from_str(&row.sample_files).unwrap_or_default();
            BreakdownEntry {
                kind: row.kind,
                count: usize::try_from(row.count).unwrap_or(0),
                destination_preview: row.destination_preview,
                sample_files: samples,
            }
        })
        .collect();

    let unclassified_files: Vec<String> = evidence_rows
        .iter()
        .filter(|ev| ev.unclassified != 0 && ev.manual_override.is_none())
        .map(|ev| ev.relative_file_path.clone())
        .collect();

    let sample_files: Vec<String> = evidence_rows
        .iter()
        .filter(|ev| ev.frame_type.is_some())
        .take(10)
        .map(|ev| ev.relative_file_path.clone())
        .collect();

    let computed_at = cached.computed_at.clone();

    // `inbox_classifications.result` stores the DB vocabulary introduced by
    // migration 0049 ('classified' / 'unclassified'), but
    // `ClassifyResponse.classification_type` is contractually the stable API
    // vocabulary ('single_type' / 'mixed' / 'unclassified') — see step 7 of
    // `classify`. Returning `cached.result` verbatim leaked 'classified' to
    // the frontend on every cache hit (re-selecting an item, or the classify
    // refetch after `inbox.reclassify`), where `canConfirm` requires exactly
    // 'single_type' — permanently disabling Confirm for already-classified
    // items (caught by the spec 037 Layer-2 Inbox journeys, PR #457). Map DB
    // → API here: 'classified' is single-type by the 0049 CHECK's definition,
    // and everything else is 'unclassified'.
    //
    // Spec 058 T035: this used to distinguish a 'mixed' case by counting
    // distinct effective frame types across the evidence rows. That count could
    // only reach two on a pre-materialization placeholder, which T012 no longer
    // creates, so the branch reported a state the app can no longer be in. The
    // cached path now mirrors the compute path above.
    let classification_type = match cached.result.as_str() {
        "classified" => "single_type".to_owned(),
        "unclassified" => "unclassified".to_owned(),
        // Pre-0049 rows can still carry the API vocabulary — pass through.
        other => other.to_owned(),
    };

    ClassifyResponse {
        inbox_item_id: item.id.clone(),
        classification_type,
        frame_type: cached.frame_type.clone(),
        content_signature: cached.content_signature.clone(),
        breakdown,
        unclassified_files,
        sample_files,
        computed_at,
    }
}
