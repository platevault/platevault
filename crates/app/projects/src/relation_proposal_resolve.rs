// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Resolving a manual relation request to stored rows
//! (`relation_proposal.manual.create`): every reference must exist, and every
//! source, subject, member and edge endpoint must sit inside the declared
//! target scope. Unknown references fail with their own contract code; scope
//! breaches are collected as `relation_proposal.invalid_membership` violations.

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    ManualRelationCreateRequest, ManualRelationKind, MosaicEdge, ProposedLineage,
};
use contracts_core::sessions::heterogeneity::shared::{EntityRef, RevisionRef};
use persistence_topology::repositories::mosaics::{self, InsertEdgeEvidence};
use persistence_topology::repositories::relation_proposal_commands as repo;
use serde_json::json;
use sqlx::SqliteConnection;

use crate::group_queries::blocking;
use crate::matching_settings::digest;
use crate::relation_proposals::{
    in_scope, invalid, kind_is_mosaic_lineage, kind_is_panel, panel_in_scope, refuse, stored,
    violation_error, Cmd, Failure, Scope,
};

/// The rows a request names, ready to store with its proposal.
pub struct Created {
    pub parts: repo::ProposalParts,
    /// The newest config revision among the source panel revisions.
    pub max_config_row: i64,
}

struct Resolver<'a> {
    conn: &'a mut SqliteConnection,
    scope: &'a Scope,
    kind: ManualRelationKind,
    parts: repo::ProposalParts,
    violations: Vec<&'static str>,
    max_config: i64,
    /// The source panel revisions, in request order.
    source_panels: Vec<repo::PanelRevisionRef>,
}

fn not_found(code: ErrorCode) -> Failure {
    blocking(code, "not found").into()
}

/// Resolve every reference of `request`.
///
/// # Errors
///
/// An unknown reference fails with its `*.not_found` code; a malformed one with
/// `validation.request_invalid`; a scope breach is a refusal listing violation
/// codes.
pub async fn resolve_parts(
    conn: &mut SqliteConnection,
    request: &ManualRelationCreateRequest,
    scope: &Scope,
    proposal_public_id: &str,
    cmd: &Cmd,
) -> Result<Created, Failure> {
    let mut r = Resolver {
        conn,
        scope,
        kind: request.relation_kind,
        parts: repo::ProposalParts { target_rows: scope.target_rows.clone(), ..Default::default() },
        violations: Vec::new(),
        max_config: 0,
        source_panels: Vec::new(),
    };
    // A panel relation keeps its source panel's scope, so a new association
    // can only come from a mosaic: accept refuses this combination always.
    if kind_is_panel(request.relation_kind) && scope.kind == "new_reviewed_cross_target" {
        r.violations.push("cross_target_panel_unsupported");
    }
    for source in &request.source_revision_refs {
        r.source(source).await?;
    }
    for subject in &request.subject_refs {
        r.subject(subject).await?;
    }
    for member in request.proposed_membership_refs.iter().flatten() {
        r.member(member).await?;
    }
    for edge in request.proposed_edges.iter().flatten() {
        r.edge(edge, cmd).await?;
    }
    let lineage: Vec<ProposedLineage> =
        request.proposed_lineage.iter().flatten().cloned().collect();
    match request.relation_kind {
        ManualRelationKind::PanelMerge | ManualRelationKind::MosaicMerge => {
            let sources: Vec<RevisionRef> = request.source_revision_refs.iter().cloned().collect();
            r.merge_lineage(&sources, &lineage).await?;
        }
        _ if !lineage.is_empty() => {
            return Err(invalid("proposedLineage", "unsupported_for_kind").into());
        }
        _ => {}
    }
    // Mosaic sources carry no panel config: anchor to the newest one.
    if r.max_config == 0 {
        r.max_config = repo::latest_config_revision(r.conn)
            .await?
            .ok_or_else(|| contracts_core::ContractError::internal("no configuration revision"))?;
    }
    r.violations.sort_unstable();
    r.violations.dedup();
    if !r.violations.is_empty() {
        return Err(refuse(
            violation_error(
                ErrorCode::RelationProposalInvalidMembership,
                proposal_public_id,
                &r.violations,
            )?,
            None,
        ));
    }
    Ok(Created { parts: r.parts, max_config_row: r.max_config })
}

/// Sorted, de-duplicated IDs.
fn distinct(mut v: Vec<&str>) -> Vec<&str> {
    v.sort_unstable();
    v.dedup();
    v
}

