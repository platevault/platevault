// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Sessions filters "Needs a Target", "Needs review", "Not in any
//! Project" and "Needs calibration", their counts, and a session row's Create Project and Add to
//! Project (LIB-FR-17, PRJ-FR-08, PRJ-FR-19, D-W59). The filters are derived
//! on read from current associations, the sessions Projects hold
//! (`project_sessions`) and session calibration. A session has a Target here
//! exactly when readiness says so: a user confirmation or the one current
//! Target holding its pointing ([`current_target_association`], D-W124); an
//! ambiguous pointing needs a Target. Both row actions hold the session through the
//! membership add ([`project_inputs::add_members`]), which admits it and
//! appends its Target and rig ([`append_target_and_rig`]): only a session
//! whose calibration is settled joins, and a refusal writes nothing.

use std::collections::{BTreeSet, HashMap, HashSet};

use platevault_model::{
    AddedRig, ApplicableQuality, Asset, ExpectedSession, LibraryError, Project, ProjectAdded,
    ProjectAddition, ProjectInput, Revision, Session, SessionFilterCounts, SessionIntake,
    SessionReadiness, SubjectInput,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

#[cfg(doc)]
use super::admission::current_target_association;
use super::admission::{self, CurrentTargets};
use super::project_inputs::{self, NewGroup, SessionAdd};
use super::projects::{
    commit_revision, insert_project, insert_project_created, load_project, require_project,
};
use super::{
    calibration, check_expected_sessions, lineage_successors, listed_sessions, load_assets,
    load_equipment, load_session_row, load_target, parse_uuid, revision, storage_overview,
    CaptureView, Catalog, Members, Result, SessionFilter, SourceProbe,
};

/// Sessions a Project holds (PRJ-FR-19): a session is in no Project until
/// one adds it, whatever its lifecycle; matching a Project's subjects and
/// rigs only makes it a suggestion.
const IN_A_PROJECT: &str = "SELECT DISTINCT session_id FROM project_sessions";

impl Catalog {
    /// The lengths of the "Needs a Target", "Needs review", "Not in any
    /// Project" and "Needs calibration" lists over the default Sessions scope, from one catalog
    /// snapshot, after the Needs calibration sessions' drifted pins are hashed
    /// ([`Catalog::hash_queued_drift`]); nothing else is written. `probe`
    /// revalidates the live root around each read.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn session_filter_counts<P: SourceProbe>(
        &self,
        probe: P,
    ) -> Result<SessionFilterCounts> {
        self.hash_queued_drift(probe).await?;
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let listed = listed_sessions(&mut snapshot, false, None, Members::Live).await?;
        let queue = calibration::calibration_queue(&mut snapshot, &listed).await?;
        let needs_calibration = u64::try_from(queue.len()).unwrap_or(u64::MAX);
        let counts = filter_counts(&mut snapshot, &listed, needs_calibration).await?;
        snapshot.rollback().await?;
        Ok(counts)
    }

    /// How many of a Project's candidate sessions are in the Library's Needs
    /// review queue (PRJ-FR-18 rule 1, LIB-FR-17, LIB-FR-20), each once: the
    /// default Sessions scope's live sessions, kept to the Project's
    /// candidates and read through [`review_queue`], the one predicate the
    /// Needs review filter and its count use. A session stays counted until
    /// its review is finished.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` when the
    /// catalog cannot be read.
    pub async fn candidate_sessions_needing_review(&self, project_id: Uuid) -> Result<u64> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        require_project(&mut snapshot, project_id).await?;
        let candidates: HashSet<Uuid> = super::projects::candidates(&mut snapshot, project_id)
            .await?
            .into_iter()
            .map(|candidate| candidate.session_id)
            .collect();
        let mut listed = listed_sessions(&mut snapshot, false, None, Members::Live).await?;
        listed.retain(|id| candidates.contains(id));
        let standing = Standing::read(&mut snapshot, &listed).await?;
        let queue = review_queue(&mut snapshot, &standing, listed).await?;
        snapshot.rollback().await?;
        Ok(u64::try_from(queue.len()).unwrap_or(u64::MAX))
    }

    /// Create Project's prefill from a session: named after its confirmed
    /// Target or the one current Target holding its pointing, which is the
    /// one subject, with its confirmed rig when it has
    /// one. Nothing is saved.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `Conflict` for a superseded one;
    /// `InvalidInput` when it has no confirmed Target or its pointing is
    /// ambiguous.
    pub async fn project_prefill(&self, session_id: Uuid) -> Result<ProjectInput> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis = SessionBasis::read(&mut snapshot, session_id).await?;
        let target = load_target(&mut snapshot, basis.target_id).await?;
        snapshot.rollback().await?;
        Ok(ProjectInput {
            name: target.candidate.designation,
            notes: None,
            subjects: vec![SubjectInput { target_id: basis.target_id, name: None }],
            rig_ids: basis.rig_id.into_iter().collect(),
            goals: Vec::new(),
        })
    }

    /// What Add to Project would add to `project_id` for the session, with the
    /// note naming a rig it adds (D-W59). Nothing is saved.
    ///
    /// # Errors
    /// `NotFound` for an unknown session or Project; `Conflict` for a
    /// superseded session; `InvalidInput` when it has no confirmed Target.
    pub async fn preview_project_addition(
        &self,
        session_id: Uuid,
        project_id: Uuid,
    ) -> Result<ProjectAddition> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis = SessionBasis::read(&mut snapshot, session_id).await?;
        let addition = addition(&mut snapshot, &basis, project_id).await?;
        snapshot.rollback().await?;
        Ok(addition)
    }

    /// The session's current Target ([`current_target_association`]), the
    /// one every membership add must name. `None` without one. Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown session.
    pub async fn session_current_target(&self, session_id: Uuid) -> Result<Option<Uuid>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let targets = CurrentTargets::read(&mut snapshot).await?;
        let current = admission::session_target(&mut snapshot, session_id, &targets).await?;
        snapshot.rollback().await?;
        Ok(current.target())
    }

    /// Add to Project from a session row (PRJ-FR-08, PRJ-FR-19): the session
    /// joins whole through the membership add, which admits it and adds its
    /// confirmed Target as the Project's last subject unless it is one and
    /// its confirmed rig as the last rig when the Project lacks it, all in
    /// one Project revision. `groups` and `adds` are core's placement of this
    /// one session. It commits only on `expected`, `expected_revision` and the
    /// previewed Target (`target_id`, and whether it `adds_subject`), and
    /// returns what it added.
    ///
    /// # Errors
    /// `Conflict` for a stale Project revision or a session whose grouping or
    /// decisions changed since `expected`; `StalePrefill` when the session's
    /// current Target, re-read in this write, is not `target_id` or the write
    /// would not add the subjects the preview showed; `NotFound` for an
    /// unknown session, Project or group; `InvalidInput` for an add of any
    /// other session, and as [`Catalog::add_project_sessions`] for every
    /// admission blocker.
    pub async fn add_session_to_project(
        &self,
        expected: &ExpectedSession,
        project_id: Uuid,
        expected_revision: Revision,
        target_id: Uuid,
        adds_subject: bool,
        groups: &[NewGroup],
        adds: &[SessionAdd],
    ) -> Result<ProjectAdded> {
        require_only(expected, target_id, adds)?;
        let added = write_txn!(self, |conn| {
            let next = project_inputs::begin_edit(conn, project_id, expected_revision).await?;
            check_expected_sessions(conn, std::slice::from_ref(expected)).await?;
            require_current_target(conn, expected.session_id, target_id).await?;
            let basis = SessionBasis::read(conn, expected.session_id).await?;
            let addition = addition(conn, &basis, project_id).await?;
            if addition.adds_subject != adds_subject {
                return Err(LibraryError::StalePrefill {
                    session_id: expected.session_id,
                    current: Some(addition.target_id),
                });
            }
            project_inputs::add_members(conn, project_id, groups, adds).await?;
            commit_revision(conn, project_id, next).await?;
            ProjectAdded { project: load_project(conn, project_id).await?, addition }
        });
        Ok(added)
    }

    /// Create Project from a session row (LIB-FR-17, PRJ-FR-01): a new open
    /// Project from `input`, prefilled by [`Catalog::project_prefill`],
    /// holding the session whole through the membership add, all at its
    /// first revision. Like Add to Project it holds only a session admission
    /// lets join; otherwise no Project is saved. `groups` and `adds` are
    /// core's placement of this one session in a Project with no groups.
    ///
    /// # Errors
    /// As [`Catalog::create_project`], and as
    /// [`Catalog::add_session_to_project`] for the session; `StalePrefill`
    /// when the session's current Target, re-read in this write, is not the
    /// prefill's `target_id` or not one of `input`'s subjects.
    pub async fn create_project_with_session(
        &self,
        input: &ProjectInput,
        target_id: Uuid,
        expected: &ExpectedSession,
        groups: &[NewGroup],
        adds: &[SessionAdd],
    ) -> Result<Project> {
        require_only(expected, target_id, adds)?;
        let project = write_txn!(self, |conn| {
            check_expected_sessions(conn, std::slice::from_ref(expected)).await?;
            require_current_target(conn, expected.session_id, target_id).await?;
            if !input.subjects.iter().any(|subject| subject.target_id == target_id) {
                return Err(LibraryError::StalePrefill {
                    session_id: expected.session_id,
                    current: Some(target_id),
                });
            }
            let id = insert_project(conn, input).await?;
            project_inputs::add_members(conn, id, groups, adds).await?;
            let project = load_project(conn, id).await?;
            let row = insert_project_created(conn, &project).await?;
            (project, row)
        });
        let (project, row) = project;
        self.announce_edit(Some(&row));
        Ok(project)
    }
}

