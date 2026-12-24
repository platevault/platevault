// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Master adoption (spec 068, D05, R15, R16): a durable review that hashes the
//! source and checks the destination without writing, then a confirmed
//! operation whose phases each commit before the next file effect. A failure
//! records its last phase and error and registers nothing; opening the catalog
//! turns a Running operation Interrupted, and a retry of the same review resumes
//! only from an installed copy that still holds the recorded identity and digest.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use platevault_model::{
    AdoptedMaster, AdoptionDestination, AdoptionOperation, AdoptionPhase, AdoptionReview,
    AdoptionSource, AdoptionState, Availability, CalibrationRules, CandidateRef, CaptureMetadata,
    Classification, CreatedFile, FileIdentity, ImportedSource, ItemReason, LibraryError,
    LibraryErrorCode, Location, LocationLifecycle, LocationRole, MasterOfferState, MasterOrigin,
    MasterProvenance, NativePath, ObservationFingerprint, OfferedSource, OwnCopyTrashOutcome,
    ProcessingMasterOffer, ReasonCode, RetryAction, ReviewState, ReviewedSource, Revision,
    SourcePlace, VolumeKind,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::contained_write::{self, Folder, InstallFailure, Temporary};
use super::{inventory, load_master};
use crate::{
    blocking, check_expected_assets, conflict, current_digest, db_revision, from_json, from_text,
    load_location, now, parse_uuid, path_from_key, path_key, require_active, require_revision,
    require_unchanged_contained, revision, scoped, to_json, to_text, Catalog, Result, SourceProbe,
    SourceRoot, MAX_PAGE,
};

mod adoption_io;
pub use adoption_io::*;
mod attempt;
#[allow(clippy::wildcard_imports)]
use attempt::*;
mod in_place;
mod own_copy;
pub use own_copy::*;
mod reviews;
mod run_copy;
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
pub use test_hooks::*;

pub(super) mod camera;

#[cfg(all(test, unix))]
mod tests {
    //! Faults only a unit test can inject: a corrupted install, an interruption
    //! after `installed` and `SQLITE_FULL` before registration. Each scenario
    //! uses real files below a temporary folder and a real no-follow probe.

    use std::collections::BTreeMap;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::time::UNIX_EPOCH;

    use platevault_model::{
        AdoptionDestination, AdoptionPhase, AdoptionSource, AdoptionState, Asset, CalibrationRules,
        CaptureKey, CaptureMetadata, Classification, Evaluation, ExpectedAsset, FileIdentity,
        GroupingResult, ImageFormat, InputEvidence, InputForm, InputKind, LibraryError,
        LibraryErrorCode, LightEvidence, Location, LocationRole, MasterBasis, MasterEvidence,
        NativePath, ObservationFingerprint, OwnCopyTrashOutcome, PathSensitivity, ReasonCode,
        ScanBatch, ScanFile, ScanObservation, ScanProgress, ScanState, SessionCandidate,
        VolumeIdentity,
    };
    use sha2::{Digest, Sha256};
    use uuid::Uuid;

    use super::{set_gate, set_hook, Hook, Point};
    use crate::{Catalog, InputQuery, LocationRegistration, SourceProbe};

    fn volume() -> VolumeIdentity {
        VolumeIdentity {
            filesystem: "apfs".into(),
            stable_id: Some("adoption-test-volume".into()),
            file_ids_stable: true,
            case: PathSensitivity::Sensitive,
            normalization: PathSensitivity::Sensitive,
        }
    }

    fn io(path: &Path, error: &std::io::Error) -> LibraryError {
        LibraryError::from_io(path, error)
    }

    /// The identity the product's probe records: the inode number and, on
    /// Linux, the kernel file handle.
    fn identity(path: &Path) -> Result<FileIdentity, LibraryError> {
        let metadata = std::fs::symlink_metadata(path).map_err(|error| io(path, &error))?;
        let handle = fs_file_handle_linux::of_path(path).map_err(|error| io(path, &error))?;
        let file_id = FileIdentity::unix_file_id(metadata.ino(), handle.as_deref());
        Ok(FileIdentity { volume: volume(), file_id: Some(file_id) })
    }

    /// A real no-follow probe of the temporary volume.
    struct Probe;

