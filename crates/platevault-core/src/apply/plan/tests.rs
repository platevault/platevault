// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::path::Path;

use time::macros::date;

use super::*;
use crate::{
    ApplicableQuality, BasisCapture, CaptureInclusion, CopyBasis, Evaluation, FileIdentity,
    GroupKeywords, GroupName, GroupOrigin, InclusionBasis, NativePath, OpticsSignature,
    PathSensitivity, PinnedFile, SessionPlacement, SettledCalibration, Verdict, VolumeIdentity,
};

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn fingerprint(n: u128) -> ObservationFingerprint {
    ObservationFingerprint {
        identity: FileIdentity {
            volume: VolumeIdentity {
                filesystem: "apfs".into(),
                stable_id: Some("vol".into()),
                file_ids_stable: true,
                case: PathSensitivity::Insensitive,
                normalization: PathSensitivity::Insensitive,
            },
            file_id: Some(n.to_string()),
        },
        size_bytes: 2880,
        modified_ns: 1,
        content_sha256: None,
    }
}

/// A raw set pin of `session` on `files`, captured on `captured`.
fn raw(session: u128, files: &[u128], captured: Date) -> SettledPin {
    SettledPin::Pinned {
        target: PinTarget {
            input: InputRef::RawSet { session_id: id(session), grouping_revision: 1 },
            captured: Some(captured),
            files: files
                .iter()
                .map(|file| PinnedFile {
                    asset_id: Some(id(*file)),
                    sha256: "a".repeat(64),
                    fingerprint: fingerprint(*file),
                })
                .collect(),
            evaluation: Evaluation {
                verdict: Verdict::Compatible,
                criteria: Vec::new(),
                evidence: Vec::new(),
            },
        },
    }
}

struct Session {
    id: u128,
    night: Date,
    lights: Vec<u128>,
    flat: SettledPin,
    dark: SettledPin,
    bias: SettledPin,
    meta: CaptureMetadata,
}

fn meta(filter: &str, exposure: f64, camera: &str) -> CaptureMetadata {
    CaptureMetadata {
        filter: Some(filter.into()),
        exposure_seconds: Some(exposure),
        gain: Some(100.0),
        offset: Some(50),
        camera: Some(camera.into()),
        binning_x: Some(1),
        binning_y: Some(1),
        ..CaptureMetadata::default()
    }
}

fn session(id: u128, night: Date, lights: &[u128], flat: SettledPin, dark: SettledPin) -> Session {
    Session {
        id,
        night,
        lights: lights.to_vec(),
        flat,
        dark,
        bias: SettledPin::Declined,
        meta: meta("Ha", 300.0, "ASI2600MM"),
    }
}

struct Layout {
    basis: ProjectBasis,
    metadata: BTreeMap<Uuid, CaptureMetadata>,
    sources: BTreeMap<Uuid, SourcePath>,
    chosen: BTreeMap<Uuid, Uuid>,
}

fn layout(groups: Vec<(&str, Vec<Session>)>) -> Layout {
    let mut metadata = BTreeMap::new();
    let mut sources = BTreeMap::new();
    let mut chosen = BTreeMap::new();
    let mut basis_groups = Vec::new();
    for (index, (name, sessions)) in groups.into_iter().enumerate() {
        let mut basis_sessions = Vec::new();
        for session in sessions {
            metadata.insert(id(session.id), session.meta);
            let captures = session
                .lights
                .iter()
                .map(|light| {
                    chosen.insert(id(*light), id(*light));
                    BasisCapture {
                        capture_key: id(*light),
                        included: true,
                        inclusion: CaptureInclusion::Included { basis: InclusionBasis::Usable },
                        copies: vec![CopyBasis {
                            asset_id: id(*light),
                            decision_revision: 1,
                            fingerprint: fingerprint(*light),
                        }],
                        quality_when_added: ApplicableQuality::Usable,
                    }
                })
                .collect();
            for pin in [&session.flat, &session.dark, &session.bias] {
                for file in pin.target().into_iter().flat_map(|target| &target.files) {
                    let asset = file.asset_id.unwrap();
                    sources.insert(asset, source(&format!("cal-{}.fits", asset.as_u128())));
                }
            }
            for light in &session.lights {
                sources.insert(id(*light), source(&format!("light-{light}.fits")));
            }
            basis_sessions.push(BasisSession {
                session_id: id(session.id),
                night: Some(session.night),
                placement: SessionPlacement::Framing,
                target_id: id(3000),
                captures,
                calibration: SettledCalibration {
                    dark: session.dark,
                    flat: session.flat,
                    bias: session.bias,
                },
            });
        }
        basis_groups.push(BasisGroup {
            id: id(1000 + index as u128),
            name: GroupName::new(name).unwrap(),
            panel: false,
            rig_id: id(2000 + index as u128),
            origin: GroupOrigin::Framing,
            optics: OpticsSignature::new(None, None, Some(250.0), None).unwrap(),
            framing: None,
            position: u32::try_from(index).unwrap(),
            sessions: basis_sessions,
        });
    }
    Layout {
        basis: ProjectBasis {
            mode: ViewMode::Symlinks,
            keywords: GroupKeywords::default(),
            groups: basis_groups,
        },
        metadata,
        sources,
        chosen,
    }
}

