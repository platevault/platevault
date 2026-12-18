// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Profile corrections route and unsupported capabilities (spec 069 T04,
//! PREP-FR-03, PREP-AC-40): no profile claims the Configuration route
//! without recorded evidence, and detection records each application as a
//! profile once.

#[path = "support/apply.rs"]
mod apply_support;

use apply_support::{world, World};
use platevault_core::*;

fn input(name: &str, executable: Option<&str>, evidence: CapabilityEvidence) -> ProfileInput {
    ProfileInput {
        name: name.into(),
        kind: ProfileKind::Generic,
        executable: executable.map(|path| NativePath::from_path(std::path::Path::new(path))),
        args: Vec::new(),
        capability_evidence: evidence,
    }
}

fn proof(capability: Capability) -> CapabilityProof {
    CapabilityProof { capability, evidence: "observed".into() }
}

fn detected(name: &str, executable: &str) -> DetectedApplication {
    DetectedApplication {
        name: name.into(),
        kind: ProfileKind::Siril,
        executable: NativePath::from_path(std::path::Path::new(executable)),
    }
}

#[cfg(unix)]
const SIRIL: &str = "/usr/bin/siril";
#[cfg(windows)]
const SIRIL: &str = "C:\\Program Files\\Siril\\siril.exe";
#[cfg(unix)]
const PIXINSIGHT: &str = "/opt/PixInsight/bin/PixInsight";
#[cfg(windows)]
const PIXINSIGHT: &str = "C:\\Program Files\\PixInsight\\PixInsight.exe";

#[tokio::test]
async fn a_route_and_unsupported_capabilities_round_trip_through_profiles() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let evidence = CapabilityEvidence {
        correction_route: CorrectionRoute::Configuration,
        proofs: vec![proof(Capability::Configuration)],
        unsupported: vec![Capability::RecognizedOutput],
        ..CapabilityEvidence::default()
    };

    let saved =
        catalog.create_profile(&input("Tool", Some(SIRIL), evidence.clone())).await.unwrap();
    let listed = catalog.profiles().await.unwrap();

    // Apply plans patched copies for this profile, so that is the route it reports.
    assert_eq!(saved.correction_route, CorrectionRoute::PatchedCopies);
    assert_eq!(saved.correction_route, saved.capability_evidence.delivered_route());
    assert_eq!(listed, vec![saved.clone()]);
    assert_eq!(listed[0].capability_evidence, evidence);

    let reset = catalog
        .update_profile(
            saved.id,
            saved.revision,
            &input("Tool", Some(SIRIL), CapabilityEvidence::default()),
        )
        .await
        .unwrap();
    assert_eq!(reset.correction_route, CorrectionRoute::PatchedCopies);
    assert_eq!(reset.capability_evidence.unsupported, Vec::<Capability>::new());
}

fn facts(unsupported: Capability) -> CapabilityEvidence {
    CapabilityEvidence {
        correction_route: CorrectionRoute::Configuration,
        proofs: vec![proof(Capability::Configuration)],
        unsupported: vec![unsupported],
        ..CapabilityEvidence::default()
    }
}

#[tokio::test]
async fn a_replaced_executable_does_not_inherit_the_correction_facts() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let evidence = facts(Capability::Layout);
    let saved =
        catalog.create_profile(&input("Tool", Some(SIRIL), evidence.clone())).await.unwrap();

    let moved = catalog
        .update_profile(saved.id, saved.revision, &input("Tool", Some(PIXINSIGHT), evidence))
        .await
        .unwrap();

    assert_eq!(moved.capability_evidence.correction_route, CorrectionRoute::PatchedCopies);
    assert_eq!(moved.capability_evidence.unsupported, Vec::<Capability>::new());

    // Evidence the update itself records for the new executable is kept.
    let fresh = facts(Capability::RecognizedOutput);
    let recorded = catalog
        .update_profile(moved.id, moved.revision, &input("Tool", Some(SIRIL), fresh))
        .await
        .unwrap();
    assert_eq!(recorded.capability_evidence.unsupported, vec![Capability::RecognizedOutput]);
    assert_eq!(recorded.capability_evidence.correction_route, CorrectionRoute::Configuration);
}

