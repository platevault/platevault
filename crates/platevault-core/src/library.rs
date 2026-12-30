// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Application operations over the clean catalog. Image paths are read-only.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;
use tokio::sync::{broadcast, Mutex};
use uuid::Uuid;

use crate::frame_review::FrameReview;
#[cfg(test)]
use crate::grouping::Intake;
use crate::grouping::{OnRigs, PairMemo};
use crate::import::mounted_root;
use crate::inventory;
use crate::patched_copy::{self, EntryFrame};
use crate::projects::{CalibrationReferences, ProjectReferences, ViewReferences};
use crate::targets::{
    SesameTargetResolver, SimbadConfig, SimbadTargetResolver, TargetAssessment, TargetIndex,
    TargetQuery, TargetSearchHit,
};
use crate::{
    AssetReference, AssociationKind, AssociationState, Availability, CorrectionInput,
    DuplicateScanTrigger, ExpectedAsset, FileIdentity, FramingMargins, ImportHashProgress,
    LibraryError, Location, LocationLifecycle, LocationRole, LookupProvider, NativePath,
    ObservationFingerprint, ReferenceKind, RemapReview, RetireReview, Revision, ScanOperation,
    ScanOptions, ScanState, StorageSettings, TargetCandidate,
};
use persistence_library::{
    Catalog, CorrectionOutcome, CorrectionPreview, LocationFailure, LocationReferences,
    LocationRegistration, SessionDetail, SessionQuery, SourceProbe, SuggestedAssociation,
    TrashedAsset, TrashedFrame,
};

mod assessment;
mod availability;
mod correction;

/// What [`AssetReferences::references_to`] returns.
pub type ReferencesFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<AssetReference>, LibraryError>> + Send + 'a>>;

/// The seam PRJ (Projects), VSEL (Views) and CAL (calibration pins) implement for the
/// records that hold library asset ids.
/// Retire location reads every registered source to name those records in its
/// review, and reads them again on confirmation, refusing when they changed. The
/// library never writes them: a retired copy stays in them, reading Retired.
pub trait AssetReferences: Send + Sync + 'static {
    /// The kind of record this source holds.
    fn kind(&self) -> ReferenceKind;
    /// Every record that holds any of `assets`, each naming which of them.
    fn references_to<'a>(&'a self, assets: &'a BTreeSet<Uuid>) -> ReferencesFuture<'a>;
}

pub struct Library {
    /// Patched-copy entry refusals established by recent correction previews.
    /// Cache misses at confirm repeat validation; the bounded eviction is safe.
    patched_entry_refusals: Mutex<PatchedEntryRefusalCache>,
    catalog: Arc<Catalog>,
    targets: Arc<TargetIndex>,
    /// SIMBAD at the launch endpoint, or the default one.
    simbad: SimbadTargetResolver,
    /// CDS Sesame at its default endpoint.
    sesame: SesameTargetResolver,
    /// A launch endpoint was configured: it serves lookups until the user
    /// saves a lookup setting (revision 0), so a dev or test endpoint works
    /// without one.
    launch_endpoint: bool,
    saved_targets: Mutex<Option<(u64, Arc<Vec<TargetCandidate>>)>>,
    scans: Mutex<HashMap<Uuid, ScanControl>>,
    /// Held while a duplicate scan runs, so two never hash at once.
    duplicate_scans: Mutex<()>,
    progress: broadcast::Sender<ScanOperation>,
    /// The id of each duplicate scan whose start or settlement was saved.
    activity_changes: broadcast::Sender<Uuid>,
    /// The id of each location whose registration, path or lifecycle changed
    /// through this library (register, reselect, remap, retire).
    location_changes: broadcast::Sender<Uuid>,
    /// Each file an import preview or recheck hashed (STO-IMP-FR-06).
    pub(crate) import_hashing: broadcast::Sender<ImportHashProgress>,
    /// The id of each location whose recorded paths changed through this
    /// library outside a scan ([`Library::subscribe_recorded_paths`]).
    recorded_paths: broadcast::Sender<Uuid>,
    references: tokio::sync::RwLock<Vec<Arc<dyn AssetReferences>>>,
    pub(crate) planning: Mutex<crate::observing_plans::PlanningRuntime>,
    frame_review: FrameReview,
    /// The issued Undo entries (063 FR-029).
    undo: crate::undo::Journal,
    /// The plate-solver backend; none until its catalogue is ready. Import
    /// uses it when `WorkflowSettings::plate_solve.auto` is on, and the
    /// Plate solve action always.
    plate_solver: std::sync::RwLock<Option<Arc<dyn crate::solver::Solver>>>,
    /// Test-only: the next N assessments are refused as if a concurrent writer
    /// had committed between the session read and the record.
    /// Test-only counters for patched-copy entry-check I/O boundaries.
    #[cfg(test)]
    patched_entry_header_reads: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    forced_conflicts: std::sync::atomic::AtomicUsize,
}

