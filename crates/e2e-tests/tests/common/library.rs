// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Harness for the rebuilt library shell (`platevault-library`, window
//! `library`, frontend `apps/desktop-ui`): real IPC without the legacy
//! `__PV_E2E__` bridge, keys the WebDriver plugin cannot deliver, and the
//! Project fixture the J38 and J42 journeys start from (astro_plan-s9d3t).
//!
//! Run against it with `PV_E2E_APP_BIN=<target>/debug/platevault-library` and
//! `PV_E2E_WINDOW_LABEL=library`.

#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use super::app::E2eApp;

/// Real Tauri IPC from the page. The rebuilt frontend exposes no
/// `window.__PV_E2E__`, so this goes through `__TAURI_INTERNALS__`, the path
/// the generated client takes. An `Err` answer from the command is an `Err`
/// here, with its payload as text.
pub async fn ipc(app: &E2eApp, cmd: &str, args: Value) -> Result<Value> {
    let script = r"
      const cb = arguments[arguments.length - 1];
      const [cmd, args] = arguments;
      // Tauri injects __TAURI_INTERNALS__ after the document exists, so the
      // first call after a launch can run before it is there. Wait for it.
      const deadline = Date.now() + 15000;
      const go = () => {
        if (!window.__TAURI_INTERNALS__) {
          if (Date.now() > deadline) {
            return cb({ ok: false, e: '__TAURI_INTERNALS__ never appeared' });
          }
          return setTimeout(go, 50);
        }
        window.__TAURI_INTERNALS__.invoke(cmd, args).then(
          (v) => cb({ ok: true, v }),
          (e) => cb({ ok: false, e: typeof e === 'string' ? e : JSON.stringify(e) }));
      };
      go();
    ";
    let reply: Value = app
        .driver
        .execute_async(script, vec![json!(cmd), args])
        .await
        .with_context(|| format!("ipc {cmd}: execute_async"))?
        .convert()?;
    if reply["ok"].as_bool() == Some(true) {
        Ok(reply["v"].clone())
    } else {
        Err(anyhow!("ipc {cmd} failed: {}", reply["e"]))
    }
}

/// A path as the library IPC takes it (`NativePathWire`).
#[cfg(unix)]
pub fn path_wire(p: &Path) -> Value {
    use std::os::unix::ffi::OsStrExt;
    json!({
        "encoding": "unix-bytes",
        "payload": p.as_os_str().as_bytes().to_vec(),
        "display": p.display().to_string(),
    })
}

/// Write a FITS light with the headers the library scan groups on: one 2880
/// byte header block and one data block. `object` `None` gives a session that
/// needs a Target.
pub fn write_light(
    dir: &Path,
    name: &str,
    object: Option<&str>,
    filter: &str,
    night: &str,
    hour: u32,
) -> Result<()> {
    write_frame(dir, name, ("LIGHT", &[]), object, filter, night, hour)
}

/// A flat for the calibration library: like [`write_light`] with
/// `IMAGETYP = 'FLAT'`, no `OBJECT` and a short exposure.
pub fn write_flat(dir: &Path, name: &str, filter: &str, night: &str, hour: u32) -> Result<()> {
    write_frame(dir, name, ("FLAT", &[]), None, filter, night, hour)
}

/// A generated master dark as a stacking tool leaves it in `Processing/`:
/// `IMAGETYP = 'DARK'` and a `STACKCNT`, which is what makes CAL read it as a
/// master and offer it.
pub fn write_master_dark(dir: &Path, name: &str, night: &str) -> Result<()> {
    write_frame(dir, name, ("DARK", &["STACKCNT=                   20"]), None, "Ha", night, 18)
}

/// Replace a frame's pixel bytes in place with a same-size, different
/// payload, as J22/P5 does after review: the headers, the file size and the
/// path stay, so a rescan reads the frame as Changed content.
pub fn drift_pixels(path: &Path) -> Result<()> {
    let mut bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let data =
        bytes.len().checked_sub(2880).ok_or_else(|| anyhow!("{} is not a FITS", path.display()))?;
    for b in &mut bytes[data..] {
        *b = b.wrapping_add(1);
    }
    std::fs::write(path, bytes).with_context(|| format!("rewrite {}", path.display()))
}

