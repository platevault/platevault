// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Rig filter lists, camera kind and field of view (spec 072 PLAN-EQ-FR-01..06,
//! LIB-FR-05 unknown filter part), and the rig version a session's night
//! records under the real capture grouping (PLAN-EQ-FR-07, LIB-FR-26).

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use persistence_library::SessionQuery;
use platevault_core::library::Library;
use platevault_core::rig::field_of_view;
use platevault_core::*;
use uuid::Uuid;

fn rig_record(
    name: &str,
    color_kind: Option<ColorKind>,
    sensor: Option<(u32, u32)>,
    pixel_size_um: Option<f64>,
    focal_length_mm: Option<f64>,
) -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: name.into(),
        camera: Some(format!("{name} camera")),
        telescope: None,
        focal_length_mm,
        pixel_size_um,
        sensor_width_px: sensor.map(|(width, _)| width),
        sensor_height_px: sensor.map(|(_, height)| height),
        color_kind,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

/// `RedCat`: an `ASI2600MM` (mono, 6248 × 4176 px of 3.76 µm) at 250 mm.
fn redcat() -> Equipment {
    rig_record("RedCat", Some(ColorKind::Mono), Some((6248, 4176)), Some(3.76), Some(250.0))
}

/// `Esprit`: an `ASI533MC` (OSC, 3008 × 3008 px of 3.76 µm) at 550 mm.
fn esprit() -> Equipment {
    rig_record("Esprit", Some(ColorKind::Osc), Some((3008, 3008)), Some(3.76), Some(550.0))
}

fn filter(name: &str, values: &[&str], bands: &[Band]) -> RigFilter {
    RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(bands),
        id: Uuid::new_v4(),
        name: name.into(),
        match_values: values.iter().map(|value| (*value).to_owned()).collect(),
        bands: bands.to_vec(),
    }
}

async fn open(dir: &Path) -> Arc<Library> {
    Library::open(&dir.join("library.sqlite"), None).await.unwrap()
}

async fn saved(library: &Library, equipment: &Equipment) -> Equipment {
    library.catalog().save_equipment(equipment, None).await.unwrap()
}

#[tokio::test]
async fn mono_rig_lists_seven_bands() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    let rig = saved(&library, &redcat()).await;
    let empty = library.rig(rig.id).await.unwrap();
    assert!(empty.bands.is_empty(), "a mono rig with no filters passes no band");
    assert_eq!(empty.filters.revision, 0, "a never-saved list reads revision 0");

    let filters = vec![
        filter("L", &["L", "Lum"], &[Band::L]),
        filter("R", &["R"], &[Band::R]),
        filter("G", &["G"], &[Band::G]),
        filter("B", &["B"], &[Band::B]),
        filter("Ha", &["Ha"], &[Band::Ha]),
        filter("SII", &["SII"], &[Band::Sii]),
        filter("OIII", &["OIII"], &[Band::Oiii]),
    ];
    let saved = library.save_rig_filters(rig.id, &filters, 0).await.unwrap();
    let all = vec![Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii, Band::Oiii];
    assert_eq!(saved.bands, all);
    assert_eq!(saved.filters.revision, 1);
    assert_eq!(saved.filters.filters, filters, "each filter keeps its values, band and position");

    drop(library);
    let reopened = open(temp.path()).await;
    let durable = reopened.rig(rig.id).await.unwrap();
    assert_eq!(durable.bands, all, "the list is durable");
    assert_eq!(durable.filters.filters, filters);
    assert_eq!(durable.equipment.color_kind, Some(ColorKind::Mono));
}

#[tokio::test]
async fn osc_rig_with_empty_list_captures_rgb() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    let rig = saved(&library, &esprit()).await;
    let read = library.rig(rig.id).await.unwrap();
    assert_eq!(read.equipment.color_kind, Some(ColorKind::Osc), "OSC comes from the camera");
    assert_eq!(read.filters.filters, [] as [platevault_core::RigFilter; 0]);
    assert_eq!(read.bands, vec![Band::R, Band::G, Band::B]);
}