impl Resolver<'_> {
    /// Whether a session row belongs to the scope by its canonical target.
    fn session_in_scope(&self, target: Option<i64>) -> bool {
        target.is_some_and(|t| self.scope.target_rows.contains(&t))
    }

    async fn source(&mut self, r: &RevisionRef) -> Result<(), Failure> {
        match (r.entity_type.as_str(), kind_is_mosaic_lineage(self.kind)) {
            ("panel_group", false) => {
                let found = repo::panel_revision_ref(
                    self.conn,
                    r.entity_id.as_str(),
                    r.revision_id.as_str(),
                )
                .await?;
                let Some(found) = found else {
                    let known = repo::panel_group_row(self.conn, r.entity_id.as_str()).await?;
                    return Err(not_found(if known.is_some() {
                        ErrorCode::PanelGroupRevisionNotFound
                    } else {
                        ErrorCode::PanelGroupNotFound
                    }));
                };
                if u64::try_from(found.revision_number).ok() != Some(r.revision_number) {
                    return Err(invalid("sourceRevisionRefs.revisionNumber", "mismatch").into());
                }
                let inside = if kind_is_panel(self.kind) {
                    panel_in_scope(self.scope, found.target_row_id, found.association_row_id)
                } else {
                    in_scope(self.scope, found.target_row_id, found.association_row_id)
                };
                if !inside {
                    self.violations.push("source_outside_scope");
                }
                self.max_config = self.max_config.max(found.config_revision_row_id);
                self.parts.panel_revision_inputs.push((found.revision_row_id, "source"));
                self.source_panels.push(found);
            }
            ("mosaic", true) => {
                let found = repo::mosaic_revision_ref(
                    self.conn,
                    r.entity_id.as_str(),
                    r.revision_id.as_str(),
                )
                .await?;
                let Some(found) = found else {
                    let known = repo::mosaic_row(self.conn, r.entity_id.as_str()).await?;
                    return Err(not_found(if known.is_some() {
                        ErrorCode::MosaicRevisionNotFound
                    } else {
                        ErrorCode::MosaicNotFound
                    }));
                };
                if u64::try_from(found.revision_number).ok() != Some(r.revision_number) {
                    return Err(invalid("sourceRevisionRefs.revisionNumber", "mismatch").into());
                }
                if !in_scope(self.scope, found.target_row_id, found.association_row_id) {
                    self.violations.push("source_outside_scope");
                }
                self.parts.mosaic_revision_inputs.push((found.revision_row_id, "source"));
            }
            _ => return Err(invalid("sourceRevisionRefs.entityType", "unsupported").into()),
        }
        Ok(())
    }

    /// A light session by public ID, checked against the scope.
    async fn session(
        &mut self,
        id: &str,
        not_light: &'static str,
        outside: &'static str,
    ) -> Result<i64, Failure> {
        let Some((row, kind, target)) = repo::session_ref(self.conn, id).await? else {
            return Err(not_found(ErrorCode::SessionNotFound));
        };
        if kind != "light" {
            self.violations.push(not_light);
        }
        if !self.session_in_scope(target) {
            self.violations.push(outside);
        }
        Ok(row)
    }

    /// A panel group's head, checked against the scope.
    async fn group_head(
        &mut self,
        id: &str,
        outside: &'static str,
    ) -> Result<repo::PanelRevisionRef, Failure> {
        let Some(head) = repo::panel_head_ref(self.conn, id).await? else {
            return Err(not_found(ErrorCode::PanelGroupNotFound));
        };
        if !in_scope(self.scope, head.target_row_id, head.association_row_id) {
            self.violations.push(outside);
        }
        Ok(head)
    }

    async fn subject(&mut self, s: &EntityRef) -> Result<(), Failure> {
        match s.entity_type.as_str() {
            "session" => {
                let row = self
                    .session(s.entity_id.as_str(), "subject_not_light", "subject_outside_scope")
                    .await?;
                self.parts.session_inputs.push((row, "subject"));
            }
            "panel_group" => {
                let head = self.group_head(s.entity_id.as_str(), "subject_outside_scope").await?;
                self.parts.panel_revision_inputs.push((head.revision_row_id, "subject"));
            }
            _ => return Err(invalid("subjectRefs.entityType", "unsupported").into()),
        }
        Ok(())
    }

    async fn member(&mut self, m: &EntityRef) -> Result<(), Failure> {
        if kind_is_panel(self.kind) {
            if m.entity_type.as_str() != "session" {
                return Err(invalid("proposedMembershipRefs.entityType", "session_required").into());
            }
            let row = self
                .session(m.entity_id.as_str(), "member_not_light", "member_outside_scope")
                .await?;
            // An add or replace names its source group as the destination.
            let destination = match (self.kind, self.source_panels.as_slice()) {
                (ManualRelationKind::PanelAdd | ManualRelationKind::PanelReplace, [one]) => {
                    Some(one.group_row_id)
                }
                _ => None,
            };
            self.parts.panel_memberships.push((destination, row));
        } else {
            if m.entity_type.as_str() != "panel_group" {
                return Err(
                    invalid("proposedMembershipRefs.entityType", "panel_group_required").into()
                );
            }
            let head = self.group_head(m.entity_id.as_str(), "member_outside_scope").await?;
            self.parts.mosaic_memberships.push((None, head.revision_row_id));
        }
        Ok(())
    }

    async fn panel_revision(&mut self, id: &str) -> Result<repo::PanelRevisionRef, Failure> {
        repo::panel_revision_by_public_id(self.conn, id)
            .await?
            .ok_or_else(|| not_found(ErrorCode::PanelGroupRevisionNotFound))
    }

    async fn edge(&mut self, e: &MosaicEdge, cmd: &Cmd) -> Result<(), Failure> {
        if repo::edge_public_id_exists(self.conn, e.edge_id.as_str()).await? {
            return Err(invalid("proposedEdges.edgeId", "already_used").into());
        }
        let left = self.panel_revision(e.left_panel_revision_id.as_str()).await?;
        let right = self.panel_revision(e.right_panel_revision_id.as_str()).await?;
        if left.revision_row_id == right.revision_row_id {
            return Err(invalid("proposedEdges", "endpoints_equal").into());
        }
        if !in_scope(self.scope, left.target_row_id, left.association_row_id)
            || !in_scope(self.scope, right.target_row_id, right.association_row_id)
        {
            self.violations.push("edge_outside_scope");
        }
        // The schema keeps the lower revision row on the left.
        let (lo, hi) = if left.revision_row_id < right.revision_row_id {
            (&left, &right)
        } else {
            (&right, &left)
        };
        let overlap = stored(e.overlap_percent, 10_000.0, "proposedEdges.overlapPercent")?;
        if !(0..=1_000_000).contains(&overlap) {
            return Err(invalid("proposedEdges.overlapPercent", "out_of_range").into());
        }
        let rotation =
            stored(e.residual_sky_rotation_deg, 1e6, "proposedEdges.residualSkyRotationDeg")?;
        let evidence_digest = digest(&json!({
            "left": lo.revision_public_id, "right": hi.revision_public_id,
            "overlapPpm": overlap, "rotationUdeg": rotation, "parity": e.parity_match,
        }));
        // The same measurement of the same pair is one stored row, shared by
        // every proposal that names it.
        let existing = repo::find_edge_evidence(
            self.conn,
            lo.revision_row_id,
            hi.revision_row_id,
            &evidence_digest,
        )
        .await?;
        let row = if let Some(row) = existing {
            row
        } else {
            mosaics::insert_edge_evidence(
                self.conn,
                &InsertEdgeEvidence {
                    public_id: e.edge_id.as_str(),
                    left_panel_revision_row_id: lo.revision_row_id,
                    right_panel_revision_row_id: hi.revision_row_id,
                    overlap_ppm: overlap,
                    centre_separation_udeg: 0,
                    residual_orientation_udeg: rotation,
                    parity_match: e.parity_match,
                    evidence_digest: &evidence_digest,
                    config_revision_row_id: lo
                        .config_revision_row_id
                        .max(hi.config_revision_row_id),
                    evidence_row_id: None,
                    created_sequence: cmd.sequence,
                    created_at: &cmd.at,
                },
            )
            .await?
        };
        self.parts.edges.push(row);
        Ok(())
    }

    /// A merge's lineage (FR-044): every source group or mosaic retires into
    /// one new identity, named here and created on acceptance. The successor
    /// must not exist yet, so it cannot be a predecessor or any other group.
    async fn merge_lineage(
        &mut self,
        sources: &[RevisionRef],
        lineage: &[ProposedLineage],
    ) -> Result<(), Failure> {
        let sources = distinct(sources.iter().map(|s| s.entity_id.as_str()).collect());
        let preds = distinct(lineage.iter().map(|l| l.predecessor_group_id.as_str()).collect());
        let successors = distinct(lineage.iter().map(|l| l.successor_group_id.as_str()).collect());
        if sources.len() < 2 {
            self.violations.push("source_count");
        }
        if preds != sources || lineage.len() != preds.len() {
            self.violations.push("lineage_sources_mismatch");
        }
        let [successor] = successors.as_slice() else {
            self.violations.push("one_successor_required");
            return Ok(());
        };
        let exists = if kind_is_panel(self.kind) {
            repo::panel_group_row(self.conn, successor).await?.is_some()
        } else {
            repo::mosaic_row(self.conn, successor).await?.is_some()
        };
        if exists || sources.contains(successor) {
            self.violations.push("successor_exists");
        }
        self.parts.merge_successor = Some((*successor).to_owned());
        Ok(())
    }
}
