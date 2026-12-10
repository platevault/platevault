// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Per-location reads for Settings › Locations (spec 064 LIB-FR-21,
//! LIB-FR-06): each location's frame count and footprint, and the folders
//! no finished scan has read since they failed. Every query here only reads.

use std::collections::HashSet;

use platevault_model::{LibraryError, NativePath, ScanState};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

use super::{components, from_json, from_text, parse_uuid, within, Catalog, Result};

/// One location's catalogued frames: how many and the bytes they take.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationFootprint {
    pub location_id: Uuid,
    pub frame_count: u64,
    pub footprint_bytes: u64,
}

/// The frames a location catalogues: live (never Trashed) and not recorded Missing.
const FOOTPRINTS: &str =
    "SELECT l.id, COUNT(a.id) AS frames, COALESCE(SUM(a.size_bytes), 0) AS bytes \
     FROM locations l LEFT JOIN live_assets a \
       ON a.location_id = l.id AND a.availability <> 'missing' \
     GROUP BY l.id ORDER BY l.created_at, l.id";

/// How many scans one page of the unread-folder read loads.
const SCAN_PAGE: i64 = 200;

/// One scan as the unread-folder fold reads it.
struct ScopedScan {
    state: ScanState,
    complete: Vec<NativePath>,
    incomplete: Vec<NativePath>,
}

/// True when `done` is the root or `scope` itself or a folder above it.
fn covers(done: &NativePath, scope: &NativePath) -> bool {
    components(done).is_empty() || within(scope, done)
}

/// The folders no finished scan has read since they failed, folded over scans
/// given newest first, newest failure first and the root left out. A finished
/// scan (Completed or Partial) clears what it read (its complete scopes, minus
/// its own failed ones); a failed or cancelled scan clears nothing. A finished
/// scan that read the root and failed nowhere covers everything older.
#[derive(Default)]
struct UnreadFold {
    cleared: Vec<(Vec<NativePath>, Vec<NativePath>)>,
    unread: Vec<NativePath>,
    seen: HashSet<Vec<NativePath>>,
    done: bool,
}

impl UnreadFold {
    fn done(&self) -> bool {
        self.done
    }

    fn read(&self, scope: &NativePath) -> bool {
        self.cleared.iter().any(|(scopes, failed)| {
            scopes.iter().any(|s| covers(s, scope)) && !failed.iter().any(|f| covers(f, scope))
        })
    }

    fn add(&mut self, scan: ScopedScan) {
        if self.done || scan.state == ScanState::Running {
            return;
        }
        for scope in &scan.incomplete {
            let key = components(scope);
            if !key.is_empty() && !self.seen.contains(&key) && !self.read(scope) {
                self.seen.insert(key);
                self.unread.push(scope.clone());
            }
        }
        if !matches!(scan.state, ScanState::Completed | ScanState::Partial) {
            return;
        }
        self.done = scan.incomplete.is_empty()
            && scan.complete.iter().any(|scope| components(scope).is_empty());
        self.cleared.push((scan.complete, scan.incomplete));
    }

    fn unread(self) -> Vec<NativePath> {
        self.unread
    }
}

fn count(row: &sqlx::sqlite::SqliteRow, column: &str) -> Result<u64> {
    let value: i64 = row.try_get(column)?;
    u64::try_from(value)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt {column} {value}")))
}

