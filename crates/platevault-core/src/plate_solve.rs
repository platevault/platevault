// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Hinted plate solve of a frame that has no sky angle (bead astro_plan-z463y).
//!
//! A frame's sky angle comes from its header first (WCS rotation, then
//! `OBJCTROT`). Only when the header has none does a solve fill it, from the
//! header's pointing and optics. No solution leaves the angle unknown, so
//! grouping stays fail-closed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use metadata_core::FrameType;
use serde::Serialize;
use uuid::Uuid;

use crate::grouping::OnRigs;
use crate::library::{blocking, Library};
use crate::solver::{CancelFlag, SolveHints, SolveInput, SolveRequest, SolveSolution, Solver};
use crate::{
    Asset, Availability, CaptureMetadata, CorrectionInput, ExpectedAsset, ImageTypeEvidence,
    LibraryError, SKY_ROTATION_FIELD,
};

/// Time budget for one frame. A wrong hint fails after about 9 s on a 61 MP
/// frame, so a longer budget only delays the failure.
pub const FRAME_TIME_BUDGET: Duration = Duration::from_secs(20);

/// Lowest accepted `1 - false-match probability`. A backend that reports no
/// confidence is accepted on its own verdict.
const MIN_CONFIDENCE: f64 = 0.999;

/// Arcseconds per radian over 1000: `scale = 206.2648 * pixel_um / focal_mm`.
const ARCSEC_PER_RAD_K: f64 = skymath::ARCSEC_PER_RADIAN / 1000.0;

/// The hinted request for `path`, or `None` when the frame already has a sky
/// angle or its header lacks pointing, image size or optics.
#[must_use]
pub fn hinted_request(
    meta: &CaptureMetadata,
    path: &Path,
    cancel: Option<CancelFlag>,
) -> Option<SolveRequest> {
    if meta.sky_rotation_deg.is_some() {
        return None;
    }
    let ra = meta.ra_deg.or(meta.wcs_ra_deg)?;
    let dec = meta.dec_deg.or(meta.wcs_dec_deg)?;
    let binning = f64::from(meta.binning_x.filter(|b| *b > 0).unwrap_or(1));
    let scale = ARCSEC_PER_RAD_K * meta.pixel_size_um? * binning / meta.focal_length_mm?;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    Some(SolveRequest {
        input: SolveInput::ImagePath(path.to_path_buf()),
        width_px: meta.width?,
        height_px: meta.height?,
        hints: SolveHints {
            ra_deg: Some(ra.rem_euclid(360.0)),
            dec_deg: Some(dec),
            scale_estimate_arcsec_per_px: Some(scale),
            ..SolveHints::default()
        },
        time_budget: FRAME_TIME_BUDGET,
        cancel,
        hinted_only: true,
    })
}

/// What one frame's solve gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Attempt {
    /// The frame has a sky angle, or its header cannot hint a solve.
    NotAttempted,
    /// An accepted solution.
    Solved(SolveSolution),
    /// The solve ran and gave no usable answer.
    Failed,
}

/// Solve one frame from its header hints. A doubtful solution is a failure.
pub fn solve_frame(
    solver: &dyn Solver,
    path: &Path,
    meta: &CaptureMetadata,
    cancel: Option<CancelFlag>,
) -> Attempt {
    let Some(request) = hinted_request(meta, path, cancel) else { return Attempt::NotAttempted };
    match solver.solve(&request) {
        Ok(solution) if solution.confidence.is_none_or(|c| c >= MIN_CONFIDENCE) => {
            Attempt::Solved(solution)
        }
        Ok(_) => Attempt::Failed,
        Err(error) => {
            tracing::debug!(%error, path = %path.display(), "plate solve left the frame unsolved");
            Attempt::Failed
        }
    }
}

/// Frames of one run that found nothing before it stops solving: a wrong
/// hint repeats on every frame and each miss can take seconds.
const MAX_MISSES: u8 = 3;

/// The outcome of [`Library::plate_solve_frames`].
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SolveReport {
    /// Frames whose sky angle is now recorded.
    pub solved: Vec<Uuid>,
    /// Frames that were tried and stay unknown.
    pub failed: Vec<Uuid>,
    /// Frames that needed no solve or cannot hint one.
    pub skipped: Vec<Uuid>,
    /// The first reason a session's result was refused, when one was.
    pub refused: Option<String>,
}