fn write_frame(
    dir: &Path,
    name: &str,
    (imagetyp, extra): (&str, &[&str]),
    object: Option<&str>,
    filter: &str,
    night: &str,
    hour: u32,
) -> Result<()> {
    let mut cards: Vec<String> = vec![
        "SIMPLE  =                    T".into(),
        "BITPIX  =                   16".into(),
        "NAXIS   =                    2".into(),
        "NAXIS1  =                    8".into(),
        "NAXIS2  =                    8".into(),
        format!("IMAGETYP= '{imagetyp}'"),
        format!("FILTER  = '{filter}'"),
        "EXPTIME =                300.0".into(),
        format!("DATE-OBS= '{night}T{hour:02}:00:00'"),
        "GAIN    =                  100".into(),
        "XBINNING=                    1".into(),
        "YBINNING=                    1".into(),
        format!("COMMENT frame {name}"),
        "INSTRUME= 'ASI294MC'".into(),
        "TELESCOP= 'RedCat'".into(),
        "CCD-TEMP=                -10.0".into(),
    ];
    if let Some(o) = object {
        cards.insert(6, format!("OBJECT  = '{o}'"));
    }
    cards.extend(extra.iter().map(|card| (*card).to_owned()));
    let mut block = vec![b' '; 2880];
    for (i, card) in cards.iter().enumerate() {
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        block[i * 80..i * 80 + len].copy_from_slice(&bytes[..len]);
    }
    let end = cards.len() * 80;
    block[end..end + 3].copy_from_slice(b"END");
    block.extend(vec![0u8; 2880]);
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(name), block).with_context(|| format!("write fixture FITS {name}"))
}

// ---- keys ---------------------------------------------------------------------------------

/// Logs every keydown on the page, marking untrusted ones with `*`.
const KEY_LOG: &str = "window.__klog = window.__klog || []; if (!window.__klogOn) { \
    window.__klogOn = true; addEventListener('keydown', e => \
    window.__klog.push(e.key + (e.isTrusted ? '' : '*')), true); }";

/// The WebDriver private-use code point for a key name.
fn webdriver_key(key: &str) -> &str {
    match key {
        "ArrowDown" => "\u{e015}",
        "ArrowUp" => "\u{e013}",
        "ArrowLeft" => "\u{e012}",
        "ArrowRight" => "\u{e014}",
        other => other,
    }
}

/// Press `[Ctrl+][Shift+]Key` on the focused element.
///
/// `tauri-plugin-webdriver` sends every key as an untrusted event and
/// delivers Home, End, Page Up, Page Down and F10 with an empty `key`, so
/// the page never sees them (astro_plan-s9d3t, item 3). Letters, `?`, `/`,
/// `[`, `,` and the arrows arrive as the driver sends them. Anything else,
/// and the keys whose browser default does nothing on an untrusted event
/// (Tab, Enter, Space, Escape), is dispatched as a script `KeyboardEvent`
/// with the key's real `key` and `code`; the default action is then done here
/// when the page did not prevent it. Before that fallback, those keys are sent
/// through the X server with `xdotool` ([`press_trusted`]) when a display and
/// the tool are there, which gives trusted events and the browser's own
/// default action (astro_plan-ujt2x). Returns `"driver"`, `"trusted"` or
/// `"synthetic"`.
///
/// shortcut: Tab order is approximated by the document's focusable elements
/// (inside the open dialog when there is one); upgrade when a journey needs
/// roving or `inert` handling.
pub async fn press(app: &E2eApp, spec: &str) -> Result<&'static str> {
    app.driver.execute(KEY_LOG, vec![]).await?;
    let (mods, key) = match spec.rsplit_once('+') {
        Some((m, k)) if !k.is_empty() => (m, k),
        _ => ("", spec),
    };
    let (ctrl, shift) = (mods.contains("Ctrl"), mods.contains("Shift"));
    let driven = key.chars().count() == 1 && key != " "
        || matches!(key, "ArrowDown" | "ArrowUp" | "ArrowLeft" | "ArrowRight");
    if driven {
        let count = |v: Value| v.as_u64().unwrap_or(0);
        let before =
            count(app.driver.execute("return window.__klog.length", vec![]).await?.convert()?);
        let mut chain = app.driver.action_chain();
        if ctrl {
            chain = chain.key_down('\u{e009}');
        }
        if shift {
            chain = chain.key_down('\u{e008}');
        }
        chain = chain.send_keys(webdriver_key(key));
        if shift {
            chain = chain.key_up('\u{e008}');
        }
        if ctrl {
            chain = chain.key_up('\u{e009}');
        }
        chain.perform().await.context("key actions")?;
        tokio::time::sleep(Duration::from_millis(150)).await;
        let after =
            count(app.driver.execute("return window.__klog.length", vec![]).await?.convert()?);
        if after > before {
            return Ok("driver");
        }
    }
    if press_trusted(app, key, ctrl, shift).await? {
        return Ok("trusted");
    }
    app.driver.execute(SYNTHETIC_KEY, vec![json!(key), json!(ctrl), json!(shift)]).await?;
    tokio::time::sleep(Duration::from_millis(150)).await;
    Ok("synthetic")
}

