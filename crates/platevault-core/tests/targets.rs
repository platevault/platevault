//! Offline target catalog, provider adapter and association evidence, exercised
//! against the real bundled seed and a loopback SIMBAD TAP endpoint.

// Included whole: import.rs, not this test, calls `separation_from_deg`, and
// the crate-visible items are private to this test crate.
#[path = "../src/targets.rs"]
#[allow(dead_code, clippy::redundant_pub_crate)]
mod targets;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

use platevault_core::{
    AngularSize, AssociationState, CaptureMetadata, Catalogue, CatalogueMembership, EvidenceItem,
    LibraryError, Provenance, SkyCoordinates, TargetAlias, TargetCandidate, TargetCone,
};
use simbad_resolver::identity::{namespace, target_id_from_designation};
use simbad_resolver::{RANK_EXACT, RANK_PREFIX};
use targets::{
    assess_target, normalize_alias, user_target, ObjectType, OfflineTargetResolver, SimbadConfig,
    SimbadTargetResolver, TargetIndex, TargetQuery, UserTargetInput, ASSOCIATION_RULE, ICRS_FRAME,
    TARGET_ID_NAMESPACE,
};

const SEED_JSON: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/seed/seed.json"));
const M31_RA: f64 = 10.684_708;
const M31_DEC: f64 = 41.268_75;

static INDEX: LazyLock<TargetIndex> =
    LazyLock::new(|| TargetIndex::bundled().expect("bundled seed loads"));

fn index() -> &'static TargetIndex {
    &INDEX
}

fn text(query: &str, limit: usize) -> TargetQuery {
    TargetQuery { text: Some(query.to_owned()), cone: None, limit }
}

fn cone(ra_deg: f64, dec_deg: f64, radius_deg: f64) -> TargetCone {
    TargetCone { ra_deg, dec_deg, radius_deg }
}

fn seed(query: &str) -> TargetCandidate {
    index().search(&text(query, 1), &[]).unwrap().remove(0).candidate
}

fn invalid(result: Result<impl std::fmt::Debug, LibraryError>) -> bool {
    result.is_err_and(|error| error.code() == platevault_core::LibraryErrorCode::InvalidInput)
}

fn separation(a: (f64, f64), b: (f64, f64)) -> f64 {
    let eq = |(ra, dec): (f64, f64)| {
        skymath::Equatorial::j2000(
            skymath::Angle::from_degrees(ra),
            skymath::Angle::from_degrees(dec),
        )
        .unwrap()
    };
    skymath::separation(eq(a), eq(b)).degrees()
}

#[test]
fn bundled_seed_reports_the_pinned_dataset_and_its_real_counts() {
    let provenance = index().provenance();
    assert_eq!(
        provenance.sha256,
        "4dfb7d44437ef076a146892304bba5237b752e610d2bcf26acd9924570c9c198"
    );
    assert_eq!(provenance.dataset, "bundled-seed/v2/sha256:4dfb7d44437ef076");
    assert_eq!(provenance.version, 2);
    assert_eq!(provenance.generated_at, "2026-10-07T15:27:42.918477Z");
    assert!(provenance.source.starts_with("SIMBAD TAP (CDS"), "{}", provenance.source);
    assert_eq!((provenance.target_count, provenance.alias_count), (16_514, 21_107));

    let reloaded = TargetIndex::bundled().unwrap();
    let ngc7000 = seed("NGC 7000");
    assert_eq!(ngc7000.id, target_id_from_designation(&namespace(TARGET_ID_NAMESPACE), "NGC 7000"));
    assert_eq!(reloaded.candidate(ngc7000.id), Some(ngc7000));
}

#[test]
fn known_designations_and_aliases_resolve_offline_with_seed_provenance() {
    let dataset = Provenance::Seed { dataset: index().provenance().dataset.clone() };
    for (query, designation, alias) in [
        ("NGC7000", "NGC 7000", "NGC 7000"),
        ("north america nebula", "NGC 7000", "North America Nebula"),
        ("LBN 373", "NGC 7000", "LBN 373"),
        ("M31", "M 31", "M 31"),
        ("ngc-224", "M 31", "NGC 224"),
        ("Andromeda Galaxy", "M 31", "Andromeda Galaxy"),
    ] {
        let hits = index().search(&text(query, 5), &[]).unwrap();
        let top = &hits[0];
        assert_eq!(top.candidate.designation, designation, "{query}");
        assert_eq!(
            (top.rank, top.matched_alias.as_deref()),
            (Some(RANK_EXACT), Some(alias)),
            "{query}"
        );
        assert_eq!(top.candidate.provenance, dataset, "{query}");
        assert!(top.candidate.aliases.iter().all(|a| a.provenance == dataset), "{query}");
        assert_eq!(top.separation_deg, None);
    }

    let ngc7000 = seed("ngc 7000");
    assert_eq!(ngc7000.provider_id.as_deref(), Some("59950"));
    assert_eq!(ngc7000.object_type, "open_cluster");
    let coordinates = ngc7000.coordinates.unwrap();
    assert_eq!(coordinates.frame, ICRS_FRAME);
    assert!(
        (coordinates.ra_deg - 314.695_833).abs() < 1e-6
            && (coordinates.dec_deg - 44.33).abs() < 1e-9
    );

    let prefix = index().search(&text("north amer", 3), &[]).unwrap();
    assert_eq!(prefix[0].candidate.designation, "NGC 7000");
    assert_eq!(
        (prefix[0].rank, prefix[0].matched_alias.as_deref()),
        (Some(RANK_PREFIX), Some("North America"))
    );
}

fn designations(query: &str, limit: usize) -> Vec<String> {
    index()
        .search(&text(query, limit), &[])
        .unwrap()
        .into_iter()
        .map(|hit| hit.candidate.designation)
        .collect()
}

#[test]
fn famous_objects_rank_first_for_short_and_common_name_queries() {
    // F-22: text-only ranking buried famous targets under faint NGCs.
    assert_eq!(designations("crab", 5)[0], "M 1");
    let m3 = index().search(&text("m 3", 30), &[]).unwrap();
    assert_eq!(m3[0].candidate.designation, "M 3");
    let messier = |hit: &targets::TargetSearchHit| {
        hit.candidate.catalogues.iter().any(|c| c.catalogue == Catalogue::Messier)
    };
    let leading = m3.iter().take_while(|hit| messier(hit)).count();
    assert!(
        leading >= 5 && m3[leading..].iter().all(|hit| !messier(hit)),
        "Messier objects must precede every other catalogue"
    );
}

