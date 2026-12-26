// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Sessions quality-state filter, the counts per quality state on each
//! row and the measurement columns (spec 066 VSEL-FR-05). Every value is
//! derived on read from the asset rows and the cached measurement records;
//! nothing here writes, and a column with no value reads `None` so the
//! surface can say "Not measured".
//!
//! A capture counts under its applicable quality (D16), read the way the
//! session's members read it, and a measurement counts only while its
//! recorded fingerprint still matches the copy's bytes.
//!
//! shortcut: a capture whose decisions conflict or whose rehash is pending
//! counts in no state, and the facet reads every session's copies as full
//! assets; give them states of their own, or a narrower read, when a surface
//! needs them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use platevault_model::{
    ApplicableQuality, Asset, MeasurementOutcome, MeasurementRecord, MetricId, MetricState,
    Quality, Units,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteConnection;
use uuid::Uuid;

use super::{json_ids, Result};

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

/// The state a capture's applicable quality counts in: a decision whose bytes
/// changed no longer counts, so the capture needs review again.
pub fn counted_state(quality: ApplicableQuality) -> Option<Quality> {
    match quality {
        ApplicableQuality::Usable => Some(Quality::Usable),
        ApplicableQuality::Unusable => Some(Quality::Unusable),
        ApplicableQuality::Unreviewed | ApplicableQuality::ChangedContent { .. } => {
            Some(Quality::Unreviewed)
        }
        ApplicableQuality::VerificationPending { .. }
        | ApplicableQuality::Conflicting
        | ApplicableQuality::ConflictingCopies => None,
    }
}

/// Captures per state over `(capture key, applicable quality)` pairs; a
/// capture counts once however many of its copies are listed.
pub fn quality_counts<'a>(
    captures: impl IntoIterator<Item = (&'a str, ApplicableQuality)>,
) -> QualityCounts {
    let mut seen = HashSet::new();
    let mut counts = QualityCounts::default();
    for (key, quality) in captures {
        if seen.insert(key) {
            if let Some(state) = counted_state(quality) {
                *counts.slot(state) += 1;
            }
        }
    }
    counts
}

/// The measurement columns over these copies' latest valid measured records.
pub async fn session_measurements(
    conn: &mut SqliteConnection,
    copies: &[&Asset],
) -> Result<SessionMeasurements> {
    if copies.is_empty() {
        return Ok(SessionMeasurements::default());
    }
    let by_id: HashMap<Uuid, &Asset> = copies.iter().map(|copy| (copy.id, *copy)).collect();
    let ids: BTreeSet<Uuid> = by_id.keys().copied().collect();
    let identities = crate::measurements::identities(conn, &ids).await?;
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT record FROM measurement_records \
         WHERE asset_id IN (SELECT value FROM json_each(?1)) ORDER BY measured_at, id",
    )
    .bind(json_ids(&ids)?)
    .fetch_all(&mut *conn)
    .await?;
    // Each stored row's record of the copy's current digest, latest or earlier,
    // judged by the one validity rule (PIX-FR-01); the newest measured Valid
    // record of each copy wins, and a value that is not Valid is left out.
    let mut latest: HashMap<Uuid, MeasurementRecord> = HashMap::new();
    for text in &rows {
        let record = crate::measurements::record_for(text, &identities)?;
        if !matches!(record.outcome, MeasurementOutcome::Measured { .. }) {
            continue;
        }
        let current = by_id.get(&record.asset_id).is_some_and(|asset| {
            let identity = identities.get(&asset.id).cloned().unwrap_or_default();
            crate::measurements::validity(asset, &identity, Some(&record), &record.method)
                == platevault_model::RecordValidity::Valid
        });
        if current {
            latest.insert(record.asset_id, record);
        }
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
    let column = |slot: u8| values.get(&slot).map_or_default(|found| column_of(found));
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
    // Values in different units are never mixed: the most common wins, and
    // on a tie the units declared first.
    by_units.sort_by_key(|(units, list)| (std::cmp::Reverse(list.len()), *units as u8));
    let Some((units, mut list)) = by_units.into_iter().next() else {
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