#[tokio::test]
async fn dual_band_osc_passes_rgb_ha_oiii() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    let rig = saved(&library, &esprit()).await;
    let dual = [filter("L-eXtreme", &["L-eXtreme", "LeXtr"], &[Band::Oiii, Band::Ha])];
    let read = library.save_rig_filters(rig.id, &dual, 0).await.unwrap();
    assert_eq!(read.bands, vec![Band::R, Band::G, Band::B, Band::Ha, Band::Oiii]);
}

/// Settings > Equipment lists every rig as `rig` reads one: its filter list,
/// the bands it captures and its field of view, by name.
#[tokio::test]
async fn lists_every_rig_with_its_filters_bands_and_field_of_view() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    assert!(library.rigs().await.unwrap().is_empty());
    let redcat = saved(&library, &redcat()).await;
    let esprit = saved(&library, &esprit()).await;
    let dual = [filter("L-eXtreme", &["L-eXtreme"], &[Band::Oiii, Band::Ha])];
    library.save_rig_filters(esprit.id, &dual, 0).await.unwrap();

    let rigs = library.rigs().await.unwrap();
    let read: Vec<(Uuid, u64, Vec<Band>)> = rigs
        .iter()
        .map(|rig| (rig.equipment.id, rig.filters.revision, rig.bands.clone()))
        .collect();
    assert_eq!(
        read,
        [
            (esprit.id, 1, vec![Band::R, Band::G, Band::B, Band::Ha, Band::Oiii]),
            (redcat.id, 0, Vec::new()),
        ]
    );
    for rig in &rigs {
        let one = library.rig(rig.equipment.id).await.unwrap();
        assert_eq!(rig.filters, one.filters, "a listed rig reads as the single read does");
        assert_eq!(rig.field_of_view, one.field_of_view);
        assert!(rig.field_of_view.is_some());
    }
}

const HALPHA_FRAMES: [&str; 2] = ["Halpha_001.fits", "Halpha_002.fits"];

fn write_halpha(root: &Path, name: &str, start: &str) {
    support::fits(
        &root.join(name),
        &[
            ("IMAGETYP", "'LIGHT'"),
            ("FILTER", "'Halpha'"),
            ("EXPTIME", "300"),
            ("DATE-OBS", &format!("'{start}'")),
            ("OBJECT", "'NGC 7000'"),
            ("INSTRUME", "'ZWO ASI2600MM Pro'"),
            ("TELESCOP", "'RedCat 51'"),
            ("FOCALLEN", "250"),
        ],
    )
    .unwrap();
}

/// The J15 `Halpha-test` session, the `RedCat` rig listing SII and OIII (Halpha is an alias of Ha, F-33) and the
/// OSC `Esprit` rig with an empty list.
struct HalphaTest {
    _temp: tempfile::TempDir,
    root: PathBuf,
    library: Arc<Library>,
    session: Session,
    redcat: Equipment,
    esprit: Equipment,
}

impl HalphaTest {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Filter-test").join("Captures");
        std::fs::create_dir_all(&root).unwrap();
        write_halpha(&root, HALPHA_FRAMES[0], "2026-09-12T22:00:00");
        write_halpha(&root, HALPHA_FRAMES[1], "2026-09-12T22:05:00");
        let library = open(temp.path()).await;
        let location = library
            .register_location(
                NativePath::from_path(&root),
                "Filter-test/Captures".into(),
                LocationRole::Captures,
            )
            .await
            .unwrap();
        assert_eq!(
            scan_support::scan_to_end(&library, location.id).await.state,
            ScanState::Completed
        );
        let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
        assert_eq!(sessions.len(), 1);
        let session = sessions[0].session.clone();
        let redcat = saved(&library, &redcat()).await;
        let esprit = saved(&library, &esprit()).await;
        let listed =
            [filter("SII", &["SII"], &[Band::Sii]), filter("OIII", &["OIII"], &[Band::Oiii])];
        library.save_rig_filters(redcat.id, &listed, 0).await.unwrap();
        Self { _temp: temp, root, library, session, redcat, esprit }
    }

    fn digests(&self) -> Vec<String> {
        HALPHA_FRAMES.iter().map(|name| support::digest(&self.root.join(name))).collect()
    }

    async fn confirm_redcat(&self) {
        let expected = ExpectedSession {
            session_id: self.session.id,
            grouping_revision: self.session.grouping_revision,
            decision_revision: self.session.decision_revision,
        };
        self.library.catalog().confirm_equipment(&[expected], self.redcat.id).await.unwrap();
    }

    fn halpha_unknown_on_redcat(&self) -> Vec<RigFilterValues> {
        vec![RigFilterValues {
            equipment_id: self.redcat.id,
            rig_name: "RedCat".into(),
            values: vec![RigFilterValue {
                value: "Halpha".into(),
                session_ids: vec![self.session.id],
            }],
        }]
    }

    async fn observed_filters(&self) -> Vec<Option<String>> {
        let detail = self.library.catalog().session(self.session.id).await.unwrap();
        detail.assets.iter().map(|asset| asset.observed.filter.clone()).collect()
    }
}