#[test]
fn within_a_catalogue_larger_objects_rank_first() {
    let hits = index().search(&text("ngc 1", 400), &[]).unwrap();
    let sizes: Vec<f64> = hits
        .iter()
        .filter(|hit| hit.rank == Some(RANK_PREFIX) && hit.candidate.common_name.is_none())
        .filter(|hit| {
            let has = |wanted| hit.candidate.catalogues.iter().any(|c| c.catalogue == wanted);
            has(Catalogue::Ngc) && !has(Catalogue::Messier) && !has(Catalogue::Caldwell)
        })
        .map(|hit| hit.candidate.angular_size.map_or(0.0, |s| s.major_arcmin))
        .collect();
    assert!(sizes.len() > 10);
    assert!(sizes.windows(2).all(|w| w[0] >= w[1]), "not size-ordered: {sizes:?}");
}

#[test]
fn stars_and_double_stars_are_hidden_unless_named_exactly() {
    let hidden = |hit: &targets::TargetSearchHit| {
        matches!(hit.candidate.object_type.as_str(), "double_star")
    };
    for query in ["hd", "hd 1", "ngc 2", "a", "ads"] {
        let hits = index().search(&text(query, 50), &[]).unwrap();
        assert!(
            hits.iter().filter(|hit| hit.rank != Some(RANK_EXACT)).all(|hit| !hidden(hit)),
            "{query}"
        );
    }
    // An exact designation still finds a hidden type.
    let seed_json: serde_json::Value = serde_json::from_slice(SEED_JSON).unwrap();
    let double = seed_json["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["object_type"] == "double_star")
        .expect("seed has double stars")["primary_designation"]
        .as_str()
        .unwrap()
        .to_owned();
    let hits = index().search(&text(&double, 5), &[]).unwrap();
    assert_eq!(hits[0].candidate.designation, double);
}

#[test]
fn imaging_targets_typed_other_stay_searchable_by_name() {
    // Flaming Star (IC 405), Crescent (HD 192163) and Cen A are seed type `other`.
    for (query, designation) in
        [("flaming", "IC 405"), ("crescent", "HD 192163"), ("cen a", "NAME Centaurus A")]
    {
        let found = designations(query, 10);
        assert!(found.iter().any(|d| d == designation), "{query}: {found:?}");
    }
}

#[test]
fn typed_cone_returns_exactly_the_seed_objects_inside_it_nearest_first() {
    let center = cone(M31_RA, M31_DEC, 1.0);
    let query = TargetQuery { text: None, cone: Some(center), limit: 1_000 };
    let hits = index().search(&query, &[]).unwrap();

    let seed: serde_json::Value = serde_json::from_slice(SEED_JSON).unwrap();
    let inside: Vec<&str> = seed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| {
            let position = (e["ra_deg"].as_f64().unwrap(), e["dec_deg"].as_f64().unwrap());
            separation((M31_RA, M31_DEC), position) <= 1.0
        })
        .map(|e| e["primary_designation"].as_str().unwrap())
        .collect();
    let mut found: Vec<&str> = hits.iter().map(|h| h.candidate.designation.as_str()).collect();
    assert_eq!(found[0], "M 31");
    assert!(found.contains(&"M 32") && found.contains(&"M 110"), "{found:?}");
    found.sort_unstable();
    let mut expected = inside.clone();
    expected.sort_unstable();
    assert_eq!(found, expected);

    for hit in &hits {
        let c = hit.candidate.coordinates.as_ref().unwrap();
        let independent = separation((M31_RA, M31_DEC), (c.ra_deg, c.dec_deg));
        assert!(
            (hit.separation_deg.unwrap() - independent).abs() < 1e-9,
            "{}",
            hit.candidate.designation
        );
        assert_eq!(hit.rank, None);
    }
    assert!(hits.windows(2).all(|w| w[0].separation_deg <= w[1].separation_deg));

    let far = TargetQuery { text: Some("NGC 7000".into()), cone: Some(center), limit: 5 };
    assert_eq!(index().search(&far, &[]).unwrap(), [] as [targets::TargetSearchHit; 0]);
    let near = TargetQuery {
        text: Some("NGC 7000".into()),
        cone: Some(cone(314.7, 44.33, 0.5)),
        limit: 5,
    };
    let near = index().search(&near, &[]).unwrap();
    assert_eq!(near.len(), 1);
    assert_eq!(
        (near[0].rank, near[0].candidate.designation.as_str()),
        (Some(RANK_EXACT), "NGC 7000")
    );
    assert!(near[0].separation_deg.unwrap() < 0.01);

    for bad in [
        cone(M31_RA, 95.0, 1.0),
        cone(360.0, 0.0, 1.0),
        cone(M31_RA, M31_DEC, -1.0),
        cone(f64::NAN, 0.0, 1.0),
    ] {
        assert!(invalid(
            index().search(&TargetQuery { text: None, cone: Some(bad), limit: 5 }, &[])
        ));
    }
}

#[test]
fn queries_without_searchable_input_are_refused() {
    assert!(invalid(index().search(&text("M31", 0), &[])));
    assert!(invalid(index().search(&text("  ", 5), &[])));
    assert!(invalid(index().search(&text("!!!", 5), &[])));
    assert!(invalid(index().search(&TargetQuery { text: None, cone: None, limit: 5 }, &[])));
    assert_eq!(normalize_alias("NGC-7000"), "ngc 7000");
    assert_eq!(text("NGC-7000", 1).alias_key().as_deref(), Some("ngc 7000"));
    assert_eq!(text("--", 1).alias_key(), None);
}

#[test]
fn explicit_user_targets_stay_distinct_from_seed_records() {
    let input = UserTargetInput {
        designation: " M 31 ".into(),
        aliases: vec!["My Andromeda".into(), "m31".into()],
        common_name: None,
        object_type: ObjectType::Galaxy,
        coordinates: Some(SkyCoordinates { ra_deg: 10.7, dec_deg: 41.3, frame: ICRS_FRAME.into() }),
    };
    let user = user_target(&input).unwrap();
    assert_eq!(
        (user.designation.as_str(), &user.provenance, user.provider_id.as_deref()),
        ("M 31", &Provenance::User, None)
    );
    let keys: Vec<(&str, &str)> =
        user.aliases.iter().map(|a| (a.normalized.as_str(), a.kind.as_str())).collect();
    assert_eq!(keys, [("m 31", "designation"), ("my andromeda", "user")]);
    assert!(user.aliases.iter().all(|a| a.provenance == Provenance::User));

    let seed_m31 = seed("M 31");
    assert_ne!(user.id, seed_m31.id);
    let hits = index().search(&text("m 31", 10), std::slice::from_ref(&user)).unwrap();
    let exact: Vec<&Provenance> = hits
        .iter()
        .filter(|h| h.rank == Some(RANK_EXACT))
        .map(|h| &h.candidate.provenance)
        .collect();
    assert_eq!(exact.len(), 2);
    assert!(exact.contains(&&Provenance::User) && exact.contains(&&seed_m31.provenance));
    let own = index().search(&text("my andromeda", 5), std::slice::from_ref(&user)).unwrap();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].candidate, user);

    let unknown_position =
        user_target(&UserTargetInput { coordinates: None, ..input.clone() }).unwrap();
    assert_eq!(unknown_position.coordinates, None);
    let in_cone = TargetQuery { text: None, cone: Some(cone(M31_RA, M31_DEC, 0.5)), limit: 50 };
    let cone_hits = index().search(&in_cone, std::slice::from_ref(&unknown_position)).unwrap();
    assert!(cone_hits.iter().all(|h| h.candidate.id != unknown_position.id));

    for bad in [
        UserTargetInput { designation: "  ".into(), ..input.clone() },
        UserTargetInput { aliases: vec!["!!".into()], ..input.clone() },
        UserTargetInput {
            coordinates: Some(SkyCoordinates { ra_deg: 10.7, dec_deg: 41.3, frame: "fk4".into() }),
            ..input.clone()
        },
        UserTargetInput {
            coordinates: Some(SkyCoordinates {
                ra_deg: 10.7,
                dec_deg: 95.0,
                frame: ICRS_FRAME.into(),
            }),
            ..input
        },
    ] {
        assert!(invalid(user_target(&bad)));
    }
}

