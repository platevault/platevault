// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! F-17 (astro_plan-a6mdf) load harness: UI read commands against a 221-file
//! library while back-to-back rescans and the calibration watcher write.
//!
//! Ignored by default. Run it under load with
//! `F17_SECONDS=30 cargo test -p platevault_core --test it f17_load -- --ignored --nocapture`
//! and read the `F17 cmd=...` lines: worst-case latency per UI read command.
//! The `F17_*` variables are read only here.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use persistence_library::SessionQuery;
use platevault_core::calibration_process::ProcessHost;
use platevault_core::handoff::{ViewLaunch, ViewLauncher};
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::{LocationRole, NativePath};

#[path = "support/scan.rs"]
mod scan_support;
use scan_support::ScanWatch;

#[derive(Default)]
struct Launcher(Mutex<Vec<ViewLaunch>>);
impl ViewLauncher for Launcher {
    fn launch(&self, launch: &ViewLaunch) -> Result<(), String> {
        self.0.lock().unwrap().push(launch.clone());
        Ok(())
    }
}

fn write_fits(path: &Path, cards: &[String]) {
    let mut header = Vec::new();
    for card in cards.iter().map(String::as_str).chain(["END"]) {
        let mut bytes = [b' '; 80];
        bytes[..card.len()].copy_from_slice(card.as_bytes());
        header.extend_from_slice(&bytes);
    }
    header.resize(header.len().div_ceil(2880) * 2880, b' ');
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(&header).unwrap();
    file.write_all(&[0_u8; 2880]).unwrap();
}

/// 221 FITS files: 7 nights of 10 frames per kind, plus 11 extra lights.
fn generate(root: &Path) -> usize {
    let mut count = 0;
    for night in 0..7 {
        let day = format!("2026-09-{:02}", night + 1);
        for kind in ["LIGHT", "DARK", "FLAT"] {
            let folder = root.join(format!("M31/{day}_{night}/{kind}"));
            std::fs::create_dir_all(&folder).unwrap();
            let frames = if kind == "LIGHT" && night == 0 { 21 } else { 10 };
            for frame in 0..frames {
                let (minute, second) = (frame / 3, (frame % 3) * 20);
                let cards = [
                    "SIMPLE  =                    T".to_owned(),
                    "BITPIX  =                   16".to_owned(),
                    "NAXIS   =                    2".to_owned(),
                    "NAXIS1  =                    4".to_owned(),
                    "NAXIS2  =                    4".to_owned(),
                    format!("IMAGETYP= '{kind}'"),
                    "OBJECT  = 'M31'".to_owned(),
                    "FILTER  = 'L'".to_owned(),
                    "EXPTIME =                  300".to_owned(),
                    format!("DATE-OBS= '{day}T21:{minute:02}:{second:02}'"),
                    "RA      =            10.684708".to_owned(),
                    "DEC     =             41.26875".to_owned(),
                    "FOCALLEN=                  530".to_owned(),
                    "XPIXSZ  =                 3.76".to_owned(),
                ];
                write_fits(&folder.join(format!("{kind}_{frame:04}.fits")), &cards);
                count += 1;
            }
        }
    }
    count
}

fn env_secs(name: &str, default: u64) -> Duration {
    Duration::from_secs(std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default))
}

fn report(name: &str, mut samples: Vec<Duration>) {
    samples.sort();
    let n = samples.len();
    let at = |percent: usize| samples.get((n * percent / 100).min(n.saturating_sub(1))).copied();
    println!(
        "F17 cmd={name} n={n} p50={:?} p99={:?} worst={:?}",
        at(50).unwrap_or_default(),
        at(99).unwrap_or_default(),
        samples.last().copied().unwrap_or_default()
    );
}

#[test]
#[ignore = "load harness: run by hand under CPU or IO load, see the module doc"]
fn f17_load() {
    let workers = std::env::var("F17_WORKERS").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .unwrap()
        .block_on(run());
}

