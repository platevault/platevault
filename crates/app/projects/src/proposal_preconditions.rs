// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The preconditions the relation proposal commands guard
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! Each guard is one function that runs on the caller's connection, inside
//! the command's `BEGIN IMMEDIATE` transaction, and refuses with its own
//! error: a refusal names the one invariant that failed. A command runs only
//! the guards its contract lists; `relation_proposal.manual.create` and
//! `relation_proposal.accept` compose them in their own order.
//!
//! The guards that read return `Result<Result<T, ContractError>, ContractError>`
//! like the commands: the outer `Err` is a storage failure (rolls back), the
//! inner `Err` a refusal to record.
//!
//! ## Freshness model (FR-048)
//!
//! A panel proposal's equipment evidence compares sessions; it depends on
//! these facts, which `relation_proposal.manual.create` stamps and
//! `relation_proposal.accept` rechecks inside its `BEGIN IMMEDIATE`
//! transaction before any write:
//!
//! | Fact | Stamped as | Refusal at accept |
//! | --- | --- | --- |
//! | each source panel revision | `proposal_panel_revision_input` | [`source_head`]: `relation_proposal.stale`, `panel_group` ref |
//! | each donor group's head (a lineage predecessor the accept retires) | `proposal_donor_revision` | [`donor_heads`]: `relation_proposal.stale`, `panel_group` ref |
//! | the kept source representative | `proposal_session_evidence`, role `kept_representative` | [`kept_representative`]: `relation_proposal.stale`, `session` ref |
//! | the metadata- and equipment-resolution heads of the kept representative, every proposed member, every subject, every other source member and every donor member | `proposal_session_evidence` | [`session_evidence`]: `relation_proposal.stale`, `session` ref |
//!
//! Adding or removing a member of a source or donor group, or changing its
//! representative, writes a new head revision; a session's equipment or
//! metadata change moves its resolution head. Each edit between create and
//! accept therefore moves one stamped fact.
//!
//! Create itself guards the time between measurement and submission:
//! [`equipment_claim`] refuses an `equipment: compatible` claim that the
//! current resolutions of the sessions the accepted revision holds contradict,
//! as [`settings_revision`] refuses evidence measured under other settings
//! (`sessions-groups-proposals.md:663-669`).

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::shared::ContractRange;
use contracts_core::sessions::heterogeneity::FiniteDecimal;
use contracts_core::{ContractError, FieldError};
use persistence_topology::repositories::panels::{self, PanelGroupRevisionRow, PanelGroupRow};
use persistence_topology::repositories::proposal_writes::{self as w, RotationRange};
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use crate::group_queries::{blocking, storage};

type Checked<T> = Result<Result<T, ContractError>, ContractError>;

/// Field paths are part of the refusal: `validation.request_invalid` with one
/// field error.
pub fn invalid(field: &str, reason: &str) -> ContractError {
    ContractError::request_invalid(vec![FieldError {
        field: field.to_owned(),
        code: reason.to_owned(),
        message: "Request is invalid.".to_owned(),
    }])
}

/// `value * scale`, rounded, as a stored integer.
#[allow(clippy::cast_possible_truncation)]
pub fn scaled(value: f64, scale: f64, field: &str) -> Result<i64, ContractError> {
    let scaled = (value * scale).round();
    if scaled.abs() > 9.0e15 {
        return Err(invalid(field, "out_of_range"));
    }
    Ok(scaled as i64)
}

/// `relation_proposal.invalid_membership` with up to 100 violations.
pub fn membership_refused(proposal_id: Option<&str>, violations: &[Value]) -> ContractError {
    let violations: Vec<&Value> = violations.iter().take(100).collect();
    blocking(ErrorCode::RelationProposalInvalidMembership, "membership violates the rules")
        .with_details(json!({ "proposalId": proposal_id, "violations": violations }))
}

/// `relation_proposal.stale` with up to 100 `RevisionRef`s.
pub fn stale(proposal_id: &str, refs: &[Value]) -> ContractError {
    blocking(ErrorCode::RelationProposalStale, "a referenced revision changed").with_details(
        json!({
            "proposalId": proposal_id,
            "staleRefCount": refs.len(),
            "staleRefs": refs.iter().take(100).collect::<Vec<_>>(),
            "truncated": refs.len() > 100,
        }),
    )
}

fn panel_ref(group: &PanelGroupRow, revision: &PanelGroupRevisionRow) -> Value {
    json!({
        "entityType": "panel_group",
        "entityId": group.public_id,
        "revisionId": revision.public_id,
        "revisionNumber": revision.revision_number,
    })
}

// ── manual.create ────────────────────────────────────────────────────────────

/// Guard: a reference names the entity type its position takes, so its ID is
/// never looked up in another entity's table.
pub fn entity_type(field: &str, actual: &str, expected: &str) -> Result<(), ContractError> {
    if actual == expected {
        Ok(())
    } else {
        Err(invalid(field, "entity_type_unsupported"))
    }
}