#[tokio::test]
async fn unmatched_filter_reads_unknown_and_add_changes_only_rig() {
    let fx = HalphaTest::new().await;
    let before = fx.digests();
    assert!(
        fx.library.rig_unknown_filters(None).await.unwrap().is_empty(),
        "no prompt names a rig before the session's rig is confirmed"
    );

    fx.confirm_redcat().await;
    assert_eq!(fx.library.rig_unknown_filters(None).await.unwrap(), fx.halpha_unknown_on_redcat());
    assert_eq!(
        fx.library.rig_unknown_filters(Some(fx.redcat.id)).await.unwrap(),
        fx.halpha_unknown_on_redcat()
    );
    assert_eq!(
        fx.library.rig_unknown_filters(Some(fx.esprit.id)).await.unwrap(),
        [] as [platevault_core::RigFilterValues; 0]
    );

    // "Add Halpha to RedCat" with band Ha.
    let rig = fx.library.rig(fx.redcat.id).await.unwrap();
    let mut filters = rig.filters.filters.clone();
    filters.push(filter("Halpha", &["Halpha"], &[Band::Ha]));
    let added =
        fx.library.save_rig_filters(fx.redcat.id, &filters, rig.filters.revision).await.unwrap();
    assert_eq!(added.filters.filters.len(), 3, "SII, OIII and Halpha");
    assert_eq!(added.bands, vec![Band::Ha, Band::Sii, Band::Oiii]);
    assert!(
        fx.library.rig_unknown_filters(None).await.unwrap().is_empty(),
        "Halpha leaves the unknown values listed for RedCat"
    );

    let esprit = fx.library.rig(fx.esprit.id).await.unwrap();
    assert!(esprit.filters.filters.is_empty(), "adding to RedCat leaves Esprit's list empty");
    assert_eq!(esprit.filters.revision, 0);
    assert_eq!(esprit.equipment.decision_revision, fx.esprit.decision_revision);
    assert_eq!(added.equipment.decision_revision, fx.redcat.decision_revision);
    assert_eq!(fx.digests(), before, "no header byte changes");
    assert_eq!(fx.observed_filters().await, vec![Some("Halpha".to_owned()); 2]);
    let associations = fx.library.catalog().session(fx.session.id).await.unwrap().associations;
    assert!(associations.iter().any(|association| association.kind == AssociationKind::Equipment
        && association.subject_id == Some(fx.redcat.id)
        && association.state == AssociationState::Confirmed));
}

/// F-33: `Halpha` is unknown on `RedCat` (not on its list) but not unmapped: a built-in filter claims it.
#[tokio::test]
async fn a_value_a_built_in_claims_is_unknown_on_a_rig_but_not_unmapped() {
    let fx = HalphaTest::new().await;
    fx.confirm_redcat().await;
    assert_eq!(fx.library.rig_unknown_filters(None).await.unwrap(), fx.halpha_unknown_on_redcat());
    assert_eq!(fx.library.unmapped_filter_values().await.unwrap(), []);
}

