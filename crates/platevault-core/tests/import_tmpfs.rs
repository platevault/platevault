// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! astro_plan-00yon round 4: a managed copy through a link or rename on a
//! tmpfs is adopted on the camera the import chose.
//!
//! The folder the hops go through reads as a volume without stable file IDs
//! (`testing::volumes::on`), so no real tmpfs is needed.
//!
//! The fixtures below are the minimum of `import.rs`'s own, duplicated here.

#![cfg(feature = "test-volumes")]

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::import::ImportCheck;
use platevault_core::library::Library;
use platevault_core::testing::volumes::VolumeSpec;
use platevault_core::*;
use uuid::Uuid;

const CHECK: ImportCheck = ImportCheck {
    settle_interval: Duration::from_millis(40),
    between_checks: None,
    after_hash: None,
    before_listing: None,
    change_time: None,
    after_offline: None,
    after_step: None,
    fail_write: None,
};

const CAMERA: &str = "'ZWO ASI2600MM Pro'";

/// A stand-in OS Trash that moves each entry into a private bin.
struct FakeTrash {
    bin: PathBuf,
    moved: AtomicUsize,
}

impl FakeTrash {
    fn new(bin: &Path) -> Self {
        fs::create_dir_all(bin).unwrap();
        Self { bin: bin.to_path_buf(), moved: AtomicUsize::new(0) }
    }
}

impl OsTrash for FakeTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&std::path::Path) -> bool,
    ) -> Result<(), MoveRefused> {
        let count = self.moved.fetch_add(1, Ordering::SeqCst) + 1;
        fs::rename(entry, self.bin.join(count.to_string())).map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn as_dyn(trash: &Arc<FakeTrash>) -> Arc<dyn OsTrash> {
    Arc::clone(trash) as Arc<dyn OsTrash>
}

fn native(path: &Path) -> NativePath {
    NativePath::from_path(path)
}

/// `path` with each `/` read as the platform separator, as the import records
/// it.
fn rel(path: &str) -> NativePath {
    NativePath::from_path(&path.split('/').collect::<PathBuf>())
}

fn frame(path: &Path, keywords: &[(&str, &str)]) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    support::fits(path, keywords).unwrap();
    path.to_path_buf()
}

struct Fixture {
    temp: tempfile::TempDir,
    card: PathBuf,
    calibration: PathBuf,
    library: Arc<Library>,
    calibration_id: Uuid,
}

impl Fixture {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("share").join("card");
        let captures = temp.path().join("Astro-T7").join("Captures");
        let calibration = temp.path().join("Astro-T7").join("Calibration");
        for folder in [&card, &captures, &calibration] {
            fs::create_dir_all(folder).unwrap();
        }
        let library = Library::open(&temp.path().join("catalog.sqlite"), None).await.unwrap();
        library
            .register_location(
                native(&captures),
                "Astro-T7/Captures".into(),
                LocationRole::Captures,
            )
            .await
            .unwrap();
        let calibration_id = library
            .register_location(
                native(&calibration),
                "Astro-T7/Calibration".into(),
                LocationRole::Calibration,
            )
            .await
            .unwrap()
            .id;
        Self { temp, card, calibration, library, calibration_id }
    }

    fn trash(&self) -> Arc<FakeTrash> {
        Arc::new(FakeTrash::new(&self.temp.path().join("bin")))
    }

    async fn preview(&self) -> ImportOperation {
        self.library
            .preview_import(ImportSourceSpec::Folder { path: native(&self.card) }, CHECK)
            .await
            .unwrap()
    }

    async fn run(
        &self,
        preview: &ImportOperation,
        mode: ImportMode,
        trash: &Arc<FakeTrash>,
    ) -> ImportOperation {
        let started = self.library.start_import(preview.id, preview.revision, mode).await.unwrap();
        assert_eq!(started.state, ImportState::Running);
        self.library.run_import(started.id, as_dyn(trash)).await.unwrap()
    }
}

fn camera(model: &str, alias: &str) -> Camera {
    Camera {
        id: Uuid::new_v4(),
        model: model.into(),
        alias: Some(alias.to_owned()),
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    }
}

/// Two cameras of the fixture's model, "2600 A" and "2600 B".
async fn two_cameras(library: &Library) -> (Camera, Camera) {
    let model = "ZWO ASI2600MM Pro";
    let saved = library
        .catalog()
        .save_cameras(&[camera(model, "2600 A"), camera(model, "2600 B")])
        .await
        .unwrap();
    let named = |alias: &str| saved.iter().find(|c| c.alias.as_deref() == Some(alias)).cloned();
    (named("2600 A").unwrap(), named("2600 B").unwrap())
}

/// Import `masters/master_dark_300s.fits` on camera A by Copy and return both
/// cameras, the Calibration location and the imported file.
async fn imported_master_on_a(fixture: &Fixture) -> (Camera, Camera, Uuid, PathBuf) {
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master: Vec<u32> = preview
        .items
        .iter()
        .filter(|item| item.relative_path == rel("masters/master_dark_300s.fits"))
        .map(|item| item.seq)
        .collect();
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    let calibration = fixture.calibration_id;
    let imported = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let original = fixture.calibration.join(imported.relative_path.relative_path().unwrap());
    (a, b, calibration, original)
}

