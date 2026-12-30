// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//! F4 Apply (spec 066 VSEL-AC-28/29/31/32/34/35, 069 PREP-AC-05/06/11/12/14/
//! 25/26/28/32/33/34/36/38/39, 071 STO-AC-11/26; astro-plan-y1zq7,
//! astro-plan-mks5g, astro-plan-q8rxp, astro-plan-x18oa): the View rebuilt
//! from the originals only, corrected frames as isolated patched copies, a
//! restart-safe swap, and old copies deleted only once their originals
//! verify, against a real catalog and real files.

#[path = "support/apply.rs"]
mod apply_support;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use apply_support::{
    calibration_frames, catalogued, corrected, digest, file_node, frame, hard_links, meta, native,
    reads_below, scan, scan_files, sep24_frame, wire, world, Gate, Recorder, World, DARKS, HA,
    HA_FLATS, HA_GAIN_0, OIII, PATIENCE, SEP24, SEP28,
};
use metadata_core::MetadataExtractor;
use platevault_core::apply::{ApplyControl, Unattended};
use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::library::InventoryProbe;
use platevault_core::*;
use serde_json::{json, Value};

fn names(tree: &[String], folder: &str) -> Vec<String> {
    tree.iter()
        .filter_map(|path| path.strip_prefix(folder).map(str::to_owned))
        .filter(|rest| !rest.contains('/'))
        .collect()
}

fn layout_of(preview: &ApplyPreview) -> Vec<(String, LayoutState)> {
    preview
        .layout
        .iter()
        .map(|f| (f.path.to_path_buf().unwrap().display().to_string(), f.state))
        .collect()
}

/// The catalog's storage key of `path`: its encoding tag, then its bytes.
fn path_key(path: &NativePath) -> Vec<u8> {
    match path {
        NativePath::UnixBytes(bytes) => [0].into_iter().chain(bytes.iter().copied()).collect(),
        NativePath::WindowsUtf16(units) => {
            [1].into_iter().chain(units.iter().flat_map(|unit| unit.to_le_bytes())).collect()
        }
    }
}

/// Move the installed View's darks to the layout before the exposure part,
/// `Darks/GAIN_<g>/`, as an Apply of that release built them. Returns their
/// wire paths, sorted.
async fn as_before_the_exposure_part(world: &World) -> Vec<String> {
    world.sql("DROP TRIGGER view_manifest_entries_built_update", &[]).await;
    let mut conn = world.conn().await;
    let rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT generation, seq, entry FROM view_manifest_entries \
         WHERE project_id = ?1 AND input = 'dark'",
    )
    .bind(world.project.to_string())
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let mut old = Vec::new();
    let mut emptied = BTreeSet::new();
    for (generation, seq, entry) in rows {
        let mut entry: Value = serde_json::from_str(&entry).unwrap();
        let path: NativePath = serde_json::from_value(entry["path"].clone()).unwrap();
        let new = path.to_path_buf().unwrap();
        let folder = new.parent().unwrap().to_string_lossy().replace("_300s", "");
        let earlier = Path::new(&folder).join(new.file_name().unwrap());
        fs::create_dir_all(world.view().join(&folder)).unwrap();
        fs::rename(world.view().join(&new), world.view().join(&earlier)).unwrap();
        emptied.insert(new.parent().unwrap().to_path_buf());
        let native = NativePath::from_path(&earlier);
        entry["path"] = serde_json::to_value(&native).unwrap();
        sqlx::query(
            "UPDATE view_manifest_entries SET entry = ?1, path_key = ?2 \
             WHERE project_id = ?3 AND generation = ?4 AND seq = ?5",
        )
        .bind(entry.to_string())
        .bind(path_key(&native))
        .bind(world.project.to_string())
        .bind(generation)
        .bind(seq)
        .execute(&mut conn)
        .await
        .unwrap();
        old.push(fs_pathsafe::wire_path(&earlier));
    }
    for folder in emptied {
        fs::remove_dir(world.view().join(folder)).unwrap();
    }
    old.sort();
    old
}