/// The session's current Target, re-read in the write's snapshot
/// ([`current_target_association`]), must be the one the preview or prefill
/// resolved: a Target edit since then (D-W124) need not change the session's
/// revisions, so `ExpectedSession` cannot catch it.
pub async fn require_current_target(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    target_id: Uuid,
) -> Result<()> {
    let targets = CurrentTargets::read(conn).await?;
    let current = admission::session_target(conn, session_id, &targets).await?.target();
    match current {
        Some(target) if target == target_id => Ok(()),
        current => Err(LibraryError::StalePrefill { session_id, current }),
    }
}

/// Every add still stands on the decision revision the user saw, in the
/// caller's transaction: the whole batch is refused on the first session a
/// decision has moved since its preview, and none joins. A superseded
/// session is left to the admission rule, which names its successors.
///
/// # Errors
/// `Conflict` naming the stale session with its current decision revision;
/// `NotFound` for a session that no longer exists.
pub async fn require_current_decisions(
    conn: &mut SqliteConnection,
    adds: &[SessionAdd],
) -> Result<()> {
    for add in adds {
        let row = load_session_row(conn, add.session_id).await?;
        if row.superseded_by.is_none() && row.session.decision_revision != add.decision_revision {
            return Err(LibraryError::Conflict {
                id: add.session_id,
                current: row.session.decision_revision,
                successors: Vec::new(),
            });
        }
    }
    Ok(())
}

