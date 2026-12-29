// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//! The Targets list over the library facade (spec 072 PLAN-TGT-FR-01..05/07..10,
//! PLAN-TGT-AC-01..10/15/16, PV-PLAN-SC-04/05): My targets with Project badges,
//! Browse catalogues, unified search with its sources and "SIMBAD not searched",
//! tonight's planning columns against the Plan area windows, zero-Img-time
//! reasons, unknown values sorting last, no-site rows, and saved presets.

#[path = "support/scan.rs"]
mod scan_support;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;

use persistence_library::SessionQuery;
use platevault_core::calendar::render_ics;
use platevault_core::library::Library;
use platevault_core::planning_project::ProjectPlanningQuery;
use platevault_core::targets::{
    user_target, ObjectType, SimbadConfig, TargetQuery, UserTargetInput, ICRS_FRAME,
};

use platevault_core::tonight::TonightQuery;
use platevault_core::*;
use time::macros::{date, datetime};
use time::Date;
use uuid::Uuid;
#[path = "support/mod.rs"]
mod support;

const BACKYARD: (f64, f64) = (52.09, 5.12);
const TROMSO: (f64, f64) = (69.65, 18.96);

async fn open(database: &Path) -> Arc<Library> {
    Library::open(database, None).await.unwrap()
}

async fn site(library: &Library, name: &str, (lat, lon): (f64, f64), zone: &str) -> Uuid {
    let input = SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: name.into(),
        latitude_deg: lat,
        longitude_deg: lon,
        elevation_m: None,
        time_zone: zone.into(),
        obstruction_floor_deg: None,
    };
    library.save_site(None, None, &input).await.unwrap().site.id
}

fn criteria(moon: MoonCriterion) -> PlanCriteria {
    PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon,
        min_duration_minutes: 30,
    }
}

/// Store `criteria`'s scalar fields as the library criteria, the default every
/// Targets list read plans under. The library stores no flat Moon rule (its
/// band curves grade the Moon), so the flat rule is not stored.
async fn store_criteria(library: &Library, criteria: PlanCriteria) {
    let catalog = library.catalog();
    let current = catalog.library_plan_criteria().await.unwrap();
    let values = PlanCriteriaValues { moon: current.criteria.moon, ..values_of(&criteria) };
    catalog.save_library_plan_criteria(current.revision, &values).await.unwrap();
}

/// A flat criteria's scalar fields as library values, with the seed's curves.
fn values_of(criteria: &PlanCriteria) -> PlanCriteriaValues {
    PlanCriteriaValues {
        min_altitude_deg: criteria.min_altitude_deg,
        darkness: criteria.darkness,
        moon: PlanCriteriaValues::SEED.moon,
        min_duration_minutes: criteria.min_duration_minutes,
    }
}

/// The library criteria's Moon curves, which grade every band (D-W175).
async fn library_moon(library: &Library) -> MoonAvoidance {
    library.catalog().library_plan_criteria().await.unwrap().criteria.moon
}

/// Save `moon` as the library criteria's Moon curves, with every band's curve
/// override on: the physical model grades a band without one.
async fn save_moon(library: &Library, moon: &MoonAvoidance) {
    let catalog = library.catalog();
    let mut saved = catalog.library_plan_criteria().await.unwrap();
    saved.criteria.moon = *moon;
    catalog.save_library_plan_criteria(saved.revision, &saved.criteria).await.unwrap();
    curve_all(library).await;
}

/// Turn every band's curve override on in the library's Moon settings.
async fn curve_all(library: &Library) {
    let catalog = library.catalog();
    let mut settings = catalog.library_moon_settings().await.unwrap();
    settings.settings.curve_override = Band::ALL.into_iter().collect();
    catalog.save_library_moon_settings(settings.revision, &settings.settings).await.unwrap();
}

fn query(show: TargetsShow, site: Option<Uuid>, night: Date) -> TargetsQuery {
    TargetsQuery {
        show,
        catalogues: Vec::new(),
        preset: None,
        site_id: site,
        night: Some(night),
        sort: None,
        offset: 0,
        limit: None,
        rigs: RigSelection::None,
        ..TargetsQuery::default()
    }
}