impl Catalog {
    /// Every registered location's frame count and footprint: its live frames
    /// not recorded Missing and the bytes they take (LIB-FR-21). Trashed frames
    /// are left out (LIB-FR-18).
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn location_footprints(&self) -> Result<Vec<LocationFootprint>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(FOOTPRINTS).fetch_all(&mut *conn).await?;
        rows.iter()
            .map(|row| {
                Ok(LocationFootprint {
                    location_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                    frame_count: count(row, "frames")?,
                    footprint_bytes: count(row, "bytes")?,
                })
            })
            .collect()
    }

    /// The folders of one location no finished scan has read since they failed
    /// (LIB-FR-06), newest failure first, the root left out: Rescan scans it.
    /// Reads the location's scans newest first, in one read transaction, back to
    /// its newest finished whole-location scan with no failure.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn unread_scopes(&self, location_id: Uuid) -> Result<Vec<NativePath>> {
        use sqlx::Connection;
        let mut conn = self.reader().await?;
        let mut tx = conn.begin().await?;
        let mut fold = UnreadFold::default();
        let mut offset = 0;
        while !fold.done() {
            let rows = sqlx::query(
                "SELECT state, complete_scopes, incomplete_scopes FROM scan_operations \
                 WHERE location_id = ?1 ORDER BY sequence DESC LIMIT ?2 OFFSET ?3",
            )
            .bind(location_id.to_string())
            .bind(SCAN_PAGE)
            .bind(offset)
            .fetch_all(&mut *tx)
            .await?;
            if rows.is_empty() {
                break;
            }
            offset += SCAN_PAGE;
            for row in &rows {
                fold.add(ScopedScan {
                    state: from_text(&row.try_get::<String, _>("state")?)?,
                    complete: from_json(&row.try_get::<String, _>("complete_scopes")?)?,
                    incomplete: from_json(&row.try_get::<String, _>("incomplete_scopes")?)?,
                });
            }
        }
        tx.commit().await?;
        Ok(fold.unread())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(text: &str) -> NativePath {
        NativePath::UnixBytes(text.as_bytes().to_vec())
    }

    fn scan(state: ScanState, complete: &[NativePath], incomplete: &[NativePath]) -> ScopedScan {
        ScopedScan { state, complete: complete.to_vec(), incomplete: incomplete.to_vec() }
    }

    fn fold(scans: Vec<ScopedScan>) -> Vec<NativePath> {
        let mut fold = UnreadFold::default();
        for scan in scans {
            fold.add(scan);
        }
        fold.unread()
    }

    #[test]
    fn a_folder_stays_unread_however_many_siblings_are_retried() {
        let b = path("2026-09-19");
        let siblings: Vec<_> = (1..=20).map(|i| path(&format!("2026-10-{i:02}"))).collect();
        let mut scans: Vec<_> = siblings
            .iter()
            .rev()
            .map(|s| scan(ScanState::Completed, std::slice::from_ref(s), &[]))
            .collect();
        let mut failed = vec![b.clone()];
        failed.extend(siblings.iter().cloned());
        scans.push(scan(ScanState::Partial, &[path("")], &failed));
        assert_eq!(fold(scans), vec![b]);
    }

    #[test]
    fn folders_are_told_apart_by_native_path_not_display_text() {
        let a = NativePath::UnixBytes(vec![65]);
        let a_slash_b = NativePath::UnixBytes(vec![65, 92, 66]);
        let (fe, ff) = (NativePath::UnixBytes(vec![0xfe]), NativePath::UnixBytes(vec![0xff]));
        assert_eq!(fe.display(), ff.display());
        let scans = vec![
            scan(ScanState::Completed, &[a.clone(), fe.clone()], &[]),
            scan(ScanState::Partial, &[], &[a, a_slash_b.clone(), fe, ff.clone()]),
        ];
        assert_eq!(fold(scans), vec![a_slash_b, ff]);
    }

    #[test]
    fn a_cancelled_or_failed_scan_never_clears_a_folder() {
        let b = path("2026-09-19");
        let scans = vec![
            scan(ScanState::Canceled, &[], &[path("")]),
            scan(ScanState::Failed, std::slice::from_ref(&b), &[]),
            scan(ScanState::Partial, &[], std::slice::from_ref(&b)),
        ];
        assert_eq!(fold(scans), vec![b]);
    }

    #[test]
    fn a_whole_location_scan_replaces_the_list_and_the_root_is_never_listed() {
        let scans = vec![
            scan(ScanState::Partial, &[path("")], &[path("2026-09-20"), path("")]),
            scan(ScanState::Completed, &[path("")], &[]),
            scan(ScanState::Partial, &[], &[path("2026-09-19")]),
        ];
        assert_eq!(fold(scans), vec![path("2026-09-20")]);
    }

    #[test]
    fn a_partial_scan_keeps_the_failures_below_a_folder_it_could_not_open() {
        let (a, b, night) = (path("A"), path("B"), path("B/night"));
        let newer = scan(ScanState::Partial, &[a.clone(), b.clone()], std::slice::from_ref(&b));
        let older = scan(ScanState::Partial, &[], &[a, night.clone()]);
        assert_eq!(fold(vec![newer, older]), vec![b, night]);
    }

    #[test]
    fn a_running_scan_is_not_read() {
        let scans = vec![
            scan(ScanState::Running, &[path("")], &[path("X")]),
            scan(ScanState::Partial, &[], &[path("Y")]),
        ];
        assert_eq!(fold(scans), vec![path("Y")]);
    }
}
