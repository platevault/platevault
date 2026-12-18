// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Storage overview (spec 071 STO-FR-11, STO-FR-12, STO-AC-12, D16) on
//! the composed library over real files: location availability, live
//! content-identity duplicate candidates and archive transfers in separate
//! sections; a candidate shown authorizes nothing; and external drift in an
//! entry the application wrote blocks that item. A Project's footprint is its
//! Apply sheet's, so Storage lists none (record §2 line 20). Whose archive a
//! transfer is (`ArchiveOwner`) is covered by `wrap_up.rs`.

#[path = "support/apply.rs"]
mod apply_support;
#[path = "support/storage_overview.rs"]
mod overview_support;
#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use apply_support::{catalogued, World, HA, OIII};
use overview_support::{append, register, step_to, transfer_draft, BinTrash, Duplicates};
use persistence_library::{SessionDuplicates, SessionFilter, SessionQuery};
use platevault_core::custody::trash::OsTrash;
use platevault_core::library::Library;
use platevault_core::*;
use uuid::Uuid;

/// Every file below `root` with its digest, the catalog's own files aside.
fn files(root: &Path) -> Vec<(String, String)> {
    World::tree(root)
        .into_iter()
        .filter(|path| !path.contains(".sqlite"))
        .map(|path| {
            let digest = support::digest(&root.join(&path));
            (path, digest)
        })
        .collect()
}

/// STO-AC-12: given registered online and offline locations, duplicate
/// content and an archive transfer, Storage shows each in its own section: a
/// Trash operation is no transfer and a Trashed copy is no duplicate.
#[tokio::test]
async fn overview_separates_availability_duplicates_transfers() {
    let world = catalogued(ViewMode::Symlinks).await;
    let root = fs::canonicalize(world.temp.path()).unwrap();
    let duplicates = Duplicates::new(&world.library, &root).await;
    let drive = register(&world.library, &root.join("Travel drive"), "Travel drive").await;
    world
        .catalog()
        .mark_location_unavailable(drive.id, Availability::Offline, "the drive is unplugged")
        .await
        .unwrap();
    let archive = root.join("Archive");
    fs::create_dir_all(&archive).unwrap();
    let source = world.light(HA[0]);
    let draft = transfer_draft(&world.library, &source, &archive, "NGC 7000/Ha_001.fits").await;
    let transfer = world
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &[draft])
        .await
        .unwrap()
        .id;
    let trash = BinTrash::in_folder(&root.join("OS Trash"));
    let copied = world.library.run_storage_operation(transfer, trash).await.unwrap();
    assert_eq!(copied.items[0].outcome, Some(ItemOutcome::Copied), "{copied:?}");

    let overview = world.library.storage_overview().await.unwrap();

    // Location availability: every registered location once, as LIB observed it.
    let mut registered: Vec<Uuid> = vec![world.captures.id, world.calibration.id, drive.id];
    registered.extend(duplicates.locations.iter().map(|location| location.id));
    let listed: BTreeSet<Uuid> = overview.locations.iter().map(|state| state.location.id).collect();
    assert_eq!(listed, registered.iter().copied().collect(), "{:#?}", overview.locations);
    assert_eq!(overview.locations.len(), registered.len());
    for state in &overview.locations {
        if state.location.id == drive.id {
            assert_eq!(state.location.availability, Availability::Offline);
            let failure = state.failure.as_ref().expect("the offline reason is named");
            assert_eq!(failure.reason, "the drive is unplugged");
        } else {
            assert_eq!(state.location.availability, Availability::Available, "{state:?}");
            assert!(state.failure.is_none());
        }
    }

    // Duplicate candidates: the frame's live copies in Disk A and Disk B only.
    assert_eq!(overview.duplicates.len(), 1, "{:#?}", overview.duplicates);
    let candidate = &overview.duplicates[0];
    assert_eq!(candidate.sha256, duplicates.sha256);
    let homes: Vec<Uuid> = candidate.copies.iter().map(|copy| copy.location_id).collect();
    assert_eq!(homes, vec![duplicates.locations[0].id, duplicates.locations[1].id]);
    assert!(candidate.copies.iter().all(|copy| copy.availability == Availability::Available));

    // Archive transfers: the Copy with its phases, no Project's or Sessions'
    // archive; the Trash of the Disk C copy is not one.
    assert_eq!(overview.transfers.len(), 1, "{:#?}", overview.transfers);
    let shown = &overview.transfers[0];
    assert_eq!(shown.operation_id, transfer);
    assert_ne!(shown.operation_id, duplicates.cleanup);
    assert_eq!(
        (shown.kind, shown.state, shown.archive.as_ref()),
        (StorageOperationKind::Copy, StorageOperationState::Settled, None)
    );
    let item = &shown.items[0];
    assert_eq!(item.source, NativePath::from_path(&source));
    assert_eq!((item.phase, item.outcome), (ItemPhase::Settled, Some(ItemOutcome::Copied)));
    assert!(item.blocked.is_none(), "{item:?}");

    // The sections stay separate on the wire, with no run footprints.
    let wire = serde_json::to_value(&overview).unwrap();
    let sections: BTreeSet<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(sections, ["duplicates", "locations", "transfers"].into_iter().collect());
}