/// A session row adds its one session, the one it was read for, on the
/// Target the preview or prefill resolved.
fn require_only(expected: &ExpectedSession, target_id: Uuid, adds: &[SessionAdd]) -> Result<()> {
    match adds {
        [add] if add.session_id == expected.session_id && add.target_id == target_id => Ok(()),
        _ => Err(LibraryError::InvalidInput(format!(
            "a session row adds only its session {}",
            expected.session_id
        ))),
    }
}

/// Keep the sessions of `listed` that `filter` lists, in order. No filter and
/// "Trashed" keep every one: the Trashed scope is chosen by the listing.
pub async fn retain(
    conn: &mut SqliteConnection,
    filter: Option<SessionFilter>,
    mut listed: Vec<Uuid>,
) -> Result<Vec<Uuid>> {
    let filter = match filter {
        Some(SessionFilter::NeedsCalibration) => {
            let mut queue = Vec::with_capacity(listed.len());
            for id in listed {
                if !calibration::session_needs(conn, id).await?.is_empty() {
                    queue.push(id);
                }
            }
            return Ok(queue);
        }
        Some(SessionFilter::NeedsReview) => {
            let standing = Standing::read(conn, &listed).await?;
            return review_queue(conn, &standing, listed).await;
        }
        Some(SessionFilter::Duplicates) => {
            let held = storage_overview::session_duplicates(conn, &listed).await?;
            listed.retain(|id| held.contains_key(id));
            return Ok(listed);
        }
        Some(filter @ (SessionFilter::NeedsTarget | SessionFilter::NotInAnyProject)) => filter,
        Some(SessionFilter::Trashed) | None => return Ok(listed),
    };
    let standing = Standing::read(conn, &listed).await?;
    listed.retain(|id| standing.holds(filter, *id));
    Ok(listed)
}

