// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Slice B3a (astro_plan-jpak2.4), intake: the rebuilt Import and Location
//! intake journeys that replace the legacy `inbox_ui_journeys` suite.
//!
//! The rebuilt app has no Inbox. Its intake is Import (Source, Review, Import)
//! over a folder, plus a Captures location that is catalogued where it lies.
//! A source folder is chosen through the OS folder picker, which WebDriver
//! cannot drive, so each journey previews its folder over real IPC
//! (`import_preview`, the call the picker's answer feeds) and then reads and
//! clicks the real Import dialog at `/import?import=<id>`.
//!
//! Legacy to rebuilt:
//! - mixed folder splits into single-type items: `import_review_types_each_file_of_a_mixed_folder`
//! - unclassified gate and bulk reclassify: `import_unclassified_files_wait_until_typed`
//! - missing-path banner blocks confirm: `import_holds_calibration_files_without_a_calibration_location`
//! - confirm does not move until apply: `import_copies_only_after_the_user_confirms`
//! - in-place catalogue moves nothing: `catalogue_in_place_moves_nothing`

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use thirtyfour::By;

use super::{body_text, launch, navigate, wait_text};
use crate::common::library::{
    fixture_dir, ipc, path_from_wire, path_wire, register_and_scan, write_flat, write_light,
};
use crate::common::E2eApp;

const NIGHT: &str = "2026-08-02";

/// A scratch tree: a source folder to import from and, when asked for, a
/// registered Captures and Calibration location to import into.
struct Intake {
    _dir: tempfile::TempDir,
    source: PathBuf,
    captures: PathBuf,
    calibration: PathBuf,
}

async fn intake(app: &E2eApp, calibration_location: bool) -> Result<Intake> {
    let dir = fixture_dir(app)?;
    let source = dir.path().join("Source");
    let captures = dir.path().join("Captures");
    let calibration = dir.path().join("Calibration");
    for d in [&source, &captures, &calibration] {
        std::fs::create_dir_all(d)?;
    }
    register(app, &captures, "Captures", "captures").await?;
    if calibration_location {
        register(app, &calibration, "Calibration", "calibration").await?;
    }
    Ok(Intake { _dir: dir, source, captures, calibration })
}

async fn register(app: &E2eApp, dir: &Path, name: &str, role: &str) -> Result<()> {
    ipc(
        app,
        "library_register_location",
        json!({ "path": path_wire(dir), "displayName": name, "role": role }),
    )
    .await?;
    Ok(())
}

/// Give a fixture frame another `IMAGETYP`, keeping the header's length.
fn retype(path: &Path, from: &str, to: &str) -> Result<()> {
    assert_eq!(from.len(), to.len(), "same-length retype only");
    let mut bytes = std::fs::read(path)?;
    let want = format!("IMAGETYP= '{from}'").into_bytes();
    let at = bytes
        .windows(want.len())
        .position(|w| w == want)
        .ok_or_else(|| anyhow!("{} has no IMAGETYP '{from}'", path.display()))?;
    bytes[at..at + want.len()].copy_from_slice(format!("IMAGETYP= '{to}'").as_bytes());
    std::fs::write(path, bytes)?;
    Ok(())
}

/// The preview of `source`, which writes nothing (`import_preview`).
async fn preview(app: &E2eApp, source: &Path) -> Result<Value> {
    ipc(app, "import_preview", json!({ "source": { "kind": "folder", "path": path_wire(source) } }))
        .await
}

async fn status(app: &E2eApp, id: &Value) -> Result<Value> {
    ipc(app, "import_status", json!({ "id": id })).await
}

/// Open the Import dialog on import `id` and wait for its Review.
async fn open_import(app: &E2eApp, id: &str) -> Result<()> {
    navigate(app, &format!("/import?import={id}")).await?;
    wait_text(app, "Copy or Move").await
}

/// The `phase` and `classification` of the item whose file is `name`.
fn item<'a>(op: &'a Value, name: &str) -> Result<&'a Value> {
    op["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|i| i["relativePath"]["display"].as_str().is_some_and(|p| p.ends_with(name)))
        })
        .ok_or_else(|| anyhow!("no item {name} in {}", op["items"]))
}

/// The text of the table row showing `name`, whatever the row's markup.
async fn row_text(app: &E2eApp, name: &str) -> Result<String> {
    let script = r"
      const name = arguments[0];
      const rows = [...document.querySelectorAll('tr, [role=row]')].filter((r) => r.innerText.includes(name));
      return rows.length ? rows[rows.length - 1].innerText : '';
    ";
    Ok(app.driver.execute(script, vec![json!(name)]).await?.convert()?)
}