#[derive(Clone)]
pub(crate) struct PatchedEntryRefusalBasis {
    expected: Vec<ExpectedAsset>,
    corrections: Vec<CorrectionInput>,
    refusals: HashMap<(Uuid, String), Option<crate::PatchRefusal>>,
}

/// Maximum number of correction previews whose refusal basis stays cached.
/// Older previews remain confirmable; a cache miss repeats validation.
const PATCHED_ENTRY_REFUSAL_CACHE_CAPACITY: usize = 64;

struct PatchedEntryRefusalCache {
    entries: HashMap<Uuid, PatchedEntryRefusalBasis>,
    insertion_order: VecDeque<Uuid>,
}

impl PatchedEntryRefusalCache {
    fn new() -> Self {
        Self { entries: HashMap::new(), insertion_order: VecDeque::new() }
    }

    fn insert(&mut self, preview_id: Uuid, basis: PatchedEntryRefusalBasis) {
        if let std::collections::hash_map::Entry::Occupied(mut entry) =
            self.entries.entry(preview_id)
        {
            entry.insert(basis);
            return;
        }

        if self.entries.len() == PATCHED_ENTRY_REFUSAL_CACHE_CAPACITY {
            if let Some(oldest) = self.insertion_order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(preview_id, basis);
        self.insertion_order.push_back(preview_id);
    }

    fn remove(&mut self, preview_id: &Uuid) -> Option<PatchedEntryRefusalBasis> {
        let basis = self.entries.remove(preview_id)?;
        if let Some(index) = self.insertion_order.iter().position(|id| id == preview_id) {
            self.insertion_order.remove(index);
        }
        Some(basis)
    }
}

/// Re-reads of one session before a conflicting assessment is reported.
const ASSESSMENT_ATTEMPTS: usize = 3;
/// Duplicate candidates hashed and bound per catalog transaction.
const COPY_CHUNK: usize = 16;

struct ScanControl {
    canceled: Arc<AtomicBool>,
    pending_failure: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LibrarySession {
    pub detail: SessionDetail,
    pub target_assessments: Vec<TargetAssessment>,
    /// The Target the session resolves to now: the one a membership add must
    /// name (a confirmation, else the one Target holding every pointing).
    /// `None` where it has none or several candidates.
    pub current_target: Option<Uuid>,
}

/// A committed metadata correction plus the outcome of re-deriving the target
/// suggestions of the resulting sessions (those holding a corrected asset and every
/// regroup successor).
///
/// The correction is durable whether or not the refresh succeeds. A failed refresh,
/// including a session another writer kept changing through every re-read, is
/// reported here; the catalog's fail-closed `NeedsReview` state stays in place and
/// the next scan or correction retries it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ConfirmedCorrection {
    #[serde(flatten)]
    pub outcome: CorrectionOutcome,
    pub association_refresh: Option<crate::ErrorResponse>,
}

/// The inventory's source probe. Each probe holds the volume probes of one
/// run of reads (`inventory::VolumeCache`): clone it across the reads of a
/// run so each root's volume is probed once, and create a new one per run.
#[derive(Clone, Default)]
pub struct InventoryProbe {
    volumes: Arc<inventory::VolumeCache>,
}

impl persistence_library::SourceProbe for InventoryProbe {
    fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint, LibraryError> {
        inventory::probe_fingerprint_in(path, &*self.volumes)
    }

    fn root_identity(&self, location: &Location) -> Result<FileIdentity, LibraryError> {
        inventory::validate_location_root_in(location, &*self.volumes)
    }
}

impl Library {
    /// Open a fresh-schema catalog and load the offline target dataset, with
    /// the catalog's Projects and calibration pins registered as reference
    /// sources. Interrupted scan recovery is owned by the catalog.
    ///
    /// # Errors
    /// Returns catalog persistence, seed validation or provider configuration errors.
    pub async fn open(
        path: &Path,
        provider: Option<&SimbadConfig>,
    ) -> Result<Arc<Self>, LibraryError> {
        Self::open_with_lookup(path, provider, None).await
    }

    /// [`Self::open`] with the test seams of `check` in import recovery.
    ///
    /// # Errors
    /// As [`Self::open`].
    pub async fn open_checked(
        path: &Path,
        check: crate::import::ImportCheck,
    ) -> Result<Arc<Self>, LibraryError> {
        Box::pin(Self::open_inner(path, None, None, check)).await
    }