/// The Sessions filters' counts over `listed`, the default Sessions scope,
/// given how many of them need calibration.
pub async fn filter_counts(
    conn: &mut SqliteConnection,
    listed: &[Uuid],
    needs_calibration: u64,
) -> Result<SessionFilterCounts> {
    let standing = Standing::read(conn, listed).await?;
    let count = |filter| listed.iter().filter(|id| standing.holds(filter, **id)).count() as u64;
    let needs_review = review_queue(conn, &standing, listed.to_vec()).await?.len();
    let duplicates = storage_overview::session_duplicates(conn, listed).await?.len();
    Ok(SessionFilterCounts {
        needs_target: count(SessionFilter::NeedsTarget),
        needs_review: u64::try_from(needs_review).unwrap_or(u64::MAX),
        not_in_any_project: count(SessionFilter::NotInAnyProject),
        needs_calibration,
        duplicates: u64::try_from(duplicates).unwrap_or(u64::MAX),
    })
}

/// The sessions of `listed` the Needs target and Not in any Project filters
/// list, in order.
pub async fn filter_sessions(
    conn: &mut SqliteConnection,
    listed: &[Uuid],
) -> Result<(Vec<Uuid>, Vec<Uuid>)> {
    let standing = Standing::read(conn, listed).await?;
    let of = |filter| listed.iter().copied().filter(|id| standing.holds(filter, *id)).collect();
    Ok((of(SessionFilter::NeedsTarget), of(SessionFilter::NotInAnyProject)))
}

/// Which of the listed sessions have a Target and which are in a Project:
/// read once per request, then shared by every filter and count.
#[derive(Default)]
pub struct Standing {
    confirmed: HashSet<Uuid>,
    in_project: HashSet<Uuid>,
}

impl Standing {
    /// The facts for `listed`, with every session's Target resolved in one
    /// batch ([`admission::session_targets`]).
    pub async fn read(conn: &mut SqliteConnection, listed: &[Uuid]) -> Result<Self> {
        let targets = CurrentTargets::read(conn).await?;
        let confirmed = admission::session_targets(conn, listed, &targets)
            .await?
            .into_iter()
            .filter_map(|(id, found)| found.target().map(|_| id))
            .collect();
        Ok(Self { confirmed, in_project: session_ids(conn, IN_A_PROJECT).await? })
    }

    /// Whether `filter` lists `id`; the Needs calibration and Needs review
    /// queues are read apart.
    pub fn holds(&self, filter: SessionFilter, id: Uuid) -> bool {
        match filter {
            SessionFilter::NeedsTarget => !self.confirmed.contains(&id),
            SessionFilter::NotInAnyProject => {
                self.confirmed.contains(&id) && !self.in_project.contains(&id)
            }
            SessionFilter::Trashed
            | SessionFilter::NeedsReview
            | SessionFilter::NeedsCalibration
            | SessionFilter::Duplicates => true,
        }
    }
}

/// The review queue over `listed`, in order: the sessions whose readiness
/// reads Needs review (LIB-FR-17, LIB-FR-20). The one predicate for the list
/// and its counts; [`review_set`] reads it.
async fn review_queue(
    conn: &mut SqliteConnection,
    standing: &Standing,
    mut listed: Vec<Uuid>,
) -> Result<Vec<Uuid>> {
    let queue = review_set(conn, standing, &listed).await?;
    listed.retain(|id| queue.contains(id));
    Ok(listed)
}