/// STO-FR-11, D16: showing a duplicate candidate, however often, records no
/// operation, moves or changes no file and changes no catalog record. The
/// candidate names only live copies and carries nothing that approves removal.
#[tokio::test]
async fn candidate_display_authorizes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let library = Library::open(&root.join("library.sqlite"), None).await.unwrap();
    let duplicates = Duplicates::new(&library, &root).await;
    let catalog = library.catalog();
    let unsettled = |operations: Vec<StorageOperation>| -> Vec<Uuid> {
        operations.into_iter().map(|operation| operation.id).collect()
    };
    let operations = unsettled(catalog.unsettled_storage_operations().await.unwrap());
    let records = |assets: &[Asset]| -> Vec<(Uuid, Availability, Quality, Revision)> {
        assets
            .iter()
            .map(|asset| (asset.id, asset.availability, asset.quality, asset.decision_revision))
            .collect()
    };
    let mut before = Vec::new();
    for location in &duplicates.locations {
        before.push(records(&catalog.location_assets(location.id).await.unwrap()));
    }
    let before_files = files(&root);

    let first = library.storage_overview().await.unwrap();
    let second = library.storage_overview().await.unwrap();

    assert_eq!(first.duplicates.len(), 1, "{:#?}", first.duplicates);
    let candidate = &first.duplicates[0];
    let named: Vec<Uuid> = candidate.copies.iter().map(|copy| copy.asset_id).collect();
    assert_eq!(named, duplicates.assets[..2].to_vec(), "the Trashed copy is never a candidate");
    let wire = serde_json::to_value(candidate).unwrap();
    let fields: BTreeSet<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(fields, ["copies", "sha256", "sizeBytes"].into_iter().collect());
    assert_eq!(
        serde_json::to_value(&first.duplicates).unwrap(),
        serde_json::to_value(&second.duplicates).unwrap()
    );

    assert_eq!(
        unsettled(catalog.unsettled_storage_operations().await.unwrap()),
        operations,
        "no operation is recorded"
    );
    assert!(catalog.archive_transfers().await.unwrap().is_empty(), "no transfer is recorded");
    for (location, recorded) in duplicates.locations.iter().zip(&before) {
        let after = records(&catalog.location_assets(location.id).await.unwrap());
        assert_eq!(&after, recorded, "no decision or availability changes");
    }
    assert_eq!(files(&root), before_files, "no file moves or changes");
    for path in &duplicates.paths[..2] {
        assert_eq!(support::digest(path), duplicates.sha256, "every live copy stays in place");
    }
}