    /// [`Self::open`] with the CDS Sesame endpoint as well; `None` keeps the
    /// default CDS endpoint.
    ///
    /// # Errors
    /// As [`Self::open`].
    pub async fn open_with_lookup(
        path: &Path,
        provider: Option<&SimbadConfig>,
        sesame: Option<&SimbadConfig>,
    ) -> Result<Arc<Self>, LibraryError> {
        Box::pin(Self::open_inner(path, provider, sesame, crate::import::ImportCheck::default()))
            .await
    }

    async fn open_inner(
        path: &Path,
        provider: Option<&SimbadConfig>,
        sesame: Option<&SimbadConfig>,
        check: crate::import::ImportCheck,
    ) -> Result<Arc<Self>, LibraryError> {
        let catalog = Arc::new(Catalog::open(path).await?);
        let targets = blocking(TargetIndex::bundled_shared).await?;
        // Admission reads a saved Target's footprint as the scan does.
        persistence_library::footprint::register_seed_extents(targets.seed_extents());
        let launch_endpoint = provider.is_some();
        let simbad = SimbadTargetResolver::simbad(&provider.cloned().unwrap_or_default())?;
        let sesame = SesameTargetResolver::sesame(sesame)?;
        let (progress, _) = broadcast::channel(128);
        let (location_changes, _) = broadcast::channel(64);
        let (activity_changes, _) = broadcast::channel(64);
        let (import_hashing, _) = broadcast::channel(256);
        let (recorded_paths, _) = broadcast::channel(64);
        let planning =
            Mutex::new(crate::observing_plans::PlanningRuntime::new(Arc::clone(&catalog)));
        let projects: Arc<dyn AssetReferences> =
            Arc::new(ProjectReferences { catalog: Arc::clone(&catalog) });
        let calibration: Arc<dyn AssetReferences> =
            Arc::new(CalibrationReferences { catalog: Arc::clone(&catalog) });
        let views: Arc<dyn AssetReferences> =
            Arc::new(ViewReferences { catalog: Arc::clone(&catalog) });
        let frame_review = FrameReview::new(Arc::clone(&catalog));
        let library = Arc::new(Self {
            patched_entry_refusals: Mutex::new(PatchedEntryRefusalCache::new()),
            catalog,
            targets,
            simbad,
            sesame,
            launch_endpoint,
            scans: Mutex::new(HashMap::new()),
            duplicate_scans: Mutex::new(()),
            saved_targets: Mutex::new(None),
            progress,
            activity_changes,
            location_changes,
            import_hashing,
            recorded_paths,
            planning,
            references: tokio::sync::RwLock::new(vec![projects, calibration, views]),
            frame_review,
            undo: crate::undo::Journal::default(),
            plate_solver: std::sync::RwLock::new(None),
            #[cfg(test)]
            patched_entry_header_reads: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            forced_conflicts: std::sync::atomic::AtomicUsize::new(0),
        });
        // The saved file-name keyword rules apply to every scan from the start.
        library.sync_keyword_matching().await?;
        // APPLY (069, F4): restore the old View or finish installing the new
        // one for every Apply an earlier run left unsettled.
        crate::apply::reconcile(&library).await;
        // IMP (071, STO-IMP-FR-06): an import an earlier run left Running
        // reads Interrupted with Retry, as a run that stops leaves it.
        Box::pin(library.recover_imports(check)).await;
        // CAL (068, F4): match the sessions whose calibration matching an
        // earlier run left pending (LIB-FR-23, LIB-FR-25).
        library.match_calibration_after_scan().await;
        Ok(library)
    }

    #[must_use]
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Install (or with `None` remove) the plate-solver backend.
    pub fn set_plate_solver(&self, solver: Option<Arc<dyn crate::solver::Solver>>) {
        *self.plate_solver.write().unwrap_or_else(std::sync::PoisonError::into_inner) = solver;
    }

