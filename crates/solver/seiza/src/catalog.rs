// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! On-demand download of the Tycho-2 lite star catalogue.
//!
//! Only this 25 MB catalogue is fetched, on first use. Gaia data (CC BY-SA 3.0 IGO) is never bundled or fetched here.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use sha2::{Digest, Sha256};

/// File name inside the data directory.
pub const TYCHO2_LITE_FILE: &str = "stars-lite-tycho2.bin";
/// Hosted by the seiza project; SHA-256 matches `regression/hosted.json`.
pub const TYCHO2_LITE_URL: &str = "https://downloads.seiza.fyi/data/stars-lite-tycho2.bin";
/// SHA-256 of the 25 473 888-byte file, checked after every download.
pub const TYCHO2_LITE_SHA256: &str =
    "9fdf3ce736cf6602ad676d3b50a673a25c0843358241c07ad617fcd05a6f1b1b";

/// Why the catalogue could not be made available.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    /// The download or the file system failed.
    #[error("catalogue download failed: {0}")]
    Download(String),
    /// The downloaded bytes did not match the pinned SHA-256.
    #[error("catalogue checksum mismatch: got {0}")]
    Checksum(String),
    /// The cancel flag was set during the download.
    #[error("catalogue download cancelled")]
    Cancelled,
}

/// Where a catalogue file is fetched from and the SHA-256 it must have.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub url: &'a str,
    pub sha256: &'a str,
}

impl Source<'static> {
    /// The pinned Tycho-2 lite catalogue.
    pub const TYCHO2_LITE: Self = Self { url: TYCHO2_LITE_URL, sha256: TYCHO2_LITE_SHA256 };
}

/// Bytes received so far and the total, when the server reports it.
pub type Progress<'a> = &'a mut dyn FnMut(u64, Option<u64>);

/// Return the catalogue path inside `data_dir`, downloading it first when it
/// is missing or its checksum is wrong. Blocking: run it on a worker thread.
/// `progress` is called after every chunk; setting `cancel` stops the
/// download at the next chunk.
///
/// # Errors
/// See [`CatalogError`]. A failed, cancelled or mismatching download leaves
/// no file at the final path.
pub fn ensure_catalog(
    data_dir: &Path,
    source: Source<'_>,
    progress: Progress<'_>,
    cancel: &AtomicBool,
) -> Result<PathBuf, CatalogError> {
    let target = crate::catalog_path(data_dir);
    if file_sha256(&target).is_ok_and(|h| h == source.sha256) {
        return Ok(target);
    }
    download_to(source.url, source.sha256, &target, progress, cancel)?;
    Ok(target)
}

/// Download `url` to `target`, verifying `sha256` before the file appears.
fn download_to(
    url: &str,
    sha256: &str,
    target: &Path,
    progress: Progress<'_>,
    cancel: &AtomicBool,
) -> Result<(), CatalogError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let io = |e: std::io::Error| CatalogError::Download(e.to_string());
    let dir = target.parent().ok_or_else(|| CatalogError::Download("no data directory".into()))?;
    std::fs::create_dir_all(dir).map_err(io)?;
    // One file per download: a cancelled download that ends late must not delete
    // or overwrite the partial file of the retry that replaced it.
    let partial =
        target.with_extension(format!("bin.{}.part", NEXT.fetch_add(1, Ordering::Relaxed)));
    let result = fetch_verified(url, sha256, &partial, progress, cancel);
    match result {
        Ok(()) => std::fs::rename(&partial, target).map_err(io),
        Err(e) => {
            // Best effort: a stale partial file is overwritten next time anyway.
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

fn fetch_verified(
    url: &str,
    sha256: &str,
    partial: &Path,
    progress: Progress<'_>,
    cancel: &AtomicBool,
) -> Result<(), CatalogError> {
    let net = |e: reqwest::Error| CatalogError::Download(e.to_string());
    let io = |e: std::io::Error| CatalogError::Download(e.to_string());
    // shortcut: one overall deadline, since blocking reqwest has no per-read
    // timeout; 10 minutes covers 25 MB at about 50 kB/s. Upgrade to a streaming
    // client with a read timeout if slower links matter.
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(30))
        .timeout(std::time::Duration::from_secs(600))
        .build()
        .map_err(net)?;
    let mut resp = client.get(url).send().map_err(net)?.error_for_status().map_err(net)?;
    let total = resp.content_length();
    let mut received = 0_u64;
    let mut file = std::fs::File::create(partial).map_err(io)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(CatalogError::Cancelled);
        }
        let n = std::io::Read::read(&mut resp, &mut buf).map_err(io)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(io)?;
        received += n as u64;
        progress(received, total);
    }
    file.sync_all().map_err(io)?;
    let got = hex::encode(hasher.finalize());
    if got == sha256 {
        Ok(())
    } else {
        Err(CatalogError::Checksum(got))
    }
}

fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut f, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    /// Serve `abc` once on a local port and return its URL, keeping tests offline.
    fn serve_abc() -> (String, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 1024];
            let _ = std::io::Read::read(&mut s, &mut buf);
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc");
        });
        (format!("http://127.0.0.1:{port}/f.bin"), server)
    }

    fn quiet(_: u64, _: Option<u64>) {}

    #[test]
    fn file_sha256_matches_known_vector() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("x.bin");
        std::fs::write(&path, b"abc").expect("write");
        assert_eq!(file_sha256(&path).expect("hash"), ABC);
    }

    #[test]
    fn wrong_checksum_is_rejected_and_leaves_no_file() {
        let (url, server) = serve_abc();
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join(TYCHO2_LITE_FILE);
        let err =
            download_to(&url, TYCHO2_LITE_SHA256, &target, &mut quiet, &AtomicBool::new(false));
        server.join().expect("server");
        assert!(
            matches!(err, Err(CatalogError::Checksum(ref h)) if h.starts_with("ba7816bf")),
            "{err:?}"
        );
        assert!(!target.exists());
    }

    #[test]
    fn right_checksum_installs_the_file_and_reports_progress() {
        let (url, server) = serve_abc();
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join(TYCHO2_LITE_FILE);
        let mut seen = Vec::new();
        let mut record = |got: u64, total: Option<u64>| seen.push((got, total));
        download_to(&url, ABC, &target, &mut record, &AtomicBool::new(false)).expect("installs");
        server.join().expect("server");
        assert_eq!(std::fs::read(&target).expect("read"), b"abc");
        assert_eq!(seen.last(), Some(&(3, Some(3))));
    }

    fn no_partials(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .expect("read dir")
            .all(|e| e.expect("entry").path().extension().is_none_or(|x| x != "part"))
    }

    #[test]
    fn cancel_stops_the_download_and_leaves_no_file() {
        let (url, server) = serve_abc();
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join(TYCHO2_LITE_FILE);
        let err = download_to(&url, ABC, &target, &mut quiet, &AtomicBool::new(true));
        server.join().expect("server");
        assert!(matches!(err, Err(CatalogError::Cancelled)), "{err:?}");
        assert!(!target.exists());
        assert!(no_partials(target.parent().expect("dir")));
    }

    /// Network test: `cargo test -p platevault_solver_seiza -- --ignored`.
    #[test]
    #[ignore = "downloads 25 MB from downloads.seiza.fyi"]
    fn real_download_verifies_the_pinned_checksum() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data = dir.path().join("seiza");
        let path = ensure_catalog(&data, Source::TYCHO2_LITE, &mut quiet, &AtomicBool::new(false))
            .expect("download");
        assert_eq!(file_sha256(&path).expect("hash"), TYCHO2_LITE_SHA256);
        // Second call finds the verified file and returns without a download.
        assert_eq!(
            ensure_catalog(&data, Source::TYCHO2_LITE, &mut quiet, &AtomicBool::new(true))
                .expect("cached"),
            path
        );
    }

    #[test]
    fn unreachable_url_leaves_no_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("sub").join(TYCHO2_LITE_FILE);
        let err = download_to(
            "http://127.0.0.1:9/none.bin",
            TYCHO2_LITE_SHA256,
            &target,
            &mut quiet,
            &AtomicBool::new(false),
        );
        assert!(matches!(err, Err(CatalogError::Download(_))));
        assert!(!target.exists());
        assert!(no_partials(target.parent().expect("dir")));
    }
}