#[allow(clippy::too_many_lines, reason = "one linear harness script: setup, loops, report")]
async fn run() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path().join("captures");
    assert_eq!(generate(&root), 221);
    let library = Arc::new(Library::open(&data.path().join("catalog.sqlite"), None).await.unwrap());
    let location = library
        .register_location(NativePath::from_path(&root), "f17".into(), LocationRole::Captures)
        .await
        .unwrap();
    let watch = ScanWatch::new(&library);
    let scan = library.start_scan(location.id, None).await.unwrap();
    watch.terminal(scan.id, Duration::from_secs(600)).await;

    let stop = Arc::new(AtomicBool::new(false));
    let mut tasks = Vec::new();
    {
        let (l, s) = (Arc::clone(&library), Arc::clone(&stop));
        tasks.push(tokio::spawn(async move {
            let host =
                ProcessHost { launcher: Arc::new(Launcher::default()) as Arc<dyn ViewLauncher> };
            while !s.load(Ordering::Acquire) {
                let _ = l.calibration_watch(&host, false).await;
            }
        }));
    }
    {
        let (l, s, id) = (Arc::clone(&library), Arc::clone(&stop), location.id);
        tasks.push(tokio::spawn(async move {
            while !s.load(Ordering::Acquire) {
                let w = ScanWatch::new(&l);
                if let Ok(op) = l.start_scan(id, None).await {
                    w.terminal(op.id, Duration::from_secs(600)).await;
                }
            }
        }));
    }
    // The UI: one task per command, each a sequential loop with a short pause.
    let run_for = env_secs("F17_SECONDS", 30);
    let mut ui = Vec::new();
    macro_rules! ui_loop {
        ($name:expr, $l:ident => $body:expr) => {{
            let (l, s) = (Arc::clone(&library), Arc::clone(&stop));
            ui.push(tokio::spawn(async move {
                let mut samples = Vec::new();
                while !s.load(Ordering::Acquire) {
                    let t = Instant::now();
                    let r: Result<(), String> = {
                        let $l = &l;
                        $body
                    }
                    .await;
                    samples.push(t.elapsed());
                    if let Err(e) = r {
                        println!("F17 cmd={} error after {:?}: {e}", $name, t.elapsed());
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                ($name, samples)
            }));
        }};
    }
    ui_loop!("list_locations", l => async {
        l.catalog().list_locations().await.map(drop).map_err(|e| e.to_string())
    });
    ui_loop!("list_sessions", l => async {
        l.catalog().list_sessions(&SessionQuery::default()).await.map(drop).map_err(|e| e.to_string())
    });
    ui_loop!("session_issue_sources", l => async {
        l.catalog()
            .session_issue_sources(InventoryProbe::default())
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    });
    ui_loop!("calibration_processes", l => async {
        l.calibration_processes().await.map(drop).map_err(|e| e.to_string())
    });

    // Extra heavy readers, as a UI page that fires many commands at once.
    let heavy: usize = std::env::var("F17_HEAVY").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    for _ in 0..heavy {
        let (l, s) = (Arc::clone(&library), Arc::clone(&stop));
        tasks.push(tokio::spawn(async move {
            while !s.load(Ordering::Acquire) {
                let _ = l.catalog().session_issue_sources(InventoryProbe::default()).await;
                let _ = l.calibration_processes().await;
            }
        }));
    }
    // How late the runtime wakes a 10 ms timer: a blocked worker thread shows here.
    let lag = {
        let s = Arc::clone(&stop);
        tokio::spawn(async move {
            let mut samples = Vec::new();
            while !s.load(Ordering::Acquire) {
                let t = Instant::now();
                tokio::time::sleep(Duration::from_millis(10)).await;
                samples.push(t.elapsed().saturating_sub(Duration::from_millis(10)));
            }
            samples
        })
    };
    tokio::time::sleep(run_for).await;
    stop.store(true, Ordering::Release);
    report("runtime_timer_lag", lag.await.unwrap());
    for t in ui {
        let (name, samples) = t.await.unwrap();
        report(name, samples);
    }
    for t in tasks {
        let _ = tokio::time::timeout(Duration::from_secs(120), t).await;
    }
}
