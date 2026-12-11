// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Sessions quality-state filter, the counts per quality state on each
//! row and the measurement columns (spec 066 VSEL-FR-05). Every value is
//! derived on read from the asset rows and the cached measurement records;
//! nothing here writes, and a column with no value reads `None` so the
//! surface can say "Not measured".
//!
//! shortcut: a capture with conflicting explicit decisions on its copies is
//! counted once in each state it holds, and a measurement is taken as
//! recorded without re-checking the file; both are settled by the 067 review
//! read when a surface needs the verified figure.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use platevault_model::{
    MeasurementOutcome, MeasurementRecord, MetricId, MetricState, Quality, Units,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteConnection;
use sqlx::Row;
use uuid::Uuid;

use super::{from_json, json_ids, parse_uuid, Result};

/// Logical captures of a session in each recorded quality state. A capture
/// counts once however many copies it has.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct QualityCounts {
    pub unreviewed: u64,
    pub usable: u64,
    pub unusable: u64,
}

impl QualityCounts {
    fn slot(&mut self, quality: Quality) -> &mut u64 {
        match quality {
            Quality::Unreviewed => &mut self.unreviewed,
            Quality::Usable => &mut self.usable,
            Quality::Unusable => &mut self.unusable,
        }
    }
}

/// One measurement column of a session row: the median over its measured
/// frames. `median` `None` is Not measured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MeasurementColumn {
    pub median: Option<f64>,
    /// Units the frames declared; the most common when they differ.
    pub units: Option<Units>,
    /// Frames that contributed a value.
    pub frames: u64,
}

/// A session row's measurement columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionMeasurements {
    pub stars: MeasurementColumn,
    pub fwhm: MeasurementColumn,
    pub eccentricity: MeasurementColumn,
    pub hfr: MeasurementColumn,
}

fn parse_quality(text: &str) -> Option<Quality> {
    match text {
        "unreviewed" => Some(Quality::Unreviewed),
        "usable" => Some(Quality::Usable),
        "unusable" => Some(Quality::Unusable),
        _ => None,
    }
}

/// Captures per recorded quality state over these copies.
pub async fn quality_counts(
    conn: &mut SqliteConnection,
    copies: &BTreeSet<Uuid>,
) -> Result<QualityCounts> {
    let rows = sqlx::query(
        "SELECT quality, COUNT(DISTINCT COALESCE(content_sha256, id)) AS captures \
         FROM assets WHERE id IN (SELECT value FROM json_each(?1)) GROUP BY quality",
    )
    .bind(json_ids(copies)?)
    .fetch_all(&mut *conn)
    .await?;
    let mut counts = QualityCounts::default();
    for row in &rows {
        let Some(quality) = parse_quality(&row.try_get::<String, _>("quality")?) else {
            continue;
        };
        let captures: i64 = row.try_get("captures")?;
        *counts.slot(quality) = u64::try_from(captures).unwrap_or(0);
    }
    Ok(counts)
}

/// The measurement columns over these copies' latest measured records.
pub async fn session_measurements(
    conn: &mut SqliteConnection,
    copies: &BTreeSet<Uuid>,
) -> Result<SessionMeasurements> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT record FROM measurement_records WHERE outcome = 'measured' \
         AND asset_id IN (SELECT value FROM json_each(?1)) ORDER BY measured_at, id",
    )
    .bind(json_ids(copies)?)
    .fetch_all(&mut *conn)
    .await?;
    // The newest measured record of each copy wins.
    let mut latest: HashMap<Uuid, MeasurementRecord> = HashMap::new();
    for text in &rows {
        let record: MeasurementRecord = from_json(text)?;
        latest.insert(record.asset_id, record);
    }
    let mut values: BTreeMap<u8, Vec<(f64, Units)>> = BTreeMap::new();
    for record in latest.values() {
        let MeasurementOutcome::Measured { metrics, .. } = &record.outcome else { continue };
        for metric in metrics {
            let slot = match metric.metric {
                MetricId::StarCount => 0,
                MetricId::FwhmMedian => 1,
                MetricId::EccentricityMedian => 2,
                MetricId::HfrMedian => 3,
                _ => continue,
            };
            if let (MetricState::Measured, Some(value)) = (metric.state, metric.value) {
                values.entry(slot).or_default().push((value, metric.units));
            }
        }
    }
    let column = |slot: u8| values.get(&slot).map(|found| column_of(found)).unwrap_or_default();
    Ok(SessionMeasurements {
        stars: column(0),
        fwhm: column(1),
        eccentricity: column(2),
        hfr: column(3),
    })
}

fn column_of(found: &[(f64, Units)]) -> MeasurementColumn {
    let mut by_units: Vec<(Units, Vec<f64>)> = Vec::new();
    for (value, units) in found {
        match by_units.iter_mut().find(|(known, _)| known == units) {
            Some((_, list)) => list.push(*value),
            None => by_units.push((*units, vec![*value])),
        }
    }
    // Values in different units are never mixed: the most common wins.
    let Some((units, mut list)) = by_units.into_iter().max_by_key(|(_, list)| list.len()) else {
        return MeasurementColumn::default();
    };
    list.sort_by(f64::total_cmp);
    let middle = list.len() / 2;
    let median = if list.len() % 2 == 1 {
        list[middle]
    } else {
        f64::midpoint(list[middle - 1], list[middle])
    };
    MeasurementColumn {
        median: Some(median),
        units: Some(units),
        frames: u64::try_from(list.len()).unwrap_or(u64::MAX),
    }
}

/// Each listed session's recorded quality states over its copies that are
/// not Retired: Trashed copies apart from the rest, so a live listing reads
/// the live copies and the Trashed listing the Trashed ones.
pub async fn session_qualities(
    conn: &mut SqliteConnection,
    trashed: bool,
) -> Result<HashMap<Uuid, HashSet<Quality>>> {
    let rows = sqlx::query(
        "SELECT DISTINCT session_id, quality FROM assets WHERE session_id IS NOT NULL \
         AND availability <> 'retired' AND (availability = 'trashed') = ?1",
    )
    .bind(trashed)
    .fetch_all(&mut *conn)
    .await?;
    let mut found: HashMap<Uuid, HashSet<Quality>> = HashMap::new();
    for row in &rows {
        let id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        if let Some(quality) = parse_quality(&row.try_get::<String, _>("quality")?) {
            found.entry(id).or_default().insert(quality);
        }
    }
    Ok(found)
}
