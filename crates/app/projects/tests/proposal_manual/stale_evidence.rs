// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── Stale equipment evidence: the sequence matrix (review r3) ──────────────────

/// One camera and optical profile, for equipment resolutions that resolve
/// them.
async fn kit(w: &World) -> (i64, i64) {
    let pool = w.db.pool();
    let seq = support::insert_sequence(pool).await;
    let camera: i64 = sqlx::query_scalar(
        "INSERT INTO camera (public_id, display_name, created_sequence, created_at)
         VALUES (?, 'cam', ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    let profile: i64 = sqlx::query_scalar(
        "INSERT INTO optical_profile
             (public_id, display_name, representative_focal_length_um,
              representative_raster_width, representative_raster_height,
              created_sequence, created_at)
         VALUES (?, 'scope', 500000, 6000, 4000, ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    (camera, profile)
}

/// Give a session a new accepted equipment resolution on `(camera, profile)`
/// and point its head at it.
async fn equip(w: &World, session: &str, kit: (i64, i64), focal_mm: i64, severity: &str) {
    let (camera, profile) = kit;
    let pool = w.db.pool();
    let session_row = session_row_of(w, session).await;
    let seq = support::insert_sequence(pool).await;
    let previous: Option<i64> = sqlx::query_scalar(
        "SELECT head_resolution_row_id FROM session_equipment_resolution_head
         WHERE session_row_id = ?",
    )
    .bind(session_row)
    .fetch_optional(pool)
    .await
    .unwrap();
    let number: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(revision_number), 0) + 1 FROM session_equipment_resolution
         WHERE session_row_id = ?",
    )
    .bind(session_row)
    .fetch_one(pool)
    .await
    .unwrap();
    let next: i64 = sqlx::query_scalar(
        "INSERT INTO session_equipment_resolution
             (public_id, session_row_id, revision_number, predecessor_resolution_row_id,
              camera_row_id, optical_profile_row_id, focal_length_reported_um,
              comparison_severity, assignment_mode, config_revision_row_id, actor_row_id,
              created_sequence, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'reviewed', ?, ?, ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(session_row)
    .bind(number)
    .bind(previous)
    .bind(camera)
    .bind(profile)
    .bind(focal_mm * 1000)
    .bind(severity)
    .bind(w.cfg)
    .bind(w.actor_row)
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO session_equipment_resolution_head (session_row_id, head_resolution_row_id)
         VALUES (?, ?)
         ON CONFLICT (session_row_id) DO UPDATE
         SET head_resolution_row_id = excluded.head_resolution_row_id,
             head_generation = head_generation + 1",
    )
    .bind(session_row)
    .bind(next)
    .execute(pool)
    .await
    .unwrap();
}

/// A panel's current head as a [`Panel`] source, and its revision number.
async fn head_of(w: &World, p: &Panel) -> (Panel, i64) {
    let (revision, number): (String, i64) = sqlx::query_as(
        "SELECT r.public_id, r.revision_number FROM panel_group g
         JOIN panel_group_revision r ON r.row_id = g.head_revision_row_id
         WHERE g.public_id = ?",
    )
    .bind(&p.group)
    .fetch_one(w.db.pool())
    .await
    .unwrap();
    (Panel { group: p.group.clone(), revision, session: p.session.clone() }, number)
}

/// A `panel_add` of `joining` into `source`'s current head, retiring
/// `joining`'s group, with the given equipment claim.
async fn add_request(w: &World, source: &Panel, joining: &Panel, equipment: &str) -> Value {
    let (head, number) = head_of(w, source).await;
    let mut req = lineage_request(w, &head, joining, "panel_add");
    req["sourceRevisionRefs"][0]["revisionNumber"] = json!(number);
    req["evidence"]["equipment"] = json!(equipment);
    req
}

/// Accept `id` against `source`'s current head.
async fn accept_now(
    w: &World,
    id: &str,
    source: &Panel,
) -> Result<
    contracts_core::sessions::heterogeneity::relations::ProposalAcceptResponse,
    contracts_core::ContractError,
> {
    let (head, _) = head_of(w, source).await;
    relation_proposal_accept(w.db.pool(), &actor(), &accept_request(id, &head, &uid7())).await
}

/// Add `joining` to `source` through an accepted proposal with no claim.
async fn add_member(w: &World, source: &Panel, joining: &Panel) {
    let id = create(w, add_request(w, source, joining, "unknown").await).await;
    accept_now(w, &id, source).await.unwrap();
}

/// A new head revision of `group` with `members` and `representative`,
/// attributed to an existing proposal row.
async fn append_revision(w: &World, group: &Panel, members: &[&str], representative: &str) {
    let pool = w.db.pool();
    let group_row: i64 = sqlx::query_scalar("SELECT row_id FROM panel_group WHERE public_id = ?")
        .bind(&group.group)
        .fetch_one(pool)
        .await
        .unwrap();
    let proposal: i64 = sqlx::query_scalar("SELECT MIN(row_id) FROM relation_proposal")
        .fetch_one(pool)
        .await
        .unwrap();
    let mut rows = Vec::new();
    for (i, m) in members.iter().enumerate() {
        rows.push((session_row_of(w, m).await, i64::try_from(i).unwrap()));
    }
    let rep = session_row_of(w, representative).await;
    let seq = support::insert_sequence(pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let (g, head) = panels::fetch_panel_group_head(&mut tx, group_row).await.unwrap();
    panels::append_panel_revision(
        &mut tx,
        &panels::AppendPanelRevision {
            revision_public_id: &uid7(),
            panel_group_row_id: group_row,
            parent_revision_row_id: head.row_id,
            current_revision_number: head.revision_number,
            members: &rows,
            representative_session_row_id: rep,
            proposal_row_id: proposal,
            evidence_row_id: None,
            config_revision_row_id: w.cfg,
            actor_row_id: w.actor_row,
            reason_code: "test_edit",
            created_sequence: seq,
            created_at: TS,
            expected_head_generation: g.head_generation,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// One edit made between `manual.create` and `accept`.
#[derive(Clone, Copy, Debug)]
enum Edit {
    None,
    /// Review r3 sequence 1: the kept source representative's equipment.
    RepresentativeEquipment,
    MemberEquipment,
    SourceMemberEquipment,
    MemberMetadata,
    SourceMemberAdd,
    SourceMemberRemove,
    SourceRepresentative,
    DonorRevision,
    DonorMemberAdd,
}

/// Every equipment fact a `panel_add` with an `equipment: compatible` claim
/// depends on, edited alone between create and accept, makes accept refuse
/// with `relation_proposal.stale` naming the moved fact, and write nothing.
/// Source A holds sessions A (representative) and C; B joins from its own
/// group, which accept retires. All share one camera, profile and 500 mm.
#[tokio::test]
#[allow(clippy::many_single_char_names)]
async fn accept_refuses_every_stale_equipment_basis_edit() {
    for edit in [
        Edit::None,
        Edit::RepresentativeEquipment,
        Edit::MemberEquipment,
        Edit::SourceMemberEquipment,
        Edit::MemberMetadata,
        Edit::SourceMemberAdd,
        Edit::SourceMemberRemove,
        Edit::SourceRepresentative,
        Edit::DonorRevision,
        Edit::DonorMemberAdd,
    ] {
        let w = world(true).await;
        let k = kit(&w).await;
        let (a, b, c) = (panel(&w).await, panel(&w).await, panel(&w).await);
        for p in [&a, &b, &c] {
            equip(&w, &p.session, k, 500, "normal").await;
        }
        add_member(&w, &a, &c).await;
        let id = create(&w, add_request(&w, &a, &b, "compatible").await).await;
        let a_group = head_of(&w, &a).await.0;
        let b_group = head_of(&w, &b).await.0;
        let moved: (&str, &str) = match edit {
            Edit::None => ("", ""),
            Edit::RepresentativeEquipment => {
                equip(&w, &a.session, k, 900, "red").await;
                ("session", a.session.as_str())
            }
            Edit::MemberEquipment => {
                equip(&w, &b.session, k, 900, "red").await;
                ("session", b.session.as_str())
            }
            Edit::SourceMemberEquipment => {
                equip(&w, &c.session, k, 900, "red").await;
                ("session", c.session.as_str())
            }
            Edit::MemberMetadata => {
                advance_resolution(&w, &b.session).await;
                ("session", b.session.as_str())
            }
            Edit::SourceMemberAdd => {
                let d = panel(&w).await;
                add_member(&w, &a, &d).await;
                ("panel_group", a_group.group.as_str())
            }
            Edit::SourceMemberRemove => {
                append_revision(&w, &a, &[&a.session], &a.session).await;
                ("panel_group", a_group.group.as_str())
            }
            Edit::SourceRepresentative => {
                append_revision(&w, &a, &[&a.session, &c.session], &c.session).await;
                ("panel_group", a_group.group.as_str())
            }
            Edit::DonorRevision => {
                append_revision(&w, &b, &[&b.session], &b.session).await;
                ("panel_group", b_group.group.as_str())
            }
            Edit::DonorMemberAdd => {
                let d = panel(&w).await;
                add_member(&w, &b, &d).await;
                ("panel_group", b_group.group.as_str())
            }
        };
        let before = accept_footprint(&w).await;
        // Accept against the source head the proposal was written for.
        let result = relation_proposal_accept(
            w.db.pool(),
            &actor(),
            &accept_request(&id, &a_group, &uid7()),
        )
        .await;
        if matches!(edit, Edit::None) {
            assert_eq!(result.unwrap().result_counts.retired_group_count, 1);
            continue;
        }
        let err = result.expect_err(&format!("{edit:?} accepted"));
        assert_eq!(err.code, ErrorCode::RelationProposalStale, "{edit:?}");
        let v = serde_json::to_value(&err).unwrap();
        let refs = v["details"]["staleRefs"].as_array().unwrap().clone();
        assert!(
            refs.iter()
                .any(|r| r["entityType"] == json!(moved.0) && r["entityId"] == json!(moved.1)),
            "{edit:?}: {refs:?}"
        );
        assert_eq!(accept_footprint(&w).await, before, "{edit:?} changed rows");
    }
}

/// The kept representative is named in the stored basis, not by the caller.
#[tokio::test]
async fn create_stamps_the_kept_source_representative() {
    let w = world(true).await;
    let k = kit(&w).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    equip(&w, &a.session, k, 500, "normal").await;
    equip(&w, &b.session, k, 500, "normal").await;
    create(&w, add_request(&w, &a, &b, "compatible").await).await;
    let kept: String = sqlx::query_scalar(
        "SELECT s.public_id FROM proposal_session_evidence e JOIN session s ON s.row_id = e.session_row_id
         WHERE e.basis_role = 'kept_representative'",
    )
    .fetch_one(w.db.pool())
    .await
    .unwrap();
    assert_eq!(kept, a.session);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM proposal_donor_revision").await, 1);
}

/// Review r3 sequence 2: B is measured at 500 mm, then changes to 900 mm/red
/// before the unchanged request is submitted. Create checks the compatible
/// claim against the current resolutions (`sessions-groups-proposals.md:663-669`
/// guards evidence at submission) and stores nothing; each other contradiction
/// is refused the same way, and a claim of `unknown` is not checked.
///
/// Review r4: the check reads the stored FR-090 outcome (same camera, same
/// optical profile, severity not `red`) and compares no focal lengths, so a
/// 505 mm session on the 500 mm session's profile (`normal` or `yellow`) is
/// created. A pair on one profile is compatible whatever the focal readings.
#[tokio::test]
#[allow(clippy::many_single_char_names)]
async fn create_refuses_a_compatible_claim_the_current_equipment_contradicts() {
    #[derive(Clone, Copy, Debug)]
    enum Change {
        Same,
        Unknown,
        FocalAndRed,
        /// 500 vs 505 mm, same camera and profile, `normal`.
        Near,
        /// 500 vs 525 mm: exactly 5% from the representative, `normal`.
        FivePercent,
        /// Review band (FR-090 above 5% through 10%): `yellow` is not `red`.
        Yellow,
        /// 900 mm on the same profile at `normal`: the stored outcome rules.
        FarSameProfile,
        Red,
        Camera,
        Profile,
        NoHead,
        RepresentativeRed,
        /// Found by the round-4 adversary: a kept source member that is
        /// neither the representative nor proposed.
        SourceMember,
    }
    for change in [
        Change::Same,
        Change::Unknown,
        Change::FocalAndRed,
        Change::Near,
        Change::FivePercent,
        Change::Yellow,
        Change::FarSameProfile,
        Change::Red,
        Change::Camera,
        Change::Profile,
        Change::NoHead,
        Change::RepresentativeRed,
        Change::SourceMember,
    ] {
        let w = world(true).await;
        let k = kit(&w).await;
        let other = kit(&w).await;
        let (a, b, c) = (panel(&w).await, panel(&w).await, panel(&w).await);
        equip(&w, &a.session, k, 500, "normal").await;
        equip(&w, &c.session, k, 500, "normal").await;
        add_member(&w, &a, &c).await;
        if !matches!(change, Change::NoHead) {
            equip(&w, &b.session, k, 500, "normal").await;
        }
        // Measured above; the request is prepared now, the edit lands next.
        let claim = if matches!(change, Change::Unknown) { "unknown" } else { "compatible" };
        let req = add_request(&w, &a, &b, claim).await;
        match change {
            Change::Same | Change::NoHead => {}
            Change::Unknown | Change::FocalAndRed => equip(&w, &b.session, k, 900, "red").await,
            Change::Near => equip(&w, &b.session, k, 505, "normal").await,
            Change::FivePercent => equip(&w, &b.session, k, 525, "normal").await,
            Change::Yellow => equip(&w, &b.session, k, 540, "yellow").await,
            Change::FarSameProfile => equip(&w, &b.session, k, 900, "normal").await,
            Change::Red => equip(&w, &b.session, k, 500, "red").await,
            Change::Camera => equip(&w, &b.session, (other.0, k.1), 500, "normal").await,
            Change::Profile => equip(&w, &b.session, (k.0, other.1), 500, "normal").await,
            Change::RepresentativeRed => equip(&w, &a.session, k, 500, "red").await,
            Change::SourceMember => equip(&w, &c.session, k, 900, "red").await,
        }
        let before = (
            one(&w, "SELECT COUNT(*) FROM relation_proposal").await,
            one(&w, "SELECT COUNT(*) FROM relation_evidence").await,
        );
        let result = relation_proposal_manual_create(w.db.pool(), &actor(), &parse(req)).await;
        if matches!(
            change,
            Change::Same
                | Change::Unknown
                | Change::Near
                | Change::FivePercent
                | Change::Yellow
                | Change::FarSameProfile
        ) {
            result.unwrap();
            continue;
        }
        let err = result.expect_err(&format!("{change:?} created"));
        assert_eq!(err.code, ErrorCode::ValidationRequestInvalid, "{change:?}");
        let v = serde_json::to_value(&err).unwrap();
        assert_eq!(v["details"]["fields"][0]["field"], json!("evidence.equipment"), "{change:?}");
        let after = (
            one(&w, "SELECT COUNT(*) FROM relation_proposal").await,
            one(&w, "SELECT COUNT(*) FROM relation_evidence").await,
        );
        assert_eq!(after, before, "{change:?} stored rows");
    }
}