fn source(name: &str) -> SourcePath {
    SourcePath {
        location_id: id(9),
        path: NativePath::from_path(&Path::new("/library").join(name)),
    }
}
fn plan_paths(layout: &Layout) -> Result<Vec<PathBuf>, ApplyBlocker> {
    let names = BTreeMap::new();
    let plan = plan(&PlanInput {
        basis: &layout.basis,
        metadata: &layout.metadata,
        sources: &layout.sources,
        names: &names,
        chosen: &layout.chosen,
        installed: None,
    })?;
    Ok(plan.entries.iter().map(|entry| entry.path.clone()).collect())
}
fn has_path(paths: &[PathBuf], expected: &Path) -> bool {
    paths.iter().any(|path| path == expected)
}

#[test]
fn two_groups_that_would_share_a_folder_are_refused() {
    let night = date!(2026 - 10 - 12);
    let layout = layout(vec![
        ("Red Cat", vec![session(1, night, &[10], raw(5, &[50], night), SettledPin::Declined)]),
        ("Red_Cat", vec![session(2, night, &[11], raw(5, &[50], night), SettledPin::Declined)]),
    ]);
    let Err(ApplyBlocker::FolderClash { clash, name, other, folder }) = plan_paths(&layout) else {
        panic!("no folder clash");
    };
    assert_eq!(clash, FolderClashKind::SharedFolder);
    assert_eq!((name.as_str(), other.as_deref()), ("Red Cat", Some("Red_Cat")));
    assert_eq!(folder.as_deref(), Some("GROUP_Red-Cat"));
}

/// STO-IMP-AC-08: an original named after a Windows device is refused
/// with its path and name rather than placed under that name.
#[test]
fn an_original_named_after_a_windows_device_is_refused_not_placed() {
    let night = date!(2026 - 10 - 12);
    let mut layout = layout(vec![(
        "RedCat",
        vec![session(1, night, &[10], raw(5, &[50], night), SettledPin::Declined)],
    )]);
    layout.sources.insert(id(10), source("CON.fits"));
    assert_eq!(
        plan_paths(&layout),
        Err(ApplyBlocker::EntryNameRefused {
            path: layout.sources[&id(10)].path.clone(),
            name: "CON.fits".into(),
        })
    );
}

#[test]
fn several_cameras_put_darks_inside_each_group() {
    let night = date!(2026 - 10 - 12);
    let mut esprit = session(2, night, &[11], raw(6, &[60], night), raw(8, &[80], night));
    esprit.meta = meta("OIII", 300.0, "ASI294MM");
    let layout = layout(vec![
        ("RedCat", vec![session(1, night, &[10], raw(5, &[50], night), raw(7, &[70], night))]),
        ("Esprit", vec![esprit]),
    ]);
    let paths = plan_paths(&layout).unwrap();
    assert!(
        has_path(&paths, Path::new("GROUP_RedCat/NIGHT_2026-10-12/Lights/Ha_300s/light-10.fits")),
        "{paths:#?}"
    );
    assert!(has_path(&paths, Path::new("GROUP_RedCat/NIGHT_2026-10-12/Flats/Ha/cal-50.fits")));
    assert!(has_path(&paths, Path::new("GROUP_RedCat/Darks/cal-70.fits")));
    assert!(has_path(&paths, Path::new("GROUP_Esprit/Darks/cal-80.fits")));
    assert!(!paths.iter().any(|path| path.starts_with(Path::new("Darks"))));
}

/// PREP-FR-16, PREP-AC-38: a Project that mixes gain puts its darks in
/// a gain folder that ends in the exposure, and its bias in the gain
/// folder alone; offset, uniform here, names no folder.
#[test]
fn mixed_gain_puts_the_exposure_in_dark_folders_but_not_bias() {
    let (first, second) = (date!(2026 - 10 - 12), date!(2026 - 10 - 13));
    let mut high = session(1, first, &[10], raw(5, &[50], first), raw(7, &[70], first));
    high.bias = raw(8, &[80], first);
    let mut low = session(2, second, &[11], raw(6, &[60], second), raw(9, &[90], second));
    low.bias = raw(4, &[40], second);
    low.meta = CaptureMetadata { gain: Some(0.0), ..meta("Ha", 300.0, "ASI2600MM") };
    let layout = layout(vec![("RedCat", vec![high, low])]);
    let paths = plan_paths(&layout).unwrap();
    for expected in [
        "NIGHT_2026-10-12/Lights/Ha_GAIN_100_300s/light-10.fits",
        "NIGHT_2026-10-13/Lights/Ha_GAIN_0_300s/light-11.fits",
        "Darks/GAIN_100_300s/cal-70.fits",
        "Darks/GAIN_0_300s/cal-90.fits",
        "Bias/GAIN_100/cal-80.fits",
        "Bias/GAIN_0/cal-40.fits",
    ] {
        assert!(has_path(&paths, Path::new(expected)), "{expected}: {paths:#?}");
    }
    assert!(!paths.iter().any(|path| path.to_string_lossy().contains("OFFSET_")));
}

