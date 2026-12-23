// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    // ── Routing ──────────────────────────────────────────────────────────────

    /// Route every preview item from its recorded evidence: holds, duplicates,
    /// destination location and templated path, collisions, and the light's
    /// confirmed rig with any unknown FILTER value. A light's `{target}` is
    /// its session's Target, its sessions split within `margins`; never
    /// OBJECT (D-W129).
    pub(super) async fn route(
        &self,
        source_id: Option<Uuid>,
        operation_id: Uuid,
        choices: &[ImportChoice],
        margins: &FramingMargins,
        targets: (u64, &[TargetCandidate]),
        items: &mut [ImportItemRecord],
    ) -> Result<(), LibraryError> {
        let locations = self.active_locations().await?;
        let mut context = RouteContext {
            writable: destination_writability(&locations).await?,
            locations,
            imported: match source_id {
                Some(source) => self.catalog().imported_from_source(source, operation_id).await?,
                None => HashMap::new(),
            },
            choices,
            first_copy: HashMap::new(),
            claimed: HashMap::new(),
            rigs: HashMap::new(),
            versions: HashMap::new(),
            cameras: self.catalog().cameras().await?,
        };
        let mut placing = Vec::new();
        for (index, record) in items.iter_mut().enumerate() {
            if let Some(frame_type) = self.route_item(record, &mut context).await? {
                placing.push((index, frame_type));
            }
        }
        let to_place: HashSet<u32> =
            placing.iter().map(|&(index, _)| items[index].item.seq).collect();
        let formed = review::sessions(items, margins, |record| to_place.contains(&record.item.seq));
        let targets = self.session_targets(&formed, false, targets);
        let mut target_of: HashMap<u32, &TargetCandidate> = HashMap::new();
        for (formed, (target, _recommended, _chosen)) in formed.iter().zip(&targets) {
            if let Some(target) = target {
                target_of.extend(formed.session.items.iter().map(|seq| (*seq, target)));
            }
        }
        for (index, frame_type) in placing {
            let record = &mut items[index];
            let target = target_of.get(&record.item.seq).copied();
            record.item.target_id = target.map(|target| target.id);
            let target = target.map(|target| target.designation.as_str());
            match self.place(record, frame_type, target, &mut context).await? {
                Some(hold) => hold.apply(&mut record.item),
                None => record.item.phase = ImportItemPhase::Ready,
            }
        }
        Ok(())
    }

    /// Hold the item, or return the frame type it is placed as.
    pub(super) async fn route_item(
        &self,
        record: &mut ImportItemRecord,
        context: &mut RouteContext<'_>,
    ) -> Result<Option<NamingFrameType>, LibraryError> {
        clear_route(&mut record.item);
        record.item.phase = if record.item.excluded && decision::left_out(record) {
            ImportItemPhase::Excluded
        } else if record.item.excluded {
            // Left out, and changed since: held until answered for the file
            // as it is now, never imported unasked.
            record.item.block = Some(ImportBlock::ChangedSinceLeftOut);
            ImportItemPhase::Blocked
        } else if record.item.block.is_some() {
            ImportItemPhase::Blocked
        } else {
            ImportItemPhase::Settling
        };
        if record.item.phase != ImportItemPhase::Settling {
            return Ok(None);
        }
        let (Some(evidence), Some(metadata)) = (&record.evidence, &record.metadata) else {
            return Ok(None);
        };
        let Some(sha256) = evidence.sha256.as_deref() else { return Ok(None) };
        if let Some(hold) = self.existing_copy(&record.item, sha256, metadata, context).await? {
            hold.apply(&mut record.item);
            return Ok(None);
        }
        let Some(frame_type) = record.item.frame_type() else {
            record.item.phase = ImportItemPhase::Unclassified;
            return Ok(None);
        };
        if frame_type == NamingFrameType::Light {
            let (mut rig, unknown) = self.light_rig(metadata, &mut context.rigs).await?;
            if let Some(rig) = &mut rig {
                let versions = match context.versions.entry(rig.equipment_id) {
                    std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(self.catalog().rig_versions(rig.equipment_id).await?)
                    }
                };
                rig.version_id =
                    platevault_model::RigVersion::for_night(versions, observing_night(metadata))
                        .map(|version| version.id);
            }
            record.item.rig = rig;
            record.item.unknown_filter = unknown;
        }
        record.item.camera = camera_question(record, &context.cameras, false);
        Ok(Some(frame_type))
    }

    /// A copy of these bytes the library or this import already has: a frame
    /// imported from the saved source, a library frame, or an earlier file.
    pub(super) async fn existing_copy(
        &self,
        item: &ImportItem,
        sha256: &str,
        metadata: &CaptureMetadata,
        context: &mut RouteContext<'_>,
    ) -> Result<Option<Hold>, LibraryError> {
        if let Some(operation_id) = context.imported.get(sha256) {
            return Ok(Some(Hold::Duplicate(ImportDuplicate::SameSource {
                operation_id: *operation_id,
            })));
        }
        match self.indexed_copy(sha256, item.size_bytes, metadata).await? {
            IndexedCopy::Found(asset_id) => {
                return Ok(Some(Hold::Duplicate(ImportDuplicate::IndexedFrame { asset_id })));
            }
            IndexedCopy::Unproven(asset_id, detail) => {
                return Ok(Some(Hold::Block(ImportBlock::DuplicateUnproven { asset_id, detail })));
            }
            IndexedCopy::None => {}
        }
        if let Some((seq, source_path)) = context.first_copy.get(sha256) {
            let duplicate =
                ImportDuplicate::SameImport { seq: *seq, source_path: source_path.clone() };
            return Ok(Some(Hold::Duplicate(duplicate)));
        }
        context.first_copy.insert(sha256.to_owned(), (item.seq, item.source_path.clone()));
        Ok(None)
    }

    /// Route a typed item to its role's location and templated path, held
    /// when the location is missing, unchosen or unwritable, the template
    /// refuses it, or its destination is taken. `{target}` is `target`, the
    /// light's session's Target; OBJECT never fills it (D-W129).
    pub(super) async fn place(
        &self,
        record: &mut ImportItemRecord,
        frame_type: NamingFrameType,
        target: Option<&str>,
        context: &mut RouteContext<'_>,
    ) -> Result<Option<Hold>, LibraryError> {
        let (Some(evidence), Some(metadata)) = (&record.evidence, &record.metadata) else {
            return Err(missing_evidence(&record.item));
        };
        let size_bytes = evidence.fingerprint.size_bytes;
        let sha256 = evidence.sha256.clone().ok_or_else(|| missing_evidence(&record.item))?;
        let mut naming = naming_metadata(metadata, frame_type);
        naming.target = target.map(str::to_owned);
        let item = &mut record.item;
        let role = role_of(frame_type);
        item.role = Some(role);
        let location = match chosen_location(&context.locations, context.choices, role) {
            Ok(location) => location.clone(),
            Err(block) => return Ok(Some(Hold::Block(block))),
        };
        item.destination_location_id = Some(location.id);
        if let Some(Writability::NotWritable { detail }) = context.writable.get(&location.id) {
            let detail = detail.clone();
            let block = ImportBlock::DestinationUnwritable { location_id: location.id, detail };
            return Ok(Some(Hold::Block(block)));
        }
        let resolution = match self.destination_naming(frame_type, &naming).await {
            Ok(Rendered::Named(resolution)) => resolution,
            // Held, keeping the left-out token names on the row (FR-07).
            Ok(Rendered::Empty { omitted }) => {
                let detail = names_no_folder(frame_type, &omitted);
                item.omitted = omitted;
                return Ok(Some(Hold::Block(ImportBlock::Naming { detail })));
            }
            Err(
                LibraryError::InvalidInput(detail)
                | LibraryError::InvalidField { message: detail, .. },
            ) => {
                return Ok(Some(Hold::Block(ImportBlock::Naming { detail })));
            }
            Err(error) => return Err(error),
        };
        let source = item.source_path.to_path_buf()?;
        let name = source.file_name().ok_or_else(|| {
            LibraryError::InvalidInput(format!("{} names no file", source.display()))
        })?;
        let mut relative = PathBuf::new();
        for segment in resolution.relative_path.split('/').filter(|part| !part.is_empty()) {
            relative.push(segment);
        }
        relative.push(name);
        item.destination_path = Some(NativePath::from_path(&relative));
        item.fallbacks = resolution.fallbacks;
        item.omitted = resolution.omitted;
        let destination = location.path.to_path_buf()?.join(&relative);
        if let Some(seq) = context.claimed.get(&destination) {
            return Ok(Some(Hold::Block(ImportBlock::CollidesWithItem { seq: *seq })));
        }
        let (probe_path, digest) = (destination.clone(), sha256);
        let path = NativePath::from_path(&destination);
        match blocking(move || Ok(occupant(&probe_path, size_bytes, &digest))).await? {
            Occupant::Vacant => {
                context.claimed.insert(destination, item.seq);
                Ok(None)
            }
            Occupant::Same => Ok(Some(Hold::Duplicate(ImportDuplicate::AtDestination { path }))),
            Occupant::Different => Ok(Some(Hold::Block(ImportBlock::Collision { path }))),
        }
    }

    /// Whether a library frame holds these bytes. A recorded digest decides;
    /// an unhashed frame of the same size and DATE-OBS is hashed (and its
    /// digest bound) to prove it either way.
    pub(super) async fn indexed_copy(
        &self,
        sha256: &str,
        size_bytes: u64,
        metadata: &CaptureMetadata,
    ) -> Result<IndexedCopy, LibraryError> {
        let candidates = self
            .catalog()
            .content_candidates(sha256, size_bytes, metadata.date_obs.as_deref())
            .await?;
        let mut unproven = None;
        for (asset_id, digest) in candidates {
            match digest {
                Some(digest) if digest == sha256 => return Ok(IndexedCopy::Found(asset_id)),
                Some(_) => {}
                None => {
                    match self.catalog().verify_digest(asset_id, InventoryProbe::default()).await {
                        Ok(evidence) if evidence.sha256 == sha256 => {
                            return Ok(IndexedCopy::Found(asset_id));
                        }
                        Ok(_) => {}
                        Err(error) => {
                            unproven = unproven.or_else(|| Some((asset_id, error.to_string())));
                        }
                    }
                }
            }
        }
        Ok(unproven.map_or(IndexedCopy::None, |(asset_id, detail)| {
            IndexedCopy::Unproven(asset_id, detail)
        }))
    }

    /// The light's confirmed rig, when its camera and telescope name exactly
    /// one, and its FILTER value when no filter on that rig matches it.
    pub(super) async fn light_rig(
        &self,
        metadata: &CaptureMetadata,
        rigs: &mut HashMap<(String, Option<String>), Option<(ImportRig, RigFilters)>>,
    ) -> Result<(Option<ImportRig>, Option<UnknownFilter>), LibraryError> {
        let Some(camera) = trimmed(metadata.camera.as_deref()) else { return Ok((None, None)) };
        let key = (camera, trimmed(metadata.telescope.as_deref()));
        if !rigs.contains_key(&key) {
            let confirmed = self.catalog().confirmed_rigs_for(&key.0, key.1.as_deref()).await?;
            let rig = match confirmed.as_slice() {
                [(equipment_id, name)] => {
                    let filters = self.catalog().rig_filters(*equipment_id).await?;
                    Some((
                        ImportRig {
                            equipment_id: *equipment_id,
                            name: name.clone(),
                            version_id: None,
                        },
                        filters,
                    ))
                }
                _ => None,
            };
            rigs.insert(key.clone(), rig);
        }
        let Some((rig, filters)) = rigs.get(&key).cloned().flatten() else {
            return Ok((None, None));
        };
        let mut unmatched = trimmed(metadata.filter.as_deref())
            .filter(|value| !filters.filters.iter().any(|filter| filter.matches(value)));
        // The user's own aliases are read only for a value the shared table does not place.
        if let Some(value) = &unmatched {
            let aliases = self.catalog().filter_aliases().await?;
            if filters.filters.iter().any(|filter| filter.matches_in(&aliases, value)) {
                unmatched = None;
            }
        }
        let unknown = unmatched.map(|value| UnknownFilter {
            equipment_id: rig.equipment_id,
            rig_name: rig.name.clone(),
            value,
        });
        Ok((Some(rig), unknown))
    }

    pub(super) async fn active_locations(&self) -> Result<Vec<Location>, LibraryError> {
        let mut locations = self.catalog().list_locations().await?;
        locations.retain(|location| {
            location.lifecycle == LocationLifecycle::Active
                && location.role != LocationRole::Results
        });
        Ok(locations)
    }
}