#[tokio::test]
async fn a_file_replaced_at_the_same_path_drops_the_correction_facts() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("tool");
    std::fs::write(&exe, b"v1").unwrap();
    let path = exe.to_str().unwrap();
    let saved = catalog
        .create_profile(&input("Tool", Some(path), facts(Capability::Layout)))
        .await
        .unwrap();
    assert_eq!(saved.capability_evidence.unsupported, vec![Capability::Layout]);
    assert_eq!(catalog.profile(saved.id).await.unwrap(), saved);

    std::fs::write(&exe, b"version two").unwrap();

    let read = catalog.profile(saved.id).await.unwrap();
    assert_eq!(read.capability_evidence.correction_route, CorrectionRoute::PatchedCopies);
    assert_eq!(read.capability_evidence.unsupported, Vec::<Capability>::new());
    // An update that only renames the profile, echoing what it read, does not
    // bring them back.
    let renamed = catalog
        .update_profile(
            read.id,
            read.revision,
            &input("Renamed", Some(path), read.capability_evidence.clone()),
        )
        .await
        .unwrap();
    assert_eq!(renamed.capability_evidence.unsupported, Vec::<Capability>::new());
}

#[tokio::test]
async fn a_profile_saved_before_the_route_existed_reads_patched_copies() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let saved = catalog
        .create_profile(&input("Old", Some(SIRIL), CapabilityEvidence::default()))
        .await
        .unwrap();
    world
        .sql(
            "UPDATE profiles SET capability_evidence = '{\"inputBehavior\":\"unknown\",\"proofs\":[]}' WHERE id = ?1",
            &[&saved.id.to_string()],
        )
        .await;

    let read = catalog.profile(saved.id).await.unwrap();

    assert_eq!(read.correction_route, CorrectionRoute::PatchedCopies);
    assert_eq!(read.capability_evidence.unsupported, Vec::<Capability>::new());
}

#[tokio::test]
async fn no_profile_claims_configuration_without_evidence_or_lists_a_proven_capability() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let claim = CapabilityEvidence {
        correction_route: CorrectionRoute::Configuration,
        ..CapabilityEvidence::default()
    };
    let refused = catalog.create_profile(&input("Tool", None, claim)).await.unwrap_err();
    assert_eq!(refused.code(), LibraryErrorCode::InvalidInput, "{refused:?}");

    let contradiction = CapabilityEvidence {
        proofs: vec![proof(Capability::Layout)],
        unsupported: vec![Capability::Layout],
        ..CapabilityEvidence::default()
    };
    let refused = catalog.create_profile(&input("Tool", None, contradiction)).await.unwrap_err();
    assert_eq!(refused.code(), LibraryErrorCode::InvalidInput, "{refused:?}");
    assert_eq!(catalog.profiles().await.unwrap(), Vec::<Profile>::new());
}

async fn names(world: &World) -> Vec<String> {
    world.catalog().profiles().await.unwrap().into_iter().map(|profile| profile.name).collect()
}

#[tokio::test]
async fn detection_records_each_application_once() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let apps = [detected("Siril", SIRIL), detected("PixInsight", PIXINSIGHT)];

    let first = catalog.record_detected_applications(&apps).await.unwrap();
    let second = catalog.record_detected_applications(&apps).await.unwrap();

    assert_eq!(first.len(), 2);
    assert!(second.is_empty(), "{second:?}");
    assert_eq!(names(&world).await, ["PixInsight", "Siril"]);
    let siril = first.iter().find(|profile| profile.name == "Siril").unwrap();
    assert_eq!(siril.args, Vec::<String>::new());
    assert_eq!(siril.kind, ProfileKind::Siril);
    assert_eq!(siril.correction_route, CorrectionRoute::PatchedCopies);
}

#[tokio::test]
async fn detection_skips_an_executable_or_name_a_profile_already_has() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    catalog
        .create_profile(&input("My Siril", Some(SIRIL), CapabilityEvidence::default()))
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = dir.path().join("pi");
    catalog
        .create_profile(&input(
            "PixInsight",
            Some(elsewhere.to_str().unwrap()),
            CapabilityEvidence::default(),
        ))
        .await
        .unwrap();

    let added = catalog
        .record_detected_applications(&[
            detected("Siril", SIRIL),
            detected("PixInsight", PIXINSIGHT),
        ])
        .await
        .unwrap();

    assert!(added.is_empty(), "{added:?}");
    assert_eq!(names(&world).await, ["My Siril", "PixInsight"]);
}

#[tokio::test]
async fn the_list_holds_the_detected_applications_whichever_read_comes_first() {
    let world = world(ViewMode::Copies).await;
    let apps = [detected("Siril", SIRIL), detected("PixInsight", PIXINSIGHT)];

    // The View's read, first on a fresh catalog.
    let first = world.library.profiles_after_detection(&apps).await.unwrap();
    // Settings: the list read, then the detection's own write.
    let list = world.library.profiles_after_detection(&apps).await.unwrap();
    let recorded = world.catalog().record_detected_applications(&apps).await.unwrap();

    assert_eq!(first.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["PixInsight", "Siril"]);
    assert_eq!(list, first);
    assert!(recorded.is_empty(), "{recorded:?}");
}
