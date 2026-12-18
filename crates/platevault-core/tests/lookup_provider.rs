// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Target lookup provider (spec 064 LIB-FR-13): the default at revision 0,
//! a revision-checked save that survives reopening, and an explicit lookup
//! that honours it.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use persistence_library::LOOKUP_PROVIDER_ID;
use platevault_core::library::Library;
use platevault_core::targets::SimbadConfig;
use platevault_core::*;

async fn open(database: &std::path::Path) -> Arc<Library> {
    Library::open(database, None).await.unwrap()
}

/// Nothing saved: online lookup is off and CDS Sesame is the provider.
#[tokio::test]
async fn unsaved_lookup_reads_sesame_offline_at_revision_zero() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let record = library.lookup_settings().await.unwrap();
    assert_eq!(record.revision, 0);
    assert_eq!(record.settings, LookupSettings { online: false, provider: LookupProvider::Sesame });
}

/// A save stores at the next revision and survives reopening; a stale
/// revision is a Conflict naming the setting and stores nothing.
#[tokio::test]
async fn a_save_is_revision_checked_and_survives_reopening() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("library.sqlite");
    let library = open(&database).await;
    let simbad = LookupSettings { online: true, provider: LookupProvider::Simbad };
    let first = library.save_lookup_settings(0, &simbad).await.unwrap();
    assert_eq!(first, LookupSettingsRecord { settings: simbad, revision: 1 });

    let stale = library.save_lookup_settings(0, &LookupSettings::default()).await.unwrap_err();
    assert!(
        matches!(stale, LibraryError::Conflict { id, current: 1, .. } if id == LOOKUP_PROVIDER_ID),
        "{stale:?}"
    );
    assert_eq!(library.lookup_settings().await.unwrap(), first);
    drop(library);
    assert_eq!(open(&database).await.lookup_settings().await.unwrap(), first);
}

/// With online lookup off, an explicit lookup is `ProviderUnavailable`
/// without any request, whichever provider is chosen.
#[tokio::test]
async fn resolve_is_unavailable_while_online_lookup_is_off() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let off = LookupSettings { online: false, provider: LookupProvider::Simbad };
    library.save_lookup_settings(0, &off).await.unwrap();
    assert!(matches!(
        library.resolve_target("M31").await,
        Err(LibraryError::ProviderUnavailable(_))
    ));
}

/// A launch endpoint serves lookups only until the user saves a setting:
/// saving online off then refuses without a request.
#[tokio::test]
async fn a_saved_setting_overrides_the_launch_endpoint() {
    let temp = tempfile::tempdir().unwrap();
    let config = SimbadConfig::from_settings("http://127.0.0.1:9/tap", 1);
    let library = Library::open(&temp.path().join("library.sqlite"), Some(&config)).await.unwrap();
    // Unsaved: the launch endpoint is asked (and its failure is not "off").
    let before = library.resolve_target("M31").await.unwrap_err().to_string();
    assert!(!before.contains("online lookup is off"), "{before}");
    library.save_lookup_settings(0, &LookupSettings::default()).await.unwrap();
    let after = library.resolve_target("M31").await.unwrap_err().to_string();
    assert!(after.contains("online lookup is off"), "{after}");
}

/// Search says `Off` only when the setting it read has lookup off; with
/// lookup on and the provider unreachable it says `NotSearched`, never `Off`.
#[tokio::test]
async fn search_reports_off_only_for_the_setting_it_read() {
    let temp = tempfile::tempdir().unwrap();
    let config = SimbadConfig::from_settings("http://127.0.0.1:9/tap", 1);
    let library = Library::open(&temp.path().join("library.sqlite"), Some(&config)).await.unwrap();
    let off = LookupSettings { online: false, provider: LookupProvider::Simbad };
    library.save_lookup_settings(0, &off).await.unwrap();
    assert_eq!(library.targets_search("M31").await.unwrap().simbad, SimbadSearch::Off);

    // Another writer turns lookup on; the provider then fails.
    let on = LookupSettings { online: true, provider: LookupProvider::Simbad };
    library.save_lookup_settings(1, &on).await.unwrap();
    let found = library.targets_search("M31").await.unwrap();
    assert!(matches!(found.simbad, SimbadSearch::NotSearched { .. }), "{:?}", found.simbad);
}

