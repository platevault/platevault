// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! On-demand download of the Tycho-2 lite star catalogue.
//!
//! Only this 25 MB catalogue is fetched, and only when the user turned the
//! backend on. Gaia data (CC BY-SA 3.0 IGO) is never bundled or fetched here.

use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// File name inside the data directory.
pub const TYCHO2_LITE_FILE: &str = "stars-lite-tycho2.bin";
/// Hosted by the seiza project; SHA-256 matches `regression/hosted.json`.
pub const TYCHO2_LITE_URL: &str = "https://downloads.seiza.fyi/data/stars-lite-tycho2.bin";
/// SHA-256 of the 25 473 888-byte file, checked after every download.
pub const TYCHO2_LITE_SHA256: &str =
    "9fdf3ce736cf6602ad676d3b50a673a25c0843358241c07ad617fcd05a6f1b1b";

/// User settings for the optional seiza backend. Off by default.
///
/// shortcut: a plain struct, not yet a key in the settings registry; the
/// registry key and UI belong to the slice that wires the backend in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SeizaSettings {
    /// Whether the seiza backend may be used at all.
    pub enabled: bool,
    /// Directory the catalogue is stored in. `None` means not chosen yet.
    pub data_dir: Option<PathBuf>,
}

/// Why the catalogue could not be made available.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    /// The backend is switched off in settings.
    #[error("the seiza backend is disabled")]
    Disabled,
    /// No data directory was chosen.
    #[error("no seiza data directory is set")]
    NoDataDir,
    /// The download or the file system failed.
    #[error("catalogue download failed: {0}")]
    Download(String),
    /// The downloaded bytes did not match the pinned SHA-256.
    #[error("catalogue checksum mismatch: got {0}")]
    Checksum(String),
}

/// Return the catalogue path, downloading it first when it is missing or its
/// checksum is wrong. Blocking: run it on a worker thread.
///
/// # Errors
/// See [`CatalogError`]. A failed or mismatching download leaves no file at
/// the final path.
pub fn ensure_catalog(settings: &SeizaSettings) -> Result<PathBuf, CatalogError> {
    if !settings.enabled {
        return Err(CatalogError::Disabled);
    }
    let dir = settings.data_dir.as_deref().ok_or(CatalogError::NoDataDir)?;
    let target = dir.join(TYCHO2_LITE_FILE);
    if file_sha256(&target).is_ok_and(|h| h == TYCHO2_LITE_SHA256) {
        return Ok(target);
    }
    download_to(TYCHO2_LITE_URL, TYCHO2_LITE_SHA256, &target)?;
    Ok(target)
}

/// Download `url` to `target`, verifying `sha256` before the file appears.
fn download_to(url: &str, sha256: &str, target: &Path) -> Result<(), CatalogError> {
    let io = |e: std::io::Error| CatalogError::Download(e.to_string());
    let dir = target.parent().ok_or(CatalogError::NoDataDir)?;
    std::fs::create_dir_all(dir).map_err(io)?;
    let partial = target.with_extension("bin.part");
    let result = fetch_verified(url, sha256, &partial);
    match result {
        Ok(()) => std::fs::rename(&partial, target).map_err(io),
        Err(e) => {
            // Best effort: a stale partial file is overwritten next time anyway.
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

fn fetch_verified(url: &str, sha256: &str, partial: &Path) -> Result<(), CatalogError> {
    let net = |e: reqwest::Error| CatalogError::Download(e.to_string());
    let io = |e: std::io::Error| CatalogError::Download(e.to_string());
    let mut resp = reqwest::blocking::get(url).map_err(net)?.error_for_status().map_err(net)?;
    let mut file = std::fs::File::create(partial).map_err(io)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut resp, &mut buf).map_err(io)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(io)?;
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

    #[test]
    fn disabled_and_missing_dir_are_refused_without_network() {
        let off = SeizaSettings { enabled: false, data_dir: Some("/nonexistent".into()) };
        assert!(matches!(ensure_catalog(&off), Err(CatalogError::Disabled)));
        let no_dir = SeizaSettings { enabled: true, data_dir: None };
        assert!(matches!(ensure_catalog(&no_dir), Err(CatalogError::NoDataDir)));
    }

    #[test]
    fn file_sha256_matches_known_vector() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("x.bin");
        std::fs::write(&path, b"abc").expect("write");
        assert_eq!(
            file_sha256(&path).expect("hash"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn wrong_checksum_is_rejected_and_leaves_no_file() {
        // Serve nothing: a local one-shot HTTP server keeps the test offline.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 1024];
            let _ = std::io::Read::read(&mut s, &mut buf);
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc")
                .expect("write");
        });
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join(TYCHO2_LITE_FILE);
        let url = format!("http://127.0.0.1:{port}/f.bin");
        let err = download_to(&url, TYCHO2_LITE_SHA256, &target);
        server.join().expect("server");
        assert!(
            matches!(err, Err(CatalogError::Checksum(ref h)) if h.starts_with("ba7816bf")),
            "{err:?}"
        );
        assert!(!target.exists());
        // The right checksum for the same bytes installs the file.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 1024];
            let _ = std::io::Read::read(&mut s, &mut buf);
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc")
                .expect("write");
        });
        let ok = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        download_to(&format!("http://127.0.0.1:{port}/f.bin"), ok, &target).expect("installs");
        server.join().expect("server");
        assert_eq!(std::fs::read(&target).expect("read"), b"abc");
    }

    /// Network test: `cargo test -p platevault_solver_seiza -- --ignored`.
    #[test]
    #[ignore = "downloads 25 MB from downloads.seiza.fyi"]
    fn real_download_verifies_the_pinned_checksum() {
        let dir = tempfile::tempdir().expect("tempdir");
        let s = SeizaSettings { enabled: true, data_dir: Some(dir.path().join("seiza")) };
        let path = ensure_catalog(&s).expect("download");
        assert_eq!(file_sha256(&path).expect("hash"), TYCHO2_LITE_SHA256);
        // Second call finds the verified file and returns without a download.
        assert_eq!(ensure_catalog(&s).expect("cached"), path);
    }

    #[test]
    fn unreachable_url_leaves_no_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("sub").join(TYCHO2_LITE_FILE);
        let err = download_to("http://127.0.0.1:9/none.bin", TYCHO2_LITE_SHA256, &target);
        assert!(matches!(err, Err(CatalogError::Download(_))));
        assert!(!target.exists());
        assert!(!target.with_extension("bin.part").exists());
    }
}