    /// The installed plate-solver backend, if its catalogue is ready.
    #[must_use]
    pub fn plate_solver(&self) -> Option<Arc<dyn crate::solver::Solver>> {
        self.plate_solver.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub(crate) fn undo_journal(&self) -> &crate::undo::Journal {
        &self.undo
    }

    /// The catalog, shared, for work that must outlive its caller.
    #[must_use]
    pub fn catalog_shared(&self) -> Arc<Catalog> {
        Arc::clone(&self.catalog)
    }

    /// Measurement runs, previews, star diagnostics and imports (spec 067).
    #[must_use]
    pub const fn frame_review(&self) -> &FrameReview {
        &self.frame_review
    }

    #[must_use]
    pub fn subscribe_scan_progress(&self) -> broadcast::Receiver<ScanOperation> {
        self.progress.subscribe()
    }

    /// The id of each duplicate scan whose start or settlement was saved from
    /// now on. A lagged receiver has missed changes and re-reads Activity.
    #[must_use]
    pub fn subscribe_activity_changes(&self) -> broadcast::Receiver<Uuid> {
        self.activity_changes.subscribe()
    }

    /// Each file an import preview or recheck hashes, as it is kept
    /// (STO-IMP-FR-06). A lagged receiver has missed files, not the total.
    #[must_use]
    pub fn subscribe_import_hashing(&self) -> broadcast::Receiver<ImportHashProgress> {
        self.import_hashing.subscribe()
    }

    /// The id of each location registered, reselected, remapped or retired
    /// from now on. A lagged receiver has missed changes and re-reads the
    /// locations.
    #[must_use]
    pub fn subscribe_location_changes(&self) -> broadcast::Receiver<Uuid> {
        self.location_changes.subscribe()
    }

    /// Publish a committed location change; nobody listening is not an error.
    fn location_changed(&self, location: Location) -> Location {
        let _ = self.location_changes.send(location.id);
        location
    }

    /// The id of each location whose recorded paths change outside a scan
    /// from now on, once per change: frames recorded Trashed there, or a
    /// record an archive moved out of or into it. A lagged receiver has missed
    /// some and re-reads every location.
    #[must_use]
    pub fn subscribe_recorded_paths(&self) -> broadcast::Receiver<Uuid> {
        self.recorded_paths.subscribe()
    }

    /// Announce that the paths the catalog records in `location` changed
    /// outside a scan ([`Library::subscribe_recorded_paths`]); nobody
    /// listening is not an error.
    pub(crate) fn recorded_paths_changed(&self, location: Uuid) {
        let _ = self.recorded_paths.send(location);
    }

    /// Record frames the storage custody moved to the OS Trash
    /// ([`Catalog::record_trashed`]), then announce the location of each
    /// ([`Library::recorded_paths_changed`]).
    ///
    /// # Errors
    /// As [`Catalog::record_trashed`].
    pub(crate) async fn record_trashed(
        &self,
        storage_operation_id: Uuid,
        frames: &[TrashedFrame],
    ) -> Result<Vec<TrashedAsset>, LibraryError> {
        let trashed = self.catalog.record_trashed(storage_operation_id, frames).await?;
        let locations: BTreeSet<Uuid> =
            trashed.iter().map(|trashed| trashed.asset.location_id).collect();
        for location in locations {
            self.recorded_paths_changed(location);
        }
        Ok(trashed)
    }

    #[must_use]
    pub fn seed_target(&self, id: Uuid) -> Option<TargetCandidate> {
        self.targets.candidate(id)
    }

    /// The bundled seed index, for the Targets list's Browse and search.
    pub(crate) fn target_index(&self) -> &TargetIndex {
        &self.targets
    }

    /// Review replacement paths without changing originals or registered paths.
    ///
    /// # Errors
    /// Refuses inaccessible/unqualified roots, stale revisions or missing byte proof.
    pub async fn review_remap(
        &self,
        location_id: Uuid,
        expected: Revision,
        proposed: NativePath,
    ) -> Result<RemapReview, LibraryError> {
        let root = proposed.to_path_buf()?;
        let observed = blocking(move || inventory::observe_root(&root)).await?;
        let probe = InventoryProbe::default();
        self.catalog
            .review_remap(
                location_id,
                expected,
                &proposed,
                &observed.identity,
                observed.volume_kind,
                probe,
            )
            .await
    }

    /// Apply a reviewed remap; see [`Catalog::apply_remap`].
    ///
    /// # Errors
    /// `Conflict`, `IdentityConflict` or `NoByteProof` leave every path unchanged.
    pub async fn apply_remap(
        &self,
        review_id: Uuid,
        expected: Revision,
    ) -> Result<Location, LibraryError> {
        let location =
            self.catalog.apply_remap(review_id, expected, InventoryProbe::default()).await?;
        Ok(self.location_changed(location))
    }

    /// Every registered location, each Active and Available one with its
    /// volume's free and used space and low-space flag probed now through
    /// the root check Import uses (Home Status, PRJ-FR-17 section 4;
    /// Settings › Locations, LIB-FR-21), low under the share the workflow
    /// settings' `storage` names. All stay unknown, never zero, for a retired
    /// or offline location and for a root or volume that cannot be read.
    ///
    /// # Errors
    /// Catalog read failures, recorded workflow settings that are not valid
    /// among them.
    pub async fn list_locations(&self) -> Result<Vec<Location>, LibraryError> {
        Ok(self.list_location_states().await?.into_iter().map(|(location, _)| location).collect())
    }

    /// `list_locations` with each location's last access failure, both read from
    /// the same location row.
    ///
    /// # Errors
    /// As `list_locations`.
    pub async fn list_location_states(
        &self,
    ) -> Result<Vec<(Location, Option<LocationFailure>)>, LibraryError> {
        let mut states = self.catalog.list_locations_with_failures().await?;
        let storage = self.catalog.workflow_settings().await?.0.storage;
        let probes: Vec<Location> = states.iter().map(|(location, _)| location.clone()).collect();
        let spaces = blocking(move || {
            Ok(probes.iter().map(|location| volume_space(location, storage)).collect::<Vec<_>>())
        })
        .await?;
        for ((location, _), space) in states.iter_mut().zip(spaces) {
            location.free_bytes = space.map(|space| space.free);
            location.used_bytes = space.map(|space| space.used);
            location.low_space = space.map(|space| space.low);
        }
        Ok(states)
    }

    /// Register a qualified native root without scanning or modifying its files.
    ///
    /// # Errors
    /// Refuses invalid roots, unknown identity, overlap or persistence failure.
    pub async fn register_location(
        &self,
        path: NativePath,
        name: String,
        role: LocationRole,
    ) -> Result<Location, LibraryError> {
        let root = path.to_path_buf()?;
        let observed = blocking(move || inventory::observe_root(&root)).await?;
        let location = self
            .catalog
            .register_location(&LocationRegistration {
                name,
                path,
                role,
                identity: observed.identity,
                volume_kind: observed.volume_kind,
            })
            .await?;
        Ok(self.location_changed(location))
    }

    /// Restore a location only when its registered volume and folder still match.
    ///
    /// # Errors
    /// Returns access, identity, stale revision or persistence errors.
    pub async fn reselect_location(
        &self,
        id: Uuid,
        expected: Revision,
        path: NativePath,
    ) -> Result<Location, LibraryError> {
        let root = path.to_path_buf()?;
        let identity = blocking(move || inventory::observe_root_identity(&root)).await?;
        let location = self.catalog.reselect_location(id, expected, &path, &identity).await?;
        Ok(self.location_changed(location))
    }

    /// Register a feature's records that hold asset ids (see [`AssetReferences`]).
    pub async fn register_references(&self, source: Arc<dyn AssetReferences>) {
        self.references.write().await.push(source);
    }

    /// Durably review Retire location, naming the Projects and calibration
    /// records of every registered source that hold its copies. No file or
    /// record changes.
    ///
    /// # Errors
    /// Returns catalog or reference-source errors; see
    /// [`Catalog::review_retire_location`].
    pub async fn review_retire_location(
        &self,
        location_id: Uuid,
    ) -> Result<RetireReview, LibraryError> {
        let references = self.read_references(location_id).await?;
        self.catalog.review_retire_location(location_id, &references).await
    }

    /// Confirm a reviewed Retire location after reading every reference again.
    /// Catalog-only: no file bytes are read or changed.
    ///
    /// # Errors
    /// `Conflict` when the review is stale, the location's availability differs
    /// from the review or a scan of the location is Running; see
    /// [`Catalog::retire_location`].
    pub async fn retire_location(
        &self,
        review_id: Uuid,
        location_id: Uuid,
        expected: Revision,
    ) -> Result<Location, LibraryError> {
        let references = self.read_references(location_id).await?;
        let location =
            self.catalog.retire_location(review_id, location_id, expected, &references).await?;
        Ok(self.location_changed(location))
    }

    async fn read_references(&self, location_id: Uuid) -> Result<LocationReferences, LibraryError> {
        let assets: BTreeSet<Uuid> =
            self.catalog.location_assets(location_id).await?.iter().map(|asset| asset.id).collect();
        let sources = self.references.read().await.clone();
        let mut references = Vec::new();
        let mut consulted = Vec::with_capacity(sources.len());
        for source in sources {
            consulted.push(source.kind());
            references.extend(source.references_to(&assets).await?);
        }
        Ok(LocationReferences { assets, references, consulted })
    }

    /// Return only after the Running operation is durably recorded.
    ///
    /// # Errors
    /// Refuses an unknown location, overlapping active scan or failed durable write.
    pub async fn start_scan(
        self: &Arc<Self>,
        location_id: Uuid,
        relative_scope: Option<NativePath>,
    ) -> Result<ScanOperation, LibraryError> {
        let operation = self.catalog.begin_scan(location_id, relative_scope.clone()).await?;
        self.supervise_scan(&operation, relative_scope, None, true).await;
        Ok(operation)
    }

    /// Scan like [`Self::start_scan`], and also rehash every frame that holds a
    /// bound digest, so a rewrite that kept its size, mtime and file id no longer
    /// passes for the bytes the digest was taken from. It reads each such file in
    /// full: run it on request or on a long interval, not on every scan.
    ///
    /// # Errors
    /// As [`Self::start_scan`].
    pub async fn start_content_verify_scan(
        self: &Arc<Self>,
        location_id: Uuid,
        relative_scope: Option<NativePath>,
    ) -> Result<ScanOperation, LibraryError> {
        let operation =
            self.catalog.begin_content_verify_scan(location_id, relative_scope.clone()).await?;
        self.supervise_scan(&operation, relative_scope, None, false).await;
        Ok(operation)
    }

    /// Supervise a new scan confined to the reviewed relative subtree.
    ///
    /// # Errors
    /// Refuses invalid scope, unknown location, concurrent scan or persistence failure.
    pub async fn retry_scope(
        self: &Arc<Self>,
        location_id: Uuid,
        scope: NativePath,
    ) -> Result<ScanOperation, LibraryError> {
        let operation = self.catalog.retry_scope(location_id, scope.clone()).await?;
        self.supervise_scan(&operation, Some(scope), None, false).await;
        Ok(operation)
    }

    /// Scan a location, or the `scope` folder of it, splitting the sessions
    /// it forms within `margins` rather than the Settings: an import indexes
    /// its lights within its own split limits (CF2, owner 2026-10-20).
    ///
    /// # Errors
    /// As [`Self::start_scan`] and [`Self::retry_scope`].
    pub(crate) async fn scan_within(
        self: &Arc<Self>,
        location_id: Uuid,
        scope: Option<NativePath>,
        margins: FramingMargins,
    ) -> Result<ScanOperation, LibraryError> {
        let operation = match &scope {
            None => self.catalog.begin_scan(location_id, None).await?,
            Some(scope) => self.catalog.retry_scope(location_id, scope.clone()).await?,
        };
        // The Import runs its own duplicate scan once it completes.
        self.supervise_scan(&operation, scope, Some(margins), false).await;
        Ok(operation)
    }

    /// `margins` split the sessions the scan forms; `None` reads the Settings.
    /// With `duplicates`, an index that completes, partly or wholly, is
    /// followed by a duplicate scan (LIB-AC-43).
    async fn supervise_scan(
        self: &Arc<Self>,
        operation: &ScanOperation,
        relative_scope: Option<NativePath>,
        margins: Option<FramingMargins>,
        duplicates: bool,
    ) {
        let canceled = Arc::new(AtomicBool::new(false));
        self.catalog.watch_cancel(operation.id, Arc::clone(&canceled));
        self.scans.lock().await.insert(
            operation.id,
            ScanControl { canceled: Arc::clone(&canceled), pending_failure: None },
        );
        let library = Arc::clone(self);
        let id = operation.id;
        tokio::spawn(async move {
            let began = std::time::Instant::now();
            tracing::info!(operation_id = %id, "scan started");
            let outcome = library.run_scan(id, relative_scope, margins, &canceled).await;
            tracing::info!(operation_id = %id, ok = outcome.is_ok(), elapsed = ?began.elapsed(), "scan ended");
            let finished = match outcome {
                Ok(()) => true,
                Err(error) => match library.catalog.scan_status(id).await {
                    Ok(recorded) if recorded.state != ScanState::Running => {
                        let _ = library.progress.send(recorded);
                        true
                    }
                    _ => {
                        if let Ok(failed) = library
                            .catalog
                            .abort_scan(id, ScanState::Failed, &error.to_string())
                            .await
                        {
                            let _ = library.progress.send(failed);
                            true
                        } else {
                            if let Some(control) = library.scans.lock().await.get_mut(&id) {
                                control.pending_failure = Some(error.to_string());
                            }
                            false
                        }
                    }
                },
            };
            if finished {
                library.scans.lock().await.remove(&id);
            }
            let indexed = matches!(
                library.catalog.scan_status(id).await.map(|scan| scan.state),
                Ok(ScanState::Completed | ScanState::Partial)
            );
            if duplicates && indexed && !canceled.load(Ordering::Acquire) {
                library.scan_duplicates(DuplicateScanTrigger::Index).await;
            }
        });
    }

    /// Run one duplicate scan over the registered library locations and
    /// record it in Activity (LIB-AC-43). Scans run one at a time; one that
    /// cannot finish is recorded Failed. Reads files only.
    pub(crate) async fn scan_duplicates(&self, trigger: DuplicateScanTrigger) {
        let _turn = self.duplicate_scans.lock().await;
        let Ok(id) = self.catalog.begin_duplicate_scan(trigger).await else {
            return;
        };
        let _ = self.activity_changes.send(id);
        if self.hash_duplicates(id).await.is_err() {
            let _ = self.catalog.fail_duplicate_scan(id).await;
        }
        let _ = self.activity_changes.send(id);
    }

    async fn hash_duplicates(&self, id: Uuid) -> Result<(), LibraryError> {
        let work = self.catalog.duplicate_scan_work(id).await?;
        // One run of reads: every chunk reuses the probe of each root's volume.
        let probe = InventoryProbe::default();
        for chunk in work.chunks(COPY_CHUNK) {
            self.catalog.hash_duplicate_candidates(id, chunk, probe.clone()).await?;
        }
        self.catalog.finish_duplicate_scan(id).await?;
        Ok(())
    }

    /// Request cancellation without claiming that the worker already stopped.
    ///
    /// # Errors
    /// Returns unknown operation, missing supervisor or persistence errors.
    pub async fn cancel_scan(&self, id: Uuid) -> Result<ScanOperation, LibraryError> {
        let operation = self.catalog.scan_status(id).await?;
        if operation.state == ScanState::Running {
            let scans = self.scans.lock().await;
            let control = scans.get(&id).ok_or_else(|| {
                LibraryError::SourceUnavailable(
                    "scan supervisor is not active; reload durable status".into(),
                )
            })?;
            control.canceled.store(true, Ordering::Release);
            let pending = control.pending_failure.clone();
            drop(scans);
            if let Some(reason) = pending {
                let failed = self.catalog.abort_scan(id, ScanState::Failed, &reason).await?;
                self.scans.lock().await.remove(&id);
                let _ = self.progress.send(failed.clone());
                return Ok(failed);
            }
        }
        // Acknowledges the request; the durable operation may still be Running.
        Ok(operation)
    }

    /// Rank the complete saved and seed candidate set using shared normalization.
    ///
    /// # Errors
    /// Returns invalid query/cone/limit or catalog read errors.
    pub async fn search_targets(
        &self,
        query: &TargetQuery,
    ) -> Result<Vec<TargetSearchHit>, LibraryError> {
        let saved = self.saved_targets().await?;
        self.targets.search(query, &saved)
    }

    /// Return explicit provider evidence from the saved lookup provider
    /// (CDS Sesame by default); local search does not require a provider.
    ///
    /// # Errors
    /// Returns invalid/unknown/ambiguous queries or `ProviderUnavailable`,
    /// which includes online lookup being off.
    pub async fn resolve_target(&self, query: &str) -> Result<TargetCandidate, LibraryError> {
        let (settings, _) = self.effective_lookup_settings().await?;
        self.resolve_target_with(&settings, query).await
    }

    /// [`Self::resolve_target`] against settings the caller already read, so
    /// one read decides both whether lookup is off and which provider asks.
    pub(crate) async fn resolve_target_with(
        &self,
        settings: &crate::LookupSettings,
        query: &str,
    ) -> Result<TargetCandidate, LibraryError> {
        if !settings.online {
            return Err(LibraryError::ProviderUnavailable(
                "online lookup is off; local target search remains available".into(),
            ));
        }
        match settings.provider {
            LookupProvider::Sesame => self.sesame.resolve(query).await,
            LookupProvider::Simbad => self.simbad.resolve(query).await,
        }
    }

    /// The lookup settings that [`Self::resolve_target`] acts on, at their
    /// saved revision. A launch endpoint serves until the user saves a
    /// setting: unsaved, it reads as online SIMBAD.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog or its saved setting can't be read.
    pub(crate) async fn effective_lookup_settings(
        &self,
    ) -> Result<(crate::LookupSettings, Revision), LibraryError> {
        let (settings, revision) = self.catalog.lookup_settings().await?;
        Ok((
            crate::lookup_provider::effective_lookup(self.launch_endpoint, settings, revision),
            revision,
        ))
    }

    /// Whether a launch endpoint serves while no lookup setting is saved.
    pub(crate) fn launch_endpoint(&self) -> bool {
        self.launch_endpoint
    }

    /// Inspect recorded membership and non-confirming target evidence.
    ///
    /// # Errors
    /// Returns `NotFound` or catalog read errors; never measures or modifies sources.
    pub async fn session(&self, id: Uuid) -> Result<LibrarySession, LibraryError> {
        let detail = self.catalog.session(id).await?;
        let frames = detail.assets.iter().map(crate::Asset::target_frame).collect::<Vec<_>>();
        let saved = self.saved_targets().await?;
        let confirmed = detail
            .associations
            .iter()
            .find(|association| {
                association.kind == AssociationKind::Target
                    && association.state == AssociationState::Confirmed
            })
            .and_then(|association| association.subject_id);
        let target_assessments = self.targets.candidates_for_session(&frames, &saved, confirmed);
        let current_target = self.catalog.session_current_target(id).await?;
        Ok(LibrarySession { detail, target_assessments, current_target })
    }

    pub(crate) async fn saved_targets(&self) -> Result<Arc<Vec<TargetCandidate>>, LibraryError> {
        Ok(self.saved_targets_at().await?.1)
    }

    /// The saved Targets with the `target_generation` they were read at.
    pub(crate) async fn saved_targets_at(
        &self,
    ) -> Result<(u64, Arc<Vec<TargetCandidate>>), LibraryError> {
        const PAGE: u32 = 1000;
        let mut cached = self.saved_targets.lock().await;
        let generation = self.catalog.target_generation().await?;
        if let Some((recorded, candidates)) = &*cached {
            if *recorded == generation {
                return Ok((generation, Arc::clone(candidates)));
            }
        }
        for _ in 0..4 {
            let before = self.catalog.target_generation().await?;
            let mut offset = 0_u32;
            let mut saved = Vec::new();
            loop {
                let page = self.catalog.list_targets(offset, PAGE).await?;
                let count = u32::try_from(page.len()).map_err(|_| {
                    LibraryError::PersistenceFailure("target page exceeds u32".into())
                })?;
                saved.extend(page.into_iter().map(|record| record.candidate));
                if count < PAGE {
                    break;
                }
                offset = offset.checked_add(count).ok_or_else(|| {
                    LibraryError::PersistenceFailure("target index exceeds u32".into())
                })?;
            }
            if self.catalog.target_generation().await? == before {
                let candidates = Arc::new(saved);
                *cached = Some((before, Arc::clone(&candidates)));
                drop(cached);
                return Ok((before, candidates));
            }
        }
        Err(LibraryError::PersistenceFailure(
            "target catalog changed repeatedly during search; retry".into(),
        ))
    }

    /// The framing margins intake splits sessions with (LIB-FR-04): the
    /// workflow settings, else their defaults. Read once per intake, so the
    /// margins in force when frames arrive set their split.
    ///
    /// # Errors
    /// Returns the catalog's read errors.
    pub async fn framing_margins(&self) -> Result<FramingMargins, LibraryError> {
        Ok(self.catalog.workflow_settings().await?.0.framing)
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, LibraryError> + Send + 'static,
) -> Result<T, LibraryError> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        LibraryError::SourceUnavailable(format!("library worker interrupted: {error}"))
    })?
}