    impl SourceProbe for Probe {
        fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint, LibraryError> {
            let metadata = std::fs::symlink_metadata(path).map_err(|error| io(path, &error))?;
            if !metadata.is_file() {
                return Err(LibraryError::InvalidInput("not a regular file".into()));
            }
            let modified = metadata.modified().map_err(|error| io(path, &error))?;
            Ok(ObservationFingerprint {
                identity: identity(path)?,
                size_bytes: metadata.len(),
                modified_ns: i128::try_from(
                    modified.duration_since(UNIX_EPOCH).unwrap().as_nanos(),
                )
                .unwrap(),
                content_sha256: None,
            })
        }
        fn root_identity(&self, location: &Location) -> Result<FileIdentity, LibraryError> {
            identity(&location.path.to_path_buf()?)
        }
    }

    /// Classification only: a stack count above 1 on a flat is a master flat.
    /// Adoption never evaluates or matches, so those calls fail the test.
    struct Rules;

    impl CalibrationRules for Rules {
        fn classify(
            &self,
            effective: &CaptureMetadata,
            _relative_path: &NativePath,
        ) -> Option<Classification> {
            let flat = effective.image_type.as_deref()?.eq_ignore_ascii_case("flat");
            let count = effective.stack_count.filter(|count| *count > 1);
            flat.then(|| Classification {
                kind: InputKind::Flat,
                master: count.map(|count| MasterEvidence {
                    basis: MasterBasis::HeaderStackCount,
                    stack_count: Some(count),
                    detector: "unit".into(),
                }),
            })
        }
        fn evaluate(&self, _: InputKind, _: &LightEvidence, _: &InputEvidence) -> Evaluation {
            unreachable!("adoption evaluates no criterion")
        }
        fn match_session(
            &self,
            _: InputKind,
            _: &platevault_model::SessionLight,
            _: &[platevault_model::SessionInput],
            _: &platevault_model::WorkflowSettings,
        ) -> platevault_model::KindMatch {
            unreachable!("adoption matches no session")
        }
    }

    fn one_session(assets: &[Asset]) -> GroupingResult {
        let mut ids: Vec<Uuid> = assets.iter().map(|asset| asset.id).collect();
        ids.sort_unstable();
        GroupingResult {
            sessions: vec![SessionCandidate {
                key: CaptureKey("capture-v1|type=flat|night=2026-09-20@date-loc-noon".into()),
                asset_ids: ids,
                provisional: Vec::new(),
                date_basis: Some("date-loc-noon".into()),
                framing: None,
            }],
        }
    }

    struct Lib {
        dir: tempfile::TempDir,
        catalog: Catalog,
        calibration_root: PathBuf,
        calibration: Location,
        master: Asset,
    }

    async fn location(catalog: &Catalog, root: &Path, role: LocationRole) -> Location {
        std::fs::create_dir_all(root).unwrap();
        catalog
            .register_location(&LocationRegistration {
                name: root.file_name().unwrap().to_string_lossy().into_owned(),
                path: NativePath::from_path(root),
                role,
                identity: identity(root).unwrap(),
                volume_kind: platevault_model::VolumeKind::Local,
            })
            .await
            .unwrap()
    }

