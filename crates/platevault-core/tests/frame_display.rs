// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Display-only frame review surfaces (spec 067 PIX-FR-03, PIX-FR-12,
//! PIX-AC-16): thumbnails decoded by the PIX decoder, cached against the
//! SHA-256 of the bytes they were decoded from, and the histogram of the
//! linear plane. Neither starts measurement or changes a library record, and
//! every fixture file is only ever read.
#![allow(clippy::too_many_lines, clippy::cast_precision_loss)]

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use persistence_library::SessionQuery;
use platevault_core::frame_review::FrameReview;
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::*;
use platevault_pixels::display::{HISTOGRAM_BINS, THUMBNAIL_SIDE};
use platevault_pixels::fixtures::{quantize, write_fits, FitsImage, SyntheticFrame, SyntheticStar};
use platevault_pixels::{SampleFormat as StoredFormat, Scaling as StoredScaling};
use sqlx::Connection;
use uuid::Uuid;

/// FITS stores unsigned 16-bit data as signed samples with this BZERO.
const BZERO: StoredScaling = StoredScaling { zero: 32768.0, scale: 1.0 };
const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn header(index: usize) -> Vec<(&'static str, String)> {
    vec![
        ("IMAGETYP", "'LIGHT'".into()),
        ("INSTRUME", "'ASI2600MM'".into()),
        ("FILTER", "'Ha'".into()),
        ("EXPTIME", "300".into()),
        ("DATE-OBS", format!("'2026-09-10T20:{:02}:00'", index * 5)),
    ]
}

/// An unsigned 16-bit FITS frame of `values` (row-major plane units).
fn fits_u16(path: &Path, width: u32, height: u32, values: &[f64], index: usize) {
    let samples = quantize(values, StoredFormat::I16, BZERO);
    let cards = header(index);
    let bytes = write_fits(&FitsImage {
        width,
        height,
        channels: 1,
        samples: &samples,
        scaling: BZERO,
        blank: None,
        cards: &cards,
    })
    .unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A 300×200 frame with one star; its thumbnail is level 1, 150×100.
fn star_frame(seed: u64) -> SyntheticFrame {
    SyntheticFrame {
        stars: vec![SyntheticStar {
            x: 120.4,
            y: 80.6,
            amplitude: 3000.0,
            sigma_major: 2.0,
            sigma_minor: 1.8,
            angle_deg: 30.0,
        }],
        ..SyntheticFrame::new(300, 200, seed, 1000.0, 10.0)
    }
}

fn write_star_frame(path: &Path, seed: u64, index: usize) {
    let frame = star_frame(seed);
    fits_u16(path, frame.width, frame.height, &frame.render(), index);
}

fn write_star_frames(root: &Path, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| {
            let name = format!("Ha_{index:03}.fits");
            write_star_frame(&root.join(&name), index as u64 + 1, index);
            name
        })
        .collect()
}

/// A library over one generated root.
struct Shelf {
    _temp: tempfile::TempDir,
    database: PathBuf,
    root: PathBuf,
    library: Option<Arc<Library>>,
    location: Uuid,
    names: Vec<String>,
    ids: BTreeMap<String, Uuid>,
}

impl Shelf {
    async fn new(write: impl FnOnce(&Path) -> Vec<String>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Captures");
        std::fs::create_dir(&root).unwrap();
        let names = write(&root);
        let database = temp.path().join("library.sqlite");
        let library = Library::open(&database, None).await.unwrap();
        let location = library
            .register_location(
                NativePath::from_path(&root),
                "Captures".into(),
                LocationRole::Captures,
            )
            .await
            .unwrap();
        let mut shelf = Self {
            _temp: temp,
            database,
            root,
            library: Some(library),
            location: location.id,
            names,
            ids: BTreeMap::new(),
        };
        shelf.scan().await;
        shelf
    }

    /// Scan to its terminal state and re-read the asset ids.
    async fn scan(&mut self) {
        let library = Arc::clone(self.library());
        let watch = scan_support::ScanWatch::new(&library);
        let started = library.start_scan(self.location, None).await.unwrap();
        let finished = watch.terminal(started.id, Duration::from_secs(60)).await;
        assert_eq!(finished.state, ScanState::Completed);
        self.ids = library
            .catalog()
            .location_assets(self.location)
            .await
            .unwrap()
            .into_iter()
            .map(|asset| (asset.relative_path.display(), asset.id))
            .collect();
        assert!(self.names.iter().all(|name| self.ids.contains_key(name)));
    }