/// A probed volume: the bytes free to the user, the bytes in use (its
/// capacity less its free blocks, as `df` counts them), and whether the
/// free bytes are low under the workflow settings' share.
#[derive(Clone, Copy)]
struct VolumeSpace {
    free: u64,
    used: u64,
    low: bool,
}

/// The volume space of an Active, Available location under `storage`;
/// `None` when the location is not probed or cannot be.
fn volume_space(location: &Location, storage: StorageSettings) -> Option<VolumeSpace> {
    if location.lifecycle != LocationLifecycle::Active
        || location.availability != Availability::Available
    {
        return None;
    }
    let root = mounted_root(location).ok()?;
    let free = fs4::available_space(&root).ok()?;
    let capacity = fs4::total_space(&root).ok().filter(|&capacity| capacity > 0)?;
    let used = capacity.saturating_sub(fs4::free_space(&root).ok()?);
    Some(VolumeSpace { free, used, low: storage.is_low(free, capacity) })
}

/// How a root that failed its identity check reads: Offline when it is gone,
/// Unreadable when access is denied, `IdentityConflict` for another volume or
/// folder; `None` for any other failure.
pub(crate) fn root_failure(error: &LibraryError) -> Option<Availability> {
    match error {
        LibraryError::Context { error, .. } => root_failure(error),
        LibraryError::IdentityConflict(_) => Some(Availability::IdentityConflict),
        LibraryError::AccessDenied(_) => Some(Availability::Unreadable),
        LibraryError::SourceUnavailable(_) | LibraryError::NotFound(_) => {
            Some(Availability::Offline)
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
pub(crate) mod fixtures;

#[cfg(test)]
mod tests;
