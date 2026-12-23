// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    /// Preview a correction and the regroup it causes under the current
    /// framing margins; nothing but the plan is recorded. A correction no
    /// patched copy can deliver is refused here, as Apply refuses it again
    /// (PREP-FR-03, D-W123): a field no header keyword carries, a cleared
    /// value the frame's header holds, or a text value FITS can't hold in
    /// the card it is written to.
    ///
    /// # Errors
    /// `CorrectionUndeliverable` naming the frame and field of such a
    /// correction; the catalog's preview errors.
    pub async fn preview_correction(
        &self,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
    ) -> Result<CorrectionPreview, LibraryError> {
        let margins = self.framing_margins().await?;
        self.preview_correction_within(expected, corrections, &margins).await
    }

    /// [`Self::preview_correction`] within `margins`: the limits a frame
    /// the correction moves out of its session starts a new one under.
    pub(crate) async fn preview_correction_within(
        &self,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        margins: &FramingMargins,
    ) -> Result<CorrectionPreview, LibraryError> {
        self.preview_correction_owned(None, expected, corrections, margins).await
    }

    /// [`Self::preview_correction_within`] by import `owner`'s worker.
    pub(crate) async fn preview_correction_owned(
        &self,
        owner: Option<Uuid>,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        margins: &FramingMargins,
    ) -> Result<CorrectionPreview, LibraryError> {
        let refusals = self.refuse_undeliverable(expected, corrections, None).await?;
        let fields = self.rig_fields().await?;
        let grouping = OnRigs { margins, fields: &fields, memo: None };
        let preview =
            self.catalog.preview_correction_as(owner, expected, corrections, grouping).await?;
        self.patched_entry_refusals.lock().await.insert(
            preview.id,
            PatchedEntryRefusalBasis {
                expected: expected.to_vec(),
                corrections: corrections.to_vec(),
                refusals,
            },
        );
        Ok(preview)
    }

    /// Confirm a reviewed correction preview, then re-derive the target suggestion
    /// of every resulting session: those holding a corrected asset and every
    /// successor of the regroup. A preview holding a correction no patched
    /// copy can deliver is refused, as its preview was.
    ///
    /// # Errors
    /// `CorrectionUndeliverable` as [`Self::preview_correction`]; the
    /// catalog's confirmation errors; a refresh failure after commit is
    /// reported in [`ConfirmedCorrection::association_refresh`] instead.
    pub async fn confirm_correction(
        &self,
        preview_id: Uuid,
        expected: &[crate::ExpectedAsset],
    ) -> Result<ConfirmedCorrection, LibraryError> {
        let margins = self.framing_margins().await?;
        self.confirm_correction_within(preview_id, expected, &margins).await
    }

    /// [`Self::confirm_correction`] within `margins`, as
    /// [`Self::preview_correction_within`].
    pub(crate) async fn confirm_correction_within(
        &self,
        preview_id: Uuid,
        expected: &[crate::ExpectedAsset],
        margins: &FramingMargins,
    ) -> Result<ConfirmedCorrection, LibraryError> {
        self.confirm_correction_owned(None, preview_id, expected, margins).await
    }

    /// [`Self::confirm_correction_within`] by import `owner`'s worker.
    pub(crate) async fn confirm_correction_owned(
        &self,
        owner: Option<Uuid>,
        preview_id: Uuid,
        expected: &[crate::ExpectedAsset],
        margins: &FramingMargins,
    ) -> Result<ConfirmedCorrection, LibraryError> {
        let preview = self.catalog.correction_preview(preview_id).await?;
        let cached = self.patched_entry_refusals.lock().await.remove(&preview_id);
        let cached = cached.filter(|basis| {
            basis.expected.len() == expected.len()
                && basis.expected.iter().all(|item| {
                    expected.iter().any(|candidate| {
                        candidate.asset_id == item.asset_id
                            && candidate.decision_revision == item.decision_revision
                            && candidate.fingerprint.equivalent(&item.fingerprint)
                    })
                })
                && basis.corrections.len() == preview.corrections.len()
                && basis.corrections.iter().zip(&preview.corrections).all(|(left, right)| {
                    left.asset_id == right.asset_id
                        && left.field == right.field
                        && left.value == right.value
                })
        });
        self.refuse_undeliverable(expected, &preview.corrections, cached).await?;
        let fields = self.rig_fields().await?;
        let grouping = OnRigs { margins, fields: &fields, memo: None };
        let outcome =
            self.catalog.confirm_correction_as(owner, preview_id, expected, grouping).await?;
        let association_refresh = match self.refresh_sessions(&outcome).await {
            Ok(()) => None,
            Err(error) => Some(error.response(Some(preview_id), None)),
        };
        Ok(ConfirmedCorrection { outcome, association_refresh })
    }

    /// The first of `corrections` no isolated patched copy can deliver, as
    /// a coded refusal naming its frame and field (PREP-FR-03, D-W123).
    /// Each corrected frame is loaded in one batch; header evidence is captured
    /// at preview and reused on confirm while the preview inputs still match.
    /// Unknown frames remain the catalog correction transaction's responsibility;
    /// cache misses, including after restart, recompute validation before confirmation.
    pub(crate) async fn refuse_undeliverable(
        &self,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        basis: Option<PatchedEntryRefusalBasis>,
    ) -> Result<HashMap<(Uuid, String), Option<crate::PatchRefusal>>, LibraryError> {
        let named: HashSet<Uuid> = expected.iter().map(|item| item.asset_id).collect();
        let correction_ids: Vec<Uuid> = corrections
            .iter()
            .filter(|item| named.contains(&item.asset_id))
            .map(|item| item.asset_id)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let entries = self.catalog.correction_entry_assets(&correction_ids).await?;
        let has_basis = basis.is_some();
        let prior = basis.map(|basis| basis.refusals).unwrap_or_default();
        let mut refusals = prior;
        let mut frames = HashMap::with_capacity(entries.len());
        for entry in entries {
            let source = entry
                .root
                .as_deref()
                .zip(entry.asset.relative_path.relative_path().ok())
                .map(|(root, relative)| root.join(relative));
            let needs_alias_read = !has_basis
                && ["telescope", "camera"].iter().any(|field| {
                    corrections
                        .iter()
                        .any(|item| item.asset_id == entry.asset.id && item.field == *field)
                });
            #[cfg(test)]
            if needs_alias_read && matches!(entry.asset.format, crate::ImageFormat::Fits) {
                self.patched_entry_header_reads.fetch_add(1, Ordering::Relaxed);
            }
            let aliases = if needs_alias_read
                && matches!(entry.asset.format, crate::ImageFormat::Fits)
            {
                source.as_deref().and_then(|path| metadata_fits::patch::hierarch_aliases(path).ok())
            } else {
                None
            };

            frames.insert(
                entry.asset.id,
                EntryFrame { observed: entry.asset.observed, hierarch_aliases: aliases },
            );
        }
        for correction in corrections {
            if !named.contains(&correction.asset_id) {
                continue;
            }
            let Some(frame) = frames.get(&correction.asset_id) else { continue };
            let key = (correction.asset_id, correction.field.clone());
            if refusals.contains_key(&key) {
                continue;
            }
            let refusal = patched_copy::entry_refusal(&correction.field, &correction.value, frame);
            refusals.insert(key, refusal);
            if let Some(refusal) = refusal {
                return Err(LibraryError::CorrectionUndeliverable {
                    identity: correction.asset_id,
                    path: None,
                    field: correction.field.clone(),
                    refusal,
                });
            }
        }
        Ok(refusals)
    }
}