/// Give the Project a Siril profile, so Apply builds its working sets.
async fn with_siril(world: &World) {
    let profile = ProfileInput {
        name: "Siril".into(),
        kind: ProfileKind::Siril,
        executable: None,
        args: Vec::new(),
        capability_evidence: CapabilityEvidence {
            input_behavior: InputBehavior::ReadOnly,
            proofs: vec![CapabilityProof {
                capability: Capability::Input,
                evidence: "opens View/ read-only".into(),
            }],
            ..CapabilityEvidence::default()
        },
    };
    let profile = world.catalog().create_profile(&profile).await.unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
}

/// Each Siril set's dark links, as `<set> -> <View path>`, sorted.
fn siril_dark_links(world: &World) -> Vec<String> {
    let siril = world.folder().join("Processing/Siril");
    let mut links: Vec<String> = Vec::new();
    for set in fs::read_dir(&siril).unwrap() {
        let set = set.unwrap().path();
        let Ok(files) = fs::read_dir(set.join("darks")) else { continue };
        for link in files {
            let link = link.unwrap().path();
            let to = fs::read_link(&link).unwrap();
            let to = fs_pathsafe::wire_path(&to);
            let to = to.split_once("View/").unwrap().1.to_owned();
            links.push(format!("{} -> {to}", set.file_name().unwrap().to_string_lossy()));
        }
    }
    links.sort();
    links
}

/// The digest of every file below the calibration location, by path.
fn library_darks(world: &World) -> Vec<(String, String)> {
    let root = world.calibration.path.to_path_buf().unwrap();
    World::tree(&root).into_iter().map(|path| (digest(&root.join(&path)), path)).collect()
}

struct FolderTrash(std::path::PathBuf);

impl OsTrash for FolderTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }
    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&std::path::Path) -> bool,
    ) -> Result<(), MoveRefused> {
        fs::create_dir_all(&self.0).map_err(|error| error.to_string())?;
        fs::rename(entry, self.0.join(entry.file_name().unwrap()))
            .map_err(|error| error.to_string().into())
    }
}

const HA_DIR: &str = "NIGHT_2026-10-12/Lights/Ha_300s/";

/// The user saves `files` in `View/`, leaves them unticked at the next
/// Apply and keeps each in `View (previous)/` (D-W110).
async fn keep(world: &World, files: &[(&str, &[u8])]) {
    for (relative, bytes) in files {
        let path = world.view().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
    }
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.leftovers.len(), files.len(), "{:#?}", report.leftovers);
    let trash = FolderTrash(world.temp.path().join("Trash"));
    for (relative, _) in files {
        let path = native(&format!("View (previous)/{relative}"));
        world
            .library
            .review_view_leftover(world.project, path, PreviousItemReview::Kept, &trash)
            .await
            .unwrap();
    }
}

fn kept_folder(world: &World) -> PathBuf {
    world.folder().join("View (kept)")
}

async fn manifests_in(world: &World, state: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM view_manifests WHERE project_id = ?1 AND state = ?2")
        .bind(world.project.to_string())
        .bind(state)
        .fetch_one(&mut world.conn().await)
        .await
        .unwrap()
}

/// Writes `bytes` at `at` in the new View once it is installed, before the
/// ticked foreign files move, as another program could.
struct WriteOnInstall {
    at: PathBuf,
    bytes: &'static [u8],
    done: AtomicBool,
}

impl ApplyControl for WriteOnInstall {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::NewInstalled && !self.done.swap(true, Ordering::SeqCst) {
            fs::create_dir_all(self.at.parent().unwrap()).unwrap();
            fs::write(&self.at, self.bytes).unwrap();
        }
        false
    }
}

/// Every foreign outcome update fails from now on, as `PlateVault` closing
/// after a ticked foreign file's attempt and before its outcome is recorded
/// would leave it.
const CLOSE_BEFORE_OUTCOME: &str = "CREATE TRIGGER closed_before_outcome \
     BEFORE UPDATE OF state ON apply_foreign_items \
     BEGIN SELECT RAISE(ABORT, 'PlateVault closed'); END";