/// STO-FR-12: an entry the application wrote that changed outside
/// `PlateVault` blocks its item for review before anything mutates: the copy
/// a transfer wrote, a transfer item's reviewed source, and a destination
/// another file now occupies. The overview changes neither the files nor the
/// journal.
#[tokio::test]
async fn external_drift_in_app_written_entry_blocks_item() {
    let world = catalogued(ViewMode::Symlinks).await;
    let root = fs::canonicalize(world.temp.path()).unwrap();
    let archive = root.join("Archive");
    fs::create_dir_all(archive.join("taken")).unwrap();
    let occupied = archive.join("taken/OIII_002.fits");
    fs::write(&occupied, b"a file PlateVault did not write").unwrap();
    let (written, drifted, blocked) =
        (world.light(HA[1]), world.light(OIII[0]), world.light(OIII[1]));
    let drafts = vec![
        transfer_draft(&world.library, &written, &archive, "copied/Ha_002.fits").await,
        transfer_draft(&world.library, &drifted, &archive, "pending/OIII_001.fits").await,
        transfer_draft(&world.library, &blocked, &archive, "taken/OIII_002.fits").await,
    ];
    let transfer = world
        .catalog()
        .record_storage_operation(StorageOperationKind::Move, &drafts)
        .await
        .unwrap()
        .id;
    let trash: Arc<dyn OsTrash> = BinTrash::in_folder(&root.join("OS Trash"));
    let journal =
        step_to(&world.library, transfer, &trash, 0, ItemPhase::DestinationVerified).await;
    let copy = archive.join("copied/Ha_002.fits");
    append(&copy);
    append(&drifted);
    let before_files = files(&root);

    let overview = world.library.storage_overview().await.unwrap();

    let shown = overview.transfers.iter().find(|view| view.operation_id == transfer).unwrap();
    let codes: Vec<(ItemPhase, Option<ReasonCode>)> = shown
        .items
        .iter()
        .map(|item| (item.phase, item.blocked.as_ref().map(|reason| reason.code)))
        .collect();
    assert_eq!(
        codes,
        vec![
            (ItemPhase::DestinationVerified, Some(ReasonCode::DestinationChanged)),
            (ItemPhase::Pending, Some(ReasonCode::SourceDrift)),
            (ItemPhase::Pending, Some(ReasonCode::DestinationOccupied)),
        ],
        "{:#?}",
        shown.items
    );
    assert!(shown.items[0].blocked.as_ref().unwrap().detail.contains(&copy.display().to_string()));
    assert!(shown.items[1]
        .blocked
        .as_ref()
        .unwrap()
        .detail
        .contains(&drifted.display().to_string()));

    assert_eq!(files(&root), before_files, "both versions stay where they are");
    let after = world.catalog().storage_operation(transfer).await.unwrap();
    assert_eq!(after.items, journal.items, "the journal is unchanged");
    assert_eq!(after.state, StorageOperationState::Running);
}

/// LIB-FR-22: each session row reads its verified duplicate copies and their
/// bytes: copies beyond one per SHA-256 among live copies in registered
/// locations. The Trashed `Disk C` copy counts no copy, on any row.
#[tokio::test]
async fn session_reads_count_verified_duplicate_copies() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let library = Library::open(&root.join("library.sqlite"), None).await.unwrap();
    let duplicates = Duplicates::new(&library, &root).await;
    let size = fs::metadata(&duplicates.paths[0]).unwrap().len();
    let catalog = library.catalog();
    let query = SessionQuery::default();
    let sessions = catalog.list_sessions(&query).await.unwrap();
    let live = &duplicates.assets[..2];
    let (holding, others): (Vec<_>, Vec<_>) = sessions
        .iter()
        .partition(|summary| summary.session.asset_ids.iter().any(|id| live.contains(id)));
    assert!(!holding.is_empty(), "{sessions:#?}");
    let one = SessionDuplicates { copies: 1, bytes: size };
    for summary in &holding {
        assert_eq!(summary.duplicates, Some(one), "{summary:#?}");
        let detail = catalog.session(summary.session.id).await.unwrap();
        assert_eq!(detail.summary.duplicates, Some(one), "the session detail reads the same");
    }
    for summary in &others {
        assert_eq!(summary.duplicates, None, "{summary:#?}");
    }
    let trashed = SessionQuery { filter: Some(SessionFilter::Trashed), ..query };
    for summary in catalog.list_sessions(&trashed).await.unwrap() {
        assert_eq!(summary.duplicates, None, "{summary:#?}");
    }
}

