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

    assert_eq!(saved.correction_route, CorrectionRoute::Configuration);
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

#[tokio::test]
async fn a_changed_launch_keeps_the_route_and_unsupported_list() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let evidence = CapabilityEvidence {
        correction_route: CorrectionRoute::Configuration,
        proofs: vec![proof(Capability::Configuration)],
        unsupported: vec![Capability::Layout],
        ..CapabilityEvidence::default()
    };
    let saved =
        catalog.create_profile(&input("Tool", Some(SIRIL), evidence.clone())).await.unwrap();

    let moved = catalog
        .update_profile(saved.id, saved.revision, &input("Tool", Some(PIXINSIGHT), evidence))
        .await
        .unwrap();

    assert_eq!(moved.correction_route, CorrectionRoute::Configuration);
    assert_eq!(moved.capability_evidence.unsupported, vec![Capability::Layout]);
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
    catalog
        .create_profile(&input("PixInsight", Some("/elsewhere/pi"), CapabilityEvidence::default()))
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
