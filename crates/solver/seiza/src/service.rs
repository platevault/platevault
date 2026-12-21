// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Makes the seiza backend ready: downloads the catalogue on first use, opens
//! it and hands the solver to the app. One state machine the UI reads.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use platevault_core::solver::Solver;

use crate::{ensure_catalog, SeizaSolver, Source, TYCHO2_LITE_SHA256, TYCHO2_LITE_URL};

/// Where the backend stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Not prepared, or the download was cancelled.
    Idle,
    /// The catalogue is downloading.
    Downloading { received: u64, total: Option<u64> },
    /// The solver is installed.
    Ready,
    /// The catalogue could not be fetched or opened.
    Failed(String),
}

type Install = Box<dyn Fn(Arc<dyn Solver>) + Send + Sync>;

/// Prepares the backend in the background and reports its status.
pub struct Service {
    data_dir: PathBuf,
    url: String,
    sha256: String,
    install: Install,
    status: Mutex<Status>,
    /// The running download's own flag. Each `prepare` makes a new one, so an
    /// older download that is still winding down can neither be revived nor
    /// write the status of the newer one.
    cancel: Mutex<Arc<AtomicBool>>,
}

impl Service {
    /// A service that stores the catalogue in `data_dir` and passes the ready
    /// solver to `install`.
    #[must_use]
    pub fn new(data_dir: PathBuf, install: Install) -> Arc<Self> {
        Self::with_source(data_dir, TYCHO2_LITE_URL, TYCHO2_LITE_SHA256, install)
    }

    pub(crate) fn with_source(
        data_dir: PathBuf,
        url: &str,
        sha256: &str,
        install: Install,
    ) -> Arc<Self> {
        Arc::new(Self {
            data_dir,
            url: url.to_owned(),
            sha256: sha256.to_owned(),
            install,
            status: Mutex::new(Status::Idle),
            cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
        })
    }

    /// The current status.
    #[must_use]
    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Set the status, unless a newer download has replaced `run`'s.
    fn set(&self, run: &Arc<AtomicBool>, status: Status) {
        let current = self.cancel.lock().unwrap_or_else(PoisonError::into_inner);
        if Arc::ptr_eq(&current, run) {
            *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
        }
    }

    /// Start preparing on a worker thread. Does nothing while downloading or
    /// once ready; after a failure or a cancel it starts again.
    pub fn prepare(self: &Arc<Self>) {
        {
            let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
            if matches!(*status, Status::Downloading { .. } | Status::Ready) {
                return;
            }
            *status = Status::Downloading { received: 0, total: None };
        }
        let run = Arc::new(AtomicBool::new(false));
        *self.cancel.lock().unwrap_or_else(PoisonError::into_inner) = Arc::clone(&run);
        let this = Arc::clone(self);
        std::thread::spawn(move || this.run(&run));
    }

    /// Stop a running download. The status returns to [`Status::Idle`] at once.
    pub fn cancel_download(&self) {
        self.cancel.lock().unwrap_or_else(PoisonError::into_inner).store(true, Ordering::Relaxed);
        // At once, so a retry starts a new download instead of waiting for this one to wind down.
        let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*status, Status::Downloading { .. }) {
            *status = Status::Idle;
        }
    }

    fn run(&self, cancel: &Arc<AtomicBool>) {
        let mut progress =
            |received, total| self.set(cancel, Status::Downloading { received, total });
        let source = Source { url: &self.url, sha256: &self.sha256 };
        let outcome = ensure_catalog(&self.data_dir, source, &mut progress, cancel)
            .map_err(|error| error.to_string())
            .and_then(|path| SeizaSolver::open(&path).map_err(|error| error.to_string()));
        match outcome {
            _ if cancel.load(Ordering::Relaxed) => self.set(cancel, Status::Idle),
            Ok(solver) => {
                (self.install)(Arc::new(solver));
                self.set(cancel, Status::Ready);
            }
            Err(message) => {
                tracing::warn!(%message, "plate solver not ready");
                self.set(cancel, Status::Failed(message));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{Duration, Instant};

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn serve_abc() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = std::io::Read::read(&mut s, &mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
                );
            }
        });
        format!("http://127.0.0.1:{port}/f.bin")
    }

    fn settled(service: &Service) -> Status {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            let status = service.status();
            if !matches!(status, Status::Downloading { .. }) {
                return status;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        service.status()
    }

    #[test]
    fn a_download_that_is_not_a_catalogue_ends_failed_and_installs_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let installed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&installed);
        let service = Service::with_source(
            dir.path().to_path_buf(),
            &serve_abc(),
            ABC,
            Box::new(move |_| flag.store(true, Ordering::Relaxed)),
        );
        service.prepare();
        assert!(matches!(settled(&service), Status::Failed(_)));
        assert!(!installed.load(Ordering::Relaxed));
    }

    /// Answers the n-th connection after `delays[n]`, each with the body `abc`.
    fn serve_abc_after(delays: [u64; 2]) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            for delay in delays {
                let Ok((mut s, _)) = listener.accept() else { return };
                std::thread::spawn(move || {
                    let mut buf = [0u8; 1024];
                    let _ = std::io::Read::read(&mut s, &mut buf);
                    let _ = s.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\n",
                    );
                    std::thread::sleep(Duration::from_millis(delay));
                    let _ = s.write_all(b"abc");
                });
            }
        });
        format!("http://127.0.0.1:{port}/f.bin")
    }

    #[test]
    fn a_cancelled_download_that_ends_late_does_not_touch_the_retry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = Service::with_source(
            dir.path().to_path_buf(),
            &serve_abc_after([400, 1500]),
            ABC,
            Box::new(|_| {}),
        );
        service.prepare();
        std::thread::sleep(Duration::from_millis(100));
        service.cancel_download();
        service.prepare();
        // The first download ends at ~400 ms; the retry is still waiting for its body.
        std::thread::sleep(Duration::from_millis(800));
        assert!(matches!(service.status(), Status::Downloading { .. }), "{:?}", service.status());
    }

    #[test]
    fn an_unreachable_source_ends_failed_and_can_be_retried() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = Service::with_source(
            dir.path().to_path_buf(),
            "http://127.0.0.1:9/none.bin",
            ABC,
            Box::new(|_| {}),
        );
        service.prepare();
        assert!(matches!(settled(&service), Status::Failed(_)));
        service.prepare();
        assert!(matches!(settled(&service), Status::Failed(_)));
    }
}