#[test]
fn a_second_flat_set_for_one_night_takes_its_own_night_folder() {
    let night = date!(2026 - 10 - 14);
    let mut later = session(2, night, &[11], raw(6, &[60], night), SettledPin::Declined);
    later.meta = meta("Ha", 600.0, "ASI2600MM");
    let layout = layout(vec![(
        "RedCat",
        vec![
            session(1, night, &[10], raw(5, &[50], date!(2026 - 10 - 13)), SettledPin::Declined),
            later,
        ],
    )]);
    let paths = plan_paths(&layout).unwrap();
    assert!(
        has_path(&paths, Path::new("NIGHT_2026-10-14/Lights/Ha_300s/light-10.fits")),
        "{paths:#?}"
    );
    assert!(has_path(&paths, Path::new("NIGHT_2026-10-14/Flats/Ha/cal-50.fits")));
    assert!(has_path(&paths, Path::new("NIGHT_2026-10-14-2/Lights/Ha_600s/light-11.fits")));
    assert!(has_path(&paths, Path::new("NIGHT_2026-10-14-2/Flats/Ha/cal-60.fits")));
}

#[test]
fn two_dark_versions_with_the_same_settings_go_to_their_nights() {
    let (first, second) = (date!(2024 - 10 - 12), date!(2026 - 10 - 13));
    let mut short = session(3, second, &[12], raw(5, &[50], second), raw(9, &[90], second));
    short.meta = meta("Ha", 120.0, "ASI2600MM");
    let layout = layout(vec![(
        "RedCat",
        vec![
            session(1, first, &[10], raw(5, &[50], first), raw(7, &[70], first)),
            session(2, second, &[11], raw(5, &[50], second), raw(8, &[80], second)),
            short,
        ],
    )]);
    let paths = plan_paths(&layout).unwrap();
    assert!(has_path(&paths, Path::new("NIGHT_2024-10-12/Darks/cal-70.fits")), "{paths:#?}");
    assert!(has_path(&paths, Path::new("NIGHT_2026-10-13/Darks/cal-80.fits")));
    assert!(has_path(&paths, Path::new("Darks/cal-90.fits")), "another setting stays shared");
    assert!(!paths.iter().any(|path| {
        path == Path::new("Darks/cal-70.fits") || path == Path::new("Darks/cal-80.fits")
    }));
}

#[test]
fn a_long_filter_name_fits_one_path_component() {
    let night = date!(2026 - 10 - 12);
    let mut long = session(1, night, &[10], raw(5, &[50], night), SettledPin::Declined);
    long.meta = meta(&"Hydrogen alpha narrowband ".repeat(16), 300.0, "ASI2600MM");
    let paths = plan_paths(&layout(vec![("RedCat", vec![long])])).unwrap();
    for path in &paths {
        for part in path.components() {
            let part = part.as_os_str().to_string_lossy();
            assert!(layout::component_len(&part) <= COMPONENT_LIMIT, "{part}");
        }
    }
    assert!(
        paths.iter().any(|path| {
            path.starts_with(Path::new("NIGHT_2026-10-12/Lights"))
                && path.components().any(|part| {
                    let part = part.as_os_str().to_string_lossy();
                    part.starts_with("Hydrogen-alpha-narrowband-") && part.ends_with("_300s")
                })
        }),
        "{paths:#?}"
    );
}

#[test]
fn filter_values_that_share_a_token_stay_apart() {
    let night = date!(2026 - 10 - 12);
    let mut greek = session(2, night, &[11], raw(6, &[60], night), SettledPin::Declined);
    greek.meta = meta("Hα", 300.0, "ASI2600MM");
    let mut plain = session(1, night, &[10], raw(5, &[50], night), SettledPin::Declined);
    plain.meta = meta("H", 300.0, "ASI2600MM");
    let paths = plan_paths(&layout(vec![("RedCat", vec![plain, greek])])).unwrap();
    let lights: BTreeSet<&str> = paths
        .iter()
        .filter_map(|path| path.strip_prefix(Path::new("NIGHT_2026-10-12/Lights")).ok())
        .filter_map(|rest| rest.components().next())
        .map(|part| part.as_os_str().to_str().unwrap())
        .collect();
    assert_eq!(lights.len(), 2, "{paths:#?}");
    assert!(lights.contains("H_300s"));
}

/// A View folder with `/` between its parts, so the expectations read
/// the same where the path separator is `\`.
fn slash(folder: &Path) -> String {
    let parts: Vec<_> =
        folder.components().map(|part| part.as_os_str().to_string_lossy()).collect();
    parts.join("/")
}