/// Guard: `expectedMatchingSettingsRevision` equals the accepted settings
/// revision the envelope is stamped with. Refuses with the matching-settings
/// stale error.
pub fn settings_revision(expected: u64, head_revision: i64) -> Result<(), ContractError> {
    let actual = u64::try_from(head_revision).map_err(|_| ContractError::internal("revision"))?;
    if actual == expected {
        return Ok(());
    }
    Err(crate::matching_settings::stale(expected, actual)?)
}

/// Guard: the allowed residual rotation ranges, in stored micro degrees with
/// their endpoint flags. A range must hold at least one value: `min < max`,
/// or `min == max` closed at both ends.
pub fn rotation_ranges(
    ranges: &[ContractRange<FiniteDecimal>],
) -> Result<Vec<RotationRange>, ContractError> {
    const FIELD: &str = "evidence.allowedResidualRotationRangesDeg";
    let mut stored = Vec::with_capacity(ranges.len());
    for range in ranges {
        let lower = scaled(range.min.get(), 1e6, FIELD)?;
        let upper = scaled(range.max.get(), 1e6, FIELD)?;
        if lower > upper {
            return Err(invalid(FIELD, "inverted"));
        }
        if lower == upper && !(range.min_inclusive && range.max_inclusive) {
            return Err(invalid(FIELD, "empty"));
        }
        stored.push(RotationRange {
            lower_udeg: lower,
            upper_udeg: upper,
            lower_inclusive: range.min_inclusive,
            upper_inclusive: range.max_inclusive,
        });
    }
    Ok(stored)
}

/// Guard: an `equipment: compatible` claim holds for the current accepted
/// equipment resolutions of `reference` (the kept representative, or the
/// first member when the kind keeps none) and every other session the
/// accepted revision holds (`compared`: the proposed members and, for
/// `panel_add`, the kept source members): each has a head with a camera and
/// an optical profile, both equal to the reference's, and none is `red`.
/// Refuses with `validation.request_invalid` on `evidence.equipment`.
///
/// The focal length is not compared here. FR-090 (`spec.md:480-485`) already
/// folds a reading within 5% of the immutable profile representative into the
/// same optical profile; the head's `optical_profile_row_id` and
/// `comparison_severity` record that outcome, and FR-021 (`spec.md:318-320`)
/// asks only for compatible equipment, so a 500 mm and a 505 mm session on
/// one profile are compatible. Only `red` marks a pair incompatible: `yellow`
/// (review) does not.
///
/// shortcut: this reads the stored FR-090 outcome and does not recompute it
/// from the focal lengths; no such resolver is in the tree yet. When it
/// lands, it owns the tolerance and this guard needs no change.
pub async fn equipment_claim(
    conn: &mut SqliteConnection,
    reference: i64,
    members: &[i64],
) -> Checked<()> {
    let contradicted = || Ok(Err(invalid("evidence.equipment", "contradicts_current_equipment")));
    let Some(basis) = w::session_equipment_facts(conn, reference).await.map_err(storage)? else {
        return contradicted();
    };
    if basis.camera_row_id.is_none()
        || basis.optical_profile_row_id.is_none()
        || basis.comparison_severity == "red"
    {
        return contradicted();
    }
    for member in members {
        let facts = w::session_equipment_facts(conn, *member).await.map_err(storage)?;
        let Some(facts) = facts else { return contradicted() };
        if facts.camera_row_id != basis.camera_row_id
            || facts.optical_profile_row_id != basis.optical_profile_row_id
            || facts.comparison_severity == "red"
        {
            return contradicted();
        }
    }
    Ok(Ok(()))
}

// ── Both commands ────────────────────────────────────────────────────────────

/// The target scope a proposal declares.
pub struct Scope<'a> {
    pub targets: &'a [i64],
    pub association: Option<i64>,
}

/// A source, subject, member or lineage endpoint and where it belongs.
pub struct Scoped {
    pub reference: String,
    pub target: Option<i64>,
    pub association: Option<i64>,
}

/// Guard: every reference belongs to the declared scope: its canonical
/// target is one of the scope's, or it is of the scope's association.
pub fn target_scope(
    proposal_id: Option<&str>,
    scope: &Scope<'_>,
    refs: &[Scoped],
) -> Result<(), ContractError> {
    let violations: Vec<Value> = refs
        .iter()
        .filter(|r| {
            let by_target = r.target.is_some_and(|t| scope.targets.contains(&t));
            let by_association = r.association.is_some() && r.association == scope.association;
            !(by_target || by_association)
        })
        .map(|r| json!({ "ref": r.reference, "reason": "outside_target_scope" }))
        .collect();
    if violations.is_empty() {
        Ok(())
    } else {
        Err(membership_refused(proposal_id, &violations))
    }
}

/// A session as a [`Scoped`] reference.
pub async fn scoped_session(
    conn: &mut SqliteConnection,
    session_row: i64,
    session_id: &str,
) -> Result<Scoped, ContractError> {
    Ok(Scoped {
        reference: session_id.to_owned(),
        target: w::session_target_row(conn, session_row).await.map_err(storage)?,
        association: None,
    })
}