#[tokio::test]
async fn declined_prompt_keeps_unknown() {
    let fx = HalphaTest::new().await;
    fx.confirm_redcat().await;
    let before = fx.library.rig(fx.redcat.id).await.unwrap();
    assert_eq!(fx.library.rig_unknown_filters(None).await.unwrap(), fx.halpha_unknown_on_redcat());

    // Declining writes nothing: the prompt stays available on the session and in
    // Settings > Equipment, and RedCat's list is unchanged.
    let after = fx.library.rig(fx.redcat.id).await.unwrap();
    assert_eq!(after.filters, before.filters);
    let names: Vec<&str> = after.filters.filters.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["SII", "OIII"]);
    assert_eq!(fx.library.rig_unknown_filters(None).await.unwrap(), fx.halpha_unknown_on_redcat());
    assert_eq!(
        fx.library.rig_unknown_filters(Some(fx.redcat.id)).await.unwrap(),
        fx.halpha_unknown_on_redcat()
    );
    assert_eq!(fx.observed_filters().await, vec![Some("Halpha".to_owned()); 2]);
}

#[tokio::test]
async fn not_now_hides_a_value_and_show_restores_it() {
    let fx = HalphaTest::new().await;
    fx.confirm_redcat().await;
    let before = fx.library.rig(fx.redcat.id).await.unwrap();
    assert!(fx.library.rig_hidden_filters().await.unwrap().is_empty(), "nothing hidden yet");

    fx.library.set_rig_filter_hidden(fx.redcat.id, " Halpha ", true).await.unwrap();
    fx.library.set_rig_filter_hidden(fx.redcat.id, "Halpha", true).await.unwrap();
    let hidden =
        platevault_core::RigHiddenFilter { equipment_id: fx.redcat.id, value: "Halpha".into() };
    assert_eq!(fx.library.rig_hidden_filters().await.unwrap(), vec![hidden]);
    // Not now changes no filter list and keeps the value unknown.
    assert_eq!(fx.library.rig(fx.redcat.id).await.unwrap().filters, before.filters);
    assert_eq!(fx.library.rig_unknown_filters(None).await.unwrap(), fx.halpha_unknown_on_redcat());

    fx.library.set_rig_filter_hidden(fx.redcat.id, "Halpha", false).await.unwrap();
    assert!(fx.library.rig_hidden_filters().await.unwrap().is_empty(), "Show brings it back");

    let empty = fx.library.set_rig_filter_hidden(fx.redcat.id, "  ", true).await.unwrap_err();
    assert_eq!(empty.code(), LibraryErrorCode::InvalidInput);
    let unknown =
        fx.library.set_rig_filter_hidden(Uuid::new_v4(), "Halpha", true).await.unwrap_err();
    assert_eq!(unknown.code(), LibraryErrorCode::NotFound);
}

#[tokio::test]
async fn a_batch_hides_in_one_transaction_and_an_older_undo_never_removes_a_newer_hide() {
    let fx = HalphaTest::new().await;
    fx.confirm_redcat().await;
    let lib = &fx.library;
    let rig = fx.redcat.id;
    let values = vec![" Halpha ".to_owned(), "OIII".to_owned()];
    let hidden =
        |value: &str| platevault_core::RigHiddenFilter { equipment_id: rig, value: value.into() };
    // Clean Undo: both values come back shown.
    let token = lib.set_rig_filters_hidden(rig, &values, true).await.unwrap().unwrap();
    assert_eq!(lib.rig_hidden_filters().await.unwrap(), vec![hidden("Halpha"), hidden("OIII")]);
    // A repeat changes nothing and offers no Undo.
    assert!(lib.set_rig_filters_hidden(rig, &values, true).await.unwrap().is_none());
    lib.undo(&token).await.unwrap();
    assert_eq!(lib.rig_hidden_filters().await.unwrap(), vec![]);
    // Double Undo is refused: the token was used.
    assert_eq!(lib.undo(&token).await.unwrap_err().code(), LibraryErrorCode::Conflict);

    // r3 finding 3: window A hides Halpha, B shows and hides it again; A's Undo is stale.
    let a = lib.set_rig_filters_hidden(rig, &values[..1], true).await.unwrap().unwrap();
    lib.set_rig_filter_hidden(rig, "Halpha", false).await.unwrap();
    lib.set_rig_filter_hidden(rig, "Halpha", true).await.unwrap();
    assert_eq!(lib.undo(&a).await.unwrap_err().code(), LibraryErrorCode::Conflict);
    assert_eq!(
        lib.rig_hidden_filters().await.unwrap(),
        vec![hidden("Halpha")],
        "the newer hide stays"
    );

    // Show, then Undo: the hidden rows come back as they were, hidden times included.
    let show = lib.set_rig_filters_hidden(rig, &values[..1], false).await.unwrap().unwrap();
    assert_eq!(lib.rig_hidden_filters().await.unwrap(), vec![]);
    lib.undo(&show).await.unwrap();
    assert_eq!(lib.rig_hidden_filters().await.unwrap(), vec![hidden("Halpha")]);
}