    /// A Results location with one Siril master flat whose observed header
    /// carries `history` bytes, and a Calibration location with `masters/`.
    async fn library(history: usize) -> Lib {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let results_root = dir.path().join("Processing");
        let results = location(&catalog, &results_root, LocationRole::Captures).await;
        let relative = "NGC7000/output/master_flat_Ha.fit";
        let path = results_root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"SIMPLE  = T / Siril master flat, 30 frames").unwrap();
        let metadata = CaptureMetadata {
            raw: BTreeMap::from([("HISTORY".to_owned(), "x".repeat(history))]),
            image_type: Some("Flat".into()),
            filter: Some("Ha".into()),
            stack_count: Some(30),
            ..CaptureMetadata::default()
        };
        let file = ScanFile {
            relative_path: NativePath::from_path(Path::new(relative)),
            fingerprint: Probe.fingerprint(&path).unwrap(),
            format: ImageFormat::Fits,
            metadata,
        };
        let operation = catalog.begin_scan(results.id, None).await.unwrap();
        let root = Probe.root_identity(&results).unwrap();
        let progress = ScanProgress { discovered: 1, metadata_read: 1, ..ScanProgress::default() };
        let batch =
            ScanBatch { files: vec![file.clone()], issues: Vec::new(), progress: progress.clone() };
        catalog.apply_scan_batch(operation.id, &root, &batch, one_session).await.unwrap();
        let observation = ScanObservation {
            location_id: results.id,
            root_identity: root,
            files: vec![file],
            issues: Vec::new(),
            complete_scopes: vec![NativePath::UnixBytes(Vec::new())],
            incomplete_scopes: Vec::new(),
            progress,
            state: ScanState::Completed,
        };
        catalog
            .finish_scan(
                operation.id,
                &observation,
                |location| Probe.root_identity(location),
                one_session,
            )
            .await
            .unwrap();
        let calibration_root = dir.path().join("Calibration");
        let calibration = location(&catalog, &calibration_root, LocationRole::Calibration).await;
        std::fs::create_dir_all(calibration_root.join("masters")).unwrap();
        let master = catalog.location_assets(results.id).await.unwrap().remove(0);
        Lib { dir, catalog, calibration_root, calibration, master }
    }

    fn source(asset: &Asset) -> AdoptionSource {
        AdoptionSource::Asset {
            asset_id: asset.id,
            expected: ExpectedAsset {
                asset_id: asset.id,
                decision_revision: asset.decision_revision,
                fingerprint: asset.fingerprint.clone(),
            },
        }
    }

    fn into(lib: &Lib, name: &str) -> AdoptionDestination {
        AdoptionDestination {
            location_id: lib.calibration.id,
            relative_path: NativePath::from_path(&Path::new("masters").join(name)),
        }
    }

    fn sha_of(path: &Path) -> String {
        hex::encode(Sha256::digest(std::fs::read(path).unwrap()))
    }

    /// Whether a handling record of the bytes `sha256` (an adopted master)
    /// exists.
    async fn handled(catalog: &Catalog, sha256: &str) -> bool {
        let mut conn = catalog.reader().await.unwrap();
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM adopted_masters WHERE content_sha256 = ?1)",
        )
        .bind(sha256)
        .fetch_one(&mut *conn)
        .await
        .unwrap()
    }

    async fn masters(catalog: &Catalog) -> usize {
        let operations =
            catalog.list_adoptions(Some(AdoptionState::Completed), 0, 0).await.unwrap();
        operations.iter().filter(|operation| operation.master.is_some()).count()
    }

    async fn reopen(lib: Lib) -> Lib {
        let Lib { dir, catalog, calibration_root, calibration, master } = lib;
        catalog.close().await.unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        Lib { dir, catalog, calibration_root, calibration, master }
    }

    #[tokio::test]
    async fn a_corrupted_install_fails_names_the_copy_and_blocks_a_retry() {
        let lib = library(16).await;
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::CorruptInstalled);
        let operation =
            Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap();

        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        assert_eq!(
            (operation.state, operation.phase),
            (AdoptionState::Failed, AdoptionPhase::Installed)
        );
        assert!(operation.master.is_none() && operation.master_id.is_none());
        let error = operation.error.clone().unwrap();
        assert_eq!(error.code, LibraryErrorCode::IdentityConflict, "{error:?}");
        assert_eq!(error.scope, Some(NativePath::from_path(&copy)), "the installed copy is named");
        assert!(operation.installed.is_some(), "the installed copy is recorded");
        assert!(copy.exists(), "the installed copy is left in place");
        assert_eq!(masters(&lib.catalog).await, 0, "nothing is registered");

        let corrupted = std::fs::read(&copy).unwrap();
        let retry = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe))
            .await
            .unwrap_err();
        assert_eq!(retry.code(), LibraryErrorCode::IdentityConflict, "{retry}");
        assert!(retry.to_string().contains("no longer hashes"), "{retry}");
        assert_eq!(std::fs::read(&copy).unwrap(), corrupted, "the retry replaced nothing");
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    #[tokio::test]
    async fn an_interrupted_adoption_resumes_by_recorded_identity_and_registers_once() {
        let lib = library(16).await;
        let source_sha =
            sha_of(&lib.dir.path().join("Processing/NGC7000/output/master_flat_Ha.fit"));
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::InterruptAfterInstalled);
        let stopped = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe))
            .await
            .unwrap_err();
        assert!(matches!(stopped, LibraryError::Canceled), "{stopped}");

        let lib = reopen(lib).await;
        let interrupted =
            lib.catalog.list_adoptions(Some(AdoptionState::Interrupted), 0, 0).await.unwrap();
        assert_eq!(interrupted.len(), 1, "opening the catalog interrupts the running adoption");
        assert_eq!(interrupted[0].phase, AdoptionPhase::Installed);
        let installed =
            interrupted[0].installed.clone().expect("the installed identity is recorded");
        assert!(interrupted[0].finished_at.is_some());

        let operation =
            Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap();
        assert_eq!(
            (operation.state, operation.phase),
            (AdoptionState::Completed, AdoptionPhase::Registered)
        );
        assert_eq!(
            operation.installed.as_ref(),
            Some(&installed),
            "resumed by the recorded identity"
        );
        assert!(operation.temporary.is_none(), "the resume copied nothing");
        let master = operation.master.unwrap();
        assert_eq!(master.fingerprint.identity, installed.identity);
        assert_eq!(master.fingerprint.content_sha256.as_deref(), Some(source_sha.as_str()));
        assert_eq!(masters(&lib.catalog).await, 1, "registered exactly once");
        assert_eq!(lib.catalog.list_adoptions(None, 0, 0).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_destination_replaced_after_an_interruption_is_refused() {
        let lib = library(16).await;
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::InterruptAfterInstalled);
        Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap_err();
        let lib = reopen(lib).await;
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let bytes = std::fs::read(&copy).unwrap();
        // The deleted copy stays open so ext4/XFS cannot hand its inode to the
        // replacement; that reuse is a documented residual not covered here.
        let _held = std::fs::File::open(&copy).unwrap();
        std::fs::remove_file(&copy).unwrap();
        std::fs::write(&copy, &bytes).unwrap();

        let error = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe))
            .await
            .unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::IdentityConflict, "{error}");
        assert_eq!(error.response(None, None).scope, Some(NativePath::from_path(&copy)));
        assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the other file is left as it was");
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    /// The observed header is large enough that the master row needs new pages.
    #[tokio::test]
    async fn sqlite_full_before_registration_records_failure_and_registers_nothing() {
        let lib = library(400_000).await;
        let sha = sha_of(&lib.dir.path().join("Processing/NGC7000/output/master_flat_Ha.fit"));
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        assert!(!handled(&lib.catalog, &sha).await, "never handled before the adoption");
        set_hook(Hook::FullBeforeRegister);
        let error = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe))
            .await
            .unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::PersistenceFailure, "{error}");

        let lib = reopen(lib).await;
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let failed = lib.catalog.list_adoptions(Some(AdoptionState::Failed), 0, 0).await.unwrap();
        assert_eq!(failed.len(), 1, "the operation reads failed after reopen");
        assert_eq!(failed[0].phase, AdoptionPhase::Verified);
        assert_eq!(failed[0].error.as_ref().unwrap().scope, Some(NativePath::from_path(&copy)));
        assert!(copy.exists(), "the installed copy is left in place");
        assert_eq!(masters(&lib.catalog).await, 0, "no master row after reopen");
        // astro_plan-00yon r6: the copy's bytes exist, but the commit that
        // would record them failed: no handling record and no master row.
        assert!(!handled(&lib.catalog, &sha).await, "no handling record without its row");

        let retried =
            Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap();
        assert_eq!(
            retried.state,
            AdoptionState::Completed,
            "an unlimited retry resumes and registers"
        );
        assert_eq!(masters(&lib.catalog).await, 1);
        assert!(handled(&lib.catalog, &sha).await, "the registered copy is a handling record");
    }

    /// CAL-AC-09: source bytes that change after the copy verified but before
    /// registration block adoption. The drifted source and the verified copy are
    /// named, the copy stays unregistered and is offered nowhere, and the review
    /// never registers while the source differs from its reviewed digest.
    #[tokio::test]
    async fn source_drift_between_copy_and_registration_registers_nothing() {
        let lib = library(16).await;
        let source_path = lib.dir.path().join("Processing/NGC7000/output/master_flat_Ha.fit");
        let reviewed_sha = sha_of(&source_path);
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::ChangeSourceBeforeRegister);
        let operation =
            Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap();
        assert_eq!(
            (operation.state, operation.phase),
            (AdoptionState::Failed, AdoptionPhase::Verified),
            "{operation:?}"
        );
        assert!(operation.master.is_none());
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let error = operation.error.expect("the drift is recorded");
        assert_eq!(error.code, LibraryErrorCode::IdentityConflict, "{error:?}");
        assert_eq!(error.scope, Some(NativePath::from_path(&copy)), "the copy is named");
        assert_eq!(operation.review_id, review.id, "the review names the drifted source");
        assert!(operation.installed.is_some(), "the verified copy is recorded, not registered");
        assert_eq!(sha_of(&copy), reviewed_sha, "the verified copy stays in place");
        assert_eq!(masters(&lib.catalog).await, 0, "nothing is registered");
        let query = InputQuery { form: Some(InputForm::Master), ..InputQuery::default() };
        assert!(
            lib.catalog.calibration_inputs(&query, &Rules).await.unwrap().is_empty(),
            "no copy is offered for reuse"
        );

        let retried = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe))
            .await
            .unwrap_err();
        assert_eq!(
            retried.code(),
            LibraryErrorCode::Conflict,
            "a new review is required: {retried}"
        );
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    /// CAL-AC-09: restoring the source bytes after a drift failure does not
    /// revive the review. The retry is refused as spent, naming the leftover
    /// copy, and registers nothing. A new review of the destination is refused
    /// naming the copy as `PlateVault`'s own (CAL-AC-08); once the copy is gone,
    /// that review copies, verifies and registers.
    #[tokio::test]
    async fn restoring_the_source_after_drift_does_not_revive_the_review() {
        let lib = library(16).await;
        let source_path = lib.dir.path().join("Processing/NGC7000/output/master_flat_Ha.fit");
        let original = std::fs::read(&source_path).unwrap();
        let modified = std::fs::metadata(&source_path).unwrap().modified().unwrap();
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::ChangeSourceBeforeRegister);
        let failed =
            Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap();
        assert_eq!(failed.state, AdoptionState::Failed, "{failed:?}");
        std::fs::write(&source_path, &original).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&source_path)
            .unwrap()
            .set_modified(modified)
            .unwrap();

        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let retry = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe))
            .await
            .unwrap_err();
        assert_eq!(retry.code(), LibraryErrorCode::Conflict, "{retry}");
        assert_eq!(retry.response(None, None).scope, Some(NativePath::from_path(&copy)));
        assert_eq!(masters(&lib.catalog).await, 0, "nothing is registered");
        let query = InputQuery { form: Some(InputForm::Master), ..InputQuery::default() };
        assert!(lib.catalog.calibration_inputs(&query, &Rules).await.unwrap().is_empty());
        assert_eq!(sha_of(&copy), sha_of(&source_path), "the copy stays, unregistered");
        assert_eq!(lib.catalog.list_adoptions(None, 0, 0).await.unwrap().len(), 1);

        let own = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap_err();
        assert_eq!(own.code(), LibraryErrorCode::OwnCopy, "{own}");
        let response = own.response(None, None);
        assert_eq!(response.identity, Some(failed.id), "the operation that left it");
        assert_eq!(response.scope, Some(NativePath::from_path(&copy)));
        let basis = lib.catalog.own_copy_basis(failed.id).await.unwrap();
        assert_eq!(basis.installed, failed.installed.clone().unwrap());
        assert_eq!(basis.sha256, review.source.sha256);

        std::fs::remove_file(&copy).unwrap();
        let fresh = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        let adopted =
            Box::pin(lib.catalog.adopt_master(fresh.id, fresh.revision, Probe)).await.unwrap();
        assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:?}");
        assert_eq!(masters(&lib.catalog).await, 1);
        assert_eq!(sha_of(&copy), sha_of(&source_path));
        let gone = lib.catalog.own_copy_basis(failed.id).await.unwrap_err();
        assert_eq!(gone.code(), LibraryErrorCode::IdentityConflict, "{gone}");
    }

    /// CAL-AC-08: a review taken while the destination was free is refused at
    /// confirmation when `PlateVault`'s own copy has since taken the path, and
    /// an unrelated file there stays an ordinary occupant.
    #[tokio::test]
    async fn confirming_over_an_own_copy_is_refused_as_such_and_replaces_nothing() {
        let lib = library(16).await;
        let destination = into(&lib, "master_flat_Ha.fit");
        let first = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        let second = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::ChangeSourceBeforeRegister);
        let failed =
            Box::pin(lib.catalog.adopt_master(first.id, first.revision, Probe)).await.unwrap();
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let bytes = std::fs::read(&copy).unwrap();

        let refused = Box::pin(lib.catalog.adopt_master(second.id, second.revision, Probe))
            .await
            .unwrap_err();
        assert_eq!(refused.code(), LibraryErrorCode::OwnCopy, "{refused}");
        assert_eq!(refused.response(None, None).identity, Some(failed.id));
        assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the copy is never overwritten");
        assert_eq!(masters(&lib.catalog).await, 0);

        std::fs::remove_file(&copy).unwrap();
        std::fs::write(&copy, b"someone else's master").unwrap();
        let other = Box::pin(lib.catalog.adopt_master(second.id, second.revision, Probe))
            .await
            .unwrap_err();
        assert_eq!(other.code(), LibraryErrorCode::IdentityConflict, "{other}");
        assert_eq!(std::fs::read(&copy).unwrap(), b"someone else's master");
    }

    /// Hold `call` at its gate: it is polled until it reaches the gate's point
    /// and then waits there, outside any transaction, for `gate.release`.
    async fn hold<F: std::future::Future + Unpin>(gate: &super::Gate, call: &mut F)
    where
        F::Output: std::fmt::Debug,
    {
        tokio::select! {
            biased;
            () = gate.reached.notified() => {}
            done = call => panic!("the call finished before its gate: {done:?}"),
        }
    }

    /// An interrupted adoption with its installed copy at the destination,
    /// after a reopen: what both a resume and a Move to Trash may act on.
    async fn interrupted(lib: Lib) -> (Lib, platevault_model::AdoptionReview, Uuid) {
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::InterruptAfterInstalled);
        Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap_err();
        let lib = reopen(lib).await;
        let operation =
            lib.catalog.list_adoptions(Some(AdoptionState::Interrupted), 0, 0).await.unwrap();
        assert_eq!(operation.len(), 1);
        let id = operation[0].id;
        (lib, review, id)
    }

    fn reason_code(outcome: Option<&OwnCopyTrashOutcome>) -> Option<ReasonCode> {
        match outcome? {
            OwnCopyTrashOutcome::Moved => None,
            OwnCopyTrashOutcome::Refused { reason } | OwnCopyTrashOutcome::Failed { reason } => {
                Some(reason.code)
            }
        }
    }

    /// CAL-AC-09: two confirmations of one review overlap. The later one read
    /// the review before the earlier one recorded a source drift; it is held
    /// after its reads until that drift is committed, and the writer then
    /// refuses it as spent: it starts no operation.
    #[tokio::test]
    async fn a_confirmation_admitted_before_a_drift_cannot_start_after_it() {
        let lib = library(16).await;
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        let gate = set_gate(Point::BeforeStart);
        let mut late = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe));
        hold(&gate, &mut late).await;

        set_hook(Hook::ChangeSourceBeforeRegister);
        let drifted =
            Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap();
        assert_eq!(drifted.state, AdoptionState::Failed, "{drifted:?}");

        gate.release.notify_one();
        let refused = late.await.unwrap_err();
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        assert_eq!(refused.code(), LibraryErrorCode::Conflict, "{refused}");
        assert_eq!(refused.response(None, None).scope, Some(NativePath::from_path(&copy)));
        let operations = lib.catalog.list_adoptions(None, 0, 0).await.unwrap();
        assert_eq!(operations.len(), 1, "the held confirmation started no operation");
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    /// CAL-AC-09 across restarts: a restart mid-adoption leaves the review
    /// resumable, a drift on that resume spends it, and the review stays spent
    /// after the next restart, with the source bytes restored.
    #[tokio::test]
    async fn a_review_spent_after_a_restart_stays_spent_after_the_next() {
        let lib = library(16).await;
        let source_path = lib.dir.path().join("Processing/NGC7000/output/master_flat_Ha.fit");
        let original = std::fs::read(&source_path).unwrap();
        let modified = std::fs::metadata(&source_path).unwrap().modified().unwrap();
        let (lib, review, _) = Box::pin(interrupted(lib)).await;

        set_hook(Hook::ChangeSourceBeforeRegister);
        let resumed =
            Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap();
        assert_eq!(resumed.state, AdoptionState::Failed, "the resume ran, then drift: {resumed:?}");
        assert!(resumed.temporary.is_none(), "it resumed the installed copy");

        let lib = reopen(lib).await;
        std::fs::write(&source_path, &original).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&source_path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let retry = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe))
            .await
            .unwrap_err();
        assert_eq!(retry.code(), LibraryErrorCode::Conflict, "{retry}");
        assert_eq!(lib.catalog.list_adoptions(None, 0, 0).await.unwrap().len(), 2);
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    /// CAL-FR-07: a Move to Trash admitted first holds the copy's destination.
    /// The interrupted adoption's resume is refused and starts no operation,
    /// as is a second Move to Trash, which records its refusal. Once the move
    /// is recorded, the resume copies afresh and registers a file that exists.
    #[tokio::test]
    async fn a_move_to_trash_in_flight_refuses_the_resume_it_races() {
        let (lib, review, operation) = Box::pin(interrupted(library(16).await)).await;
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let (attempt, basis) = lib.catalog.begin_own_copy_trash(operation).await.unwrap();
        assert_eq!(basis.operation_id, operation);

        let resume = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe))
            .await
            .unwrap_err();
        assert_eq!(resume.code(), LibraryErrorCode::Conflict, "{resume}");
        assert_eq!(lib.catalog.list_adoptions(None, 0, 0).await.unwrap().len(), 1);
        let second = lib.catalog.begin_own_copy_trash(operation).await.unwrap_err();
        assert_eq!(second.code(), LibraryErrorCode::Conflict, "{second}");

        std::fs::remove_file(&copy).unwrap();
        lib.catalog.settle_own_copy_trash(attempt, &OwnCopyTrashOutcome::Moved).await.unwrap();
        let attempts = lib.catalog.own_copy_trash_attempts(operation).await.unwrap();
        assert_eq!(attempts.len(), 2, "{attempts:?}");
        assert_eq!(attempts[0].outcome, Some(OwnCopyTrashOutcome::Moved));
        assert_eq!(reason_code(attempts[1].outcome.as_ref()), Some(ReasonCode::Protected));
        assert!(attempts.iter().all(|attempt| attempt.finished_at.is_some()));

        let adopted =
            Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe)).await.unwrap();
        assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:?}");
        assert!(adopted.temporary.is_some(), "copied afresh, not resumed");
        assert_eq!(sha_of(&copy), review.source.sha256, "the registered file exists");
    }

    /// CAL-FR-07: an adoption admitted first holds the destination. A Move to
    /// Trash asked while it registers the copy is refused and recorded; the
    /// copy registers in place, and a later Move to Trash is refused as a
    /// registered master's.
    #[tokio::test]
    async fn a_move_to_trash_is_refused_while_the_resume_registers_the_copy() {
        let (lib, review, operation) = Box::pin(interrupted(library(16).await)).await;
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let gate = set_gate(Point::BeforeRegister);
        let mut resume = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe));
        hold(&gate, &mut resume).await;

        let refused = lib.catalog.begin_own_copy_trash(operation).await.unwrap_err();
        assert_eq!(refused.code(), LibraryErrorCode::Conflict, "{refused}");
        assert_eq!(refused.response(None, None).scope, Some(NativePath::from_path(&copy)));

        gate.release.notify_one();
        let adopted = resume.await.unwrap();
        assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:?}");
        assert!(copy.exists(), "the registered master's file is in place");
        let late = lib.catalog.begin_own_copy_trash(operation).await.unwrap_err();
        assert_eq!(late.code(), LibraryErrorCode::IdentityConflict, "{late}");
        let attempts = lib.catalog.own_copy_trash_attempts(operation).await.unwrap();
        assert_eq!(attempts.len(), 2, "{attempts:?}");
        assert!(attempts
            .iter()
            .all(|attempt| reason_code(attempt.outcome.as_ref()) == Some(ReasonCode::Protected)));
    }

    /// STO-FR-05: a restart between asking the OS Trash and recording its
    /// outcome records the attempt failed, interrupted, and frees the copy's
    /// destination for a new attempt.
    #[tokio::test]
    async fn a_move_to_trash_cut_by_a_restart_reads_failed_and_frees_the_copy() {
        let (lib, _, operation) = Box::pin(interrupted(library(16).await)).await;
        lib.catalog.begin_own_copy_trash(operation).await.unwrap();
        let lib = reopen(lib).await;
        let attempts = lib.catalog.own_copy_trash_attempts(operation).await.unwrap();
        assert_eq!(attempts.len(), 1);
        assert!(
            matches!(&attempts[0].outcome, Some(OwnCopyTrashOutcome::Failed { reason })
                if reason.code == ReasonCode::Interrupted),
            "{attempts:?}"
        );
        lib.catalog.begin_own_copy_trash(operation).await.unwrap();
    }
}