    fn library(&self) -> &Arc<Library> {
        self.library.as_ref().expect("library open")
    }

    fn review(&self) -> &FrameReview {
        self.library().frame_review()
    }

    fn path(&self, index: usize) -> PathBuf {
        self.root.join(&self.names[index])
    }

    fn assets(&self) -> Vec<Uuid> {
        self.names.iter().map(|name| self.ids[name]).collect()
    }

    /// Close the library, as an app exit does, and open it again.
    async fn reopen(&mut self) {
        self.library = None;
        self.library = Some(Library::open(&self.database, None).await.unwrap());
    }

    fn manifest(&self) -> Vec<String> {
        (0..self.names.len()).map(|index| support::digest(&self.path(index))).collect()
    }

    /// Every asset and session record with quality, decisions and digests.
    async fn library_state(&self) -> serde_json::Value {
        let catalog = self.library().catalog();
        let assets = catalog.location_assets(self.location).await.unwrap();
        let query = SessionQuery { include_superseded: true, ..SessionQuery::default() };
        let mut sessions = Vec::new();
        for summary in catalog.list_sessions(&query).await.unwrap() {
            sessions.push(catalog.session(summary.session.id).await.unwrap());
        }
        serde_json::json!({ "assets": assets, "sessions": sessions })
    }