// ── Loopback SIMBAD TAP ──────────────────────────────────────────────────────

const M31_BASIC: &str =
    "oid\tmain_id\tra\tdec\totype_txt\tV\tgaldim_majaxis\tgaldim_minaxis\tgaldim_angle\n\
    1575544\t\"M  31\"\t10.6847083\t41.26875\t\"G\"\t3.44\t\t\t\n";
const M31_IDENT: &str = "id\n\"M   31\"\n\"NGC   224\"\n\"NAME Andromeda Galaxy\"\n";
const EMPTY_BASIC: &str =
    "oid\tmain_id\tra\tdec\totype_txt\tV\tgaldim_majaxis\tgaldim_minaxis\tgaldim_angle\n";
const AMBIGUOUS_BASIC: &str =
    "oid\tmain_id\tra\tdec\totype_txt\tV\tgaldim_majaxis\tgaldim_minaxis\tgaldim_angle\n\
    1575544\t\"M  31\"\t10.6847083\t41.26875\t\"G\"\t3.44\t\t\t\n\
    999999\t\"Some Other\"\t11.0\t42.0\t\"G\"\t\t\t\t\n";

struct Tap {
    endpoint: String,
    requests: Arc<AtomicUsize>,
}

/// Minimal HTTP/1.1 TAP endpoint: the alias query gets `ident`, anything else `basic`.
fn serve(basic: &'static str, ident: &'static str) -> Tap {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/simbad/sim-tap/sync", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buffer[..n]),
                }
            }
            counter.fetch_add(1, Ordering::SeqCst);
            let head = String::from_utf8_lossy(&request);
            let body = if head.contains("FROM+ident") { ident } else { basic };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/tab-separated-values\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Tap { endpoint, requests }
}

fn simbad(endpoint: &str) -> SimbadTargetResolver {
    SimbadTargetResolver::simbad(&SimbadConfig::from_settings(endpoint, 5)).unwrap()
}

fn kind(error: &LibraryError) -> String {
    error.code().as_str().into()
}

#[tokio::test]
async fn provider_candidate_keeps_simbad_provenance_and_shares_the_seed_identity() {
    let tap = serve(M31_BASIC, M31_IDENT);
    let resolver = simbad(&tap.endpoint);
    let candidate = resolver.resolve("M31").await.unwrap();
    assert_eq!(tap.requests.load(Ordering::SeqCst), 2, "basic row plus alias round-trip");

    let provider = Provenance::Provider { name: "simbad".into(), id: Some("1575544".into()) };
    assert_eq!((candidate.designation.as_str(), &candidate.provenance), ("M 31", &provider));
    assert_eq!(candidate.provider_id.as_deref(), Some("1575544"));
    assert_eq!(candidate.object_type, "galaxy");
    assert_eq!(
        candidate.coordinates,
        Some(SkyCoordinates { ra_deg: 10.684_708_3, dec_deg: 41.268_75, frame: ICRS_FRAME.into() })
    );
    let mut aliases: Vec<(&str, &str)> =
        candidate.aliases.iter().map(|a| (a.normalized.as_str(), a.kind.as_str())).collect();
    aliases.sort_unstable();
    assert_eq!(
        aliases,
        [("andromeda galaxy", "common_name"), ("m 31", "designation"), ("ngc 224", "designation")]
    );
    assert!(candidate.aliases.iter().all(|a: &TargetAlias| a.provenance == provider));

    let seed_m31 = seed("M31");
    assert_eq!(candidate.id, seed_m31.id);
    let hits = index().search(&text("ngc 224", 10), std::slice::from_ref(&candidate)).unwrap();
    let exact: Vec<&Provenance> = hits
        .iter()
        .filter(|h| h.rank == Some(RANK_EXACT))
        .map(|h| &h.candidate.provenance)
        .collect();
    assert_eq!(
        exact,
        [&provider],
        "a saved provider record shadows the seed record it shares an id with"
    );

    assert_eq!(resolver.resolve("M 31").await.unwrap(), candidate);
    assert_eq!(tap.requests.load(Ordering::SeqCst), 2, "facade answers a repeat from its cache");
}

#[tokio::test]
async fn missing_or_failing_providers_fail_explicitly_while_local_search_works() {
    let offline = OfflineTargetResolver::offline().unwrap().resolve("M31").await.unwrap_err();
    assert_eq!(kind(&offline), "provider_unavailable");

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let refused = simbad(&format!("http://127.0.0.1:{port}/simbad/sim-tap/sync"))
        .resolve("M31")
        .await
        .unwrap_err();
    assert_eq!(kind(&refused), "provider_unavailable");

    let unknown = serve(EMPTY_BASIC, EMPTY_BASIC);
    let missing = simbad(&unknown.endpoint).resolve("Not An Object").await.unwrap_err();
    assert_eq!(kind(&missing), "not_found");
    let ambiguous = serve(AMBIGUOUS_BASIC, M31_IDENT);
    let several = simbad(&ambiguous.endpoint).resolve("M31").await.unwrap_err();
    assert_eq!(kind(&several), "invalid_input");
    assert!(invalid(simbad(&unknown.endpoint).resolve(" -- ").await));
    assert!(matches!(
        SimbadTargetResolver::simbad(&SimbadConfig::from_settings("not a url", 1)),
        Err(LibraryError::ProviderUnavailable(_))
    ));

    assert_eq!(seed("M31").designation, "M 31");
}

// ── Association evidence ─────────────────────────────────────────────────────

/// A light frame through a 400 mm / 3.76 µm / 6248×4176 train (inscribed radius ≈ 1.12°).
fn light(object: Option<&str>, wcs: Option<(f64, f64)>) -> CaptureMetadata {
    CaptureMetadata {
        image_type: Some("LIGHT".into()),
        object: object.map(str::to_owned),
        wcs_ra_deg: wcs.map(|p| p.0),
        wcs_dec_deg: wcs.map(|p| p.1),
        focal_length_mm: Some(400.0),
        pixel_size_um: Some(3.76),
        width: Some(6248),
        height: Some(4176),
        ..CaptureMetadata::default()
    }
}