impl Library {
    /// Solve the frames in `asset_ids` that are lights without a sky angle
    /// and record each solved angle as a catalog correction with source
    /// `heuristic_suggestion` and the solver's confidence. Header angles are
    /// never replaced. A frame that cannot be solved stays unknown, so
    /// grouping stays fail-closed.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read. A session whose
    /// regroup is refused (an open Project holds it) is reported in
    /// [`SolveReport::refused`] and its frames stay unknown.
    pub async fn plate_solve_frames(
        &self,
        solver: Arc<dyn Solver>,
        asset_ids: &BTreeSet<Uuid>,
        cancel: Option<CancelFlag>,
    ) -> Result<SolveReport, LibraryError> {
        let mut report = SolveReport::default();
        for held in self.catalog().sessions_holding(asset_ids).await? {
            if cancel.as_ref().is_some_and(CancelFlag::is_cancelled) {
                break;
            }
            if let Err(error) = self
                .plate_solve_session(
                    &solver,
                    held.session_id,
                    asset_ids,
                    cancel.clone(),
                    &mut report,
                )
                .await
            {
                tracing::warn!(%error, session = %held.session_id, "plate solve result refused");
                report.refused.get_or_insert_with(|| error.to_string());
            }
        }
        Ok(report)
    }

    /// The lights of `assets` named in `only` that have no sky angle, with
    /// the file each is read from. The rest go to `report.skipped`.
    async fn solvable<'a>(
        &self,
        assets: &'a [Asset],
        only: &BTreeSet<Uuid>,
        report: &mut SolveReport,
    ) -> Result<Vec<(&'a Asset, PathBuf)>, LibraryError> {
        let mut todo = Vec::new();
        let mut roots: HashMap<Uuid, Option<PathBuf>> = HashMap::new();
        for asset in assets.iter().filter(|asset| only.contains(&asset.id)) {
            let light = matches!(
                asset.effective.image_type_evidence(),
                ImageTypeEvidence::Known(FrameType::Light)
            );
            if !light
                || asset.effective.sky_rotation_deg.is_some()
                || asset.availability != Availability::Available
            {
                report.skipped.push(asset.id);
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = roots.entry(asset.location_id)
            {
                let location = self.catalog().location(asset.location_id).await?;
                slot.insert(location.path.to_path_buf().ok());
            }
            let root = roots[&asset.location_id].as_ref();
            if let (Some(root), Ok(relative)) = (root, asset.relative_path.relative_path()) {
                todo.push((asset, root.join(relative)));
            } else {
                report.skipped.push(asset.id);
            }
        }
        Ok(todo)
    }

    async fn plate_solve_session(
        &self,
        solver: &Arc<dyn Solver>,
        session_id: Uuid,
        only: &BTreeSet<Uuid>,
        cancel: Option<CancelFlag>,
        report: &mut SolveReport,
    ) -> Result<(), LibraryError> {
        let detail = self.catalog().session(session_id).await?;
        let todo = self.solvable(&detail.assets, only, report).await?;
        let jobs: Vec<(Uuid, PathBuf, CaptureMetadata)> = todo
            .iter()
            .map(|(asset, path)| (asset.id, path.clone(), asset.effective.clone()))
            .collect();
        let solver = Arc::clone(solver);
        let results = blocking(move || Ok(solve_all(&*solver, jobs, cancel.as_ref()))).await?;
        let mut expected = Vec::new();
        let mut corrections = Vec::new();
        let mut confidence = BTreeMap::new();
        for (id, attempt) in results {
            match attempt {
                Attempt::NotAttempted => report.skipped.push(id),
                Attempt::Failed => report.failed.push(id),
                Attempt::Solved(solution) => {
                    let Some((asset, _)) = todo.iter().find(|(asset, _)| asset.id == id) else {
                        continue;
                    };
                    expected.push(ExpectedAsset {
                        asset_id: id,
                        decision_revision: asset.decision_revision,
                        fingerprint: asset.fingerprint.clone(),
                    });
                    corrections.push(CorrectionInput {
                        asset_id: id,
                        field: SKY_ROTATION_FIELD.to_owned(),
                        value: serde_json::json!(solution.rotation_deg),
                    });
                    confidence.insert(id, solution.confidence.unwrap_or(1.0));
                }
            }
        }
        if corrections.is_empty() {
            return Ok(());
        }
        self.refuse_undeliverable(&expected, &corrections, None).await?;
        let margins = self.framing_margins().await?;
        let fields = self.rig_fields().await?;
        let outcome = self
            .catalog()
            .apply_suggested_corrections(
                session_id,
                &expected,
                &corrections,
                &confidence,
                OnRigs { margins: &margins, fields: &fields, memo: None },
            )
            .await;
        match outcome {
            Ok(outcome) => {
                report.solved.extend(expected.iter().map(|item| item.asset_id));
                if let Err(error) = self.refresh_sessions(&outcome).await {
                    tracing::warn!(%error, "sessions not refreshed after a plate solve");
                }
                Ok(())
            }
            Err(error) => {
                report.failed.extend(expected.iter().map(|item| item.asset_id));
                Err(error)
            }
        }
    }
}

