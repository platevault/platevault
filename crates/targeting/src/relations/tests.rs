use super::*;
// target-match embeds skymath 0.6; use its re-export so the types match.
use target_match::{skymath as tm_skymath, FootprintProvenance, ImageParity, SkyEllipse};
use tm_skymath::{Angle, Equatorial};

fn edge(left: &str, right: &str) -> MosaicEdge {
    MosaicEdge::new(format!("edge-{left}-{right}"), left, right, format!("evidence-{left}-{right}"))
        .expect("valid edge")
}

fn identified_edge(edge_id: &str, left: &str, right: &str, evidence_id: &str) -> MosaicEdge {
    MosaicEdge::new(edge_id, left, right, evidence_id).expect("valid edge")
}

fn coordinate(ra: f64, dec: f64) -> Equatorial {
    Equatorial::j2000(Angle::from_degrees(ra), Angle::from_degrees(dec)).expect("valid coordinate")
}

fn square(centre_ra: f64, provenance: &str) -> SkyFootprint {
    SkyFootprint::new(
        coordinate(centre_ra, 0.0),
        vec![
            coordinate(centre_ra - 0.5, -0.5),
            coordinate(centre_ra + 0.5, -0.5),
            coordinate(centre_ra + 0.5, 0.5),
            coordinate(centre_ra - 0.5, 0.5),
        ],
        Angle::from_degrees(0.0),
        ImageParity::Direct,
        FootprintProvenance::new(provenance).expect("valid provenance"),
    )
    .expect("valid footprint")
}

#[test]
fn singleton_panel_is_valid_and_stable() {
    let group = PanelGroupRevision::singleton("panel", "r1", "session", 7);
    assert_eq!(group.representative_session_id, "session");
    assert_eq!(group.matching_settings_revision, 7);
    assert_eq!(group.validate(), Ok(()));
}

#[test]
fn current_panel_membership_excludes_duplicates_and_replacements() {
    let first = PanelGroupRevision::singleton("p1", "r1", "old", 1);
    let duplicate = PanelGroupRevision::singleton("p2", "r2", "old", 1);
    assert_eq!(
        PanelGroupRevision::validate_current(&[first.clone(), duplicate], &[]),
        Err(RelationInvariantError::DuplicateCurrentPanelMembership)
    );

    let mut coexist = first;
    coexist.session_ids.insert("new".into());
    assert_eq!(
        PanelGroupRevision::validate_current(&[coexist], &[("old".into(), "new".into())],),
        Err(RelationInvariantError::PredecessorAndReplacementCoexist)
    );
}

#[test]
fn mosaic_requires_connected_exact_members() {
    let panels = BTreeSet::from(["a".into(), "b".into(), "c".into()]);
    assert_eq!(
        validate_mosaic_connectivity(&panels, &[edge("a", "b")]),
        Err(RelationInvariantError::DisconnectedMosaic)
    );
    assert_eq!(validate_mosaic_connectivity(&panels, &[edge("a", "b"), edge("b", "c")]), Ok(()));
}

#[test]
fn mosaic_connectivity_is_edge_order_invariant() {
    let panels = BTreeSet::from(["a".into(), "b".into(), "c".into(), "d".into()]);
    let permutations = [
        vec![edge("a", "b"), edge("b", "c"), edge("c", "d")],
        vec![edge("c", "d"), edge("a", "b"), edge("b", "c")],
        vec![edge("b", "c"), edge("c", "d"), edge("a", "b")],
    ];
    for edges in permutations {
        assert_eq!(validate_mosaic_connectivity(&panels, &edges), Ok(()));
    }
}

#[test]
fn bridge_between_accepted_components_requires_merge_review() {
    let accepted = [edge("a", "b"), edge("c", "d")];
    assert!(edge("b", "c").bridges(&accepted));
    assert!(!edge("a", "b").bridges(&accepted));
    let components =
        [BTreeSet::from(["singleton".into()]), BTreeSet::from(["a".into(), "b".into()])];
    assert!(edge("singleton", "a").bridges_accepted(&components));
}