/// The sessions of `listed` whose readiness reads Needs review, from the
/// intake facts [`super::admission::read_intake`] reads, for every session at
/// once: a fixed number of queries, and one capture view for the sessions
/// whose review was finished, since only they need their frames counted. The
/// Targets are the ones `standing` resolved for `listed`.
pub async fn review_set(
    conn: &mut SqliteConnection,
    standing: &Standing,
    listed: &[Uuid],
) -> Result<HashSet<Uuid>> {
    let confirmed = &standing.confirmed;
    let rigs = confirmed_rigs(conn).await?;
    let wanted: HashSet<Uuid> = listed
        .iter()
        .copied()
        .filter(|id| confirmed.contains(id) && rigs.contains_key(id))
        .collect();
    if wanted.is_empty() {
        return Ok(HashSet::new());
    }
    let mut intakes: HashMap<Uuid, SessionIntake> = HashMap::with_capacity(wanted.len());
    let rows =
        sqlx::query("SELECT id, grouping_revision, decision_revision, superseded_by FROM sessions")
            .fetch_all(&mut *conn)
            .await?;
    for row in &rows {
        let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        if !wanted.contains(&id) {
            continue;
        }
        let superseded = row.try_get::<Option<i64>, _>("superseded_by")?.is_some();
        let intake = SessionIntake {
            session_id: id,
            grouping_revision: revision(row.try_get("grouping_revision")?)?,
            decision_revision: revision(row.try_get("decision_revision")?)?,
            superseded,
            target_confirmed: true,
            rig_id: rigs.get(&id).copied(),
            review_finished: false,
            unreviewed_frames: 0,
            changed_frames: 0,
        };
        intakes.insert(id, intake);
    }
    let reviews = sqlx::query("SELECT session_id, grouping_revision FROM session_reviews")
        .fetch_all(&mut *conn)
        .await?;
    for row in &reviews {
        let id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        if let Some(intake) = intakes.get_mut(&id) {
            intake.review_finished =
                revision(row.try_get("grouping_revision")?)? == intake.grouping_revision;
        }
    }
    count_frames(conn, &mut intakes).await?;
    Ok(intakes
        .into_values()
        .filter(|intake| intake.readiness() == SessionReadiness::NeedsReview)
        .map(|intake| intake.session_id)
        .collect())
}

/// Each finished review's Unreviewed and Changed content frames over its
/// Live members, as `read_intake` counts them, with one capture view.
async fn count_frames(
    conn: &mut SqliteConnection,
    intakes: &mut HashMap<Uuid, SessionIntake>,
) -> Result<()> {
    let finished: Vec<Uuid> =
        intakes.values().filter(|intake| intake.review_finished).map(|i| i.session_id).collect();
    if finished.is_empty() {
        return Ok(());
    }
    let finished_set: HashSet<Uuid> = finished.iter().copied().collect();
    let rows = sqlx::query("SELECT session_id, asset_id FROM session_members")
        .fetch_all(&mut *conn)
        .await?;
    let mut members_of: HashMap<Uuid, BTreeSet<Uuid>> = HashMap::new();
    for row in &rows {
        let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        if finished_set.contains(&session) {
            let asset = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
            members_of.entry(session).or_default().insert(asset);
        }
    }
    let ids: BTreeSet<Uuid> = members_of.values().flatten().copied().collect();
    let assets: HashMap<Uuid, Asset> = load_assets(conn, &ids)
        .await?
        .into_iter()
        .filter(|asset| Members::Live.holds(asset))
        .map(|asset| (asset.id, asset))
        .collect();
    let all: Vec<Asset> = assets.values().cloned().collect();
    let view = CaptureView::read(conn, &finished, &all).await?;
    for id in finished {
        let own: Vec<Asset> = members_of
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|asset| assets.get(asset).cloned())
            .collect();
        let (mut unreviewed, mut changed) = (0_u64, 0_u64);
        for member in view.members(&own) {
            match member.applicable_quality {
                ApplicableQuality::Unreviewed => unreviewed += 1,
                ApplicableQuality::ChangedContent { .. } => changed += 1,
                _ => {}
            }
        }
        if let Some(intake) = intakes.get_mut(&id) {
            intake.unreviewed_frames = unreviewed;
            intake.changed_frames = changed;
        }
    }
    Ok(())
}