fn sets(layout: &Layout) -> Vec<(String, Vec<(&'static str, String)>)> {
    siril_sets(&layout.basis, &layout.metadata, None)
        .unwrap()
        .into_iter()
        .map(|set| {
            let links =
                set.links.into_iter().map(|link| (link.kind, slash(&link.folder))).collect();
            (set.name, links)
        })
        .collect()
}

/// PREP-AC-37: two groups with Ha and OIII lights give one Siril set
/// per group and filter, each linking the View folders its lights and
/// their calibration sit in.
#[test]
fn siril_takes_one_set_per_group_and_filter() {
    let night = date!(2026 - 10 - 14);
    let in_group = |first: u128| {
        let dark = || raw(70, &[700], night);
        let ha =
            session(first, night, &[first * 10], raw(first + 50, &[first * 100], night), dark());
        let mut oiii = session(
            first + 1,
            night,
            &[first * 10 + 1],
            raw(first + 60, &[first * 100 + 2], night),
            dark(),
        );
        oiii.meta = meta("OIII", 300.0, "ASI2600MM");
        vec![ha, oiii]
    };
    let layout = layout(vec![("RedCat", in_group(1)), ("Esprit", in_group(3))]);
    let found = sets(&layout);
    let night = "NIGHT_2026-10-14";
    let expected: Vec<(String, Vec<(&str, String)>)> = ["Esprit", "RedCat"]
        .iter()
        .flat_map(|group| {
            ["Ha", "OIII"].map(|filter| {
                let root = format!("GROUP_{group}/{night}");
                (
                    format!("GROUP_{group}_{filter}"),
                    vec![
                        ("lights", format!("{root}/Lights/{filter}_300s")),
                        ("flats", format!("{root}/Flats/{filter}")),
                        ("darks", "Darks".to_owned()),
                    ],
                )
            })
        })
        .collect();
    assert_eq!(found, expected);
}

/// A folder link reaches one night folder, so a group and filter over
/// two nights takes a set per night.
#[test]
fn siril_takes_a_set_per_night_when_a_filter_spans_nights() {
    let (first, second) = (date!(2026 - 10 - 12), date!(2026 - 10 - 13));
    let layout = layout(vec![(
        "RedCat",
        vec![
            session(1, first, &[10], raw(5, &[50], first), SettledPin::Declined),
            session(2, second, &[11], raw(6, &[60], second), SettledPin::Declined),
        ],
    )]);
    let names: Vec<String> = sets(&layout).into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["NIGHT_2026-10-12_Ha", "NIGHT_2026-10-13_Ha"]);
}

/// Review of PR 2242, finding 2 (PREP-FR-17): one set per group and
/// filter takes every exposure of its lights, and the darks of one
/// exposure.
#[test]
fn siril_takes_every_exposure_of_a_filter_in_one_set() {
    let night = date!(2026 - 10 - 14);
    let long = session(1, night, &[10], raw(5, &[50], night), raw(70, &[700], night));
    let mut short = session(2, night, &[11], raw(5, &[50], night), raw(71, &[710], night));
    short.meta = meta("Ha", 60.0, "ASI2600MM");
    let layout = layout(vec![("RedCat", vec![long, short])]);
    let found = sets(&layout);
    let lights: Vec<&str> = found
        .iter()
        .flat_map(|(_, links)| links.iter())
        .filter(|(kind, _)| *kind == "lights")
        .map(|(_, folder)| folder.as_str())
        .collect();
    let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["Ha"], "{found:#?}");
    assert_eq!(
        lights,
        ["NIGHT_2026-10-14/Lights/Ha_300s", "NIGHT_2026-10-14/Lights/Ha_60s"],
        "{found:#?}"
    );
    let darks = found[0].1.iter().filter(|(kind, _)| *kind == "darks").count();
    assert_eq!(darks, 1, "the darks of one exposure: {found:#?}");
}

/// Review of PR 2242b, finding 2: gain and offset name View folders,
/// not Siril sets, so Ha lights at two gains in one group still give one
/// set with both lights and the darks of one of them.
#[test]
fn siril_takes_every_gain_of_a_filter_in_one_set() {
    let night = date!(2026 - 10 - 14);
    let long = session(1, night, &[10], raw(5, &[50], night), raw(70, &[700], night));
    let mut short = session(2, night, &[11], raw(6, &[60], night), raw(71, &[710], night));
    short.meta = CaptureMetadata { gain: Some(200.0), ..meta("Ha", 60.0, "ASI2600MM") };
    let layout = layout(vec![("RedCat", vec![long, short])]);
    let found = sets(&layout);
    let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["Ha"], "{found:#?}");
    let lights: Vec<&str> = found[0]
        .1
        .iter()
        .filter(|(kind, _)| *kind == "lights")
        .map(|(_, folder)| folder.as_str())
        .collect();
    assert_eq!(
        lights,
        ["NIGHT_2026-10-14/Lights/Ha_GAIN_100_300s", "NIGHT_2026-10-14/Lights/Ha_GAIN_200_60s"],
        "{found:#?}"
    );
    let darks = found[0].1.iter().filter(|(kind, _)| *kind == "darks").count();
    assert_eq!(darks, 1, "the darks of one setting: {found:#?}");
}