#[test]
fn bridge_detection_handles_long_components_and_unknown_endpoints() {
    let left: BTreeSet<String> = (0..1_000).map(|index| format!("left-{index}")).collect();
    let right: BTreeSet<String> = (0..1_000).map(|index| format!("right-{index}")).collect();
    let components = [left, right];
    assert!(edge("left-999", "right-999").bridges_accepted(&components));
    assert!(!edge("left-0", "left-999").bridges_accepted(&components));
    assert!(!edge("left-0", "unknown").bridges_accepted(&components));
}

#[test]
fn mosaic_edge_rejects_blank_nested_identifiers() {
    for blank in ["", " ", "\t\n"] {
        assert_eq!(
            MosaicEdge::new(blank, "left", "right", "evidence"),
            Err(RelationInvariantError::BlankMosaicEdgeId)
        );
        assert_eq!(
            MosaicEdge::new("edge", "left", "right", blank),
            Err(RelationInvariantError::BlankEvidenceId)
        );
        assert_eq!(
            MosaicEdge::new("edge", blank, "right", "evidence"),
            Err(RelationInvariantError::BlankPanelRevisionId)
        );
    }

    let nested: Result<Vec<_>, _> =
        [("edge-a", "evidence-a"), ("edge-b", "   "), ("edge-c", "evidence-c")]
            .into_iter()
            .map(|(edge_id, evidence_id)| MosaicEdge::new(edge_id, "left", "right", evidence_id))
            .collect();
    assert_eq!(nested, Err(RelationInvariantError::BlankEvidenceId));
}

#[test]
fn lineage_cycle_is_rejected() {
    let edges = vec![("a".into(), "b".into()), ("b".into(), "a".into())];
    assert_eq!(validate_acyclic_lineage(&edges), Err(RelationInvariantError::LineageCycle));
}

#[test]
fn remembered_rejection_changes_with_material_evidence() {
    let basis = proposal_basis();
    let old = RejectionFingerprint::from_basis(&basis, "e1", 1);
    let changed = RejectionFingerprint::from_basis(&basis, "e2", 1);
    let mut remembered = RememberedRejections::default();
    remembered.remember(old.clone());
    assert!(remembered.suppresses(&old));
    assert!(!remembered.suppresses(&changed));
}

#[test]
fn manual_relation_cannot_be_vacuous() {
    let relation = ManualRelation {
        kind: RelationKind::PanelAdd,
        review_reason: "geometry unavailable".into(),
        target_scope: TargetScope::SameTarget { canonical_target_id: "target".into() },
        source_revision_ids: BTreeSet::from(["r1".into()]),
        subject_ids: BTreeSet::from(["s1".into()]),
        membership_ids: BTreeSet::new(),
        edges: Vec::new(),
        lineage: Vec::new(),
        missing_evidence_codes: BTreeSet::from(["footprint_missing".into()]),
    };
    assert_eq!(relation.validate(), Err(RelationInvariantError::RelationFreeProposal));
}

fn manual_mosaic_edge(subject_ids: BTreeSet<String>, edge: MosaicEdge) -> ManualRelation {
    ManualRelation {
        kind: RelationKind::MosaicEdge,
        review_reason: "reviewed geometry".into(),
        target_scope: TargetScope::SameTarget { canonical_target_id: "target".into() },
        source_revision_ids: BTreeSet::from(["mosaic-r1".into()]),
        subject_ids,
        membership_ids: BTreeSet::new(),
        edges: vec![edge],
        lineage: Vec::new(),
        missing_evidence_codes: BTreeSet::new(),
    }
}

#[test]
fn manual_mosaic_edge_matches_exact_reviewed_subjects() {
    let reviewed = BTreeSet::from(["a".into(), "b".into()]);
    assert_eq!(manual_mosaic_edge(reviewed.clone(), edge("a", "b")).validate(), Ok(()));
    assert_eq!(
        manual_mosaic_edge(reviewed.clone(), edge("a", "a")).validate(),
        Err(RelationInvariantError::InvalidMosaicEdge)
    );
    assert_eq!(
        manual_mosaic_edge(reviewed, edge("a", "outside")).validate(),
        Err(RelationInvariantError::MosaicEdgeOutsideReviewedSubjects)
    );
}