/// A fourth Captures location holding one frame no other location has (its
/// own filter and content), so its session shares no digest with `Duplicates`.
async fn unique_frame(library: &Arc<Library>, root: &Path) -> Uuid {
    let path = root.join("Disk D").join("M42/light_001.fits");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let fields = [
        ("IMAGETYP", "'LIGHT'"),
        ("FILTER", "'OIII'"),
        ("EXPTIME", "120"),
        ("DATE-OBS", "'2026-08-05T22:40:00'"),
    ];
    support::fits(&path, &fields).unwrap();
    let location = register(library, &root.join("Disk D"), "Disk D").await;
    assert_eq!(scan_support::scan_to_end(library, location.id).await.state, ScanState::Completed);
    let copies = library.catalog().location_assets(location.id).await.unwrap();
    assert_eq!(copies.len(), 1, "one frame in the unique location");
    copies[0].id
}

/// LIB-FR-22, J38 S11: a session's Duplicates review lists one group per
/// verified duplicated SHA-256 with every live copy and its location, under
/// the rule the row counts use. The Trashed `Disk C` copy is in no group; a
/// session without duplicates reads none; an unknown session is `NotFound`.
#[tokio::test]
async fn session_duplicates_list_each_group_with_every_live_copy() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let library = Library::open(&root.join("library.sqlite"), None).await.unwrap();
    let duplicates = Duplicates::new(&library, &root).await;
    let size = fs::metadata(&duplicates.paths[0]).unwrap().len();
    let unique = unique_frame(&library, &root).await;
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let live = &duplicates.assets[..2];
    let alone = sessions
        .iter()
        .find(|summary| summary.session.asset_ids.contains(&unique))
        .expect("the unique frame has a session");
    assert!(alone.session.asset_ids.iter().all(|id| !duplicates.assets.contains(id)), "{alone:#?}");
    let groups = library.session_duplicates(alone.session.id).await.unwrap();
    assert!(groups.is_empty(), "a session with no shared digest reads no group: {groups:#?}");
    let mut holding = 0;
    for summary in &sessions {
        let groups = library.session_duplicates(summary.session.id).await.unwrap();
        if !summary.session.asset_ids.iter().any(|id| live.contains(id)) {
            assert!(groups.is_empty(), "{groups:#?}");
            continue;
        }
        holding += 1;
        assert_eq!(groups.len(), 1, "{groups:#?}");
        let group = &groups[0];
        assert_eq!((group.sha256.as_str(), group.size_bytes), (duplicates.sha256.as_str(), size));
        let copies: Vec<(Uuid, Uuid)> =
            group.copies.iter().map(|copy| (copy.asset_id, copy.location_id)).collect();
        assert_eq!(
            copies,
            vec![
                (duplicates.assets[0], duplicates.locations[0].id),
                (duplicates.assets[1], duplicates.locations[1].id),
            ],
            "both live copies, earliest-registered location first; never the Trashed copy"
        );
        assert!(group
            .copies
            .iter()
            .all(|copy| copy.relative_path.display().ends_with("light_001.fits")));
        let extra = u64::try_from(group.copies.len() - 1).unwrap();
        assert_eq!(
            Some(extra),
            summary.duplicates.map(|d| d.copies),
            "the review agrees with the row's count"
        );
    }
    assert!(holding > 0, "{sessions:#?}");
    let unknown = library.session_duplicates(Uuid::new_v4()).await.unwrap_err();
    assert!(matches!(unknown, LibraryError::NotFound(_)), "{unknown:?}");
}