async fn seed(library: &Library, text: &str) -> TargetCandidate {
    let query = TargetQuery { text: Some(text.into()), cone: None, limit: 1 };
    library.search_targets(&query).await.unwrap().remove(0).candidate
}

/// A saved user Target in My targets.
async fn mine(library: &Library, designation: &str, at: Option<(f64, f64)>) -> TargetRecord {
    let candidate = user_target(&UserTargetInput {
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::Galaxy,
        coordinates: at.map(|(ra_deg, dec_deg)| SkyCoordinates {
            ra_deg,
            dec_deg,
            frame: ICRS_FRAME.into(),
        }),
    })
    .unwrap();
    library.catalog().save_target(&candidate, None).await.unwrap();
    library.catalog().set_favourite(candidate.id, true).await.unwrap();
    library.catalog().target(candidate.id).await.unwrap()
}

fn designations(page: &TargetsPage) -> Vec<&str> {
    page.rows.iter().map(|row| row.target.designation.as_str()).collect()
}

fn row(page: &TargetsPage, id: Uuid) -> &TargetRow {
    page.rows.iter().find(|row| row.target.id == id).unwrap()
}

/// A saved mono rig, so a Project can be created.
async fn rig(library: &Library) -> Uuid {
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "Esprit 100 + ASI2600MM".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("Esprit 100".into()),
        focal_length_mm: Some(550.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: Some(ColorKind::Mono),
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    library.catalog().save_equipment(&rig, None).await.unwrap().id
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------
/// Serve one canned SIMBAD TAP answer: the alias query gets `ident`, any other `basic`.
fn serve_tap(basic: &'static str, ident: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/simbad/sim-tap/sync", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => request.extend_from_slice(&buffer[..read]),
                }
            }
            let body = if String::from_utf8_lossy(&request).contains("FROM+ident") {
                ident
            } else {
                basic
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/tab-separated-values\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    endpoint
}

// ---------------------------------------------------------------------------
// Planning columns
// ---------------------------------------------------------------------------
async fn plan_area(
    library: &Library,
    target: Uuid,
    site: Uuid,
    night: Date,
    criteria: PlanCriteria,
) -> WindowSet {
    let query = one_night(target, site, night);
    fixed_windows(library, &query, &criteria).await
}

/// `query`'s windows under one flat Moon criterion every night: the
/// fixed-criterion calculator, which no command exposes.
async fn fixed_windows(
    library: &Library,
    query: &WindowQuery,
    criteria: &PlanCriteria,
) -> WindowSet {
    let target = library.catalog().target(query.target_id).await.unwrap();
    let site = library.catalog().site(query.site_id).await.unwrap();
    planning::compute_windows_fixed(&target, &site, query, criteria).unwrap()
}

/// Andromeda at Backyard, seen only while the Moon is up on the nights
/// [`MOON_UP_NIGHTS`] probes, with a 0 degree Ha curve and Home's criteria
/// storing Moon below the horizon. Returns the library, the site, the Target
/// and the stored criteria.
async fn moon_up_andromeda(database: &Path) -> (Arc<Library>, Uuid, Uuid, PlanCriteria) {
    let library = open(database).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let stored = criteria(MoonCriterion::BelowHorizon);
    store_criteria(&library, stored).await;
    let mut moon = library_moon(&library).await;
    moon.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 0.0, width_days: 7.0 });
    save_moon(&library, &moon).await;
    (library, backyard, andromeda, stored)
}

const MOON_UP_NIGHTS: [Date; 3] =
    [date!(2026 - 10 - 24), date!(2026 - 10 - 25), date!(2026 - 10 - 26)];

fn one_night(target: Uuid, site: Uuid, night: Date) -> WindowQuery {
    WindowQuery {
        target_id: target,
        site_id: site,
        first_night: night,
        nights: 1,
        criteria: None,
        project_id: None,
        moon_curves: None,
    }
}

#[path = "targets_list/part_01.rs"]
mod part_01;

#[path = "targets_list/part_02.rs"]
mod part_02;