/// Each session's confirmed rig; a suggested one never counts (R8), as
/// `calibration::confirmed_equipment` reads it.
async fn confirmed_rigs(conn: &mut SqliteConnection) -> Result<HashMap<Uuid, Uuid>> {
    let rows = sqlx::query(
        "SELECT session_id, equipment_id FROM associations \
         WHERE kind = 'equipment' AND state = 'confirmed' AND equipment_id IS NOT NULL",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut rigs = HashMap::with_capacity(rows.len());
    for row in &rows {
        rigs.insert(
            parse_uuid(&row.try_get::<String, _>("session_id")?)?,
            parse_uuid(&row.try_get::<String, _>("equipment_id")?)?,
        );
    }
    Ok(rigs)
}

async fn session_ids(conn: &mut SqliteConnection, sql: &'static str) -> Result<HashSet<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(sql).fetch_all(&mut *conn).await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// A current session with its Target, confirmed or the one current Target
/// holding its pointing (D-W124), and its confirmed rig.
struct SessionBasis {
    session: Session,
    target_id: Uuid,
    rig_id: Option<Uuid>,
}

impl SessionBasis {
    async fn read(conn: &mut SqliteConnection, session_id: Uuid) -> Result<Self> {
        let row = load_session_row(conn, session_id).await?;
        if let Some(lineage) = row.superseded_by {
            return Err(LibraryError::Conflict {
                id: session_id,
                current: row.session.grouping_revision,
                successors: lineage_successors(conn, lineage).await?,
            });
        }
        let targets = CurrentTargets::read(conn).await?;
        let target_id = admission::session_target(conn, session_id, &targets)
            .await?
            .target()
            .ok_or_else(|| {
                LibraryError::InvalidInput(format!("session {session_id} has no confirmed Target"))
            })?;
        let rig_id: Option<String> = sqlx::query_scalar(
            "SELECT equipment_id FROM associations \
             WHERE session_id = ?1 AND kind = 'equipment' AND state = 'confirmed'",
        )
        .bind(session_id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .flatten();
        Ok(Self {
            session: row.session,
            target_id,
            rig_id: rig_id.as_deref().map(parse_uuid).transpose()?,
        })
    }

    const fn expected(&self) -> ExpectedSession {
        ExpectedSession {
            session_id: self.session.id,
            grouping_revision: self.session.grouping_revision,
            decision_revision: self.session.decision_revision,
        }
    }
}

/// What the session adds to the Project as it stands on `conn`.
async fn addition(
    conn: &mut SqliteConnection,
    basis: &SessionBasis,
    project_id: Uuid,
) -> Result<ProjectAddition> {
    let revision = require_project(conn, project_id).await?;
    let project = project_id.to_string();
    let is_subject: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM project_subjects WHERE project_id = ?1 AND target_id = ?2)",
    )
    .bind(&project)
    .bind(basis.target_id.to_string())
    .fetch_one(&mut *conn)
    .await?;
    let mut added_rig = None;
    if let Some(rig) = basis.rig_id {
        let on_project: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM project_rigs WHERE project_id = ?1 AND equipment_id = ?2)",
        )
        .bind(&project)
        .bind(rig.to_string())
        .fetch_one(&mut *conn)
        .await?;
        if !on_project {
            added_rig = Some(AddedRig { id: rig, name: load_equipment(conn, rig).await?.name });
        }
    }
    Ok(ProjectAddition::new(
        project_id,
        revision,
        basis.expected(),
        basis.target_id,
        !is_subject,
        added_rig,
    ))
}

/// Inside a membership add (PRJ-FR-02, PRJ-FR-19): the session's confirmed
/// Target becomes the Project's last subject unless it is one, and its
/// confirmed rig the last rig when the Project lacks it. The caller commits
/// the Project revision.
pub async fn append_target_and_rig(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    session_id: Uuid,
) -> Result<ProjectAddition> {
    let basis = SessionBasis::read(conn, session_id).await?;
    let addition = addition(conn, &basis, project_id).await?;
    append(conn, &addition).await?;
    Ok(addition)
}

/// Append the subject and rig the addition names.
async fn append(conn: &mut SqliteConnection, addition: &ProjectAddition) -> Result<()> {
    let project = addition.project_id.to_string();
    if addition.adds_subject {
        sqlx::query(
            "INSERT INTO project_subjects (id, project_id, target_id, name, position) \
             VALUES (?1, ?2, ?3, NULL, (SELECT coalesce(max(position) + 1, 0) \
             FROM project_subjects WHERE project_id = ?2))",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&project)
        .bind(addition.target_id.to_string())
        .execute(&mut *conn)
        .await?;
        super::projects::restore_hidden_goals(conn, addition.project_id, addition.target_id)
            .await?;
    }
    if let Some(rig) = &addition.added_rig {
        sqlx::query(
            "INSERT INTO project_rigs (project_id, equipment_id, position) VALUES (?1, ?2, \
             (SELECT coalesce(max(position) + 1, 0) FROM project_rigs WHERE project_id = ?1))",
        )
        .bind(&project)
        .bind(rig.id.to_string())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}