/// What `PlateVault` closing mid move leaves where the volume has no
/// no-replace rename (macOS exFAT, and Linux volumes that refuse
/// `RENAME_NOREPLACE`), once the file that was at `from` is already at
/// `moved`: a verified copy at `moved` with the source's modification time,
/// and the source moved aside beside `from` to the hidden name it takes
/// before it is unlinked. Simulated here where the platform renames, so
/// the source keeps its identity. Returns that name's path.
#[cfg(unix)]
fn closed_before_the_source_unlink(from: &Path, moved: &Path) -> PathBuf {
    let aside = from.with_file_name(format!(".pv-{}.removing", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(aside.parent().unwrap()).unwrap();
    fs::rename(moved, &aside).unwrap();
    fs::copy(&aside, moved).unwrap();
    let modified = fs::metadata(&aside).unwrap().modified().unwrap();
    fs::File::options().write(true).open(moved).unwrap().set_modified(modified).unwrap();
    aside
}

/// What a Move review of the leftover at `relative` in `View (previous)/`
/// leaves when `PlateVault` closes mid move where the volume has no
/// no-replace rename ([`closed_before_the_source_unlink`]): the copy in
/// `View/` and the file moved aside, its review unrecorded. Returns where
/// it is.
#[cfg(unix)]
fn closed_mid_leftover_move(world: &World, relative: &str) -> PathBuf {
    let (from, to) = (world.previous().join(relative), world.view().join(relative));
    fs::rename(&from, &to).unwrap();
    closed_before_the_source_unlink(&from, &to)
}

/// Every review update fails from now on, as `PlateVault` closing right
/// after a kept file moved and before its move was recorded would leave it.
const CLOSE_BEFORE_RECORD: &str = "CREATE TRIGGER closed_before_record \
     BEFORE UPDATE OF review ON view_previous_items \
     BEGIN SELECT RAISE(ABORT, 'PlateVault closed'); END";

/// Apply the sheet with `PlateVault` closing right after the first kept
/// file moves, then start again.
async fn closed_after_a_kept_move(world: &mut World) {
    world.sql(CLOSE_BEFORE_RECORD, &[]).await;
    world.bump().await;
    let preview = world.preview().await;
    world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    world.sql("DROP TRIGGER closed_before_record", &[]).await;
}

/// The user saves `relative` in `View/` holding `bytes` and leaves it
/// unticked at the next Apply: a leftover of `View (previous)/` to review.
#[cfg(unix)]
async fn left_over(world: &World, relative: &str, bytes: &[u8]) -> NativePath {
    fs::write(world.view().join(relative), bytes).unwrap();
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.leftovers.len(), 1, "{:#?}", report.leftovers);
    native(&format!("View (previous)/{relative}"))
}

async fn interrupted_at(world: &World, phase: ApplyPhase) -> ApplyReport {
    let control = Recorder::default();
    *control.stop_at.lock().unwrap() = Some(phase);
    let preview = world.preview().await;
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(report.outcome, None, "stopped at {phase:?}");
    report
}

/// Makes the originals unreadable once the build has begun, after their
/// snapshots passed, so placing each copy meets a file that was readable.
#[cfg(unix)]
struct UnreadableMidBuild(Vec<PathBuf>);

#[cfg(unix)]
impl ApplyControl for UnreadableMidBuild {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::Building {
            for path in &self.0 {
                set_mode(path, 0o000);
            }
        }
        false
    }
}

// ── Corrected values as isolated patched copies ──────────────────────────────
/// The entry the View places for the light at `relative`.
fn placed(world: &World, relative: &str) -> PathBuf {
    let name = Path::new(relative).file_name().unwrap().to_string_lossy().into_owned();
    let found = World::tree(&world.view());
    let entry = found.iter().find(|path| path.ends_with(&format!("/{name}")));
    world.view().join(entry.unwrap_or_else(|| panic!("{name} is not in {found:#?}")))
}