    async fn thumbnail_rows(&self) -> i64 {
        let url = format!("sqlite://{}?mode=ro", self.database.display());
        let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
        let rows = sqlx::query_scalar("SELECT count(*) FROM frame_thumbnails")
            .fetch_one(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
        rows
    }

    /// The cached rows as (asset id, decoded at).
    async fn thumbnail_decodes(&self) -> Vec<(String, String)> {
        let url = format!("sqlite://{}?mode=ro", self.database.display());
        let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
        let rows = sqlx::query_as(
            "SELECT asset_id, decoded_at FROM frame_thumbnails ORDER BY asset_id, decoded_at",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        conn.close().await.unwrap();
        rows
    }
}

/// Request until no thumbnail reads Pending.
async fn settled(review: &FrameReview, assets: &[Uuid]) -> Vec<ThumbnailEntry> {
    settled_under(review, assets, &Stretch::Auto).await
}

/// Request under `stretch` until no thumbnail reads Pending.
async fn settled_under(
    review: &FrameReview,
    assets: &[Uuid],
    stretch: &Stretch,
) -> Vec<ThumbnailEntry> {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let entries = review.thumbnails(assets, stretch).await.unwrap();
            if entries.iter().all(|entry| entry.state != ThumbnailState::Pending) {
                return entries;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("thumbnails must settle")
}

fn ready(entries: Vec<ThumbnailEntry>) -> Vec<FrameThumbnail> {
    entries
        .into_iter()
        .map(|entry| match entry.state {
            ThumbnailState::Ready { thumbnail } => {
                assert_eq!(thumbnail.asset_id, entry.asset_id);
                *thumbnail
            }
            other => panic!("expected a ready thumbnail for {}, got {other:?}", entry.asset_id),
        })
        .collect()
}

fn rewrite_in_place_keeping_stats(path: &Path, seed: u64, index: usize) {
    let original = std::fs::metadata(path).unwrap();
    write_star_frame(path, seed, index);
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(original.modified().unwrap()).unwrap();
    let rewritten = std::fs::metadata(path).unwrap();
    assert_eq!(rewritten.len(), original.len());
    assert_eq!(rewritten.modified().unwrap(), original.modified().unwrap());
}

/// Make `path` unreadable, returning the permissions to restore.
#[cfg(unix)]
fn lock_read(path: &Path) -> std::fs::Permissions {
    let readable = std::fs::metadata(path).unwrap().permissions();
    let mut locked = readable.clone();
    std::os::unix::fs::PermissionsExt::set_mode(&mut locked, 0o000);
    std::fs::set_permissions(path, locked).unwrap();
    readable
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thumbnail_cached_by_sha_and_redecoded_on_change() {
    let mut shelf = Shelf::new(|root| write_star_frames(root, 2)).await;
    let ids = shelf.assets();

    // Nothing is cached yet: every frame reads Pending while it decodes.
    let first = shelf.review().thumbnails(&ids, &Stretch::Auto).await.unwrap();
    assert_eq!(first.iter().map(|entry| entry.asset_id).collect::<Vec<_>>(), ids);
    assert!(first.iter().all(|entry| entry.state == ThumbnailState::Pending), "{first:?}");
    let cached = ready(settled(shelf.review(), &ids).await);
    let manifest = shelf.manifest();
    for (thumbnail, digest) in cached.iter().zip(&manifest) {
        assert_eq!(&thumbnail.sha256, digest, "bound to the bytes it was decoded from");
        assert_eq!(thumbnail.fingerprint.content_sha256.as_deref(), Some(digest.as_str()));
        let image = &thumbnail.image;
        assert_eq!((image.plane, image.level, image.width, image.height), (0, 1, 150, 100));
        assert!(image.width.max(image.height) <= THUMBNAIL_SIDE);
        assert_eq!(image.channels, 1, "a mono frame stays gray");
        assert_eq!(BASE64.decode(&image.data).unwrap().len(), 150 * 100);
        assert_eq!(image.applied_stretch.kind, StretchKind::Auto, "a display stretch");
    }
    assert_eq!(shelf.thumbnail_rows().await, 2);

    // Served from the cache: no frame reads Pending again.
    let again = ready(shelf.review().thumbnails(&ids, &Stretch::Auto).await.unwrap());
    assert_eq!(again, cached);

    // Reopening shows the cached thumbnails without decoding the frames. On
    // Unix the source is unreadable meanwhile, so a decode could not succeed.
    shelf.reopen().await;
    #[cfg(unix)]
    let readable = lock_read(&shelf.path(0));
    let reopened = shelf.review().thumbnails(&ids, &Stretch::Auto).await.unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(shelf.path(0), readable).unwrap();
    assert_eq!(ready(reopened), cached);

    // A digest change: bytes rewritten in place under equal size and mtime.
    // Once the catalog records the new digest the thumbnail is decoded again.
    rewrite_in_place_keeping_stats(&shelf.path(0), 101, 0);
    let digest =
        shelf.library().catalog().verify_digest(ids[0], InventoryProbe::default()).await.unwrap();
    assert_eq!(digest.sha256, support::digest(&shelf.path(0)));
    let changed = shelf.review().thumbnails(&ids, &Stretch::Auto).await.unwrap();
    assert_eq!(changed[0].state, ThumbnailState::Pending, "{changed:?}");
    assert_eq!(changed[1].state, ThumbnailState::Ready { thumbnail: Box::new(cached[1].clone()) });
    let redecoded = ready(settled(shelf.review(), &ids).await);
    assert_eq!(redecoded[0].sha256, digest.sha256);
    assert_ne!(redecoded[0].sha256, cached[0].sha256);
    assert_ne!(redecoded[0].image.data, cached[0].image.data, "decoded from the new bytes");
    assert_eq!(redecoded[1], cached[1]);

    // An observation change: a rewrite with a new mtime, recorded by a scan.
    write_star_frame(&shelf.path(1), 202, 1);
    shelf.scan().await;
    assert_eq!(shelf.assets(), ids, "the rewritten frame keeps its asset");
    let observed = shelf.review().thumbnails(&ids, &Stretch::Auto).await.unwrap();
    let current = ThumbnailState::Ready { thumbnail: Box::new(redecoded[0].clone()) };
    assert_eq!(observed[0].state, current);
    assert_eq!(observed[1].state, ThumbnailState::Pending, "{observed:?}");
    let rescanned = ready(settled(shelf.review(), &ids).await);
    assert_eq!(rescanned[1].sha256, support::digest(&shelf.path(1)));
    assert_ne!(rescanned[1].sha256, cached[1].sha256);
    assert_eq!(shelf.thumbnail_rows().await, 2, "only the current bytes stay cached");
}

/// J22, spec 067 (T3-E2): a thumbnail request names the display stretch;
/// the thumbnail renders under it, replaces the cached one for the same
/// bytes, and starts or feeds no measurement and changes no other record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thumbnail_renders_the_requested_display_stretch() {
    let shelf = Shelf::new(|root| write_star_frames(root, 2)).await;
    let ids = shelf.assets();
    let manifest = shelf.manifest();
    let before = shelf.library_state().await;
    let auto = ready(settled(shelf.review(), &ids).await);

    let linear = Stretch::Linear { black: 0.0, white: 4000.0 };
    let requested = shelf.review().thumbnails(&ids, &linear).await.unwrap();
    assert!(requested.iter().all(|entry| entry.state == ThumbnailState::Pending), "{requested:?}");
    let stretched = ready(settled_under(shelf.review(), &ids, &linear).await);
    for (thumbnail, earlier) in stretched.iter().zip(&auto) {
        let applied = thumbnail.image.applied_stretch;
        assert_eq!(
            (applied.kind, applied.black, applied.white),
            (StretchKind::Linear, 0.0, 4000.0)
        );
        assert_eq!(thumbnail.sha256, earlier.sha256, "the same bytes");
        assert_ne!(thumbnail.image.data, earlier.image.data, "rendered under the stretch");
    }
    assert_eq!(shelf.thumbnail_rows().await, 2, "one cached thumbnail per frame");
    let again = ready(shelf.review().thumbnails(&ids, &linear).await.unwrap());
    assert_eq!(again, stretched, "served from the cache under the same stretch");

    let mtf = Stretch::Mtf { shadows: 0.1, midtones: 0.25, highlights: 0.9 };
    let toned = ready(settled_under(shelf.review(), &ids, &mtf).await);
    let applied = toned[0].image.applied_stretch;
    assert_eq!(
        (applied.kind, applied.shadows, applied.midtones, applied.highlights),
        (StretchKind::Mtf, 0.1, 0.25, 0.9)
    );
    let back = ready(settled_under(shelf.review(), &ids, &Stretch::Auto).await);
    assert_eq!(
        back.iter().map(|thumbnail| &thumbnail.image.data).collect::<Vec<_>>(),
        auto.iter().map(|thumbnail| &thumbnail.image.data).collect::<Vec<_>>()
    );

    let refused =
        shelf.review().thumbnails(&ids, &Stretch::Linear { black: 1.0, white: 1.0 }).await;
    assert!(matches!(refused, Err(LibraryError::InvalidField { .. })), "{refused:?}");

    let review = shelf.review();
    assert!(review.list_runs(0, 10).await.unwrap().is_empty(), "no measurement run exists");
    for state in review.frame_states(&ids).await.unwrap() {
        assert_eq!(state.state, FrameStateKind::NotMeasured, "{state:?}");
    }
    assert_eq!(shelf.library_state().await, before, "no asset, digest or session changes");
    assert_eq!(shelf.manifest(), manifest, "sources are only read");
}

/// A stretch equal in value to a cached one is served from the cache whatever
/// the sign of its zeros: the read and the write compare stretches alike, so
/// no request stays Pending.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thumbnail_stretch_with_a_signed_zero_reads_the_cached_render() {
    let shelf = Shelf::new(|root| write_star_frames(root, 2)).await;
    let ids = shelf.assets();
    let positive = Stretch::Linear { black: 0.0, white: 1.0 };
    let negative = Stretch::Linear { black: -0.0, white: 1.0 };
    let cached_positive = ready(settled_under(shelf.review(), &ids[..1], &positive).await);
    let cached_negative = ready(settled_under(shelf.review(), &ids[1..], &negative).await);

    let swapped = shelf.review().thumbnails(&ids[..1], &negative).await.unwrap();
    assert_eq!(ready(swapped), cached_positive, "-0.0 reads the +0.0 render");
    let swapped = shelf.review().thumbnails(&ids[1..], &positive).await.unwrap();
    assert_eq!(ready(swapped), cached_negative, "+0.0 reads the -0.0 render");
}

/// Switching to another stretch and back serves the first render again
/// without reading the source, also when the first render came from the
/// catalog after a reopen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn switching_stretches_back_reads_the_earlier_render_from_the_cache() {
    let mut shelf = Shelf::new(|root| write_star_frames(root, 2)).await;
    let ids = shelf.assets();
    let linear = Stretch::Linear { black: 0.0, white: 4000.0 };
    let auto = ready(settled(shelf.review(), &ids).await);
    shelf.reopen().await;
    let reopened = shelf.review().thumbnails(&ids, &Stretch::Auto).await.unwrap();
    assert_eq!(ready(reopened), auto, "Auto is Ready from the catalog after a reopen");
    let stretched = ready(settled_under(shelf.review(), &ids, &linear).await);

    #[cfg(unix)]
    let readable: Vec<_> = (0..ids.len()).map(|index| lock_read(&shelf.path(index))).collect();
    let back = shelf.review().thumbnails(&ids, &Stretch::Auto).await.unwrap();
    let again = shelf.review().thumbnails(&ids, &linear).await.unwrap();
    #[cfg(unix)]
    for (index, permissions) in readable.into_iter().enumerate() {
        std::fs::set_permissions(shelf.path(index), permissions).unwrap();
    }
    assert_eq!(ready(back), auto, "Auto is served again with no decode");
    assert_eq!(ready(again), stretched, "and so is Linear");
}

/// A frame that cannot be read serves only a render under the requested
/// stretch; with none cached it reads Unavailable.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreadable_frame_serves_only_the_requested_stretch() {
    let mut shelf = Shelf::new(|root| write_star_frames(root, 2)).await;
    let ids = shelf.assets();
    let linear = Stretch::Linear { black: 0.0, white: 4000.0 };
    let auto = ready(settled(shelf.review(), &ids).await);
    let stretched = ready(settled_under(shelf.review(), &ids[..1], &linear).await);
    for index in 0..ids.len() {
        std::fs::remove_file(shelf.path(index)).unwrap();
    }
    shelf.scan().await;