/// The Ha and OIII lights of one night, at gain 100, each pinning `ha`
/// and `oiii` of dark raw set 7; SII at gain 0 mixes gain. An empty pin
/// is No darks.
fn readers(ha: &[u128], oiii: &[u128]) -> Layout {
    let night = date!(2026 - 10 - 12);
    let dark = |files: &[u128]| {
        if files.is_empty() {
            SettledPin::Declined
        } else {
            raw(7, files, night)
        }
    };
    let ha = session(1, night, &[10], raw(5, &[50], night), dark(ha));
    let mut oiii = session(2, night, &[11], raw(6, &[60], night), dark(oiii));
    oiii.meta = meta("OIII", 300.0, "ASI2600MM");
    let mut sii = session(3, night, &[12], raw(4, &[40], night), raw(8, &[80], night));
    sii.meta = CaptureMetadata { gain: Some(0.0), ..meta("SII", 300.0, "ASI2600MM") };
    layout(vec![("RedCat", vec![ha, oiii, sii])])
}

/// The installed View `layout` builds, with its darks in the layout
/// before the exposure part, `Darks/GAIN_<g>/`, when `before`.
fn installed_view(layout: &Layout, before: bool) -> ViewManifest {
    manifest_of(layout, build(layout, None), before)
}

/// `layout`'s build over `installed`.
fn build(layout: &Layout, installed: Option<&ViewManifest>) -> Plan {
    let names = BTreeMap::new();
    plan(&PlanInput {
        basis: &layout.basis,
        metadata: &layout.metadata,
        sources: &layout.sources,
        names: &names,
        chosen: &layout.chosen,
        installed,
    })
    .unwrap()
}

/// A dark folder name without its `_<exposure>s` part.
fn before_exposure(folder: &str) -> &str {
    match folder.rsplit_once('_') {
        Some((head, tail))
            if tail.len() > 1
                && tail.ends_with('s')
                && tail[..tail.len() - 1].chars().all(|c| c.is_ascii_digit() || c == '.') =>
        {
            head
        }
        _ => folder,
    }
}

/// The View `built` installs, its darks in the layout before the
/// exposure part when `before`.
fn manifest_of(layout: &Layout, built: Plan, before: bool) -> ViewManifest {
    let mut entries: BTreeMap<PathBuf, ManifestEntry> = BTreeMap::new();
    for entry in built.entries {
        let mut path = entry.path.clone();
        if before && entry.source.calibration_kind() == Some(InputKind::Dark) {
            let folder = path.parent().unwrap();
            let name = folder.file_name().unwrap().to_string_lossy().into_owned();
            path = folder.with_file_name(before_exposure(&name)).join(path.file_name().unwrap());
        }
        entries.entry(path.clone()).or_insert_with(|| ManifestEntry {
            seq: entry.seq,
            path: NativePath::from_path(&path),
            group_id: entry.group_id,
            night: entry.night,
            source: entry.source,
            placement: entry.placement,
            source_sha256: entry.sha256.unwrap_or_default(),
            source_fingerprint: entry.basis,
            written: None,
            header_patch: Vec::new(),
            patched_sha256: None,
        });
    }
    ViewManifest {
        project_id: id(4000),
        generation: 1,
        state: crate::ManifestState::Installed,
        operation_id: id(4001),
        desired_revision: 1,
        basis: layout.basis.clone(),
        entries: entries.into_values().collect(),
    }
}

/// Each Siril set's linked darks by asset, as the installer picks them
/// from `built`.
fn links_in(
    layout: &Layout,
    installed: Option<&ViewManifest>,
    built: &Plan,
) -> BTreeMap<String, (Vec<PathBuf>, Vec<u128>)> {
    let mut linked = BTreeMap::new();
    for set in siril_sets(&layout.basis, &layout.metadata, installed).unwrap() {
        let mut folders = Vec::new();
        let mut darks: Vec<u128> = Vec::new();
        for link in set.links.iter().filter(|link| link.kind == "darks") {
            folders.push(link.folder.clone());
            for entry in &built.entries {
                if super::super::siril::takes(link, &entry.path, &entry.source) {
                    darks.push(entry.source_id.as_u128());
                }
            }
        }
        darks.sort_unstable();
        linked.insert(set.name, (folders, darks));
    }
    linked
}

/// Each Siril set's linked darks by asset, as the installer picks them.
fn linked_darks(layout: &Layout, installed: Option<&ViewManifest>) -> BTreeMap<String, Vec<u128>> {
    let built = build(layout, installed);
    links_in(layout, installed, &built)
        .into_iter()
        .map(|(name, (_, darks))| (name, darks))
        .collect()
}

/// The darks of raw set 7 `layout`'s build holds in `folder`.
fn held_in(layout: &Layout, installed: Option<&ViewManifest>, folder: &str) -> Vec<u128> {
    let names = BTreeMap::new();
    let built = plan(&PlanInput {
        basis: &layout.basis,
        metadata: &layout.metadata,
        sources: &layout.sources,
        names: &names,
        chosen: &layout.chosen,
        installed,
    })
    .unwrap();
    let mut held: Vec<u128> = built
        .entries
        .iter()
        .filter(|entry| entry.path.parent() == Some(Path::new(folder)))
        .map(|entry| entry.source_id.as_u128())
        .collect();
    held.sort_unstable();
    held
}