/// What `PlateVault`'s FITS reader returns for the file at `path`.
fn read_fits(path: &Path) -> metadata_core::RawFileMetadata {
    metadata_fits::FitsExtractor.extract(path).unwrap().unwrap()
}

/// The primary header's cards up to `END`, trailing blanks trimmed.
fn cards(path: &Path) -> Vec<String> {
    fs::read(path)
        .unwrap()
        .chunks(80)
        .map(|card| String::from_utf8_lossy(card).trim_end().to_owned())
        .take_while(|card| card != "END")
        .collect()
}

/// The value field of the fixed-format `keyword` card, trimmed.
fn value(path: &Path, keyword: &str) -> Option<String> {
    cards(path).into_iter().find_map(|card| {
        let name = card.get(..8).unwrap_or(card.as_str()).trim_end();
        (name == keyword && card.get(8..10) == Some("= "))
            .then(|| card[10..].split('/').next().unwrap_or_default().trim().to_owned())
    })
}

/// Cancels once the build is verified, before the swap.
#[derive(Default)]
struct CancelAfterBuild(AtomicBool);

impl ApplyControl for CancelAfterBuild {
    fn canceled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::BuildVerified {
            self.0.store(true, Ordering::SeqCst);
        }
        false
    }
}

/// The corrected XISF light of the tests below.
const XISF: &str = "2026-10-12/J23_Light_001.xisf";

/// An XISF light holding `FILTER = 'Ha'` with its image data and, when
/// `thumbnail`, a thumbnail's data block after it.
fn xisf_light(thumbnail: bool) -> Vec<u8> {
    let body = "<FITSKeyword name=\"FILTER\" value=\"'Ha'\" comment=\"\"/>";
    apply_support::xisf_frame(Some(body), &[9_u8; 16], thumbnail.then_some([5_u8; 4].as_slice()))
}

/// The `correction_undeliverable` blockers of a sheet, by original path.
fn undeliverable(preview: &ApplyPreview) -> Vec<(Value, Value, Value)> {
    let blockers = serde_json::to_value(&preview.blockers).unwrap();
    blockers
        .as_array()
        .unwrap()
        .iter()
        .filter(|blocker| blocker["blocker"] == "correction_undeliverable")
        .map(|blocker| {
            (blocker["path"].clone(), blocker["field"].clone(), blocker["refusal"].clone())
        })
        .collect()
}

/// Nothing was built: no `View/` and no `View (building)/`.
fn nothing_built(world: &World) {
    assert!(!world.view().exists() && !world.building().exists(), "nothing was built");
}

/// The generic application profile `evidence` describes.
fn generic_profile(evidence: CapabilityEvidence) -> ProfileInput {
    ProfileInput {
        name: "Generic".into(),
        kind: ProfileKind::Generic,
        executable: None,
        args: Vec::new(),
        capability_evidence: evidence,
    }
}

/// The reviewed expectation of recording a correction for `asset`.
fn expected(asset: &Asset) -> [ExpectedAsset; 1] {
    [ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    }]
}

/// The coded refusals of recording `corrections` for one frame: at the
/// preview, naming the frame, and at the confirm of the same plan
/// previewed below that check. Each carries the refused field and why.
async fn refused_at_entry(
    world: &World,
    expected: &[ExpectedAsset],
    corrections: &[CorrectionInput],
) -> [Value; 2] {
    let refused = world.library.preview_correction(expected, corrections).await.unwrap_err();
    assert_eq!(refused.code().as_str(), "correction_unpatchable", "{refused}");
    let previewed = serde_json::to_value(refused.response(None, None)).unwrap();
    assert_eq!(previewed["identity"], json!(corrections[0].asset_id), "{previewed:#}");
    let preview = world
        .catalog()
        .preview_correction(expected, corrections, apply_support::group_by_night)
        .await
        .unwrap();
    let confirmed = world.library.confirm_correction(preview.id, expected).await;
    let Err(refused) = confirmed else { panic!("the confirm takes {corrections:?}") };
    let confirmed = serde_json::to_value(refused.response(None, None)).unwrap();
    [previewed["correction"].clone(), confirmed["correction"].clone()]
}