#[tokio::test]
async fn fov_unknown_when_sensor_or_focal_unknown() {
    let close = |value: f64, expected: f64| (value - expected).abs() < 0.01;
    let fov = field_of_view(&redcat()).expect("RedCat has every dimension");
    assert!(close(fov.width_deg, 5.38) && close(fov.height_deg, 3.60), "{fov:?}");
    let fov = field_of_view(&esprit()).expect("Esprit has every dimension");
    assert!(close(fov.width_deg, 1.18) && close(fov.height_deg, 1.18), "{fov:?}");

    let mut unknown = redcat();
    unknown.sensor_width_px = None;
    assert!(field_of_view(&unknown).is_none(), "sensor width unknown");
    let mut unknown = redcat();
    unknown.sensor_height_px = None;
    assert!(field_of_view(&unknown).is_none(), "sensor height unknown");
    let mut unknown = redcat();
    unknown.pixel_size_um = None;
    assert!(field_of_view(&unknown).is_none(), "pixel size unknown");
    let mut unknown = redcat();
    unknown.focal_length_mm = None;
    assert!(field_of_view(&unknown).is_none(), "focal length unknown");

    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    let known = saved(&library, &redcat()).await;
    let read = library.rig(known.id).await.unwrap();
    assert_eq!(read.equipment.sensor_width_px, Some(6248));
    assert_eq!(read.equipment.sensor_height_px, Some(4176));
    assert!(read.field_of_view.is_some_and(|fov| close(fov.width_deg, 5.38)));
    let no_focal =
        saved(&library, &rig_record("No focal", None, Some((6248, 4176)), Some(3.76), None)).await;
    assert!(library.rig(no_focal.id).await.unwrap().field_of_view.is_none());
    let no_sensor =
        saved(&library, &rig_record("No sensor", None, None, Some(3.76), Some(250.0))).await;
    assert!(library.rig(no_sensor.id).await.unwrap().field_of_view.is_none());
}

/// PLAN-EQ-FR-05, AC-15: a rig's field of view follows the reducer its current
/// version selects, as the library holds the reducer now: a later factor edit
/// moves the field, and a version without a reducer keeps the bare focal length.
#[tokio::test]
async fn the_rig_field_follows_its_versions_reducer_factor() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    let catalog = library.catalog();
    let rig = saved(&library, &redcat()).await;
    let bare = library.rig(rig.id).await.unwrap().field_of_view.unwrap();
    let reducer = Reducer { id: Uuid::new_v4(), name: "0.8x".into(), factor: 0.8, revision: 0 };
    let reducer = catalog.save_reducer(&reducer).await.unwrap();
    let version = RigVersion {
        id: Uuid::new_v4(),
        rig_id: rig.id,
        valid_from: time::macros::date!(2026 - 10 - 01),
        optics: OpticsSignature::new(None, None, Some(250.0), Some(reducer.id)).unwrap(),
        rotator: RotatorPresence::Absent,
    };
    catalog.add_rig_version(&version).await.unwrap();

    let with_reducer = library.rig(rig.id).await.unwrap().field_of_view.unwrap();
    let at_200 = field_of_view(&Equipment { focal_length_mm: Some(200.0), ..redcat() }).unwrap();
    assert!((with_reducer.width_deg - at_200.width_deg).abs() < 1e-9, "250 mm x 0.8 is 200 mm");
    assert!(with_reducer.width_deg > bare.width_deg, "a reducer widens the field");

    let edited = Reducer { factor: 0.5, ..reducer };
    catalog.save_reducer(&edited).await.unwrap();
    let after = library.rig(rig.id).await.unwrap().field_of_view.unwrap();
    assert!(after.width_deg > with_reducer.width_deg, "a later factor edit reaches the field");
    let listed = library.rigs().await.unwrap();
    assert_eq!(listed[0].field_of_view, Some(after), "the list reads the same field");
}

