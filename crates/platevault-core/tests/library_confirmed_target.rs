//! LIB-FR-05, LIB-AC-39 (D-W153): a confirmed Target whose footprint does not
//! hold the session's pointing is saved, and the session still carries that
//! Target's footprint assessment, so its Target box can show the mismatch.
#![cfg(unix)]

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::path::Path;

use persistence_library::SessionQuery;
use platevault_core::library::Library;
use platevault_core::targets::{user_target, ObjectType, TargetQuery, UserTargetInput, ICRS_FRAME};
use platevault_core::*;
use scan_support::scan_to_end;
use uuid::Uuid;

/// M 31 by OBJECT and pointing, with a field of about half a degree.
fn write_m31_light(path: &Path, start: &str) {
    let start = format!("'{start}'");
    support::fits(
        path,
        &[
            ("IMAGETYP", "'LIGHT'"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "300"),
            ("DATE-OBS", &start),
            ("OBJECT", "'M31'"),
            ("RA", "10.684708"),
            ("DEC", "41.26875"),
            ("FOCALLEN", "1"),
            ("XPIXSZ", "3.76"),
        ],
    )
    .unwrap();
}

/// The footprint verdict of `target`'s assessment, `None` when the session
/// carries no assessment of it: `Some(false)` is the mismatch.
fn footprint(session: &library::LibrarySession, target: Uuid) -> Option<bool> {
    let assessment =
        session.target_assessments.iter().find(|assessment| assessment.candidate.id == target)?;
    assessment.evidence.iter().find_map(|item| match item {
        EvidenceItem::Coordinates { qualified, .. } => Some(*qualified),
        _ => None,
    })
}

async fn confirm(library: &Library, session_id: Uuid, target: Uuid) {
    let catalog = library.catalog();
    let session = catalog.session(session_id).await.unwrap().summary.session;
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    catalog.associate_target(&[expected], target).await.unwrap();
}

#[tokio::test]
async fn a_confirmed_off_field_target_keeps_its_footprint_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    write_m31_light(&root.join("light_1.fits"), "2026-09-12T22:00:00");
    write_m31_light(&root.join("light_2.fits"), "2026-09-12T22:05:00");
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    // M 31 is in My targets: only a library Target associates (J28 S13).
    let query = TargetQuery { text: Some("M31".into()), cone: None, limit: 5 };
    let seed = library.search_targets(&query).await.unwrap();
    let seed = seed.iter().find(|hit| hit.candidate.designation == "M 31").unwrap();
    library.catalog().act_on_target_search_result(&seed.candidate, true).await.unwrap();
    let location = library
        .register_location(NativePath::from_path(&root), "Captures".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
    let session_id = sessions[0].session.id;

    // A saved Target about 15 degrees away (M 33's position), named by no OBJECT.
    let elsewhere = user_target(&UserTargetInput {
        designation: "Elsewhere".into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::Other,
        coordinates: Some(SkyCoordinates {
            ra_deg: 23.462_1,
            dec_deg: 30.659_9,
            frame: ICRS_FRAME.into(),
        }),
    })
    .unwrap();
    let elsewhere = library.catalog().save_target(&elsewhere, None).await.unwrap().candidate;

    // The suggested M 31 holds the pointing: confirming it shows no warning.
    let m31 = library.catalog().session(session_id).await.unwrap().associations;
    let m31 = m31
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .and_then(|association| association.subject_id)
        .expect("M 31 is suggested");
    confirm(&library, session_id, m31).await;
    let read = library.session(session_id).await.unwrap();
    assert_eq!(footprint(&read, m31), Some(true));

    // Confirming the off-field Target stands and carries the mismatch.
    confirm(&library, session_id, elsewhere.id).await;
    let read = library.session(session_id).await.unwrap();
    let target = read
        .detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .unwrap();
    assert_eq!(target.state, AssociationState::Confirmed);
    assert_eq!(target.subject_id, Some(elsewhere.id));
    assert_eq!(
        footprint(&read, elsewhere.id),
        Some(false),
        "the confirmed Target's assessment: {:?}",
        read.target_assessments
    );
}