    let entries = shelf.review().thumbnails(&ids, &linear).await.unwrap();
    assert_eq!(
        entries[0].state,
        ThumbnailState::Ready { thumbnail: Box::new(stretched[0].clone()) }
    );
    assert!(
        matches!(entries[1].state, ThumbnailState::Unavailable { .. }),
        "only Auto is cached: {:?}",
        entries[1].state
    );
    let mtf = Stretch::Mtf { shadows: 0.1, midtones: 0.25, highlights: 0.9 };
    for entry in shelf.review().thumbnails(&ids, &mtf).await.unwrap() {
        assert!(matches!(entry.state, ThumbnailState::Unavailable { .. }), "{entry:?}");
    }
    assert_eq!(ready(shelf.review().thumbnails(&ids, &Stretch::Auto).await.unwrap()), auto);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thumbnail_failure_response_excludes_path_and_os_diagnostic() {
    let shelf = Shelf::new(|root| write_star_frames(root, 1)).await;
    let asset = shelf.assets()[0];
    let sentinel = shelf.path(0);
    let sentinel_text = sentinel.display().to_string();
    std::fs::remove_file(&sentinel).unwrap();
    let os_error_text = std::fs::File::open(&sentinel).unwrap_err().to_string();

    let entries = shelf.review().thumbnails(&[asset], &Stretch::Auto).await.unwrap();
    assert_eq!(entries[0].state, ThumbnailState::Pending);
    let entries = settled(shelf.review(), &[asset]).await;
    let response = serde_json::to_value(&entries[0]).unwrap();
    let response_text = response.to_string();

    assert!(
        !response_text.contains(&sentinel_text),
        "thumbnail IPC disclosed the source path: {response_text}"
    );
    assert!(
        !response_text.contains(&os_error_text),
        "thumbnail IPC disclosed OS error text: {response_text}"
    );
    assert_eq!(response["state"], "unreadable");
    assert_eq!(response["code"], "not_found");
    assert!(response["parameters"].is_object());
}

#[cfg(unix)]
fn read_folder_error(path: &Path) -> std::io::Error {
    use std::io::Read as _;

    let mut file = std::fs::File::open(path).unwrap();
    let mut byte = [0; 1];
    file.read(&mut byte).unwrap_err()
}

#[cfg(windows)]
fn read_folder_error(path: &Path) -> std::io::Error {
    std::fs::File::open(path).unwrap_err()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thumbnail_folder_response_excludes_path_and_os_diagnostic() {
    let shelf = Shelf::new(|root| write_star_frames(root, 1)).await;
    let asset = shelf.assets()[0];
    let sentinel = shelf.path(0);
    let sentinel_text = sentinel.display().to_string();
    std::fs::remove_file(&sentinel).unwrap();
    std::fs::create_dir(&sentinel).unwrap();
    let os_error_text = read_folder_error(&sentinel).to_string();

    let entries = shelf.review().thumbnails(&[asset], &Stretch::Auto).await.unwrap();
    assert_eq!(entries[0].state, ThumbnailState::Pending);
    let entries = settled(shelf.review(), &[asset]).await;
    let response = serde_json::to_value(&entries[0]).unwrap();
    let response_text = response.to_string();

    assert_eq!(response["state"], "unreadable");
    // SourceProbe::fingerprint assigns InvalidInput to directories, so thumbnail
    // failures use that stable code instead of platform-specific IO errors.
    assert_eq!(response["code"], "invalid_input");
    assert!(
        !response_text.contains(&sentinel_text),
        "thumbnail IPC disclosed the source path: {response_text}"
    );
    assert!(
        !response_text.contains(&os_error_text),
        "thumbnail IPC disclosed OS error text: {response_text}"
    );
    assert!(
        !response_text.contains("os error"),
        "thumbnail IPC disclosed an OS error: {response_text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thumbnail_never_starts_measurement() {
    let shelf = Shelf::new(|root| write_star_frames(root, 3)).await;
    let ids = shelf.assets();
    let manifest = shelf.manifest();
    let before = shelf.library_state().await;

    let thumbnails = ready(settled(shelf.review(), &ids).await);
    assert_eq!(thumbnails.len(), 3);
    let review = shelf.review();
    assert!(review.list_runs(0, 10).await.unwrap().is_empty(), "no measurement run exists");
    assert!(review.running_run().await.unwrap().is_none());
    for state in review.frame_states(&ids).await.unwrap() {
        assert_eq!(state.state, FrameStateKind::NotMeasured, "{state:?}");
        assert_eq!(state.values, [] as [platevault_core::MetricValue; 0]);
    }
    assert_eq!(shelf.library_state().await, before, "no asset, digest or session changes");
    assert_eq!(shelf.manifest(), manifest, "sources are only read");

    // Thumbnails never feed measurement: a run measures the full frame.
    let run = review.start_measurement(&ids, &[]).await.unwrap();
    let run = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let status = review.measurement_status(run.operation_id).await.unwrap();
            if status.state != RunState::Running {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run must settle");
    assert_eq!(run.state, RunState::Completed, "{run:?}");
    for (id, thumbnail) in ids.iter().zip(&thumbnails) {
        let detail = review.frame_detail(*id).await.unwrap();
        let record = detail.record.expect("measured");
        assert_eq!(record.basis.sha256(), Some(thumbnail.sha256.as_str()));
        let decoded = record.basis.decoded.expect("decoded basis");
        assert_eq!((decoded.width, decoded.height), (300, 200), "the full linear frame");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn histogram_bins_linear_plane_independent_of_stretch() {
    // 64×32 samples: 1000 + 10·(i mod 256) DN, so each of the 256 bins over
    // [1000, 3550] holds exactly 8 samples.
    let values: Vec<f64> =
        (0_u32..64 * 32).map(|index| 1000.0 + 10.0 * f64::from(index % 256)).collect();
    let shelf = Shelf::new(|root| {
        fits_u16(&root.join("ramp.fits"), 64, 32, &values, 0);
        vec!["ramp.fits".to_owned()]
    })
    .await;
    let asset = shelf.assets()[0];
    let review = shelf.review();
    let preview = review.open_frame(asset).await.unwrap();
    let statistics = &preview.planes[0].statistics;
    assert_eq!((statistics.min, statistics.max), (Some(1000.0), Some(3550.0)), "plane units");
    assert_eq!(statistics.histogram.len(), HISTOGRAM_BINS);
    assert_eq!(statistics.histogram, vec![8; HISTOGRAM_BINS]);
    assert_eq!(
        statistics.histogram.iter().map(|count| u64::from(*count)).sum::<u64>(),
        statistics.valid,
        "every valid sample is counted once"
    );

    // Different display stretches change the rendered gray values only.
    let tile = |stretch| TileRequest {
        asset_id: asset,
        sha256: preview.sha256.clone(),
        plane: 0,
        level: 0,
        x: 0,
        y: 0,
        width: 64,
        height: 32,
        stretch,
    };
    let mut grays = Vec::new();
    for stretch in [
        Stretch::Linear { black: 1000.0, white: 3550.0 },
        Stretch::Linear { black: 2000.0, white: 2100.0 },
        Stretch::Mtf { shadows: 0.0, midtones: 0.1, highlights: 1.0 },
        Stretch::Auto,
    ] {
        grays.push(review.preview_tile(&tile(stretch)).await.unwrap().data);
    }
    grays.dedup();
    assert_eq!(grays.len(), 4, "each stretch renders differently");
    let thumbnail = ready(settled(review, &[asset]).await).remove(0);
    assert_eq!(thumbnail.image.applied_stretch.kind, StretchKind::Auto);
    let reopened = review.open_frame(asset).await.unwrap();
    assert_eq!(reopened.planes[0].statistics, *statistics, "the histogram never follows a stretch");
}

/// Clients that keep requesting thumbnails while the decodes run, and after,
/// get one decode per frame and digest: each frame's row is written once, and
/// every Ready answer carries that decode.
///
/// PR-justified: guards the stale-snapshot / double-write regression (a
/// second decode of the same digest replacing a stored row). It needs 8
/// concurrent clients, six real decodes and a 500 ms hold for a late write to
/// land, so no single-client or mocked test reproduces it; a merge that
/// breaks single-flight ships duplicate decodes and flickering rows, so
/// nightly is too late.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn repeated_thumbnail_requests_store_one_decode_per_digest() {
    const CLIENTS: usize = 8;
    // Each client keeps asking while the decodes run; once every answer is
    // Ready, 25 more calls are the "after".
    const SETTLED_CALLS: usize = 25;
    let shelf = Shelf::new(|root| write_star_frames(root, 6)).await;
    let ids = shelf.assets();
    let clients: Vec<_> = (0..CLIENTS)
        .map(|_| {
            let library = Arc::clone(shelf.library());
            let ids = ids.clone();
            tokio::spawn(async move {
                let mut seen: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
                let mut settled_calls = 0;
                while settled_calls < SETTLED_CALLS {
                    let entries =
                        library.frame_review().thumbnails(&ids, &Stretch::Auto).await.unwrap();
                    let mut all_ready = true;
                    for entry in entries {
                        match entry.state {
                            ThumbnailState::Ready { thumbnail } => {
                                seen.entry(entry.asset_id)
                                    .or_default()
                                    .insert(thumbnail.decoded_at);
                            }
                            ThumbnailState::Pending => all_ready = false,
                            other => panic!("{}: {other:?}", entry.asset_id),
                        }
                    }
                    if all_ready {
                        settled_calls += 1;
                    }
                    tokio::task::yield_now().await;
                }
                seen
            })
        })
        .collect();
    let mut seen: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
    tokio::time::timeout(Duration::from_secs(60), async {
        for client in clients {
            for (asset, decodes) in client.await.unwrap() {
                seen.entry(asset).or_default().extend(decodes);
            }
        }
    })
    .await
    .expect("every client settles");
    // A redundant decode still running would replace a row within this time.
    tokio::time::sleep(Duration::from_millis(500)).await;
    for entry in shelf.review().thumbnails(&ids, &Stretch::Auto).await.unwrap() {
        let ThumbnailState::Ready { thumbnail } = entry.state else {
            panic!("{}: {:?}", entry.asset_id, entry.state);
        };
        seen.entry(entry.asset_id).or_default().insert(thumbnail.decoded_at);
    }
    assert_eq!(seen.len(), ids.len());
    for (asset, decodes) in &seen {
        assert_eq!(decodes.len(), 1, "{asset} was decoded more than once: {decodes:?}");
    }
    let mut expected: Vec<(String, String)> = seen
        .iter()
        .map(|(asset, decodes)| (asset.to_string(), decodes.first().unwrap().clone()))
        .collect();
    expected.sort();
    let mut rows = shelf.thumbnail_decodes().await;
    rows.sort();
    assert_eq!(rows, expected, "one row per frame, written by its one decode");
}

/// The limits the model exports to the bindings are the limits the renderer
/// enforces (PIX-FR-30).
#[test]
fn exported_preview_limits_match_the_renderer() {
    assert_eq!(MAX_TILE_SIDE, platevault_pixels::display::MAX_TILE_SIDE);
    assert_eq!(MAX_TILE_LEVEL, platevault_pixels::display::MAX_LEVEL);
    assert_eq!(THUMBNAIL_SIDE, platevault_pixels::display::THUMBNAIL_SIDE);
}

/// An unsigned 16-bit RGGB frame whose four sites of cell (cx, cy) all read
/// `1000 + 10 * cx + 100 * cy`, so a pixel's value names its cell.
fn write_rggb_frame(path: &Path, width: u32, height: u32) {
    let values: Vec<f64> = (0..width * height)
        .map(|i| f64::from(1000 + 10 * ((i % width) / 2) + 100 * ((i / width) / 2)))
        .collect();
    let samples = quantize(&values, StoredFormat::I16, BZERO);
    let mut cards = header(0);
    cards.push(("BAYERPAT", "'RGGB'".into()));
    let bytes = write_fits(&FitsImage {
        width,
        height,
        channels: 1,
        samples: &samples,
        scaling: BZERO,
        blank: None,
        cards: &cards,
    })
    .unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// PIX-AC-41: the tile IPC returns 3 channels for an RGGB frame and 1 for a
/// mono frame, and a gray thumbnail cached by an earlier pipeline is decoded
/// again once as colour.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn colour_frame_tiles_and_thumbnails_carry_three_channels() {
    let mut shelf = Shelf::new(|root| {
        write_rggb_frame(&root.join("Ha_rggb.fits"), 64, 48);
        fits_u16(&root.join("Ha_mono.fits"), 64, 48, &vec![1500.0; 64 * 48], 1);
        vec!["Ha_rggb.fits".into(), "Ha_mono.fits".into()]
    })
    .await;
    let ids = shelf.assets();
    let tile = |asset, sha256: &str, width, height| TileRequest {
        asset_id: asset,
        sha256: sha256.into(),
        plane: 0,
        level: 0,
        x: 0,
        y: 0,
        width,
        height,
        stretch: Stretch::Linear { black: 1000.0, white: 1500.0 },
    };

    let rggb = shelf.review().open_frame(ids[0]).await.unwrap();
    let colour = shelf.review().preview_tile(&tile(ids[0], &rggb.sha256, 32, 24)).await.unwrap();
    assert_eq!((colour.channels, colour.width, colour.height), (3, 32, 24));
    let data = BASE64.decode(&colour.data).unwrap();
    assert_eq!(data.len(), 32 * 24 * 3);
    // Cell (1, 2) holds 1000 + 10 + 200 = 1210: (1210 - 1000) / 500 * 255 = 107.1.
    let at = (2 * 32 + 1) * 3;
    assert_eq!(data[at..at + 3], [107, 107, 107]);
    assert_eq!(colour.masks, None, "no output pixel is masked");

    let mono = shelf.review().open_frame(ids[1]).await.unwrap();
    let gray = shelf.review().preview_tile(&tile(ids[1], &mono.sha256, 64, 48)).await.unwrap();
    assert_eq!((gray.channels, gray.width, gray.height), (1, 64, 48));
    assert_eq!(BASE64.decode(&gray.data).unwrap().len(), 64 * 48);

    // The thumbnail of the RGGB frame is the colour grid, 32 x 24.
    let first = ready(settled(shelf.review(), &ids).await);
    let thumbnail = &first[0].image;
    assert_eq!((thumbnail.channels, thumbnail.width, thumbnail.height), (3, 32, 24));
    assert_eq!(BASE64.decode(&thumbnail.data).unwrap().len(), 32 * 24 * 3);
    assert_eq!(first[1].image.channels, 1);

    // A thumbnail an earlier pipeline cached as gray is decoded again once.
    let url = format!("sqlite://{}", shelf.database.display());
    let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
    let aged = sqlx::query(
        "UPDATE frame_thumbnails SET pipeline = 1, channels = 1, data = zeroblob(16 * 12), \
         width = 16, height = 12 WHERE asset_id = ?1",
    )
    .bind(ids[0].to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    assert_eq!(aged.rows_affected(), 1);
    conn.close().await.unwrap();
    shelf.reopen().await;
    let again = shelf.review().thumbnails(&ids[..1], &Stretch::Auto).await.unwrap();
    assert_eq!(again[0].state, ThumbnailState::Pending, "an old gray thumbnail is not served");
    let rebuilt = ready(settled(shelf.review(), &ids[..1]).await);
    assert_eq!((rebuilt[0].image.channels, rebuilt[0].image.width), (3, 32));
    assert_eq!(shelf.thumbnail_rows().await, 2, "replaced, not added");
}