fn header_pointed(object: Option<&str>, ra_deg: f64, dec_deg: f64) -> CaptureMetadata {
    CaptureMetadata { ra_deg: Some(ra_deg), dec_deg: Some(dec_deg), ..light(object, None) }
}

fn has(evidence: &[EvidenceItem], wanted: &EvidenceItem) -> bool {
    evidence.contains(wanted)
}

fn unknown(field: &str) -> EvidenceItem {
    EvidenceItem::Unknown { field: field.into() }
}

fn coordinates_qualified(evidence: &[EvidenceItem]) -> Option<bool> {
    evidence.iter().find_map(|e| match e {
        EvidenceItem::Coordinates { qualified, .. } => Some(*qualified),
        _ => None,
    })
}

fn footprint(evidence: &[EvidenceItem]) -> Option<(f64, bool)> {
    evidence.iter().find_map(|e| match e {
        EvidenceItem::Footprint { overlap, qualified } => Some((*overlap, *qualified)),
        _ => None,
    })
}

/// A library Target with an explicit extent, as a user who stored it has.
fn sized(mut candidate: TargetCandidate, major: f64, minor: f64) -> TargetCandidate {
    candidate.angular_size = Some(platevault_model::AngularSize {
        major_arcmin: major,
        minor_arcmin: Some(minor),
        pa_deg: None,
    });
    candidate
}

#[test]
fn an_object_string_names_a_target_by_whole_tokens_only() {
    let m1 = seed("Crab Nebula");
    assert_eq!(m1.designation, "M 1", "{m1:?}");
    let m13 = seed("M13");
    for object in ["M1", "m 1", "M1 mosaic panel 2", "Crab Nebula", "crab-nebula lum"] {
        assert!(targets::object_names_candidate(&m1, object), "{object}");
    }
    // A short catalogue ID inside a longer one is no name.
    for object in ["M13", "M 13 Hercules", "M100", "NGC 19520", "", "M"] {
        assert!(!targets::object_names_candidate(&m1, object), "{object}");
    }
    assert!(targets::object_names_candidate(&m13, "M13 L"));
    assert!(!targets::object_names_candidate(&m13, "M1 M3"));
    let m33 = seed("M33");
    assert!(targets::object_names_candidate(&m33, "M33"));
    assert!(targets::object_names_candidate(&m33, "Triangulum Galaxy M 33"));
    assert!(!targets::object_names_candidate(&m33, "IC 133"));
}

#[test]
fn name_centre_and_pointing_together_settle_without_review() {
    let m31 = seed("M31");
    let at = Some((M31_RA, M31_DEC));
    let settles = |frames: &[CaptureMetadata]| {
        targets::settles_without_review(&assess_target(&m31, frames), frames)
    };
    assert!(settles(&[light(Some("M31 L"), at), light(Some("m 31"), at)]));
    // Centre and pointing agree, the name does not: the user confirms.
    assert!(!settles(&[light(Some("Wide field"), at)]));
    assert!(!settles(&[light(Some("M32"), at)]));
    assert!(!settles(&[light(None, at)]));
    // One frame without the name, or pointing elsewhere, is enough to hold back.
    assert!(!settles(&[light(Some("M31"), at), light(None, at)]));
    assert!(!settles(&[light(Some("M31"), at), light(Some("M31"), Some((20.0, 30.0)))]));
    assert!(!settles(&[]));
}

/// Each geometric condition alone holds the rule back: the name and the other
/// condition agree, yet the user still confirms.
#[test]
fn centre_alone_or_pointing_alone_outside_does_not_settle() {
    let name = Some("M31");
    // A 10-degree target: the pointing 2 degrees off is inside its footprint,
    // but the centre is outside the 1.12-degree field.
    let large = sized(seed("M31"), 600.0, 600.0);
    let frames = [header_pointed(name, M31_RA, M31_DEC + 2.0)];
    let assessment = assess_target(&large, &frames);
    assert_eq!(footprint(&assessment.evidence), Some((1.0, true)));
    assert_eq!(coordinates_qualified(&assessment.evidence), Some(false));
    assert!(!targets::settles_without_review(&assessment, &frames), "centre outside the field");

    // A 30-arcminute target: the centre is inside the field, but the pointing
    // 0.6 degrees off is outside its footprint.
    let small = sized(seed("M31"), 30.0, 30.0);
    let frames = [header_pointed(name, M31_RA, M31_DEC + 0.6)];
    let assessment = assess_target(&small, &frames);
    assert_eq!(coordinates_qualified(&assessment.evidence), Some(true));
    assert_eq!(footprint(&assessment.evidence), Some((0.0, false)));
    assert!(!targets::settles_without_review(&assessment, &frames), "pointing outside footprint");

    // Control: both inside settles.
    let frames = [header_pointed(name, M31_RA, M31_DEC + 0.1)];
    let assessment = assess_target(&small, &frames);
    assert!(targets::settles_without_review(&assessment, &frames));
}

#[test]
fn pointing_inside_the_targets_footprint_on_every_frame_suggests() {
    let m31 = seed("M31");
    let frames = [light(None, Some((M31_RA, M31_DEC))), header_pointed(Some("m 31"), 10.70, 41.25)];
    let assessment = assess_target(&m31, &frames);
    assert_eq!(assessment.state, AssociationState::Suggested, "{:?}", assessment.evidence);
    assert_eq!(assessment.provenance, Provenance::Inferred { rule: ASSOCIATION_RULE.into() });
    assert_eq!(footprint(&assessment.evidence), Some((1.0, true)));
    assert!(has(
        &assessment.evidence,
        &EvidenceItem::Alias { normalized: "m 31".into(), agrees: true }
    ));
    assert!(has(&assessment.evidence, &unknown("OBJECT")), "the label is optional");

    // Along M 31's major axis (PA 35°, 199.5' x 70.8'), not across it.
    let along = assess_target(&m31, &[header_pointed(None, 11.4, 42.1)]);
    assert_eq!(along.state, AssociationState::Suggested, "{:?}", along.evidence);
    // Outside a known footprint the pointing is known not to be in M 31.
    let across = assess_target(&m31, &[header_pointed(None, 9.9, 41.9)]);
    assert_eq!(across.state, AssociationState::Unresolved, "{:?}", across.evidence);
    assert_eq!(footprint(&across.evidence), Some((0.0, false)));
}