/// Wait for the row of `name` to show `needle`.
async fn wait_row(app: &E2eApp, name: &str, needle: &str) -> Result<()> {
    let start = Instant::now();
    loop {
        let row = row_text(app, name).await?;
        if row.contains(needle) {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(20) {
            bail!(
                "row {name} never showed {needle:?}; it shows {row:?}; page: {}",
                body_text(app).await?
            );
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The label of the Import dialog's start button ("Import 3 frames").
async fn start_label(app: &E2eApp) -> Result<String> {
    let button = app
        .driver
        .find(By::XPath(
            "//button[starts-with(normalize-space(.), 'Import ') and contains(., 'frame')]",
        ))
        .await?;
    Ok(button.text().await?.trim().to_owned())
}

/// Wait for the start button to read `label`.
async fn wait_start_label(app: &E2eApp, label: &str) -> Result<()> {
    let start = Instant::now();
    loop {
        let now = start_label(app).await.unwrap_or_default();
        if now == label {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(20) {
            bail!("the start button read {now:?}, not {label:?}; page: {}", body_text(app).await?);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Every file below `dir`, relative, sorted.
fn files_below(dir: &Path) -> Result<Vec<String>> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                walk(base, &path, out)?;
            } else {
                out.push(path.strip_prefix(base)?.display().to_string());
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    out.sort();
    Ok(out)
}

/// Right-click the row of `name` and pick `path` ("Type as", then "Light") from its menu.
async fn row_menu(app: &E2eApp, name: &str, path: &[&str]) -> Result<()> {
    let script = r"
      const name = arguments[0];
      const rows = [...document.querySelectorAll('tr, [role=row]')].filter((r) => r.innerText.includes(name));
      const row = rows[rows.length - 1];
      if (!row) return false;
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.x + 20, clientY: r.y + 5, button: 2 }));
      return true;
    ";
    let opened: bool = app.driver.execute(script, vec![json!(name)]).await?.convert()?;
    if !opened {
        bail!("no row for {name}: {}", body_text(app).await?);
    }
    for label in path {
        let xpath =
            format!("//*[@role='menuitem' or @role='menuitemradio'][normalize-space(.)='{label}']");
        let el = app.find_waiting(By::XPath(&xpath), &format!("menu item {label:?}")).await?;
        el.click().await?;
    }
    Ok(())
}

/// A mixed folder shows each file as its own item with its own type, and its
/// lights as a Session under their Target. Legacy:
/// `inbox_ui_mixed_folder_splits_into_single_type_items`.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn import_review_types_each_file_of_a_mixed_folder() -> Result<()> {
    if !super::rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let t = intake(&app, true).await?;
    write_light(&t.source, "L1.fits", Some("NGC 7000"), "Ha", NIGHT, 20)?;
    write_light(&t.source, "L2.fits", Some("NGC 7000"), "Ha", NIGHT, 21)?;
    write_flat(&t.source, "F1.fits", "Ha", NIGHT, 18)?;
    write_light(&t.source, "D1.fits", None, "Ha", NIGHT, 19)?;
    retype(&t.source.join("D1.fits"), "LIGHT", "DARK ")?;

    let op = preview(&app, &t.source).await?;
    for (file, want) in
        [("L1.fits", "light"), ("L2.fits", "light"), ("F1.fits", "flat"), ("D1.fits", "dark")]
    {
        assert_eq!(item(&op, file)?["classification"], json!(want), "{file}: {}", op["items"]);
    }
    open_import(&app, op["id"].as_str().ok_or_else(|| anyhow!("no id: {op}"))?).await?;
    wait_row(&app, "L1.fits", "Light").await?;
    wait_row(&app, "L2.fits", "Light").await?;
    wait_row(&app, "F1.fits", "Flat").await?;
    wait_row(&app, "D1.fits", "Dark").await?;
    // The two lights are one Session under their Target; the flat and dark are not Sessions.
    wait_text(&app, "NGC 7000").await?;
    assert_eq!(op["sessions"].as_array().map(Vec::len), Some(1), "{}", op["sessions"]);
    assert!(!app.error_boundary_visible().await?, "the error boundary showed on Import");
    app.shutdown().await
}

/// A file the library cannot type waits, and the start button does not count
/// it, until the user types it (here both at once from the selection). Legacy:
/// `inbox_ui_unclassified_gate_bulk_reclassify_unblocks_confirm`.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn import_unclassified_files_wait_until_typed() -> Result<()> {
    if !super::rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let t = intake(&app, true).await?;
    write_light(&t.source, "L1.fits", Some("NGC 7000"), "Ha", NIGHT, 20)?;
    write_light(&t.source, "W1.fits", Some("NGC 7000"), "Ha", NIGHT, 21)?;
    write_light(&t.source, "W2.fits", Some("NGC 7000"), "Ha", NIGHT, 22)?;
    retype(&t.source.join("W1.fits"), "LIGHT", "WEIRD")?;
    retype(&t.source.join("W2.fits"), "LIGHT", "WEIRD")?;

    let op = preview(&app, &t.source).await?;
    for file in ["W1.fits", "W2.fits"] {
        assert_eq!(item(&op, file)?["phase"], json!("unclassified"), "{}", op["items"]);
    }
    assert_eq!(op["summary"]["ready"], json!(1), "{}", op["summary"]);
    assert_eq!(op["summary"]["unclassified"], json!(2), "{}", op["summary"]);
    let id = op["id"].as_str().ok_or_else(|| anyhow!("no id: {op}"))?.to_owned();
    open_import(&app, &id).await?;
    wait_start_label(&app, "Import 1 frame").await?;

    // Type the one W1 file with the row's own menu.
    row_menu(&app, "W1.fits", &["Type as", "Light"]).await?;
    wait_start_label(&app, "Import 2 frames").await?;
    // Type the rest from the selection: W2 is the only one left unclassified.
    app.find_waiting(
        By::XPath("//input[@aria-label='Select W2.fits'] | //*[@role='checkbox'][@aria-label='Select W2.fits']"),
        "Select W2.fits checkbox",
    )
    .await?
    .click()
        .await?;
    let more = app
        .find_waiting(
            By::XPath(
                "//*[@role='region'][@aria-label='Selection']//button[normalize-space(.)='More']",
            ),
            "batch More",
        )
        .await?;
    more.click().await?;
    let batch = app
        .find_waiting(
            By::XPath("//*[@role='menuitem'][normalize-space(.)='Type as']"),
            "batch Type as",
        )
        .await?;
    batch.click().await?;
    let light = app
        .find_waiting(
            By::XPath("//*[@role='menuitem' or @role='menuitemradio'][normalize-space(.)='Light']"),
            "batch Light",
        )
        .await?;
    light.click().await?;
    wait_start_label(&app, "Import 3 frames").await?;
    let after = status(&app, &json!(id)).await?;
    assert_eq!(after["summary"]["unclassified"], json!(0), "{}", after["summary"]);
    assert_eq!(after["summary"]["ready"], json!(3), "{}", after["summary"]);
    app.shutdown().await
}

/// Calibration files with no Calibration location are held, named as held in
/// the review, left out of the start count, and not copied anywhere. Legacy:
/// `inbox_ui_missing_path_attribute_banner_blocks_confirm`.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn import_holds_calibration_files_without_a_calibration_location() -> Result<()> {
    if !super::rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let t = intake(&app, false).await?;
    write_light(&t.source, "L1.fits", Some("NGC 7000"), "Ha", NIGHT, 20)?;
    write_flat(&t.source, "F1.fits", "Ha", NIGHT, 18)?;

    let op = preview(&app, &t.source).await?;
    let flat = item(&op, "F1.fits")?;
    assert_eq!(flat["phase"], json!("blocked"), "{flat}");
    assert_eq!(flat["block"]["kind"], json!("missing_role"), "{flat}");
    assert_eq!(flat["block"]["role"], json!("calibration"), "{flat}");
    assert_eq!(op["summary"]["blocked"], json!(1), "{}", op["summary"]);
    let id = op["id"].as_str().ok_or_else(|| anyhow!("no id: {op}"))?.to_owned();
    open_import(&app, &id).await?;
    wait_start_label(&app, "Import 1 frame").await?;
    wait_text(&app, "Held").await?;
    wait_text(&app, "Add calibration location").await?;

    // Starting copies the light and never the held flat.
    app.click_button_text("Import 1 frame").await?;
    let confirm = app
        .find_waiting(
            By::XPath(
                "//*[@role='dialog' or @role='alertdialog']//button[normalize-space(.)='Copy']",
            ),
            "Copy confirm",
        )
        .await?;
    confirm.click().await?;
    settled(&app, &id).await?;
    assert!(
        files_below(&t.calibration)?.is_empty(),
        "a held file was copied: {:?}",
        files_below(&t.calibration)?
    );
    assert_eq!(files_below(&t.captures)?.len(), 1, "{:?}", files_below(&t.captures)?);
    assert!(t.source.join("F1.fits").exists(), "the held source is gone");
    app.shutdown().await
}

/// Wait for the import to settle.
async fn settled(app: &E2eApp, id: &str) -> Result<Value> {
    let start = Instant::now();
    loop {
        let op = status(app, &json!(id)).await?;
        if op["state"] == json!("settled") {
            return Ok(op);
        }
        if start.elapsed() > Duration::from_secs(60) {
            bail!("import {id} did not settle: {op}");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Review writes nothing: the destination stays empty until the user confirms
/// Copy, and then holds each file at the path the review showed. Legacy:
/// `inbox_ui_confirm_does_not_move_then_apply_moves_to_shown_destination`.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn import_copies_only_after_the_user_confirms() -> Result<()> {
    if !super::rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let t = intake(&app, true).await?;
    write_light(&t.source, "L1.fits", Some("NGC 7000"), "Ha", NIGHT, 20)?;
    write_light(&t.source, "L2.fits", Some("NGC 7000"), "Ha", NIGHT, 21)?;
    let before: Vec<Vec<u8>> = ["L1.fits", "L2.fits"]
        .iter()
        .map(|f| std::fs::read(t.source.join(f)))
        .collect::<std::io::Result<_>>()?;

    let op = preview(&app, &t.source).await?;
    let id = op["id"].as_str().ok_or_else(|| anyhow!("no id: {op}"))?.to_owned();
    open_import(&app, &id).await?;
    wait_start_label(&app, "Import 2 frames").await?;
    // Reviewed, not started: nothing is written.
    assert!(files_below(&t.captures)?.is_empty(), "Review wrote: {:?}", files_below(&t.captures)?);
    // Opening the confirm writes nothing either.
    app.click_button_text("Import 2 frames").await?;
    let confirm = app
        .find_waiting(
            By::XPath(
                "//*[@role='dialog' or @role='alertdialog']//button[normalize-space(.)='Copy']",
            ),
            "Copy confirm",
        )
        .await?;
    assert!(
        files_below(&t.captures)?.is_empty(),
        "the confirm wrote: {:?}",
        files_below(&t.captures)?
    );
    confirm.click().await?;
    let done = settled(&app, &id).await?;
    for file in ["L1.fits", "L2.fits"] {
        let shown = t.captures.join(path_from_wire(&item(&done, file)?["destinationPath"])?);
        assert!(shown.is_file(), "{file} is not at its shown destination {}", shown.display());
    }
    assert_eq!(files_below(&t.captures)?.len(), 2, "{:?}", files_below(&t.captures)?);
    // Copy leaves the source whole.
    for (file, bytes) in ["L1.fits", "L2.fits"].iter().zip(&before) {
        assert_eq!(&std::fs::read(t.source.join(file))?, bytes, "{file} changed in the source");
    }
    app.shutdown().await
}

/// Registering and scanning a Captures location catalogues its frames where
/// they lie: nothing moves and every byte stays. Legacy:
/// `inbox_ui_catalogue_in_place_zero_moves_byte_identical`.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn catalogue_in_place_moves_nothing() -> Result<()> {
    if !super::rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let dir = fixture_dir(&app)?;
    let captures = dir.path().join("Captures");
    write_light(&captures, "L1.fits", Some("NGC 7000"), "Ha", NIGHT, 20)?;
    write_light(&captures.join("Night2"), "L2.fits", Some("NGC 7000"), "Ha", "2026-08-03", 20)?;
    let names = files_below(&captures)?;
    let bytes: Vec<Vec<u8>> =
        names.iter().map(|n| std::fs::read(captures.join(n))).collect::<std::io::Result<_>>()?;

    register_and_scan(&app, &captures, "Captures").await?;
    assert_eq!(files_below(&captures)?, names, "the scan added, removed or moved a file");
    for (name, was) in names.iter().zip(&bytes) {
        assert_eq!(&std::fs::read(captures.join(name))?, was, "{name} changed");
    }
    let sessions = ipc(
        &app,
        "library_list_sessions",
        json!({ "locationId": null, "includeSuperseded": false, "filter": null, "offset": 0, "limit": 50 }),
    )
    .await?;
    assert_eq!(sessions.as_array().map(Vec::len), Some(2), "one session per night: {sessions}");
    app.shutdown().await
}