/// Review of PR 2358 rounds 3 and 4, PREP-FR-19: for every way two lights
/// that read one installed dark folder change their pins, Siril links each
/// light exactly its current pin, and the installed folder is rebuilt only
/// when both pins are the same, else it stays as installed.
#[test]
fn each_light_links_exactly_its_own_dark_pin() {
    type Pins<'a> = (&'a [u128], &'a [u128]);
    const BEFORE: &str = "Darks/GAIN_100";
    const CURRENT: &str = "Darks/GAIN_100_300s";
    let (a, b) = (70, 71);
    let cases: [(&str, Option<Pins>, Pins, &str, &[u128]); 8] = [
        ("one reader shrinks", Some((&[a, b], &[])), (&[a], &[]), BEFORE, &[a]),
        ("both shrink together", Some((&[a, b], &[a, b])), (&[a], &[a]), BEFORE, &[a]),
        ("both shrink differently", Some((&[a, b], &[a, b])), (&[a], &[b]), BEFORE, &[a, b]),
        ("one changes, one keeps", Some((&[a, b], &[a, b])), (&[a, b], &[b]), BEFORE, &[a, b]),
        ("one grows, one moves", Some((&[a], &[a])), (&[a, b], &[b]), BEFORE, &[a]),
        ("a fresh View, two pins of one set", None, (&[a], &[b]), CURRENT, &[]),
        (
            "current layout, both shrink together",
            Some((&[a, b], &[a, b])),
            (&[b], &[b]),
            CURRENT,
            &[b],
        ),
        (
            "current layout, both shrink differently",
            Some((&[a, b], &[a, b])),
            (&[a], &[b]),
            CURRENT,
            &[a, b],
        ),
    ];
    for (case, before, (ha, oiii), folder, held) in cases {
        let installed = before.map(|(ha, oiii)| {
            installed_view(&readers(ha, oiii), !case.starts_with("current layout"))
        });
        let after = readers(ha, oiii);
        let linked = linked_darks(&after, installed.as_ref());
        let expected = BTreeMap::from([
            ("Ha".to_owned(), ha.to_vec()),
            ("OIII".to_owned(), oiii.to_vec()),
            ("SII".to_owned(), vec![80]),
        ]);
        assert_eq!(linked, expected, "{case}");
        assert_eq!(held_in(&after, installed.as_ref(), folder), held, "{case}");
    }
}

/// One reader the property draws: its gain, exposure and dark pins
/// before and after Apply. A pin is a raw set and a mask of its three
/// files; `None` is No darks.
#[derive(Clone, Debug)]
struct Drawn {
    low_gain: bool,
    exposure: Option<f64>,
    before: Option<(u128, u8)>,
    after: Option<(u128, u8)>,
}

const FILTERS: [&str; 4] = ["Ha", "OIII", "SII", "Hb"];

/// The assets a drawn pin names: raw set `s` holds `s0`..`s2`.
fn pin_files(pin: Option<(u128, u8)>) -> Vec<u128> {
    pin.map(|(set, mask)| {
        (0..3).filter(|bit| mask & (1 << bit) != 0).map(|bit| set * 10 + bit).collect()
    })
    .unwrap_or_default()
}

/// One group and night, a filter per reader, each pinning its `before`
/// or `after` darks.
fn drawn(readers: &[Drawn], after: bool) -> Layout {
    let night = date!(2026 - 10 - 12);
    let sessions = readers
        .iter()
        .zip(0_u128..)
        .map(|(reader, n)| {
            let pin = if after { reader.after } else { reader.before };
            let dark =
                pin.map_or(SettledPin::Declined, |(set, _)| raw(set, &pin_files(pin), night));
            let mut drawn = session(1 + n, night, &[10 + n], raw(20 + n, &[200 + n], night), dark);
            drawn.meta = CaptureMetadata {
                gain: Some(if reader.low_gain { 0.0 } else { 100.0 }),
                exposure_seconds: reader.exposure,
                ..meta(FILTERS[usize::try_from(n).unwrap()], 300.0, "ASI2600MM")
            };
            drawn
        })
        .collect();
    layout(vec![("RedCat", sessions)])
}

fn reader() -> impl proptest::strategy::Strategy<Value = Drawn> {
    use proptest::prelude::*;
    let pin = proptest::option::of((prop_oneof![Just(7_u128), Just(8_u128)], 1_u8..8));
    (any::<bool>(), proptest::option::of(prop_oneof![Just(300.0), Just(600.0)]), pin.clone(), pin)
        .prop_map(|(low_gain, exposure, before, after)| Drawn { low_gain, exposure, before, after })
}

