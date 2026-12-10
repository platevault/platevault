// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One app per catalog, across two OS processes, through the real startup
//! claim (`library_shell::claim_startup`, the first step of `run`). The
//! children are this test binary re-run on a role in `PV_OWNER_ROLE`, so no
//! GUI or display is needed; the refusal dialog goes through the seam.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use desktop_shell::library_shell::{claim_startup, CATALOG_FILE, DATA_DIR_ENV};

const ROLE: &str = "PV_OWNER_ROLE";
const SHOWN: &str = "refusal-shown.txt";

/// Child body: claim like `run` does. `hold` prints READY and keeps the claim
/// until stdin closes; `second` records the refusal it would show and exits 1.
fn child(role: &str) {
    let dir = std::path::PathBuf::from(std::env::var_os(DATA_DIR_ENV).expect("data dir env"));
    let shown = dir.join(SHOWN);
    let claimed = claim_startup("dev.test.catalog-owner", |message| {
        std::fs::write(&shown, message).expect("record refusal");
    });
    match (role, claimed) {
        ("hold", Ok(_owner)) => {
            println!("READY");
            std::io::stdout().flush().expect("flush");
            let _ = std::io::stdin().lines().count();
        }
        ("second", Err(_)) => std::process::exit(1),
        (role, other) => panic!("{role}: unexpected claim result ok={}", other.is_ok()),
    }
}

fn spawn(role: &str, dir: &std::path::Path) -> std::process::Child {
    Command::new(std::env::current_exe().expect("test exe"))
        .args(["--exact", "child_entry", "--nocapture", "--test-threads=1"])
        .env(ROLE, role)
        .env(DATA_DIR_ENV, dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn child")
}

#[test]
fn child_entry() {
    if let Ok(role) = std::env::var(ROLE) {
        child(&role);
    }
}

#[test]
fn a_second_process_is_refused_with_a_message_and_opens_no_catalog() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut first = spawn("hold", dir.path());
    let mut lines = BufReader::new(first.stdout.take().expect("stdout")).lines();
    // libtest prefixes the line it prints with "test child_entry ... ".
    while !lines.next().expect("first process ended early").expect("read").ends_with("READY") {}

    let second = spawn("second", dir.path()).wait_with_output().expect("second");
    assert_eq!(second.status.code(), Some(1), "second instance must exit non-zero");
    let shown = std::fs::read_to_string(dir.path().join(SHOWN)).expect("refusal shown");
    assert!(shown.contains("PlateVault is already open"), "{shown}");
    assert!(!dir.path().join(CATALOG_FILE).exists(), "second opened the catalog");

    // The first is unaffected: still running, then releases on exit.
    assert!(first.try_wait().expect("poll").is_none(), "first process stopped");
    drop(first.stdin.take());
    assert!(first.wait().expect("first exit").success());
}