fn populated_manual_relation(kind: RelationKind) -> ManualRelation {
    ManualRelation {
        kind,
        review_reason: "reviewed".into(),
        target_scope: TargetScope::SameTarget { canonical_target_id: "target".into() },
        source_revision_ids: BTreeSet::from(["source".into()]),
        subject_ids: BTreeSet::from(["a".into(), "b".into()]),
        membership_ids: BTreeSet::from(["a".into(), "b".into()]),
        edges: vec![edge("a", "b")],
        lineage: vec![("old".into(), "new".into())],
        missing_evidence_codes: BTreeSet::new(),
    }
}

#[test]
fn every_manual_kind_rejects_its_vacuous_shape() {
    let mut cases = Vec::new();
    for kind in [RelationKind::PanelAdd, RelationKind::PanelReplace] {
        let mut relation = populated_manual_relation(kind);
        relation.membership_ids.clear();
        cases.push(relation);
    }
    for kind in [RelationKind::PanelSplit, RelationKind::PanelMerge] {
        let mut relation = populated_manual_relation(kind);
        relation.lineage.clear();
        cases.push(relation);
    }
    let mut mosaic_create = populated_manual_relation(RelationKind::MosaicCreate);
    mosaic_create.membership_ids = BTreeSet::from(["a".into()]);
    cases.push(mosaic_create);

    let mut mosaic_edge = populated_manual_relation(RelationKind::MosaicEdge);
    mosaic_edge.subject_ids = BTreeSet::from(["a".into()]);
    cases.push(mosaic_edge);

    let mut mosaic_split = populated_manual_relation(RelationKind::MosaicSplit);
    mosaic_split.edges.clear();
    cases.push(mosaic_split);

    let mut mosaic_merge = populated_manual_relation(RelationKind::MosaicMerge);
    mosaic_merge.lineage.clear();
    cases.push(mosaic_merge);

    assert_eq!(cases.len(), 8);
    for relation in cases {
        assert!(relation.validate().is_err(), "accepted invalid {:?}", relation.kind);
    }
}

fn proposal_basis() -> ProposalBasis {
    ProposalBasis {
        kind: RelationKind::MosaicMerge,
        target_scope: TargetScope::SameTarget { canonical_target_id: "target".into() },
        source_revision_ids: BTreeSet::from(["source-a".into(), "source-b".into()]),
        subject_ids: BTreeSet::from(["a".into(), "b".into(), "c".into()]),
        membership_ids: BTreeSet::from(["a".into(), "b".into(), "c".into()]),
        edges: vec![edge("a", "b"), edge("b", "c")],
        lineage: vec![("old-a".into(), "new".into()), ("old-b".into(), "new".into())],
    }
}

#[test]
fn canonical_proposal_fingerprint_is_reorder_stable() {
    let basis = proposal_basis();
    let mut reordered = basis.clone();
    reordered.edges.reverse();
    reordered.lineage.reverse();
    assert_eq!(basis.fingerprint("evidence-1", 7), reordered.fingerprint("evidence-1", 7));
}

#[test]
fn canonical_proposal_fingerprint_normalizes_undirected_edges_and_duplicates() {
    let mut forward = proposal_basis();
    forward.edges = vec![identified_edge("edge", "a", "b", "evidence")];

    let mut reversed = forward.clone();
    reversed.edges = vec![
        identified_edge("edge", "b", "a", "evidence"),
        identified_edge("edge", "a", "b", "evidence"),
    ];
    assert_eq!(
        forward.fingerprint("evidence-revision", 7),
        reversed.fingerprint("evidence-revision", 7)
    );
}

