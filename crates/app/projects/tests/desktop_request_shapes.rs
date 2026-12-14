// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The requests the desktop client sends for the proposal commands decode into
//! the contract types and run. The same JSON file is compared with what the
//! client sends by `relationProposalRequests.contract.test.tsx`.

use app_core_projects::relation_proposals::relation_proposal_list;
use contracts_core::sessions::heterogeneity::relations::{
    ManualRelationCreateRequest, ProposalAcceptRequest, ProposalListRequest, ProposalRejectRequest,
};
use persistence_topology::test_support as support;
use serde_json::{json, Value};

fn fixtures() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../apps/desktop/src/features/sessions/__fixtures__/relationProposalRequests.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture file")).unwrap()
}

#[tokio::test]
async fn the_list_requests_decode_and_run() {
    let f = fixtures();
    let db = support::setup_db().await;
    for name in ["default", "filtered"] {
        let request: ProposalListRequest = serde_json::from_value(f["list"][name].clone())
            .unwrap_or_else(|e| panic!("list {name}: {e}"));
        if name == "default" {
            relation_proposal_list(db.pool(), &request).await.unwrap();
        }
    }
}

#[test]
fn a_list_request_without_a_page_does_not_decode() {
    let mut request = fixtures()["list"]["default"].clone();
    request.as_object_mut().unwrap().remove("page");
    assert!(serde_json::from_value::<ProposalListRequest>(request).is_err());
}

#[test]
fn the_manual_create_request_decodes_with_its_source_revisions_and_v7_ids() {
    let f = fixtures();
    let request: ManualRelationCreateRequest =
        serde_json::from_value(f["manualCreate"].clone()).unwrap();
    assert_eq!(request.source_revision_refs.len(), 1);
    assert_eq!(request.expected_matching_settings_revision, 1);
    // The envelope ID must be a UUIDv7: a v4 ID does not decode.
    let mut v4 = f["manualCreate"].clone();
    v4["evidence"]["evidenceId"] = json!("2f1c3b5e-8a4d-4c6f-9b2e-1d3f5a7c9e04");
    assert!(serde_json::from_value::<ManualRelationCreateRequest>(v4).is_err());
    // A request with no source revisions does not decode.
    let mut none = f["manualCreate"].clone();
    none["sourceRevisionRefs"] = json!([]);
    assert!(serde_json::from_value::<ManualRelationCreateRequest>(none).is_err());
}

#[test]
fn the_accept_and_reject_requests_decode_and_an_evidence_id_is_not_a_digest() {
    let f = fixtures();
    serde_json::from_value::<ProposalAcceptRequest>(f["accept"].clone()).unwrap();
    serde_json::from_value::<ProposalRejectRequest>(f["reject"].clone()).unwrap();
    let mut wrong = f["accept"].clone();
    wrong["expectedSourceRevisionSetDigest"] = f["manualCreate"]["evidence"]["evidenceId"].clone();
    assert!(serde_json::from_value::<ProposalAcceptRequest>(wrong).is_err());
}