/// The X11 keysym `xdotool` takes for a DOM `key`, for the keys the driver
/// cannot deliver as trusted events.
fn x11_keysym(key: &str) -> Option<&str> {
    Some(match key {
        "Tab" => "Tab",
        "Enter" => "Return",
        " " => "space",
        "Escape" => "Escape",
        "Home" => "Home",
        "End" => "End",
        "PageUp" => "Prior",
        "PageDown" => "Next",
        "F10" => "F10",
        _ => return None,
    })
}

/// Send the key through the X server (`xdotool key`, XTEST), so the browser
/// sees a trusted event and does its own default action (Tab moves focus,
/// Enter and Space click a button). Works only under an X display with the
/// app window focused (the fleet-desktop-test image runs openbox under Xvfb)
/// and `xdotool` on `PATH`; otherwise, or when the page logged no key, the
/// caller falls back to the script event. Returns whether a trusted keydown
/// with the real `key` reached the page.
async fn press_trusted(app: &E2eApp, key: &str, ctrl: bool, shift: bool) -> Result<bool> {
    let Some(sym) = x11_keysym(key) else { return Ok(false) };
    if std::env::var_os("DISPLAY").is_none() {
        return Ok(false);
    }
    let mut chord = String::new();
    if ctrl {
        chord.push_str("ctrl+");
    }
    if shift {
        chord.push_str("shift+");
    }
    chord.push_str(sym);
    let count = |v: Value| v.as_u64().unwrap_or(0);
    let before = count(app.driver.execute("return window.__klog.length", vec![]).await?.convert()?);
    let sent = std::process::Command::new("xdotool")
        .args(["key", "--clearmodifiers", &chord])
        .status()
        .is_ok_and(|s| s.success());
    if !sent {
        return Ok(false);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let log: Vec<String> = app.driver.execute("return window.__klog", vec![]).await?.convert()?;
    Ok(log.len() as u64 > before && log.last().is_some_and(|k| k == key))
}

const SYNTHETIC_KEY: &str = r"
  const [key, ctrl, shift] = arguments;
  const t = document.activeElement || document.body;
  const codes = { '?': 'Slash', '/': 'Slash', '[': 'BracketLeft', ',': 'Comma', ' ': 'Space' };
  const init = { key, code: codes[key] || (key.length === 1 ? 'Key' + key.toUpperCase() : key),
    ctrlKey: ctrl, shiftKey: shift || key === '?', bubbles: true, cancelable: true };
  const down = new KeyboardEvent('keydown', init);
  t.dispatchEvent(down);
  t.dispatchEvent(new KeyboardEvent('keyup', init));
  if (key === 'Tab' && !down.defaultPrevented) {
    const all = [...document.querySelectorAll('a[href],button,input,select,textarea,[tabindex]')]
      .filter(e => !e.disabled && e.getAttribute('tabindex') !== '-1' && e.getClientRects().length
        && getComputedStyle(e).visibility !== 'hidden');
    const dlg = document.querySelector('[role=dialog]');
    const pool = dlg ? all.filter(e => dlg.contains(e)) : all;
    const i = pool.indexOf(document.activeElement);
    const n = shift ? (i <= 0 ? pool.length - 1 : i - 1) : (i + 1) % pool.length;
    if (pool[n]) pool[n].focus();
  }
  const role = t.getAttribute('role') || '';
  if (key === 'Enter' && !down.defaultPrevented
      && (t.tagName === 'BUTTON' || t.tagName === 'A' || /^(menuitem|menuitemradio|option|tab)$/.test(role))) t.click();
  if (key === ' ' && !down.defaultPrevented
      && (t.tagName === 'BUTTON' || /^(switch|checkbox|radio)$/.test(role))) t.click();
";

// ---- fixtures -----------------------------------------------------------------------------

/// The inverse of [`path_wire`].
#[cfg(unix)]
pub fn path_from_wire(v: &Value) -> Result<std::path::PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let bytes: Vec<u8> = v["payload"]
        .as_array()
        .ok_or_else(|| anyhow!("not a native path: {v}"))?
        .iter()
        .filter_map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
        .collect();
    Ok(std::ffi::OsString::from_vec(bytes).into())
}