#[test]
fn canonical_proposal_fingerprint_keeps_lineage_directed() {
    let forward = proposal_basis();
    let mut reversed = forward.clone();
    reversed.lineage = forward
        .lineage
        .iter()
        .map(|(predecessor, successor)| (successor.clone(), predecessor.clone()))
        .collect();
    assert_ne!(
        forward.fingerprint("evidence-revision", 7),
        reversed.fingerprint("evidence-revision", 7)
    );
}

#[test]
fn canonical_proposal_fingerprint_changes_with_relevant_inputs() {
    let basis = proposal_basis();
    let original = basis.fingerprint("evidence-1", 7);
    assert_ne!(original, basis.fingerprint("evidence-2", 7));
    assert_ne!(original, basis.fingerprint("evidence-1", 8));

    let mut changed_membership = basis;
    changed_membership.membership_ids.insert("d".into());
    assert_ne!(original, changed_membership.fingerprint("evidence-1", 7));
}

#[test]
fn stale_proposal_revision_is_rejected_without_mutation() {
    let fingerprint = proposal_basis().fingerprint("evidence-1", 7);
    let mut proposal = RelationProposal::pending(3, fingerprint.clone());
    assert_eq!(
        proposal.validate_pending(2, &fingerprint),
        Err(RelationInvariantError::StaleProposalRevision)
    );
    assert_eq!(
        proposal.validate_pending(3, "changed"),
        Err(RelationInvariantError::StaleProposalBasis)
    );
    assert_eq!(proposal.mark_stale(2), Err(RelationInvariantError::StaleProposalRevision));
    assert_eq!(proposal.state, ProposalState::Pending);
    assert_eq!(proposal.revision, 3);

    assert_eq!(proposal.mark_stale(3), Ok(()));
    assert_eq!(proposal.state, ProposalState::Stale);
    assert_eq!(proposal.revision, 4);
    assert_eq!(
        proposal.validate_pending(4, &fingerprint),
        Err(RelationInvariantError::ProposalNotPending)
    );
}

#[test]
fn proposal_revision_overflow_fails_without_partial_state_change() {
    let mut proposal = RelationProposal::pending(u64::MAX, "basis");
    assert_eq!(
        proposal.mark_stale(u64::MAX),
        Err(RelationInvariantError::ProposalRevisionExhausted)
    );
    assert_eq!(proposal.state, ProposalState::Pending);
    assert_eq!(proposal.revision, u64::MAX);
}

#[test]
fn point_in_uncaptured_gap_is_excluded() {
    let union = CapturedMosaic::new(&[square(8.0, "left"), square(12.0, "right")])
        .expect("valid disconnected union");
    assert_eq!(union.component_count(), 2);
    assert_eq!(
        union.measure(ObjectShape::Point(coordinate(10.0, 0.0))).expect("coverage measurement"),
        None
    );
    let captured = union
        .measure(ObjectShape::Point(coordinate(8.0, 0.0)))
        .expect("coverage measurement")
        .expect("captured point");
    assert_eq!(captured.state, MosaicObjectCoverage::Full);
    assert_eq!(captured.panel_evidence_ids, BTreeSet::from(["left".into()]));

    let spanning = SkyEllipse::new(
        coordinate(10.0, 0.0),
        Angle::from_degrees(3.0),
        Angle::from_degrees(0.25),
        Angle::from_degrees(90.0),
        128,
    )
    .expect("valid extended object");
    let extended = union
        .measure(ObjectShape::Ellipse(&spanning))
        .expect("coverage measurement")
        .expect("panels intersect extended object");
    assert_eq!(extended.state, MosaicObjectCoverage::Partial);
    assert_eq!(extended.panel_evidence_ids, BTreeSet::from(["left".into(), "right".into()]));
}

#[test]
fn forward_only_lineage_is_acyclic_across_sampled_sizes() {
    for node_count in 1_usize..128 {
        let edges: Vec<(String, String)> = (0..node_count.saturating_sub(1))
            .map(|index| (format!("n{index}"), format!("n{}", index + 1)))
            .collect();
        assert_eq!(validate_acyclic_lineage(&edges), Ok(()));
    }
}