/// PLAN-EQ-AC-08 through the real scan and capture grouping: each session's
/// night comes from its frames' `DATE-OBS`, and confirming the rig records
/// the version that night falls in.
#[tokio::test]
async fn confirming_a_rig_records_the_version_of_the_sessions_night() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Versions-test").join("Captures");
    std::fs::create_dir_all(&root).unwrap();
    write_halpha(&root, "Halpha_1005.fits", "2026-10-05T22:00:00");
    write_halpha(&root, "Halpha_1009.fits", "2026-10-09T22:00:00");
    let library = open(temp.path()).await;
    let location = library
        .register_location(
            NativePath::from_path(&root),
            "Versions-test/Captures".into(),
            LocationRole::Captures,
        )
        .await
        .unwrap();
    assert_eq!(scan_support::scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let catalog = library.catalog();
    let camera = Camera {
        id: Uuid::new_v4(),
        model: "ZWO ASI2600MM Pro".into(),
        alias: None,
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    };
    let camera = catalog.save_cameras(&[camera]).await.unwrap().remove(0);
    let rig = saved(&library, &redcat()).await;
    let flattener = Reducer { id: Uuid::new_v4(), name: "0.8x".into(), factor: 0.8, revision: 0 };
    let flattener = catalog.save_reducer(&flattener).await.unwrap();
    let version = |valid_from, reducer| RigVersion {
        id: Uuid::new_v4(),
        rig_id: rig.id,
        valid_from,
        optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), reducer).unwrap(),
        rotator: RotatorPresence::Absent,
    };
    let first = catalog.add_rig_version(&version(time::macros::date!(2026 - 10 - 01), None)).await;
    let second = catalog
        .add_rig_version(&version(time::macros::date!(2026 - 10 - 08), Some(flattener.id)))
        .await;
    let (first, second) = (first.unwrap(), second.unwrap());

    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 2, "one session per night");
    for summary in &sessions {
        let session = &summary.session;
        let expected = ExpectedSession {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        catalog.confirm_equipment(&[expected], rig.id).await.unwrap();
        let recorded = catalog.session_rig_version(session.id).await.unwrap().unwrap();
        let night_of_9_oct = session.key.0.contains("night=2026-10-09");
        let wanted = if night_of_9_oct { second.id } else { first.id };
        assert_eq!(recorded.id, wanted, "{}", session.key.0);
        assert_eq!(catalog.session_camera(session.id).await.unwrap(), Some(camera.clone()));
    }
}

/// A retried rig-filter submit answers the whole `Rig` it committed, recorded
/// in its write transaction: a rename or a delete of the rig since never
/// changes the replay, and the replay writes nothing (PLAN-EQ-FR-06).
#[tokio::test]
async fn a_replayed_rig_filter_submit_answers_the_recorded_rig() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(temp.path()).await;
    let rig = saved(&library, &redcat()).await;
    let ha = filter("Ha", &["Ha"], &[Band::Ha]);
    let submission =
        persistence_library::Submission::new(Uuid::new_v4(), "rig_filters_save", &"request")
            .unwrap();
    let created = [ha.id];
    let save = || {
        library.save_rig_filters_editing_as(
            rig.id,
            std::slice::from_ref(&ha),
            0,
            &[],
            &[],
            &created,
            Some(&submission),
        )
    };
    let first = save().await.unwrap();
    assert_eq!(first.equipment.name, "RedCat");

    let renamed = library
        .catalog()
        .save_equipment(
            &Equipment { name: "RedCat 51".into(), ..rig.clone() },
            Some(rig.decision_revision),
        )
        .await
        .unwrap();
    let replayed = save().await.unwrap();
    assert_eq!(
        replayed.equipment.name, "RedCat",
        "the replay answers the recorded rig, not the renamed one"
    );
    assert_eq!(replayed.filters, first.filters);
    assert_eq!(replayed.bands, first.bands);

    library.catalog().save_rig_filters(rig.id, &[], 1).await.unwrap();
    library.catalog().delete_equipment(rig.id, renamed.decision_revision).await.unwrap();
    let after_delete = save().await.unwrap();
    assert_eq!(
        after_delete.equipment.name, "RedCat",
        "a committed submit replays after the rig is deleted"
    );
    assert_eq!(after_delete.filters, first.filters);
}