/// What [`seed_ngc7000_project`] made.
#[derive(Debug, Clone)]
pub struct SeededProject {
    pub project_id: String,
    pub target_id: String,
    /// Sessions added to the Project.
    pub session_ids: Vec<String>,
}

/// Register `dir` as a Captures location and scan it, waiting for the scan to
/// end. Returns the location id. A volume the container cannot identify
/// answers `identity_conflict`; see the crate README ("Volume identity").
#[cfg(unix)]
pub async fn register_and_scan(app: &E2eApp, dir: &Path, display_name: &str) -> Result<String> {
    let location = ipc(
        app,
        "library_register_location",
        json!({ "path": path_wire(dir), "displayName": display_name, "role": "captures" }),
    )
    .await?;
    let id = location["id"]
        .as_str()
        .ok_or_else(|| anyhow!("register answered no location id: {location}"))?
        .to_owned();
    ipc(app, "library_start_scan", json!({ "locationId": id })).await?;
    for _ in 0..240 {
        let sessions = ipc(
            app,
            "library_list_sessions",
            json!({ "locationId": id, "includeSuperseded": false, "filter": null,
                    "offset": 0, "limit": 500 }),
        )
        .await?;
        if sessions.as_array().is_some_and(|s| !s.is_empty()) {
            return Ok(id);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    bail!("scan of {display_name} produced no session within 120 s")
}

/// Register `dir` as a Calibration location and scan it. Returns the location
/// id. Same volume rule as [`register_and_scan`].
#[cfg(unix)]
pub async fn register_calibration(app: &E2eApp, dir: &Path, display_name: &str) -> Result<String> {
    let location = ipc(
        app,
        "library_register_location",
        json!({ "path": path_wire(dir), "displayName": display_name, "role": "calibration" }),
    )
    .await?;
    let id = location["id"]
        .as_str()
        .ok_or_else(|| anyhow!("register answered no location id: {location}"))?
        .to_owned();
    scan_and_wait(app, &id, false).await?;
    Ok(id)
}

/// Scan a registered location and wait for the scan to end. `verify` reads
/// every frame's bytes (`library_start_content_verify_scan`), which finds a
/// rewrite that kept its size and path, as the drift fixture does.
pub async fn scan_and_wait(app: &E2eApp, location_id: &str, verify: bool) -> Result<Value> {
    let cmd = if verify { "library_start_content_verify_scan" } else { "library_start_scan" };
    let op = ipc(app, cmd, json!({ "locationId": location_id })).await?;
    let op_id = op["id"].clone();
    for _ in 0..240 {
        let status = ipc(app, "library_scan_status", json!({ "operationId": op_id })).await?;
        if status["state"].as_str() != Some("running") {
            return Ok(status);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    bail!("scan of {location_id} did not end within 120 s")
}

/// The J38 and J42 starting Project: `NGC 7000 HOO` with the sessions found
/// under `object_name` (the FITS `OBJECT` of the scanned lights) added to it.
///
/// Steps, all through the real IPC: save the seed Target `NGC 7000`, confirm
/// it on every listed session whose Target is unset, create the Project with
/// that subject, add the sessions. The location must already be scanned
/// ([`register_and_scan`]).
///
/// Built on top of this seed, by the tests that need them: the flats and the
/// drifted frame (`library_seeds_flats_and_drifted_frame`) and the failed Apply
/// and master offer ([`seed_failed_apply_and_master_offer`]). The `Card-2`,
/// `Spare` and `Cold-1` volumes are named through [`VolumeTable`], so they need
/// no second disk (`library_second_volume_ejects_and_mounts`).
pub async fn seed_ngc7000_project(app: &E2eApp, project_name: &str) -> Result<SeededProject> {
    let hits = ipc(
        app,
        "library_search_targets",
        json!({ "query": "NGC 7000", "cone": null, "limit": 10 }),
    )
    .await?;
    let seed_id = hits
        .as_array()
        .and_then(|h| {
            h.iter().find(|h| h["matchedAlias"].as_str().is_some_and(|a| a.contains("7000")))
        })
        .or_else(|| hits.as_array().and_then(|h| h.first()))
        .and_then(|h| h["candidate"]["id"].as_str())
        .ok_or_else(|| anyhow!("no seed Target for `NGC 7000`: {hits}"))?
        .to_owned();
    let saved = ipc(
        app,
        "library_save_target",
        json!({ "target": { "source": "seed", "id": seed_id }, "expectedRevision": null }),
    )
    .await?;
    let target_id = saved["candidate"]["id"]
        .as_str()
        .ok_or_else(|| anyhow!("save_target answered no id: {saved}"))?
        .to_owned();

    let listed = list_sessions(app).await?;
    let expected: Vec<Value> = listed
        .iter()
        .map(|s| {
            json!({
                "sessionId": s["session"]["id"],
                "groupingRevision": s["session"]["groupingRevision"],
                "decisionRevision": s["session"]["decisionRevision"],
            })
        })
        .collect();
    ipc(app, "library_associate_target", json!({ "expected": expected, "targetId": target_id }))
        .await?;

    // A Project needs a rig: the one the FITS headers name (camera, telescope).
    // A rig is made of saved parts: create its camera and telescope first.
    let camera = ipc(
        app,
        "library_save_camera",
        json!({ "input": { "id": null, "model": "ASI294MC", "alias": null, "noDarks": false,
                    "noBias": false, "colorKind": "osc", "pixelSizeUm": 4.63,
                    "sensorWidthPx": 4144, "sensorHeightPx": 2822 },
                "expectedRevision": null, "submissionId": uuid::Uuid::new_v4().to_string() }),
    )
    .await?;
    let telescope = ipc(
        app,
        "library_save_telescope",
        json!({ "input": { "id": null, "name": "RedCat", "focalLengthMm": 250.0 },
                "expectedRevision": null, "submissionId": uuid::Uuid::new_v4().to_string() }),
    )
    .await?;
    let rig = ipc(
        app,
        "library_save_equipment",
        json!({ "equipment": { "id": null, "name": "RedCat + ASI294MC",
                    "cameraId": camera["id"], "telescopeId": telescope["id"],
                    "reducerId": null, "focalLengthMm": 250.0 },
                "expectedRevision": null, "submissionId": uuid::Uuid::new_v4().to_string() }),
    )
    .await?;
    let rig_id = rig["id"]
        .as_str()
        .ok_or_else(|| anyhow!("save_equipment answered no id: {rig}"))?
        .to_owned();
    let listed = list_sessions(app).await?;
    let expected: Vec<Value> = listed
        .iter()
        .map(|s| {
            json!({
                "sessionId": s["session"]["id"],
                "groupingRevision": s["session"]["groupingRevision"],
                "decisionRevision": s["session"]["decisionRevision"],
            })
        })
        .collect();
    ipc(app, "library_confirm_equipment", json!({ "expected": expected, "equipmentId": rig_id }))
        .await?;

    let project = ipc(
        app,
        "project_create",
        json!({ "name": project_name, "notes": null,
                "subjects": [{ "targetId": target_id }], "rigIds": [rig_id],
                "goals": [], "goalTemplateId": null }),
    )
    .await?;
    let project_id = project["id"]
        .as_str()
        .ok_or_else(|| anyhow!("project_create: no id: {project}"))?
        .to_owned();

    // Admission needs a finished Review (readiness NeedsReview otherwise): mark
    // every frame Usable, then Finish Review at the listed grouping revision.
    for s in &list_sessions(app).await? {
        review_session(app, &s["session"]["id"]).await?;
    }

    // Admission needs every calibration kind settled: scanned lights have no
    // masters, so decline each kind ("No input") like the review does.
    for s in &list_sessions(app).await? {
        for kind in ["bias", "dark", "flat"] {
            decline_calibration(app, &s["session"]["id"], kind).await?;
        }
    }

    // Add to Project as the UI does: preview each session, then add it at the
    // basis the preview named. Each add moves the Project's revision.
    let mut session_ids = Vec::new();
    for (i, s) in list_sessions(app).await?.iter().enumerate() {
        let preview = ipc(
            app,
            "project_preview_session_addition",
            json!({ "sessionId": s["session"]["id"], "projectId": project_id }),
        )
        .await?;
        ipc(
            app,
            "project_add_session",
            json!({ "session": preview["session"], "projectId": project_id,
                    "expectedRevision": preview["projectRevision"],
                    "targetId": preview["targetId"], "addsSubject": preview["addsSubject"] }),
        )
        .await
        .with_context(|| format!("add session #{i} (preview {preview}, row {s})"))?;
        session_ids.extend(s["session"]["id"].as_str().map(str::to_owned));
    }
    Ok(SeededProject { project_id, target_id, session_ids })
}

/// J38/P1's `M 31 OSC`-style Project state on top of [`seed_ngc7000_project`]:
/// a failed Apply on the Project's View step (J38 S3, J42 S12) and exactly one
/// pending master offer on its Output step (J38 S4, J42 S13).
///
/// Both go through the shipped product, with no hook in it:
/// - The Project gets a processing location (`processing_root`, which must
///   exist and sit on a volume the container can identify) and Copies mode.
/// - The failed Apply: a content-verify scan records the light's digest,
///   then `light` is rewritten in place (same size, same mtime), so the
///   preview's fingerprint check still passes and Apply's digest check at the
///   snapshot fails with `originals_unverified`. The light's original bytes
///   and mtime are put back afterwards, so only the failed Apply remains and
///   no frame reads Changed content.
/// - The offer: a master dark written below the Project's `Processing/`,
///   found by the Output watcher's sweep.
///
/// Returns the Project folder.
#[cfg(unix)]
pub async fn seed_failed_apply_and_master_offer(
    app: &E2eApp,
    project: &SeededProject,
    captures_id: &str,
    light: &Path,
    processing_root: &Path,
) -> Result<std::path::PathBuf> {
    let pid = &project.project_id;
    let sheet = ipc(app, "project_apply_preview", json!({ "projectId": pid })).await?;
    ipc(
        app,
        "project_set_view_settings",
        json!({ "projectId": pid, "expectedRevision": sheet["desiredRevision"],
                "settings": { "mode": "copies", "keywords": null, "profileId": null,
                              "parent": path_wire(processing_root) } }),
    )
    .await?;

    scan_and_wait(app, captures_id, true).await?;
    let sheet = ipc(app, "project_apply_preview", json!({ "projectId": pid })).await?;
    let blockers = sheet["blockers"].clone();
    if blockers.as_array().is_none_or(|b| !b.is_empty()) {
        bail!("Apply is blocked before the fixture drifts anything: {blockers}");
    }
    let folder = path_from_wire(&sheet["projectFolder"])?;

    let original = std::fs::read(light).with_context(|| format!("read {}", light.display()))?;
    let modified = std::fs::metadata(light)?.modified()?;
    drift_pixels(light)?;
    std::fs::File::options().write(true).open(light)?.set_modified(modified)?;
    let started = ipc(
        app,
        "project_apply",
        json!({ "request": { "projectId": pid, "desiredRevision": sheet["desiredRevision"],
                             "basisDigest": sheet["basisDigest"], "ticked": [] } }),
    )
    .await;
    let settled = match started {
        Ok(status) => {
            let op = status["progress"]["operationId"].clone();
            wait_apply_settled(app, &op).await
        }
        Err(e) => Err(e),
    };
    // Put the original back whatever happened, so the library is clean again.
    std::fs::write(light, original)?;
    std::fs::File::options().write(true).open(light)?.set_modified(modified)?;
    let report = settled?;
    if report["outcome"].as_str() != Some("failed") {
        bail!("the deliberate Apply did not fail: {report}");
    }

    write_master_dark(&folder.join("Processing/WBPP/master"), "masterDark_300s.fit", "2026-08-02")?;
    for _ in 0..90 {
        let offers =
            ipc(app, "project_processing_masters_list", json!({ "projectId": pid })).await?;
        if offers.as_array().is_some_and(|o| o.len() == 1) {
            return Ok(folder);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!("no master offer appeared for {}", folder.display())
}

async fn wait_apply_settled(app: &E2eApp, operation_id: &Value) -> Result<Value> {
    for _ in 0..120 {
        let status =
            ipc(app, "project_apply_status", json!({ "operationId": operation_id })).await?;
        if status["state"].as_str() == Some("settled") {
            return Ok(status["report"].clone());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    bail!("Apply {operation_id} did not settle within 60 s")
}

/// The intake Review of one session as a person finishes it: open it, mark
/// each frame Usable at the revision and fingerprint the list names, then
/// Finish Review at the listed grouping revision.
async fn review_session(app: &E2eApp, session_id: &Value) -> Result<()> {
    ipc(app, "pix_open_session_review", json!({ "sessionId": session_id })).await?;
    let list = ipc(
        app,
        "pix_session_review_list",
        json!({ "sessionId": session_id, "filter": "all", "sort": null, "names": null }),
    )
    .await?;
    let frames = list["frames"].as_array().ok_or_else(|| anyhow!("review list: no frames"))?;
    for f in frames {
        let asset = &f["asset"];
        ipc(
            app,
            "pix_session_review_mark",
            json!({ "sessionId": session_id,
                    "mark": { "asset": { "assetId": asset["id"],
                                         "decisionRevision": asset["decisionRevision"],
                                         "fingerprint": asset["fingerprint"] },
                              "quality": "usable" } }),
        )
        .await
        .with_context(|| format!("mark frame {}", f["asset"]["id"]))?;
    }
    ipc(
        app,
        "pix_finish_review",
        json!({ "sessionId": session_id, "expectedGroupingRevision": list["groupingRevision"] }),
    )
    .await
    .map(drop)
}

/// Decline calibration `kind` for one session. The command wants the
/// calibration generation the caller saw and each decline moves it, so walk
/// up from 0 until one is accepted.
async fn decline_calibration(app: &E2eApp, session_id: &Value, kind: &str) -> Result<()> {
    let mut last = None;
    for generation in 0..6 {
        match ipc(
            app,
            "calibration_decline",
            json!({ "sessions": [[session_id, generation]], "kind": kind }),
        )
        .await
        {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("no decline attempt ran")))
}

async fn list_sessions(app: &E2eApp) -> Result<Vec<Value>> {
    let v = ipc(
        app,
        "library_list_sessions",
        json!({ "locationId": null, "includeSuperseded": false, "filter": null,
                "offset": 0, "limit": 500 }),
    )
    .await?;
    Ok(v.as_array().cloned().unwrap_or_default())
}

/// Named volumes for a host with one disk (astro_plan-0zbnl): the e2e build
/// reads them from `PV_E2E_VOLUMES` (`platevault_core::inventory::e2e_volumes`),
/// so each root reads as its own volume with a stable id, a removable one is
/// listed under Import's removable devices, and [`Self::eject`] and
/// [`Self::mount`] move the folder away and back, as a real eject does.
pub struct VolumeTable {
    file: std::path::PathBuf,
    entries: Vec<Value>,
}

impl VolumeTable {
    /// The table of `app`. Nothing is written until the first [`Self::add`].
    pub fn of(app: &E2eApp) -> Self {
        let file = app.volume_table_path();
        let entries = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { file, entries }
    }

    /// Create the folder `root` and name it the volume `id`. `removable` volumes
    /// are listed as Import devices unless `device` is false (an ejectable
    /// library disk such as `Cold-1`). Returns the canonical root: the table
    /// matches paths, so use the returned one for everything below it.
    pub fn add(
        &mut self,
        root: &Path,
        id: &str,
        removable: bool,
        device: bool,
    ) -> Result<std::path::PathBuf> {
        std::fs::create_dir_all(root).with_context(|| format!("create {}", root.display()))?;
        let root = root.canonicalize()?;
        self.entries.push(json!({
            "root": root, "id": id, "removable": removable, "device": device,
        }));
        std::fs::write(&self.file, serde_json::to_vec(&self.entries)?)
            .with_context(|| format!("write {}", self.file.display()))?;
        Ok(root)
    }

    fn ejected(root: &Path) -> std::path::PathBuf {
        let mut name = root.file_name().unwrap_or_default().to_os_string();
        name.push(".ejected");
        root.with_file_name(name)
    }

    /// Eject the volume at `root`: its folder leaves, so a location on it goes
    /// Offline and its device leaves Import's list.
    pub fn eject(&self, root: &Path) -> Result<()> {
        std::fs::rename(root, Self::ejected(root))
            .with_context(|| format!("eject {}", root.display()))
    }

    /// Mount the volume at `root` again.
    pub fn mount(&self, root: &Path) -> Result<()> {
        std::fs::rename(Self::ejected(root), root)
            .with_context(|| format!("mount {}", root.display()))
    }
}

/// Poll `check` every 500 ms until it answers `Some`, for at most `secs`.
pub async fn eventually<T, F, Fut>(what: &str, secs: u64, mut check: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Option<T>>>,
{
    for _ in 0..secs * 2 {
        if let Some(found) = check().await? {
            return Ok(found);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    bail!("{what} did not happen within {secs} s")
}

/// A scratch folder for a journey's fixtures that can hold a library location.
///
/// A location needs a volume the library can identify. On Linux that is the
/// filesystem UUID under `/dev/disk/by-uuid`, which the `fleet-desktop-test`
/// container does not have (astro_plan-s9d3t, item 2). Where that directory is
/// missing, the folder is named a volume in the app's table ([`VolumeTable`]),
/// so no bind mount of `/dev/disk` is needed. Elsewhere the host's own volume
/// identifies it, as it does for a user. `PV_E2E_FIXTURE_DIR` still chooses
/// the parent folder.
pub fn fixture_dir(app: &E2eApp) -> Result<tempfile::TempDir> {
    let dir = match std::env::var("PV_E2E_FIXTURE_DIR") {
        Ok(base) => {
            std::fs::create_dir_all(&base)?;
            tempfile::tempdir_in(base)?
        }
        Err(_) => tempfile::tempdir()?,
    };
    if cfg!(target_os = "linux") && !Path::new("/dev/disk/by-uuid").is_dir() {
        let name = dir.path().file_name().unwrap_or_default().to_string_lossy().into_owned();
        VolumeTable::of(app).add(dir.path(), &format!("E2E-FIXTURES-{name}"), false, false)?;
    }
    Ok(dir)
}