#[test]
fn a_label_or_a_target_in_the_field_alone_never_suggests_nor_asks_for_review() {
    let m31 = seed("M31");
    let label_only = assess_target(&m31, &[light(Some("M31"), None)]);
    assert_eq!(label_only.state, AssociationState::Unresolved, "a label never associates");
    assert!(has(&label_only.evidence, &unknown("pointing")));

    // M 32 is inside the field around M 31, but M 31's pointing is outside M 32.
    let field_only = assess_target(&seed("M32"), &[light(None, Some((M31_RA, M31_DEC)))]);
    assert_eq!(field_only.state, AssociationState::Unresolved, "{:?}", field_only.evidence);
    assert_eq!(coordinates_qualified(&field_only.evidence), Some(true));
    assert_eq!(footprint(&field_only.evidence), Some((0.0, false)));

    // Without an extent containment is unknown: its centre in the field
    // asks for a review, never a guess, and far away it stays unresolved.
    let mut extentless = seed("M31");
    extentless.angular_size = None;
    let no_extent = assess_target(&extentless, &[light(None, Some((M31_RA, M31_DEC)))]);
    assert_eq!(no_extent.state, AssociationState::NeedsReview);
    assert!(has(&no_extent.evidence, &unknown("target_extent")));
    let elsewhere = assess_target(&extentless, &[light(None, Some((20.0, 30.0)))]);
    assert_eq!(elsewhere.state, AssociationState::Unresolved, "{:?}", elsewhere.evidence);
}

#[test]
fn missing_object_and_coordinates_stay_unresolved() {
    let m31 = seed("M31");
    let bare = CaptureMetadata::default();
    let assessment = assess_target(&m31, std::slice::from_ref(&bare));
    assert_eq!(assessment.state, AssociationState::Unresolved);
    assert!(
        has(&assessment.evidence, &unknown("OBJECT"))
            && has(&assessment.evidence, &unknown("pointing"))
    );
    assert_eq!(assess_target(&m31, &[]).state, AssociationState::Unresolved);
    assert_eq!(index().candidates_for_frames(&[bare], &[]), [] as [targets::TargetAssessment; 0]);
}

#[test]
fn labels_never_veto_and_partial_or_unmeasured_pointing_needs_review() {
    let m31 = seed("M31");
    let at_m31 = Some((M31_RA, M31_DEC));

    let labels = assess_target(&m31, &[light(Some("M31"), at_m31), light(Some("M 33"), at_m31)]);
    assert_eq!(labels.state, AssociationState::Suggested, "{:?}", labels.evidence);
    assert!(!labels.evidence.iter().any(|e| matches!(e, EvidenceItem::Conflict { .. })));
    assert!(has(
        &labels.evidence,
        &EvidenceItem::Alias { normalized: "m 33".into(), agrees: false }
    ));

    let partial = assess_target(&m31, &[light(None, at_m31), light(None, Some((20.0, 30.0)))]);
    assert_eq!(partial.state, AssociationState::NeedsReview);
    assert_eq!(footprint(&partial.evidence), Some((0.5, false)));

    let unpointed = assess_target(&m31, &[light(None, at_m31), light(None, None)]);
    assert_eq!(unpointed.state, AssociationState::NeedsReview);

    let positionless = user_target(&UserTargetInput {
        designation: "M 31".into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::Galaxy,
        coordinates: None,
    })
    .unwrap();
    let no_target_position = assess_target(&positionless, &[light(Some("M31"), at_m31)]);
    assert_eq!(no_target_position.state, AssociationState::Unresolved, "nothing to contain");
    assert!(has(&no_target_position.evidence, &unknown("target_coordinates")));
}

/// J28 S13: OBJECT-less or mislabelled frames pointed inside the library's
/// NGC 7000 associate with it; the bundled seed never associates, and frames
/// without pointing stay unresolved. NGC 7000 carries an explicit extent
/// because the bundled seed has none yet.
#[test]
fn library_targets_whose_footprint_holds_the_pointing_associate_and_the_seed_never_does() {
    let at_ngc7000 = Some((314.695_833, 44.33));
    let ngc7000 = sized(seed("NGC 7000"), 120.0, 100.0);
    let saved = [ngc7000.clone()];

    let bare = [light(None, at_ngc7000), light(None, at_ngc7000)];
    let candidates = index().candidates_for_frames(&bare, &saved);
    let suggested: Vec<&str> = candidates
        .iter()
        .filter(|a| a.state == AssociationState::Suggested)
        .map(|a| a.candidate.designation.as_str())
        .collect();
    assert_eq!(suggested, ["NGC 7000"], "{candidates:?}");

    let cygnus = [light(Some("Cygnus field"), at_ngc7000), light(None, at_ngc7000)];
    let labelled = assess_target(&ngc7000, &cygnus);
    assert_eq!(labelled.state, AssociationState::Suggested);
    assert!(!labelled.evidence.iter().any(|e| matches!(e, EvidenceItem::Conflict { .. })));

    let unpointed = assess_target(&ngc7000, &[light(None, None)]);
    assert_eq!(unpointed.state, AssociationState::Unresolved);

    // The seed's Gulf of Mexico footprint holds the pointing, but only library
    // Targets associate.
    let seed_only = index().candidates_for_frames(&bare, &[]);
    assert!(seed_only.iter().all(|a| a.state != AssociationState::Suggested), "{seed_only:?}");

    // Two library Targets holding the pointing: ambiguity, never a pick.
    let gulf = index().search(&text("Gulf of Mexico", 1), &[]).unwrap().remove(0).candidate;
    let both = index().candidates_for_frames(&bare, &[ngc7000, gulf]);
    let suggested = both.iter().filter(|a| a.state == AssociationState::Suggested).count();
    assert_eq!(suggested, 2, "{both:?}");
}

/// A library Target with no extent is never dropped: pointed at its centre
/// with an unknown camera field, containment is unknown, so it asks for a
/// review rather than staying Unresolved; far from it, it is not offered.
#[test]
fn a_library_target_without_an_extent_pointed_at_asks_for_review() {
    let extentless = user_target(&UserTargetInput {
        designation: "My nebula".into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::EmissionNebula,
        coordinates: Some(SkyCoordinates { ra_deg: 120.0, dec_deg: -10.0, frame: "icrs".into() }),
    })
    .unwrap();
    assert_eq!(extentless.angular_size, None);
    let unknown_field = CaptureMetadata {
        image_type: Some("LIGHT".into()),
        ra_deg: Some(120.0),
        dec_deg: Some(-10.0),
        ..CaptureMetadata::default()
    };
    let saved = [extentless.clone()];
    let candidates = index().candidates_for_frames(std::slice::from_ref(&unknown_field), &saved);
    let mine: Vec<&AssociationState> =
        candidates.iter().filter(|a| a.candidate.id == extentless.id).map(|a| &a.state).collect();
    assert_eq!(mine, [&AssociationState::NeedsReview], "{candidates:?}");

    let far = CaptureMetadata { ra_deg: Some(200.0), dec_deg: Some(30.0), ..unknown_field };
    let candidates = index().candidates_for_frames(&[far], &saved);
    assert!(candidates.iter().all(|a| a.candidate.id != extentless.id), "{candidates:?}");
}