/// Solve each job in order. After [`MAX_MISSES`] misses, or a cancel, the
/// rest are not attempted.
fn solve_all(
    solver: &dyn Solver,
    jobs: Vec<(Uuid, PathBuf, CaptureMetadata)>,
    cancel: Option<&CancelFlag>,
) -> Vec<(Uuid, Attempt)> {
    let mut misses = 0_u8;
    let mut out = Vec::with_capacity(jobs.len());
    for (id, path, meta) in jobs {
        let stop = misses >= MAX_MISSES || cancel.is_some_and(CancelFlag::is_cancelled);
        let attempt = if stop {
            Attempt::NotAttempted
        } else {
            solve_frame(solver, &path, &meta, cancel.cloned())
        };
        if attempt == Attempt::Failed {
            misses += 1;
        }
        out.push((id, attempt));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::{Parity, SolveError};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fake {
        result: Result<f64, SolveError>,
        confidence: Option<f64>,
        calls: AtomicUsize,
        last: std::sync::Mutex<Option<SolveRequest>>,
    }

    impl Fake {
        fn new(result: Result<f64, SolveError>, confidence: Option<f64>) -> Self {
            Self {
                result,
                confidence,
                calls: AtomicUsize::new(0),
                last: std::sync::Mutex::default(),
            }
        }
    }

    impl Solver for Fake {
        fn solve(&self, req: &SolveRequest) -> Result<SolveSolution, SolveError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            *self.last.lock().unwrap() = Some(req.clone());
            req.validate()?;
            let rotation_deg = self.result.clone()?;
            Ok(SolveSolution {
                ra_deg: 0.0,
                dec_deg: 0.0,
                pixel_scale_arcsec_per_px: 1.0,
                rotation_deg,
                parity: Parity::Normal,
                field_size_deg: None,
                solver_id: "fake".into(),
                match_count: Some(40),
                confidence: self.confidence,
            })
        }
    }

    fn frame() -> CaptureMetadata {
        CaptureMetadata {
            ra_deg: Some(83.8),
            dec_deg: Some(-5.4),
            width: Some(3000),
            height: Some(2000),
            focal_length_mm: Some(500.0),
            pixel_size_um: Some(3.76),
            binning_x: Some(2),
            ..CaptureMetadata::default()
        }
    }

    fn attempt(solver: &Fake, meta: &CaptureMetadata) -> Attempt {
        solve_frame(solver, Path::new("a.fits"), meta, None)
    }

    #[test]
    fn missing_angle_is_solved_from_header_hints() {
        let solver = Fake::new(Ok(123.5), Some(1.0));
        let Attempt::Solved(solution) = attempt(&solver, &frame()) else { panic!("not solved") };
        assert!((solution.rotation_deg - 123.5).abs() < f64::EPSILON);
        let sent = solver.last.lock().unwrap().clone().unwrap();
        assert!(sent.hinted_only);
        // 206.2648 * 3.76 * 2 / 500
        let scale = sent.hints.scale_estimate_arcsec_per_px.unwrap();
        assert!((scale - 3.102_226).abs() < 1e-4, "{scale}");
        assert_eq!((sent.hints.ra_deg, sent.hints.dec_deg), (Some(83.8), Some(-5.4)));
    }

    #[test]
    fn header_angle_is_never_solved_over() {
        let solver = Fake::new(Ok(10.0), Some(1.0));
        let meta = CaptureMetadata { sky_rotation_deg: Some(42.0), ..frame() };
        assert_eq!(attempt(&solver, &meta), Attempt::NotAttempted);
        assert_eq!(solver.calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn frame_without_pointing_or_optics_is_not_attempted() {
        for strip in [
            |m: &mut CaptureMetadata| m.ra_deg = None,
            |m: &mut CaptureMetadata| m.focal_length_mm = None,
            |m: &mut CaptureMetadata| m.pixel_size_um = None,
            |m: &mut CaptureMetadata| m.width = None,
        ] {
            let solver = Fake::new(Ok(10.0), Some(1.0));
            let mut meta = frame();
            strip(&mut meta);
            assert_eq!(attempt(&solver, &meta), Attempt::NotAttempted);
            assert_eq!(solver.calls.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn failed_or_doubtful_solve_is_a_failure() {
        for solver in [
            Fake::new(Err(SolveError::NoSolution), None),
            Fake::new(Err(SolveError::Timeout), None),
            Fake::new(Ok(10.0), Some(0.5)),
        ] {
            assert_eq!(attempt(&solver, &frame()), Attempt::Failed);
        }
    }
}
