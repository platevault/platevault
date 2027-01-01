// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Site sky darkness (spec 063 FR-044a, contract v5): `bortleClass` and
//! `sqmOverride` save as a three-way field (left out keeps, `null` clears, a
//! number sets), an invalid value is refused with nothing written, and the
//! effective SQM is derived on read.
#![cfg(unix)]

mod support;

use persistence_library::Catalog;
use platevault_model::{MoonPenaltySettings, ObservingSite, SiteInput, SqmSource};
use serde_json::{json, Value};
use support::{kind, Fixture};

/// A save request as the shell receives it: JSON, so a missing key, `null`
/// and a value stay three different requests.
fn request(extra: &Value) -> SiteInput {
    let mut base = json!({
        "name": "Backyard",
        "latitudeDeg": 52.09,
        "longitudeDeg": 5.12,
        "timeZone": "Europe/Amsterdam",
    });
    base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    serde_json::from_value(base).expect("a site request")
}

fn reads(site: &ObservingSite) -> (Option<u8>, Option<f64>, f64, SqmSource) {
    (site.bortle_class, site.sqm_override, site.effective_sqm, site.sqm_source)
}

#[tokio::test]
async fn darkness_saves_keeps_clears_and_derives_the_effective_sqm() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();

    // FR-044a-AC-01: neither field reads the assumed class (5, SQM 20.0).
    let site = catalog.save_site(None, None, &request(&json!({}))).await.unwrap().site;
    assert_eq!(reads(&site), (None, None, 20.0, SqmSource::Assumed));
    assert_eq!(site.basis().effective_sqm, 20.0);

    // AC-02: a class, then an override on top, then clearing each.
    let saved = |expected, extra| {
        let catalog = &catalog;
        let id = site.id;
        async move { catalog.save_site(Some(id), Some(expected), &request(&extra)).await.unwrap().site }
    };
    let s = saved(1, json!({ "bortleClass": 4 })).await;
    assert_eq!((reads(&s), s.revision), ((Some(4), None, 20.8, SqmSource::Bortle), 2));
    let s = saved(2, json!({ "sqmOverride": 21.3 })).await;
    assert_eq!(reads(&s), (Some(4), Some(21.3), 21.3, SqmSource::Override));
    let s = saved(3, json!({ "sqmOverride": null })).await;
    assert_eq!(reads(&s), (Some(4), None, 20.8, SqmSource::Bortle));
    let s = saved(4, json!({ "bortleClass": null })).await;
    assert_eq!(reads(&s), (None, None, 20.0, SqmSource::Assumed));

    // AC-03: a rename that sends neither field keeps both and raises the revision.
    let s = saved(5, json!({ "bortleClass": 4, "sqmOverride": 21.3 })).await;
    let renamed = saved(6, json!({ "name": "Garden" })).await;
    assert_eq!(
        (reads(&renamed), renamed.revision, s.revision),
        ((Some(4), Some(21.3), 21.3, SqmSource::Override), 7, 6)
    );
    assert_eq!(catalog.site(site.id).await.unwrap(), renamed);

    // A create with `null` saves NULL like a create that leaves the field out.
    let other = request(&json!({ "name": "Other", "bortleClass": null, "sqmOverride": 16.0 }));
    let other = catalog.save_site(None, None, &other).await.unwrap().site;
    assert_eq!(reads(&other), (None, Some(16.0), 16.0, SqmSource::Override));
}

#[tokio::test]
async fn invalid_darkness_names_the_field_and_writes_nothing() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let site = catalog
        .save_site(None, None, &request(&json!({ "bortleClass": 3, "sqmOverride": 21.0 })))
        .await
        .unwrap()
        .site;
    // AC-04. A non-integer class is InvalidInput, not a transport error.
    let refused = [
        (json!({ "bortleClass": 0 }), "bortleClass"),
        (json!({ "bortleClass": 10 }), "bortleClass"),
        (json!({ "bortleClass": 5.5 }), "bortleClass"),
        (json!({ "bortleClass": -1 }), "bortleClass"),
        (json!({ "sqmOverride": 15.9 }), "sqmOverride"),
        (json!({ "sqmOverride": 22.6 }), "sqmOverride"),
        (json!({ "bortleClass": 0, "sqmOverride": 99.0 }), "bortleClass"),
    ];
    for (extra, field) in refused {
        let error = catalog.save_site(Some(site.id), Some(1), &request(&extra)).await.unwrap_err();
        assert_eq!(kind(&error), "invalid_input", "{extra}");
        assert!(error.to_string().contains(field), "{extra}: {error}");
        assert_eq!(catalog.site(site.id).await.unwrap(), site, "{extra} wrote");
    }
    // The bounds are valid.
    for extra in [
        json!({ "bortleClass": 1, "sqmOverride": 16.0 }),
        json!({ "bortleClass": 9, "sqmOverride": 22.5 }),
    ] {
        let revision = catalog.site(site.id).await.unwrap().revision;
        catalog.save_site(Some(site.id), Some(revision), &request(&extra)).await.unwrap();
    }
}

#[tokio::test]
async fn a_site_without_darkness_reads_the_librarys_assumed_bortle_class() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let site = catalog.save_site(None, None, &request(&json!({}))).await.unwrap().site;
    assert_eq!(reads(&site), (None, None, 20.0, SqmSource::Assumed));

    let settings =
        MoonPenaltySettings { assumed_bortle_class: 3, ..MoonPenaltySettings::registry_default() };
    catalog.save_library_moon_settings(0, &settings).await.unwrap();
    let read = catalog.site(site.id).await.unwrap();
    assert_eq!((read.effective_sqm, read.sqm_source), (21.45, SqmSource::Assumed));
    let listed = catalog.list_sites().await.unwrap();
    assert_eq!(listed.sites[0].effective_sqm, read.effective_sqm);
}