/// A major axis alone measures no footprint (the minor may be far smaller):
/// an off-centre pointing asks for review, never an implied circle; an
/// explicitly circular extent still associates.
#[test]
fn a_major_axis_alone_is_no_footprint_and_asks_for_review() {
    let mut target = user_target(&UserTargetInput {
        designation: "My knot".into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::EmissionNebula,
        coordinates: Some(SkyCoordinates { ra_deg: 120.0, dec_deg: -10.0, frame: "icrs".into() }),
    })
    .unwrap();
    // 0.5' north of a 1.737' major axis, as IC 5079 with minor and PA absent.
    let frames = [header_pointed(None, 120.0, -10.0 + 0.5 / 60.0)];
    target.angular_size =
        Some(AngularSize { major_arcmin: 1.737, minor_arcmin: None, pa_deg: None });
    let major_only = assess_target(&target, &frames);
    assert_eq!(major_only.state, AssociationState::NeedsReview, "{:?}", major_only.evidence);
    assert_eq!(footprint(&major_only.evidence), None);
    assert!(has(&major_only.evidence, &unknown("target_extent")));

    let circular = assess_target(&sized(target, 1.737, 1.737), &frames);
    assert_eq!(circular.state, AssociationState::Suggested, "{:?}", circular.evidence);
}

#[test]
fn saved_seed_targets_read_with_the_seed_catalogue_facts() {
    let seed_ngc7000 = index()
        .browse(&[Catalogue::Caldwell])
        .into_iter()
        .find(|c| c.designation == "NGC 7000")
        .expect("NGC 7000 is Caldwell 20");
    assert!(seed_ngc7000.catalogues.contains(&CatalogueMembership {
        catalogue: Catalogue::Caldwell,
        designation: "Caldwell 20".into(),
        number: Some(20),
    }));

    // The catalog stores decisions, not reference data: a saved seed target
    // reads back without size or listings, and the index restores them.
    let saved =
        TargetCandidate { angular_size: None, catalogues: Vec::new(), ..seed_ngc7000.clone() };
    let hit = index().search(&text("NGC 7000", 1), std::slice::from_ref(&saved)).unwrap().remove(0);
    assert_eq!(hit.candidate, seed_ngc7000);

    let mut sized = TargetCandidate {
        angular_size: Some(AngularSize { major_arcmin: 120.0, minor_arcmin: None, pa_deg: None }),
        ..saved
    };
    index().attach_catalogue_facts(&mut sized);
    assert_eq!(sized.angular_size.map(|s| s.major_arcmin), Some(120.0), "own facts are kept");
    assert_eq!(sized.catalogues, seed_ngc7000.catalogues);

    let mut user = user_target(&UserTargetInput {
        designation: "My nebula".into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::EmissionNebula,
        coordinates: None,
    })
    .unwrap();
    index().attach_catalogue_facts(&mut user);
    assert!(user.catalogues.is_empty() && user.angular_size.is_none());
}

/// D-W124: only LIGHT frames point a session at a Target. Darks and flats
/// pointed inside a footprint suggest nothing, and a non-light frame without
/// a pointing never keeps the lights from associating.
#[test]
fn only_light_frames_take_part_in_pointing_association() {
    let at_ngc7000 = Some((314.695_833, 44.33));
    let ngc7000 = sized(seed("NGC 7000"), 120.0, 100.0);
    let saved = [ngc7000.clone()];
    let typed = |image_type: &str, wcs| CaptureMetadata {
        image_type: Some(image_type.into()),
        ..light(None, wcs)
    };
    let suggested = |frames: &[CaptureMetadata]| {
        index()
            .candidates_for_frames(frames, &saved)
            .iter()
            .any(|a| a.candidate.id == ngc7000.id && a.state == AssociationState::Suggested)
    };
    assert!(!suggested(&[typed("DARK", at_ngc7000), typed("FLAT", at_ngc7000)]));
    assert!(suggested(&[light(None, at_ngc7000), typed("DARK", None)]));
}

/// D-W153 with D-W124: the session's confirmed Target is assessed even off
/// the field, reading Unresolved, while another saved Target still associates
/// only through a footprint holding the pointing, and a major axis alone
/// still asks for review.
#[test]
fn a_confirmed_off_field_target_is_assessed_beside_the_containment_rule() {
    let saved_at = |designation: &str, ra_deg: f64, dec_deg: f64| {
        user_target(&UserTargetInput {
            designation: designation.into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: ObjectType::EmissionNebula,
            coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: "icrs".into() }),
        })
        .unwrap()
    };
    let holding = sized(saved_at("Holding", 120.0, -10.0), 30.0, 30.0);
    let mut major_only = saved_at("Major only", 120.0, -10.05);
    major_only.angular_size =
        Some(AngularSize { major_arcmin: 10.0, minor_arcmin: None, pa_deg: None });
    let confirmed = sized(saved_at("Confirmed", 200.0, 30.0), 30.0, 30.0);
    let saved = [holding.clone(), major_only.clone(), confirmed.clone()];
    let frames = [header_pointed(None, 120.0, -10.0 + 2.0 / 60.0)];
    let state = |assessments: &[targets::TargetAssessment], id| {
        assessments.iter().find(|a| a.candidate.id == id).map(|a| a.state.clone())
    };

    let with = index().candidates_for_session(&frames, &saved, Some(confirmed.id));
    assert_eq!(state(with.as_slice(), holding.id), Some(AssociationState::Suggested), "{with:?}");
    assert_eq!(
        state(with.as_slice(), major_only.id),
        Some(AssociationState::NeedsReview),
        "{with:?}"
    );
    assert_eq!(
        state(with.as_slice(), confirmed.id),
        Some(AssociationState::Unresolved),
        "{with:?}"
    );

    let without = index().candidates_for_session(&frames, &saved, None);
    assert_eq!(
        state(without.as_slice(), confirmed.id),
        None,
        "only the confirmed one is kept off-field"
    );
    assert_eq!(state(without.as_slice(), holding.id), Some(AssociationState::Suggested));
}

/// krhh8 (owner pick b): an Unresolved Target that only sits in the field (the
/// "Gulf of Mexico" noise) is hidden, unless the session confirmed it or a
/// frame's OBJECT names it.
#[test]
fn an_unresolved_target_only_in_the_field_is_hidden_unless_confirmed_or_named() {
    let saved_at = |designation: &str, ra_deg: f64, dec_deg: f64| {
        user_target(&UserTargetInput {
            designation: designation.into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: ObjectType::EmissionNebula,
            coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: "icrs".into() }),
        })
        .unwrap()
    };
    let listed =
        |offered: &[targets::TargetAssessment], id| offered.iter().any(|a| a.candidate.id == id);
    // No extent: contained-ness is unknown, so the state stays Unresolved.
    let noise = sized(saved_at("Noise", 120.0, -10.0 + 0.5), 1.0, 1.0);
    let frames = [header_pointed(None, 120.0, -10.0)];
    let hidden = index().candidates_for_session(&frames, std::slice::from_ref(&noise), None);
    assert!(!listed(&hidden, noise.id), "{hidden:?}");
    let kept =
        index().candidates_for_session(&frames, std::slice::from_ref(&noise), Some(noise.id));
    assert!(listed(&kept, noise.id), "a confirmed Target stays");
    let named = [header_pointed(Some("Noise"), 120.0, -10.0)];
    let shown = index().candidates_for_session(&named, std::slice::from_ref(&noise), None);
    assert!(listed(&shown, noise.id), "an OBJECT-named Target stays");
}