/// A storage item copying `from` to `relative` below `root`.
async fn transfer_draft(
    library: &Library,
    from: &Path,
    root: &Path,
    relative: &str,
) -> Vec<StorageItemDraft> {
    vec![StorageItemDraft {
        source: library.review_storage_entry(native(from)).await.unwrap(),
        relied_on: Vec::new(),
        destination: Some(TransferDestination {
            root: native(root),
            relative: native(Path::new(relative)),
        }),
    }]
}

/// Scan the Calibration location and adopt the indexed file whose path
/// satisfies `pick` into `into`; `None` while no such file is indexed.
async fn adopt_file_where(
    library: &Arc<Library>,
    calibration: Uuid,
    pick: impl Fn(&str) -> bool,
    into: &str,
) -> Option<Result<AdoptionOperation, LibraryError>> {
    scan_support::scan_to_end(library, calibration).await;
    let assets = library.catalog().location_assets(calibration).await.unwrap();
    let asset = assets.into_iter().find(|asset| pick(&asset.relative_path.display()))?;
    // A master inside the Calibration location is adopted where it lies by
    // the scan (CAL-FR-06, astro_plan-8zmy6): its settled adoption is the
    // result; one the scan could not adopt gets the explicit review.
    let adoptions = library
        .calibration_list_adoptions(Some(platevault_model::AdoptionState::Completed), 0, 0)
        .await
        .unwrap();
    if let Some(adopted) = adoptions.into_iter().find(|operation| {
        operation.master.as_ref().is_some_and(|master| {
            master.provenance.source.asset_id == Some(asset.id)
                && master.relative_path == asset.relative_path
        })
    }) {
        return Some(Ok(adopted));
    }
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination { location_id: calibration, relative_path: rel(into) },
        )
        .await;
    Some(match review {
        Ok(review) => library.calibration_adopt(review.id, review.revision).await,
        Err(error) => Err(error),
    })
}

/// Edit A's model so the header's model names only B; A comes back saved.
async fn retire_model(library: &Library, a: &Camera) -> Camera {
    let saved = library
        .catalog()
        .save_cameras(&[Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() }])
        .await
        .unwrap();
    saved[0].clone()
}

/// One settled managed Copy of `from` to `relative` below `root`.
async fn managed_copy(fixture: &Fixture, from: &Path, root: &Path, relative: &str) {
    let library = &fixture.library;
    let drafts = transfer_draft(library, from, root, relative).await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &drafts)
        .await
        .unwrap()
        .id;
    let done = library.run_storage_operation(copy, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.items[0].outcome, Some(ItemOutcome::Copied), "{done:#?}");
}

/// A master imported on A, copied by a managed Copy to X on a tmpfs (no
/// stable file IDs), X hard-linked or renamed to Z, and Z copied by a second
/// managed Copy into the Calibration location. The hops cannot be proven by
/// identity, but the bytes are digest-identical to those the import chose A
/// for, and that record is the proof. The copy is adopted on A, and after A's
/// model changes B still holds no master. The folder X and Z live in reads as a
/// volume without stable file IDs, as a tmpfs does.
#[tokio::test]
async fn a_managed_copy_through_a_link_or_rename_on_tmpfs_is_adopted_on_a() {
    for link in [true, false] {
        let fixture = Fixture::new().await;
        let library = Arc::clone(&fixture.library);
        let (a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
        let shm = tempfile::tempdir().unwrap();
        let _no_stable_ids = platevault_core::testing::volumes::on(
            shm.path(),
            VolumeSpec { file_ids_stable: false, ..VolumeSpec::ext4("fake-tmpfs") },
        );
        managed_copy(&fixture, &original, shm.path(), "x.fits").await;
        let (x, z) = (shm.path().join("x.fits"), shm.path().join("z.fits"));
        if link {
            fs::hard_link(&x, &z).unwrap();
        } else {
            fs::rename(&x, &z).unwrap();
        }
        managed_copy(&fixture, &z, &fixture.calibration, "hop2/master_dark_300s.fits").await;
        fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
        let adopted = Box::pin(adopt_file_where(
            &library,
            calibration,
            |path| path.replace('\\', "/").contains("hop2/"),
            "adopted/from_hop2.fits",
        ))
        .await
        .expect("the second copy is indexed");
        // shortcut: master adoption refuses off unix (`contained_write::require_supported`);
        // drop this branch when Windows gains a folder sync after install.
        if cfg!(not(unix)) {
            let refusal = adopted.expect_err("adoption refuses off unix");
            assert!(
                refusal.to_string().contains("folder sync after a no-replace install"),
                "{refusal}"
            );
            continue;
        }
        let adopted = adopted.unwrap();
        assert_eq!(adopted.state, AdoptionState::Completed, "link={link}: {adopted:#?}");
        let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
        assert!(error.to_string().contains("calibration master(s)"), "on A: {error}");
        retire_model(&library, &a).await;
        library.catalog().delete_camera(b.id, b.revision).await.expect("B holds no master");
    }
}