// ── Loopback providers ───────────────────────────────────────────────────────

/// Serve canned answers on loopback, counting every request: `answer` maps a
/// request's text to its body. Returns the base URL and the counter.
fn serve(answer: fn(&str) -> &'static str) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&count);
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
            counted.fetch_add(1, Ordering::SeqCst);
            let body = answer(&String::from_utf8_lossy(&request));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, count)
}

/// A Sesame answer only NED has: no SIMBAD block.
fn sesame_ned_only(_: &str) -> &'static str {
    r#"<?xml version='1.0'?>
<Sesame><target name="PVQ NED Galaxy">
<Resolver name="S=Simbad"><INFO>*** nothing found ***</INFO></Resolver>
<Resolver name="N=NED">
<oname>PVQ NED Galaxy</oname>
<otype>G</otype>
<jradeg>200.5</jradeg>
<jdedeg>-20.25</jdedeg>
<alias>PVQ NED Galaxy</alias>
</Resolver>
</target></Sesame>
"#
}

/// A SIMBAD TAP answer: the alias query gets the ident rows.
fn simbad_tap(request: &str) -> &'static str {
    if request.contains("FROM+ident") {
        "id\n\"PVQ  Simbad  Nebula\"\n"
    } else {
        "oid\tmain_id\tra\tdec\totype_txt\tV\tgaldim_majaxis\tgaldim_minaxis\tgaldim_angle\n9002\t\"PVQ  Simbad  Nebula\"\t300.0\t40.0\t\"HII\"\t12.0\t\t\t\n"
    }
}

async fn open_at(
    database: &std::path::Path,
    simbad: Option<&SimbadConfig>,
    sesame: &SimbadConfig,
) -> Arc<Library> {
    Library::open_with_lookup(database, simbad, Some(sesame)).await.unwrap()
}

/// Search with `query`, add its online result and reopen: the result row,
/// the added Target and the reopened Target all name `provider`.
async fn add_online_hit(
    database: &std::path::Path,
    simbad: Option<&SimbadConfig>,
    sesame: &SimbadConfig,
    settings: LookupSettings,
    query: &str,
    source: TargetsSearchSource,
    provider: &str,
) {
    let library = open_at(database, simbad, sesame).await;
    library.save_lookup_settings(0, &settings).await.unwrap();
    let found = library.targets_search(query).await.unwrap();
    assert_eq!(found.simbad, SimbadSearch::Searched);
    let hit = found.results.iter().find(|r| r.target.designation == query).unwrap().clone();
    assert_eq!(hit.source, source);
    assert!(
        matches!(&hit.target.provenance, Provenance::Provider { name, .. } if name == provider),
        "{:?}",
        hit.target.provenance
    );
    let TargetsSearchAction::Added { target } =
        library.targets_search_result_action(&hit).await.unwrap()
    else {
        panic!("the online hit is added");
    };
    assert!(
        matches!(&target.candidate.provenance, Provenance::Provider { name, .. } if name == provider)
    );
    drop(library);

    let reopened = open_at(database, simbad, sesame).await;
    let saved = reopened.catalog().target(hit.target.id).await.unwrap();
    assert!(
        matches!(&saved.candidate.provenance, Provenance::Provider { name, .. } if name == provider),
        "{:?}",
        saved.candidate.provenance
    );
    assert!(saved
        .candidate
        .aliases
        .iter()
        .all(|alias| alias.provenance == saved.candidate.provenance));
}