/// Whether two pins, as assets, agree: the same files of each raw set
/// both use.
fn pins_agree(a: &[u128], b: &[u128]) -> bool {
    let of = |pin: &[u128], set: u128| -> Vec<u128> {
        pin.iter().copied().filter(|file| file / 10 == set).collect()
    };
    [7, 8].iter().all(|&set| {
        let (ours, theirs) = (of(a, set), of(b, set));
        ours.is_empty() || theirs.is_empty() || ours == theirs
    })
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

    /// Review of PR 2358 rounds 5 and 6, PREP-FR-17/19: for 1-4 readers
    /// with any pins, gains and exposures, fresh or over an installed View
    /// in either layout, every reader links exactly its own pin, all of
    /// which the View holds, and readers share a folder only when their
    /// pins agree. Applying again, twice, and again after the first
    /// reader changes its pin, moves no saved or linked dark. After that
    /// change, in either mode and with one dark of each set rescanned to
    /// new bytes, every pinned dark is checked against its current pin
    /// (round 7).
    #[test]
    fn every_reader_links_exactly_its_own_dark_pin(
        readers in proptest::collection::vec(reader(), 1..=4),
        installed in proptest::option::of(proptest::prelude::any::<bool>()),
        copies in proptest::prelude::any::<bool>(),
        rescan in 0_u128..3,
        change in proptest::option::of((
            proptest::prelude::prop_oneof![
                proptest::prelude::Just(7_u128),
                proptest::prelude::Just(8_u128)
            ],
            1_u8..8,
        )),
    ) {
        let installed = installed.map(|before| installed_view(&drawn(&readers, false), before));
        let after = drawn(&readers, true);
        let built = build(&after, installed.as_ref());
        let linked = links_in(&after, installed.as_ref(), &built);
        assert_exact_links(&readers, &linked)?;
        let built = assert_repeat_is_stable(&after, built, &linked)?;
        let built = assert_repeat_is_stable(&after, built, &linked)?;
        let mut changed = readers;
        changed[0].after = change;
        let mut later = drawn(&changed, true);
        if copies {
            later.basis.mode = ViewMode::Copies;
        }
        for set in [7, 8] {
            rescanned(&mut later, set * 10 + rescan);
        }
        let applied = manifest_of(&after, built, false);
        let built = build(&later, Some(&applied));
        assert_current_pins(&later, &built)?;
        let linked = links_in(&later, Some(&applied), &built);
        assert_exact_links(&changed, &linked)?;
        assert_repeat_is_stable(&later, built, &linked)?;
    }
}

type Linked = BTreeMap<String, (Vec<PathBuf>, Vec<u128>)>;

/// Every reader links exactly its pin, and readers sharing a folder
/// agree.
fn assert_exact_links(
    readers: &[Drawn],
    linked: &Linked,
) -> Result<(), proptest::test_runner::TestCaseError> {
    let mut sharing: BTreeMap<PathBuf, Vec<Vec<u128>>> = BTreeMap::new();
    for (reader, filter) in readers.iter().zip(FILTERS) {
        let expected = pin_files(reader.after);
        let (folders, darks) = linked[filter].clone();
        proptest::prop_assert_eq!(&darks, &expected, "{} links", filter);
        for folder in folders {
            sharing.entry(folder).or_default().push(expected.clone());
        }
    }
    for (folder, pins) in &sharing {
        for a in pins {
            for b in pins {
                proptest::prop_assert!(pins_agree(a, b), "{:?} shared by {:?}", folder, pins);
            }
        }
    }
    Ok(())
}

/// Installs `built`, applies `layout` again, and checks that every
/// saved dark keeps its path and every set keeps its links; returns the
/// repeat's build.
fn assert_repeat_is_stable(
    layout: &Layout,
    built: Plan,
    linked: &Linked,
) -> Result<Plan, proptest::test_runner::TestCaseError> {
    let saved = dark_entries(&built);
    let view = manifest_of(layout, built, false);
    let rebuilt = build(layout, Some(&view));
    proptest::prop_assert_eq!(dark_entries(&rebuilt), saved, "a repeat Apply moves a saved dark");
    proptest::prop_assert_eq!(
        &links_in(layout, Some(&view), &rebuilt),
        linked,
        "a repeat Apply moves a linked dark"
    );
    Ok(rebuilt)
}

/// Each dark `built` places, by path and asset.
fn dark_entries(built: &Plan) -> BTreeSet<(PathBuf, u128)> {
    built
        .entries
        .iter()
        .filter(|entry| entry.source.calibration_kind() == Some(InputKind::Dark))
        .map(|entry| (entry.path.clone(), entry.source_id.as_u128()))
        .collect()
}

/// Review of PR 2358 round 7, PREP-FR-19: Ha keeps both darks of its
/// installed folder after a rescan read new bytes of one, under the same
/// asset. The folder stays, and a Copies Apply checks that dark against
/// its current pin, not the digest the last Apply recorded.
#[test]
fn a_kept_dark_is_checked_against_its_current_pin_after_a_rescan() {
    let (a, b) = (70, 71);
    let mut before = readers(&[a, b], &[]);
    before.basis.mode = ViewMode::Copies;
    let installed = installed_view(&before, false);
    let mut after = readers(&[a, b], &[]);
    after.basis.mode = ViewMode::Copies;
    rescanned(&mut after, b);
    let built = build(&after, Some(&installed));
    assert_eq!(held_in(&after, Some(&installed), "Darks/GAIN_100_300s"), [a, b]);
    assert!(built.entries.iter().any(|entry| entry.source_id == id(b)));
    assert_current_pins(&after, &built).unwrap();
}

