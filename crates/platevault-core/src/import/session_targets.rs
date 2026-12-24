// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    // ── Session Targets (D-W129, J31 S3) ─────────────────────────────────────

    /// A saved Target, else one of the bundled index.
    pub(super) fn known_target(
        &self,
        saved: &[TargetCandidate],
        id: Uuid,
    ) -> Option<TargetCandidate> {
        saved.iter().find(|candidate| candidate.id == id).cloned().or_else(|| self.seed_target(id))
    }

    /// The Targets the frames' pointing alone matches, by the library's
    /// target matching (inside every frame's field), nearest the mean field
    /// centre first. OBJECT is left out, so it never prefills a Target.
    pub(super) fn pointing_matches(
        &self,
        frames: &[CaptureMetadata],
        saved: &[TargetCandidate],
    ) -> Vec<TargetCandidate> {
        let pointing: Vec<CaptureMetadata> =
            frames.iter().map(|frame| CaptureMetadata { object: None, ..frame.clone() }).collect();
        let mut matched: Vec<(f64, TargetCandidate)> = self
            .target_index()
            .candidates_for_frames(&pointing, saved)
            .into_iter()
            .filter_map(|assessment| {
                let centre = assessment.evidence.iter().find_map(|evidence| match evidence {
                    EvidenceItem::Coordinates { ra_deg, dec_deg, qualified: true } => {
                        Some((*ra_deg, *dec_deg))
                    }
                    _ => None,
                })?;
                let separation =
                    crate::targets::separation_from_deg(&assessment.candidate, centre.0, centre.1)
                        .unwrap_or(f64::INFINITY);
                Some((separation, assessment.candidate))
            })
            .collect();
        matched.sort_by(|left, right| left.0.total_cmp(&right.0));
        matched.into_iter().map(|(_, candidate)| candidate).collect()
    }

    /// Each formed session's Target and recommendation. The Target is the
    /// user's choice, else the one Target its pointing matches, else
    /// Unclassified. When its pointing matches several, Unclassified stays
    /// preselected and the nearest is recommended (owner, 2026-10-20);
    /// nothing files under a recommendation until the user chooses it. Once
    /// `started`, a session shows the Target routing filed it under at Start,
    /// whatever Targets were saved since; only its name is read live.
    /// `targets` are the saved Targets with their generation. Each with
    /// whether the user's choice decides it.
    pub(super) fn session_targets(
        &self,
        formed: &[review::Formed],
        started: bool,
        (generation, saved): (u64, &[TargetCandidate]),
    ) -> Vec<(Option<TargetCandidate>, Option<TargetCandidate>, bool)> {
        formed
            .iter()
            .map(|formed| {
                if started {
                    let filed = formed.filed.and_then(|id| self.known_target(saved, id));
                    return (filed, None, formed.choice.is_some());
                }
                let mut matches = self.pointing_matches(&formed.frames, saved);
                let (prefill, recommended) = if matches.len() > 1 {
                    (None, Some(matches.swap_remove(0)))
                } else {
                    (matches.pop(), None)
                };
                let choice = formed.choice_at(generation);
                let target = match choice {
                    Some(ImportTargetChoice::Unclassified) => None,
                    Some(ImportTargetChoice::Target { target_id }) => {
                        self.known_target(saved, target_id)
                    }
                    None => prefill,
                };
                (target, recommended, choice.is_some())
            })
            .collect()
    }

    /// The formed sessions as import review shows them, each with its Target,
    /// any recommendation and its calibration, and each incoming raw set's
    /// receivers. Once `started`, calibration reads the cameras Start
    /// recorded, as the run does.
    pub(super) async fn reviewed_sessions(
        &self,
        items: &[ImportItemRecord],
        view: &ViewInputs<'_>,
        started: bool,
    ) -> Result<(Vec<ImportSession>, calibration::Shown), LibraryError> {
        let formed = review::sessions(items, view.margins, review::imported_light);
        let mut shown =
            self.import_calibration(items, &formed, view.margins, view.cameras, started).await?;
        let mut sessions = self.targeted(formed, started, view.targets);
        for (session, calibration) in
            sessions.iter_mut().zip(std::mem::take(&mut shown.calibration))
        {
            session.calibration = calibration;
        }
        Ok((sessions, shown))
    }

    /// The formed sessions as import review shows them, each with its Target
    /// and any recommendation, from the saved Targets `targets` at their
    /// generation.
    pub(super) fn targeted(
        &self,
        formed: Vec<review::Formed>,
        started: bool,
        targets: (u64, &[TargetCandidate]),
    ) -> Vec<ImportSession> {
        let targets = self.session_targets(&formed, started, targets);
        let shown = |candidate: TargetCandidate| ImportSessionTarget {
            id: candidate.id,
            designation: candidate.designation,
            common_name: candidate.common_name,
        };
        formed
            .into_iter()
            .zip(targets)
            .map(|(formed, (target, recommended, chosen))| ImportSession {
                target: target.map(shown),
                recommended: recommended.map(shown),
                target_chosen: chosen,
                ..formed.session
            })
            .collect()
    }
}