/// M 33 (70′×42′) fills the field; the HII regions inside it (IC 131, IC 133)
/// are small. The big object leads the offered candidates (rc.4 walk F-13).
#[test]
fn the_largest_object_in_the_field_leads_over_small_objects_inside_it() {
    let frames = [header_pointed(Some("M 33"), 23.4621, 30.66)];
    let offered = index().candidates_for_frames(&frames, &[]);
    let names: Vec<&str> = offered.iter().map(|a| a.candidate.designation.as_str()).collect();
    assert_eq!(names.first().copied(), Some("M 33"), "{names:?}");
}

/// M 33 centred just outside the field (1.3° off, field radius ≈ 1.12°) is
/// still offered and still leads over the small objects inside it.
#[test]
fn a_large_object_just_outside_the_field_is_offered_and_leads() {
    let frames = [header_pointed(Some("M 33"), 23.4621, 30.66 + 1.3)];
    let offered = index().candidates_for_frames(&frames, &[]);
    let names: Vec<&str> = offered.iter().map(|a| a.candidate.designation.as_str()).collect();
    assert_eq!(names.first().copied(), Some("M 33"), "{names:?}");
}

// ── Coverage fixtures (F-13) ─────────────────────────────────────────────────
//
// Each row is one real field against the bundled seed. `first` leads the
// offered list; `absent` is not offered. Scores print with --nocapture.

fn long(mut frame: CaptureMetadata, focal_mm: f64) -> CaptureMetadata {
    frame.focal_length_mm = Some(focal_mm);
    frame
}

fn offered_at(
    label: Option<&str>,
    ra: f64,
    dec: f64,
    focal_mm: f64,
) -> Vec<targets::TargetAssessment> {
    index().candidates_for_frames(&[long(header_pointed(label, ra, dec), focal_mm)], &[])
}

fn offered_designations(offered: &[targets::TargetAssessment]) -> Vec<&str> {
    offered.iter().map(|a| a.candidate.designation.as_str()).collect()
}

/// `(cover, fill, part)` of the named candidate.
fn coverage_of(offered: &[targets::TargetAssessment], name: &str) -> Option<(f64, f64, bool)> {
    offered.iter().find(|a| a.candidate.designation == name).and_then(|a| {
        a.evidence.iter().find_map(|e| match e {
            EvidenceItem::Coverage { cover, fill, part } => Some((*cover, *fill, *part)),
            _ => None,
        })
    })
}

struct Fixture {
    name: &'static str,
    label: Option<&'static str>,
    at: (f64, f64),
    focal_mm: f64,
    first: Option<&'static str>,
    present: &'static [&'static str],
    absent: &'static [&'static str],
}

/// Rows around M 31: parts of a large object, its satellites and the edge.
fn fixtures_m31() -> Vec<Fixture> {
    vec![
        // M 31 fills a 400 mm field to 60 % and is 77 % inside it: a part of M 31.
        Fixture {
            name: "M31 centred, 400 mm",
            label: None,
            at: (10.6847, 41.2688),
            focal_mm: 400.0,
            first: Some("M 31"),
            present: &[],
            absent: &["M 32", "M 110"],
        },
        // A 2000 mm detail 0.5° off the centre: the enclosing object, as a part.
        Fixture {
            name: "M31 detail, 2000 mm",
            label: None,
            at: (10.6847, 41.2688 + 0.5),
            focal_mm: 2000.0,
            first: Some("M 31"),
            present: &["M 31"],
            absent: &[],
        },
        // The same detail south of M 31: M 31, not its satellite.
        Fixture {
            name: "M31 detail south, 2000 mm",
            label: None,
            at: (10.6847, 41.2688 - 0.5),
            focal_mm: 2000.0,
            first: Some("M 31"),
            present: &["M 31"],
            absent: &["M 32"],
        },
        // M 32 sits at the pointing of a 1000 mm frame of M 31: offered, but M 31 leads.
        Fixture {
            name: "M32 grazing in M31 frame, 1000 mm",
            label: None,
            at: (10.6743, 40.8652),
            focal_mm: 1000.0,
            first: Some("M 31"),
            present: &["M 31", "M 32"],
            absent: &[],
        },
        // The field is filled by M 32, M 31 only underlies it: M 32 wins.
        Fixture {
            name: "M32 fills the field, 12000 mm",
            label: None,
            at: (10.6743, 40.8652),
            focal_mm: 12000.0,
            first: Some("M 32"),
            present: &["M 31", "M 32"],
            absent: &[],
        },
        // Centred 1.45° off a 1.12° field: the edge keeps M 31 offered.
        Fixture {
            name: "M31 just outside, 400 mm",
            label: None,
            at: (10.6847, 41.2688 + 1.45),
            focal_mm: 400.0,
            first: Some("M 31"),
            present: &["M 31"],
            absent: &[],
        },
        // Far from M 31: nothing.
        Fixture {
            name: "beyond M31, 400 mm",
            label: None,
            at: (10.6847, 41.2688 + 2.0),
            focal_mm: 400.0,
            first: None,
            present: &[],
            absent: &["M 31"],
        },
    ]
}

/// Rows of whole objects, compact objects at the pointing and empty sky.
fn fixtures_whole() -> Vec<Fixture> {
    vec![
        // M 33 whole in the field; IC 131 inside it has no measured extent and ranks last.
        Fixture {
            name: "M33 vs IC131, 400 mm",
            label: Some("M 33"),
            at: (23.4621, 30.66),
            focal_mm: 400.0,
            first: Some("M 33"),
            present: &["M 33", "IC 131"],
            absent: &[],
        },
        // M 33 centred 1.3° off: still offered at its edge.
        Fixture {
            name: "M33 off-centre, 400 mm",
            label: None,
            at: (23.4621, 30.66 + 1.3),
            focal_mm: 400.0,
            first: Some("M 33"),
            present: &["M 33"],
            absent: &[],
        },
        // Orion: M 42 leads, M 43 (no measured extent) follows.
        Fixture {
            name: "M42 with M43, 400 mm",
            label: None,
            at: (83.8221, -5.3911),
            focal_mm: 400.0,
            first: Some("M 42"),
            present: &["M 43"],
            absent: &[],
        },
        Fixture {
            name: "M42 detail, 1000 mm",
            label: None,
            at: (83.8221, -5.3911),
            focal_mm: 1000.0,
            first: Some("M 42"),
            present: &["M 42"],
            absent: &[],
        },
        // The Crab (7′×5′) fills 0.2 % of a 400 mm field but sits on the pointing:
        // a whole object at the pointing is offered however small it fills.
        Fixture {
            name: "Crab, 400 mm",
            label: None,
            at: (83.6331, 22.0145),
            focal_mm: 400.0,
            first: None,
            present: &["M 1"],
            absent: &[],
        },
    ]
}