// ── accept ───────────────────────────────────────────────────────────────────

/// Guard: the source revision is still its group's accepted head, and the
/// group is active. Returns the group and its head.
pub async fn source_head(
    conn: &mut SqliteConnection,
    proposal_id: &str,
    source_revision_row: i64,
) -> Checked<(PanelGroupRow, PanelGroupRevisionRow)> {
    let source =
        panels::fetch_panel_revision_by_row_id(conn, source_revision_row).await.map_err(storage)?;
    let (group, head) =
        panels::fetch_panel_group_head(conn, source.panel_group_row_id).await.map_err(storage)?;
    if group.status != "active" || head.row_id != source_revision_row {
        return Ok(Err(stale(proposal_id, &[panel_ref(&group, &source)])));
    }
    Ok(Ok((group, head)))
}

/// Guard (FR-048): every donor group (a lineage predecessor) is active and
/// keeps the head revision stamped when the proposal was written; a donor
/// with no stamp is stale too.
pub async fn donor_heads(
    conn: &mut SqliteConnection,
    proposal_id: &str,
    lineage: &[(i64, i64)],
    stamped: &[(i64, i64)],
) -> Checked<()> {
    let mut refs = Vec::new();
    for (donor, _) in lineage {
        let (group, head) = panels::fetch_panel_group_head(conn, *donor).await.map_err(storage)?;
        let kept = stamped.iter().any(|(g, r)| g == donor && *r == head.row_id);
        if group.status != "active" || !kept {
            refs.push(panel_ref(&group, &head));
        }
    }
    if refs.is_empty() {
        Ok(Ok(()))
    } else {
        Ok(Err(stale(proposal_id, &refs)))
    }
}

/// Guard (FR-048): the representative the accepted revision keeps is the
/// one stamped `kept_representative` when the proposal was written.
pub async fn kept_representative(
    conn: &mut SqliteConnection,
    proposal_id: &str,
    stamped: &[w::SessionStamp],
    chosen: i64,
) -> Checked<()> {
    if stamped.iter().any(|s| s.basis_role == "kept_representative" && s.session_row_id == chosen) {
        return Ok(Ok(()));
    }
    let id = w::session_public_id(conn, chosen).await.map_err(storage)?;
    Ok(Err(stale(proposal_id, &[json!({ "entityType": "session", "entityId": id })])))
}

/// Guard (FR-048): every basis session keeps the metadata- and
/// equipment-resolution heads stamped when the proposal was written. A
/// referenced session with no stamp is stale too. The stale ref carries the
/// revision of the head that moved, metadata first.
pub async fn session_evidence(
    conn: &mut SqliteConnection,
    proposal_id: &str,
    referenced: &[(i64, String)],
    stamped: &[w::SessionStamp],
) -> Checked<()> {
    let mut sessions: Vec<(i64, &str)> =
        stamped.iter().map(|s| (s.session_row_id, s.session_public_id.as_str())).collect();
    for (row, id) in referenced {
        if !sessions.iter().any(|(r, _)| r == row) {
            sessions.push((*row, id.as_str()));
        }
    }
    let mut refs = Vec::new();
    for (row, id) in sessions {
        let metadata = w::session_resolution_head(conn, row).await.map_err(storage)?;
        let equipment = w::session_equipment_head(conn, row).await.map_err(storage)?;
        let stamp = stamped
            .iter()
            .find(|s| s.session_row_id == row)
            .map(|s| (s.resolution_row_id, s.equipment_resolution_row_id));
        let revision = match stamp {
            Some((m, e)) if m == metadata && e == equipment => continue,
            Some((m, _)) if m == metadata => match equipment {
                Some(r) => w::equipment_resolution_revision(conn, r).await.map_err(storage)?,
                None => None,
            },
            _ => match metadata {
                Some(r) => w::resolution_revision(conn, r).await.map_err(storage)?,
                None => None,
            },
        };
        let mut r = json!({ "entityType": "session", "entityId": id });
        if let Some((revision_id, number)) = revision {
            r["revisionId"] = json!(revision_id);
            r["revisionNumber"] = json!(number);
        }
        refs.push(r);
    }
    if refs.is_empty() {
        Ok(Ok(()))
    } else {
        Ok(Err(stale(proposal_id, &refs)))
    }
}

/// Guard (FR-046): the accepted membership holds no superseded session
/// together with its replacement.
pub async fn no_supersession_pair(
    conn: &mut SqliteConnection,
    proposal_id: &str,
    members: &[i64],
) -> Checked<()> {
    let pairs = w::superseded_pairs(conn, members).await.map_err(storage)?;
    if pairs.is_empty() {
        return Ok(Ok(()));
    }
    let mut violations = Vec::new();
    for (predecessor, _) in pairs {
        let id = w::session_public_id(conn, predecessor).await.map_err(storage)?;
        violations.push(json!({ "ref": id, "reason": "superseded_with_replacement" }));
    }
    Ok(Err(membership_refused(Some(proposal_id), &violations)))
}