/// A hit only Sesame's NED answers is listed, added and reopened as Sesame,
/// never as SIMBAD.
#[tokio::test]
async fn a_sesame_hit_keeps_sesame_as_its_source_after_reopening() {
    let (base, _) = serve(sesame_ned_only);
    let sesame = SimbadConfig::from_settings(format!("{base}/sesame?"), 5);
    let temp = tempfile::tempdir().unwrap();
    let online = LookupSettings { online: true, provider: LookupProvider::Sesame };
    add_online_hit(
        &temp.path().join("library.sqlite"),
        None,
        &sesame,
        online,
        "PVQ NED Galaxy",
        TargetsSearchSource::Sesame,
        platevault_core::targets::SESAME_PROVIDER,
    )
    .await;
}

/// Control: a SIMBAD hit keeps SIMBAD as its source.
#[tokio::test]
async fn a_simbad_hit_keeps_simbad_as_its_source_after_reopening() {
    let (base, _) = serve(simbad_tap);
    let simbad = SimbadConfig::from_settings(format!("{base}/simbad/sim-tap/sync"), 5);
    let (sesame_base, sesame_requests) = serve(sesame_ned_only);
    let sesame = SimbadConfig::from_settings(format!("{sesame_base}/sesame?"), 5);
    let temp = tempfile::tempdir().unwrap();
    let online = LookupSettings { online: true, provider: LookupProvider::Simbad };
    add_online_hit(
        &temp.path().join("library.sqlite"),
        Some(&simbad),
        &sesame,
        online,
        "PVQ Simbad Nebula",
        TargetsSearchSource::Simbad,
        platevault_core::targets::SIMBAD_PROVIDER,
    )
    .await;
    assert_eq!(sesame_requests.load(Ordering::SeqCst), 0, "SIMBAD chosen: Sesame is never asked");
}

/// Get and lookup agree: whenever get reports online lookup off, a lookup
/// sends no request; a launch endpoint with nothing saved reads online SIMBAD.
#[tokio::test]
async fn get_and_lookup_agree_on_the_effective_setting() {
    let (base, simbad_requests) = serve(simbad_tap);
    let simbad = SimbadConfig::from_settings(format!("{base}/simbad/sim-tap/sync"), 5);
    let (sesame_base, sesame_requests) = serve(sesame_ned_only);
    let sesame = SimbadConfig::from_settings(format!("{sesame_base}/sesame?"), 5);
    let requests =
        || simbad_requests.load(Ordering::SeqCst) + sesame_requests.load(Ordering::SeqCst);

    // No launch endpoint, nothing saved: off, and nothing is sent.
    let temp = tempfile::tempdir().unwrap();
    let library = open_at(&temp.path().join("library.sqlite"), None, &sesame).await;
    let record = library.lookup_settings().await.unwrap();
    assert!(!record.settings.online);
    assert!(library.resolve_target("PVQ NED Galaxy").await.is_err());
    assert_eq!(requests(), 0);

    // A launch endpoint, nothing saved: online SIMBAD, and SIMBAD is asked.
    let temp = tempfile::tempdir().unwrap();
    let library = open_at(&temp.path().join("library.sqlite"), Some(&simbad), &sesame).await;
    let record = library.lookup_settings().await.unwrap();
    let launch = LookupSettings { online: true, provider: LookupProvider::Simbad };
    assert_eq!(record, LookupSettingsRecord { settings: launch, revision: 0 });
    library.resolve_target("PVQ Simbad Nebula").await.unwrap();
    let asked = requests();
    assert!(asked > 0);
    assert_eq!(sesame_requests.load(Ordering::SeqCst), 0);

    // Saved off over the launch endpoint: get reports off, nothing more is sent.
    library.save_lookup_settings(0, &LookupSettings::default()).await.unwrap();
    assert!(!library.lookup_settings().await.unwrap().settings.online);
    let error = library.resolve_target("PVQ NED Galaxy").await.unwrap_err();
    assert!(matches!(error, LibraryError::ProviderUnavailable(_)), "{error:?}");
    assert_eq!(requests(), asked);
}