/// Compact whole objects at the pointing, offered on main at 400 mm.
fn fixtures_compact() -> Vec<Fixture> {
    vec![
        Fixture {
            name: "M57 at the pointing, 400 mm",
            label: None,
            at: (283.3963, 33.0287),
            focal_mm: 400.0,
            first: None,
            present: &["M 57"],
            absent: &[],
        },
        Fixture {
            name: "M27 at the pointing, 400 mm",
            label: None,
            at: (299.9016, 22.7211),
            focal_mm: 400.0,
            first: None,
            present: &["M 27"],
            absent: &[],
        },
        Fixture {
            name: "M13 at the pointing, 400 mm",
            label: None,
            at: (250.4217, 36.4613),
            focal_mm: 400.0,
            first: None,
            present: &["M 13"],
            absent: &[],
        },
        Fixture {
            name: "M51 at the pointing, 400 mm",
            label: None,
            at: (202.4696, 47.1952),
            focal_mm: 400.0,
            first: None,
            present: &["M 51"],
            absent: &[],
        },
        Fixture {
            name: "Crab named, 400 mm",
            label: Some("M 1"),
            at: (83.6331, 22.0145),
            focal_mm: 400.0,
            first: Some("M 1"),
            present: &["M 1"],
            absent: &[],
        },
        Fixture {
            name: "Crab, 4000 mm",
            label: None,
            at: (83.6331, 22.0145),
            focal_mm: 4000.0,
            first: Some("M 1"),
            present: &["M 1"],
            absent: &[],
        },
        // North America nebula detail: NGC 7000 as a part, its Gulf of Mexico below it.
        Fixture {
            name: "North America detail, 800 mm",
            label: None,
            at: (314.7, 44.3),
            focal_mm: 800.0,
            first: Some("NGC 7000"),
            present: &["NGC 7000", "NAME Gulf of Mexico"],
            absent: &[],
        },
        // Empty sky: nothing.
        Fixture {
            name: "empty sky, 400 mm",
            label: None,
            at: (100.0, -70.0),
            focal_mm: 400.0,
            first: None,
            present: &[],
            absent: &[],
        },
    ]
}

#[test]
fn fixture_table_of_real_fields() {
    for row in fixtures_m31().into_iter().chain(fixtures_whole()).chain(fixtures_compact()) {
        let offered = offered_at(row.label, row.at.0, row.at.1, row.focal_mm);
        let names = offered_designations(&offered);
        let scores: Vec<String> = offered
            .iter()
            .take(4)
            .map(|a| match coverage_of(&offered, &a.candidate.designation) {
                Some((cover, fill, part)) => format!(
                    "{} cover {cover:.2} fill {fill:.2} part {part}",
                    a.candidate.designation
                ),
                None => format!("{} unmeasured", a.candidate.designation),
            })
            .collect();
        eprintln!("{}: {scores:?}", row.name);
        match row.first {
            Some(first) => {
                assert_eq!(names.first().copied(), Some(first), "{}: {names:?}", row.name);
            }
            None if row.present.is_empty() => {
                assert!(offered.is_empty(), "{}: {names:?}", row.name);
            }
            None => {}
        }
        for name in row.present {
            assert!(names.contains(name), "{}: {name} missing in {names:?}", row.name);
        }
        for name in row.absent {
            assert!(!names.contains(name), "{}: {name} offered in {names:?}", row.name);
        }
    }
}

/// A part of a large object is labelled as such and never Suggested; a whole
/// object that fits is not a part.
#[test]
fn a_part_of_a_large_object_is_labelled_and_never_suggested() {
    let offered = offered_at(None, 10.6847, 41.2688 + 0.5, 2000.0);
    let m31 = offered.iter().find(|a| a.candidate.designation == "M 31").expect("M 31");
    assert_eq!(m31.state, AssociationState::NeedsReview);
    assert!(coverage_of(&offered, "M 31")
        .is_some_and(|(cover, fill, part)| part && cover < 0.1 && fill > 0.9));
    let whole = offered_at(None, 23.4621, 30.66, 400.0);
    assert!(coverage_of(&whole, "M 33").is_some_and(|(cover, _, part)| !part && cover > 0.95));
}

/// The 25 % edge of the old share is gone: whether a centre just outside the
/// field is offered follows the cover of the object, which flips with distance.
#[test]
fn an_object_beyond_the_field_is_offered_only_while_it_covers_enough_of_it() {
    let near = offered_at(None, 23.4621, 30.66 + 1.3, 400.0);
    let far = offered_at(None, 23.4621, 30.66 + 2.0, 400.0);
    assert!(coverage_of(&near, "M 33").is_some_and(|(cover, ..)| cover >= targets::EDGE_MIN_COVER));
    assert!(!offered_designations(&far).contains(&"M 33"), "{:?}", offered_designations(&far));
}

/// All panels of a mosaic count together: the union covers more of the object
/// than any panel, and each panel alone is still offered as a part of it.
#[test]
fn a_mosaic_is_graded_on_the_union_of_its_panels() {
    let panels = [(0.0, 0.3), (0.0, -0.3), (0.4, 0.0), (-0.4, 0.0)];
    let frame =
        |(dra, ddec): (f64, f64)| long(header_pointed(None, 10.6847 + dra, 41.2688 + ddec), 1000.0);
    let union: Vec<_> = panels.iter().map(|&p| frame(p)).collect();
    let all = index().candidates_for_frames(&union, &[]);
    let (union_cover, ..) = coverage_of(&all, "M 31").expect("M 31 offered for the mosaic");
    for panel in panels {
        let alone = index().candidates_for_frames(&[frame(panel)], &[]);
        let (cover, _, part) =
            coverage_of(&alone, "M 31").expect("a panel alone still offers M 31");
        assert!(part && union_cover > cover, "{panel:?}: {cover} vs {union_cover}");
    }
}

/// The named constants are fractions of an area.
#[test]
fn the_threshold_block_holds_fractions() {
    for share in [
        targets::WHOLE_COVER,
        targets::WHOLE_MIN_FILL,
        targets::PART_MIN_FILL,
        targets::EDGE_MIN_COVER,
        targets::CONTAINED_MIN_FILL,
    ] {
        assert!(share > 0.0 && share < 1.0, "{share}");
    }
}

/// Library Targets are graded the same way: a saved M 31 in a 2000 mm frame
/// records its coverage as a part.
#[test]
fn saved_targets_carry_coverage_evidence_too() {
    let m31 = sized(seed("M 31"), 199.53, 70.79);
    let assessment = assess_target(&m31, &[long(header_pointed(None, M31_RA, M31_DEC), 2000.0)]);
    assert!(assessment
        .evidence
        .iter()
        .any(|e| matches!(e, EvidenceItem::Coverage { part: true, .. })));
}
