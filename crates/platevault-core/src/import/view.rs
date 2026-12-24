// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    // ── View ─────────────────────────────────────────────────────────────────

    /// The view of a started or settled import: the margins Start recorded,
    /// with the saved Targets and cameras of now (a started import shows the
    /// Targets and cameras Start froze on its items). A preview is shown only
    /// from its token ([`Self::preview_view`]), so one reaching here is
    /// read through [`Self::import_operation`].
    pub(super) async fn import_view(
        &self,
        record: ImportRecord,
    ) -> Result<ImportOperation, LibraryError> {
        if record.state == ImportState::Previewed {
            return Box::pin(self.import_operation(record.id)).await;
        }
        let margins = self.import_margins(&record).await?;
        let (generation, saved) = self.saved_targets_at().await?;
        let cameras = self.catalog().cameras().await?;
        let view =
            ViewInputs { margins: &margins, targets: (generation, &saved), cameras: &cameras };
        self.render(record, &view).await.map(|(view, _)| view)
    }

    /// A preview as `token` shows it: rendered from the token's inputs
    /// alone. `Conflict` when the library's receivers of its raw sets are no
    /// longer the ones the token holds; the caller reads again.
    pub(super) async fn preview_view(
        &self,
        record: ImportRecord,
        token: &decision::Token,
    ) -> Result<ImportOperation, LibraryError> {
        let inputs = token.inputs();
        let view = ViewInputs {
            margins: token.margins(),
            targets: (inputs.generation, &inputs.saved),
            cameras: &inputs.cameras,
        };
        let (id, revision) = (record.id, record.revision);
        let (view, receivers) = self.render(record, &view).await?;
        if receivers != inputs.receiving {
            return Err(LibraryError::Conflict { id, current: revision, successors: Vec::new() });
        }
        Ok(view)
    }

    pub(super) async fn render(
        &self,
        mut record: ImportRecord,
        view: &ViewInputs<'_>,
    ) -> Result<(ImportOperation, HashMap<u32, String>), LibraryError> {
        let previewed = record.state == ImportState::Previewed;
        let source_availability = if previewed {
            // One observation gives both the availability shown and the
            // epoch that admits the digests beside it (STO-IMP-FR-06).
            let (epoch, seen) = self.observe(&record.source_path).await?;
            if hold_stale(&mut record.items, epoch) {
                let (source_id, id) = (record.source_id, record.id);
                self.route(
                    source_id,
                    id,
                    &record.choices,
                    view.margins,
                    view.targets,
                    &mut record.items,
                )
                .await?;
            }
            seen.against(&record.source_identity)
        } else {
            // A started import's look is recorded too: a loss it sees stops
            // the digests every preview of the folder read before it (R3').
            // Its own items keep what Start recorded; execution re-verifies.
            self.observe(&record.source_path).await?.1.against(&record.source_identity)
        };
        let locations = self.active_locations().await?;
        let margins = *view.margins;
        let (sessions, shown) = self.reviewed_sessions(&record.items, view, !previewed).await?;
        let (receiving, receivers) = (shown.receiving, shown.receivers);
        let probes = locations.clone();
        let volumes = blocking(move || {
            Ok(probes
                .iter()
                .map(|location| match mounted_root(location) {
                    Ok(root) => (fs4::available_space(&root).ok(), writability(&root)),
                    Err(error) => (None, Writability::NotWritable { detail: error.to_string() }),
                })
                .collect::<Vec<_>>())
        })
        .await?;
        let cameras = view.cameras;
        let items: Vec<ImportItem> = record
            .items
            .into_iter()
            .map(|record| {
                // In a preview the question is judged against the cameras
                // now, as Start judges it: an edited or deleted camera asks
                // again. Once started, it shows the camera Start recorded.
                if !previewed {
                    return record.item;
                }
                let camera = (record.item.phase == ImportItemPhase::Ready
                    || record.item.camera.is_some())
                .then(|| camera_question(&record, cameras, false))
                .flatten();
                ImportItem { camera, ..record.item }
            })
            .collect();
        let destinations = locations
            .iter()
            .zip(volumes)
            .map(|(location, (free_bytes, writability))| {
                let routed = items.iter().filter(|item| {
                    item.destination_location_id == Some(location.id) && counts_toward(item.phase)
                });
                let (count, bytes) = routed.fold((0_u64, 0_u64), |(count, bytes), item| {
                    (count + 1, bytes + item.size_bytes)
                });
                ImportDestination {
                    role: location.role,
                    location_id: location.id,
                    name: location.name.clone(),
                    path: location.path.clone(),
                    chosen: chosen_location(&locations, &record.choices, location.role)
                        .is_ok_and(|chosen| chosen.id == location.id),
                    items: count,
                    bytes,
                    free_bytes,
                    writability,
                }
            })
            .collect();
        Ok((
            ImportOperation {
                id: record.id,
                source_id: record.source_id,
                source_path: record.source_path,
                source_availability,
                mode: record.mode,
                state: record.state,
                revision: record.revision,
                summary: summarize(&items),
                items,
                destinations,
                sessions,
                receiving,
                split_limits: margins.split,
                split_overridden: record.split_override.is_some(),
                created_at: record.created_at,
                updated_at: record.updated_at,
                settled_at: record.settled_at,
            },
            receivers,
        ))
    }
}