/// Text an OS error carries; none of it may reach an Apply response (CT3).
#[cfg(unix)]
fn assert_no_os_text(response: &impl serde::Serialize, sentinel: &Path) {
    let text = serde_json::to_string(response).unwrap();
    for os in ["os error", "Permission denied", "No such file or directory"] {
        assert!(!text.contains(os), "{os:?} reached the response: {text}");
    }
    let sentinel = sentinel.display().to_string();
    assert!(!text.contains(&sentinel), "{sentinel} reached the response: {text}");
}

/// Point the Project's processing location at `parent`.
#[cfg(unix)]
async fn process_in(world: &World, parent: &Path) {
    let parent = serde_json::to_string(&NativePath::from_path(parent)).unwrap();
    world
        .sql(
            "UPDATE projects SET processing_parent = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &parent],
        )
        .await;
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Makes the Project folder read-only once the build is verified, so moving
/// the old View aside fails on the OS.
#[cfg(unix)]
struct ReadOnlyAtSwap(PathBuf);

#[cfg(unix)]
impl ApplyControl for ReadOnlyAtSwap {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::BuildVerified {
            set_mode(&self.0, 0o555);
        }
        false
    }
}

/// Makes one original unreadable once Apply has reserved the Project, past
/// the checks, so the snapshot meets a file the sheet found readable.
#[cfg(unix)]
struct UnreadableAtStart(PathBuf);

#[cfg(unix)]
impl ApplyControl for UnreadableAtStart {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::Reserved {
            set_mode(&self.0, 0o000);
        }
        false
    }
}

/// Another process creates an empty `View/` the moment the old View has
/// moved aside: the install is refused, and so is putting the old View back.
struct TakesView(PathBuf);

impl ApplyControl for TakesView {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == ApplyPhase::OldMoved {
            fs::create_dir(&self.0).unwrap();
        }
        false
    }
}

/// A Siril master flat in a Results folder, adopted into Calibration.
#[cfg(unix)]
async fn adopted_siril_master_flat(world: &World) -> AdoptedMaster {
    let source_root = world.temp.path().join("Work/Siril");
    fs::create_dir_all(source_root.join("master")).unwrap();
    let source_root = fs::canonicalize(source_root).unwrap();
    let relative = "master/masterFlat_Ha.fit";
    let mut metadata = meta("FLAT", Some("Ha"), 2.0, 100.0, "2026-10-12");
    metadata.stack_count = Some(30);
    let bytes = frame(
        relative,
        true,
        &["IMAGETYP= 'FLAT    '", "FILTER  = 'Ha      '", "STACKCNT=                   30"],
    );
    fs::write(source_root.join(relative), &bytes).unwrap();
    let results = world
        .library
        .register_location(
            NativePath::from_path(&source_root),
            "Siril".into(),
            LocationRole::Captures,
        )
        .await
        .unwrap();
    apply_support::scan_files(
        &world.library,
        &results,
        &source_root,
        &[(relative.into(), metadata, bytes)],
    )
    .await;
    let asset = world.asset_at(&results, relative).await;
    fs::create_dir_all(world.calibration.path.to_path_buf().unwrap().join("masters")).unwrap();
    let review = world
        .library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination {
                location_id: world.calibration.id,
                relative_path: native("masters/masterFlat_Ha.fit"),
            },
        )
        .await
        .unwrap();
    let adopted = world.library.calibration_adopt(review.id, review.revision).await.unwrap();
    adopted.master.expect("the adoption completed")
}

#[path = "project_apply/part_01.rs"]
mod part_01;

#[path = "project_apply/part_02.rs"]
mod part_02;

#[path = "project_apply/part_03.rs"]
mod part_03;

#[path = "project_apply/part_04.rs"]
mod part_04;