/// Rescan `asset` with new bytes: every pin of it takes a new basis and
/// digest, and its id stays.
fn rescanned(layout: &mut Layout, asset: u128) {
    for session in layout.basis.groups.iter_mut().flat_map(|group| &mut group.sessions) {
        let calibration = &mut session.calibration;
        for pin in [&mut calibration.dark, &mut calibration.flat, &mut calibration.bias] {
            let SettledPin::Pinned { target } = pin else { continue };
            let ours = target.files.iter_mut().filter(|file| file.asset_id == Some(id(asset)));
            for file in ours {
                file.fingerprint.modified_ns = 2;
                file.sha256 = "b".repeat(64);
            }
        }
    }
}

/// Every dark `built` places that a reader pins carries that pin's basis
/// and digest.
fn assert_current_pins(
    layout: &Layout,
    built: &Plan,
) -> Result<(), proptest::test_runner::TestCaseError> {
    let mut pinned = BTreeMap::new();
    for session in layout.basis.groups.iter().flat_map(|group| &group.sessions) {
        for file in session.calibration.dark.target().into_iter().flat_map(|pin| &pin.files) {
            pinned.insert(file.asset_id, (&file.fingerprint, &file.sha256));
        }
    }
    for entry in &built.entries {
        if entry.source.calibration_kind() != Some(InputKind::Dark) {
            continue;
        }
        if let Some((basis, sha256)) = pinned.get(&Some(entry.source_id)) {
            proptest::prop_assert_eq!(&entry.basis, *basis, "{:?}", entry.path);
            proptest::prop_assert_eq!(entry.sha256.as_ref(), Some(*sha256), "{:?}", entry.path);
        }
    }
    Ok(())
}

/// Review of PR 2358 round 6, PREP-FR-19: Ha and OIII share both darks
/// of `Darks/GAIN_100/`, then pin one each. The Apply that splits them
/// keeps the folder as installed; applying again unchanged keeps it
/// too, so both saved paths still resolve to their files.
#[test]
fn a_repeat_apply_keeps_the_folder_two_split_pins_left() {
    const BEFORE: &str = "Darks/GAIN_100";
    let (a, b) = (70, 71);
    let installed = installed_view(&readers(&[a, b], &[a, b]), true);
    let after = readers(&[a], &[b]);
    let split = build(&after, Some(&installed));
    assert_eq!(held_in(&after, Some(&installed), BEFORE), [a, b]);
    let applied = manifest_of(&after, split.clone(), false);
    assert_eq!(held_in(&after, Some(&applied), BEFORE), [a, b], "second Apply");
    assert_eq!(dark_entries(&build(&after, Some(&applied))), dark_entries(&split));
    let expected = BTreeMap::from([
        ("Ha".to_owned(), vec![a]),
        ("OIII".to_owned(), vec![b]),
        ("SII".to_owned(), vec![80]),
    ]);
    assert_eq!(linked_darks(&after, Some(&applied)), expected);
}

/// Review of PR 2358 round 5, one gain and offset: every light keeps
/// `Darks/`'s name, so the first pass must count every reader.
#[test]
fn one_gain_links_each_filter_exactly_its_pin() {
    let all = |pin: u8| Drawn {
        low_gain: false,
        exposure: Some(300.0),
        before: Some((7, 3)),
        after: Some((7, pin)),
    };
    let readers = [all(3), all(2), all(2)];
    let installed = installed_view(&drawn(&readers, false), false);
    let linked = linked_darks(&drawn(&readers, true), Some(&installed));
    let expected = BTreeMap::from([
        ("Ha".to_owned(), vec![70, 71]),
        ("OIII".to_owned(), vec![71]),
        ("SII".to_owned(), vec![71]),
    ]);
    assert_eq!(linked, expected);
}

/// Review of PR 2358 round 5: on a fresh View, a filter with no exposure
/// takes `Darks/GAIN_100/`, the folder before the exposure part of the
/// 300 s filter; reading the installed View back keeps each pin.
#[test]
fn a_filter_without_exposure_leaves_the_others_their_darks() {
    let reader =
        |low_gain, exposure, set| Drawn { low_gain, exposure, before: None, after: Some((set, 1)) };
    let readers =
        [reader(false, Some(300.0), 7), reader(false, None, 8), reader(true, Some(300.0), 9)];
    let after = drawn(&readers, true);
    let built = build(&after, None);
    let expected = BTreeMap::from([
        ("Ha".to_owned(), vec![70]),
        ("OIII".to_owned(), vec![80]),
        ("SII".to_owned(), vec![90]),
    ]);
    let darks = |installed| {
        links_in(&after, installed, &built)
            .into_iter()
            .map(|(name, (_, darks))| (name, darks))
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(darks(None), expected);
    let applied = manifest_of(&after, built.clone(), false);
    assert_eq!(darks(Some(&applied)), expected);
}
