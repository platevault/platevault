// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Handoff profiles (spec 069 PREP-FR-01/02) in the clean catalog: the
//! application a Project's View opens in, with its launch arguments and
//! capability evidence. A Project names its profile (`projects.profile_id`).
//! Every write is one `BEGIN IMMEDIATE` transaction.

use platevault_model::{
    Capability, CapabilityEvidence, CorrectionRoute, DetectedApplication, InputBehavior,
    LibraryError, LibraryErrorCode, NativePath, Profile, ProfileInput, Revision,
};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{from_json, from_text, now, parse_uuid, require_revision, revision, to_json, to_text};
use super::{Catalog, Result};

impl Catalog {
    /// Record a handoff profile (PREP-FR-01/02).
    ///
    /// # Errors
    /// `InvalidInput` for input [`ProfileInput::validate`] refuses.
    pub async fn create_profile(&self, input: &ProfileInput) -> Result<Profile> {
        input.validate()?;
        let id = Uuid::new_v4();
        let at = now()?;
        write_txn!(self, |conn| {
            refuse_duplicate(conn, id, input).await?;
            insert_profile(conn, id, input, &at).await?;
            load_profile(conn, id).await
        })
    }

    /// Record each detected application as a profile with no launch
    /// arguments (PREP-FR-01), so the profile list holds detected and added
    /// applications alike. Idempotent: one whose executable already has a
    /// profile with no arguments, or whose name another profile holds, is
    /// skipped. Returns the profiles this call added.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be written.
    pub async fn record_detected_applications(
        &self,
        detected: &[DetectedApplication],
    ) -> Result<Vec<Profile>> {
        let at = now()?;
        write_txn!(self, |conn| {
            let mut added = Vec::new();
            for app in detected {
                let input = ProfileInput {
                    name: app.name.clone(),
                    kind: app.kind,
                    executable: Some(app.executable.clone()),
                    args: Vec::new(),
                    capability_evidence: CapabilityEvidence::default(),
                };
                let id = Uuid::new_v4();
                // A detection that can't be a profile, or that the user's own
                // profiles already cover, is not an error.
                let skipped = match input.validate() {
                    Ok(()) => match refuse_duplicate(conn, id, &input).await {
                        Ok(()) => false,
                        Err(error) if error.code() == LibraryErrorCode::InvalidInput => true,
                        Err(error) => return Err(error),
                    },
                    Err(_) => true,
                };
                if skipped {
                    continue;
                }
                insert_profile(conn, id, &input, &at).await?;
                added.push(load_profile(conn, id).await?);
            }
            Ok(added)
        })
    }

    /// Replace a profile at `expected`. A Project keeps naming the profile by
    /// id, so it opens with the updated one.
    ///
    /// # Errors
    /// `InvalidInput` as [`Self::create_profile`]; `Conflict` for a stale
    /// revision; `NotFound` for an unknown profile.
    pub async fn update_profile(
        &self,
        id: Uuid,
        expected: Revision,
        input: &ProfileInput,
    ) -> Result<Profile> {
        input.validate()?;
        let at = now()?;
        write_txn!(self, |conn| {
            let current = load_profile(conn, id).await?;
            require_revision(id, current.revision, expected)?;
            refuse_duplicate(conn, id, input).await?;
            // The input proof qualifies the launch it was observed on: another
            // executable or other arguments keep none of the old Input proofs.
            // Only a proof this update adds is evidence for the new launch;
            // removing proofs or relabelling the behaviour observes nothing.
            let launch_changed =
                current.executable != input.executable || current.args != input.args;
            let mut evidence = if launch_changed {
                renewed_for_launch(&current.capability_evidence, &input.capability_evidence)
            } else {
                input.capability_evidence.clone()
            };
            // The correction facts belong to one executable: another path, or
            // the same path holding another file, keeps none of them unless
            // this update records new ones. What the update echoes is compared
            // with what the catalog stored, not with `current`: a read already
            // dropped the facts of a replaced file, so an echo of the old
            // observation would otherwise look new.
            let stored = stored_evidence(conn, id).await?;
            let observed = observe(input.executable.as_ref());
            if current.executable != input.executable || stored.observed_on != observed {
                renewed_for_executable(&stored, &mut evidence);
            }
            evidence.observed_on = observed;
            sqlx::query(
                "UPDATE profiles SET name = ?2, kind = ?3, executable = ?4, args = ?5, \
                 capability_evidence = ?6, revision = revision + 1, updated_at = ?7 WHERE id = ?1",
            )
            .bind(id.to_string())
            .bind(input.name.trim())
            .bind(to_text(&input.kind)?)
            .bind(input.executable.as_ref().map(to_json).transpose()?)
            .bind(to_json(&input.args)?)
            .bind(to_json(&evidence)?)
            .bind(&at)
            .execute(&mut *conn)
            .await?;
            load_profile(conn, id).await
        })
    }

    /// Delete a profile no Project names (PREP-FR-02).
    ///
    /// # Errors
    /// `NotFound` for an unknown profile; `Conflict` for a stale revision;
    /// `InvalidInput` on field `profile` while a Project's View still opens
    /// in it.
    pub async fn delete_profile(&self, id: Uuid, expected: Revision) -> Result<()> {
        write_txn!(self, |conn| {
            let current = load_profile(conn, id).await?;
            require_revision(id, current.revision, expected)?;
            let used: i64 =
                sqlx::query_scalar("SELECT count(*) FROM projects WHERE profile_id = ?1")
                    .bind(id.to_string())
                    .fetch_one(&mut *conn)
                    .await?;
            if used > 0 {
                return Err(LibraryError::invalid_field(
                    "profile",
                    format!("{used} Project(s) still open their View in {}", current.name),
                )
                .concerning(id));
            }
            sqlx::query("DELETE FROM profiles WHERE id = ?1")
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
            Ok(())
        })
    }

    /// # Errors
    /// `NotFound` for an unknown profile.
    pub async fn profile(&self, id: Uuid) -> Result<Profile> {
        let mut conn = self.reader().await?;
        load_profile(&mut conn, id).await
    }

    /// Every profile by name.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn profiles(&self) -> Result<Vec<Profile>> {
        let mut conn = self.reader().await?;
        let rows =
            sqlx::query("SELECT * FROM profiles ORDER BY name, id").fetch_all(&mut *conn).await?;
        rows.iter().map(profile_row).collect()
    }
}

/// Insert `input` as profile `id` at revision 1.
async fn insert_profile(
    conn: &mut SqliteConnection,
    id: Uuid,
    input: &ProfileInput,
    at: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO profiles (id, name, kind, executable, args, capability_evidence, \
         revision, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)",
    )
    .bind(id.to_string())
    .bind(input.name.trim())
    .bind(to_text(&input.kind)?)
    .bind(input.executable.as_ref().map(to_json).transpose()?)
    .bind(to_json(&input.args)?)
    .bind(to_json(&CapabilityEvidence {
        observed_on: observe(input.executable.as_ref()),
        ..input.capability_evidence.clone()
    })?)
    .bind(at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A name another application has, or the same executable with the same
/// launch arguments, is refused under its field (PREP-FR-02).
async fn refuse_duplicate(
    conn: &mut SqliteConnection,
    id: Uuid,
    input: &ProfileInput,
) -> Result<()> {
    // SQLite's lower() folds ASCII only; compare as Unicode, as create and
    // update both must.
    let wanted = input.name.trim().to_lowercase();
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM profiles WHERE id <> ?1")
        .bind(id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    if names.iter().any(|name| name.trim().to_lowercase() == wanted) {
        return Err(LibraryError::invalid_field("name", "another application has this name"));
    }
    if let Some(executable) = &input.executable {
        let same: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM profiles WHERE id <> ?1 AND executable = ?2 AND args = ?3",
        )
        .bind(id.to_string())
        .bind(to_json(executable)?)
        .bind(to_json(&input.args)?)
        .fetch_one(&mut *conn)
        .await?;
        if same > 0 {
            return Err(LibraryError::invalid_field(
                "executable",
                "another application has this executable with the same launch arguments",
            ));
        }
    }
    Ok(())
}

/// Profile `id` in the caller's snapshot.
///
/// # Errors
/// `NotFound` for an unknown profile.
pub async fn load_profile(conn: &mut SqliteConnection, id: Uuid) -> Result<Profile> {
    let row = sqlx::query("SELECT * FROM profiles WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("profile {id}")))?;
    profile_row(&row)
}

/// The evidence as stored for profile `id`, before a read drops the facts of
/// a replaced executable.
async fn stored_evidence(conn: &mut SqliteConnection, id: Uuid) -> Result<CapabilityEvidence> {
    let text: String = sqlx::query_scalar("SELECT capability_evidence FROM profiles WHERE id = ?1")
        .bind(id.to_string())
        .fetch_one(&mut *conn)
        .await?;
    from_json(&text)
}

fn profile_row(row: &SqliteRow) -> Result<Profile> {
    let executable: Option<String> = row.try_get("executable")?;
    let executable: Option<NativePath> = executable.as_deref().map(from_json).transpose()?;
    let mut evidence: CapabilityEvidence = from_json(row.try_get("capability_evidence")?)?;
    // Facts recorded against another file than the one at the path now hold
    // for nothing: stored before the route existed, they read as the default.
    if evidence.observed_on != observe(executable.as_ref()) {
        evidence.correction_route = CorrectionRoute::default();
        evidence.unsupported.clear();
    }
    Ok(Profile {
        id: parse_uuid(row.try_get("id")?)?,
        name: row.try_get("name")?,
        kind: from_text(row.try_get("kind")?)?,
        executable,
        args: from_json(row.try_get("args")?)?,
        correction_route: evidence.delivered_route(),
        capability_evidence: evidence,
        revision: revision(row.try_get("revision")?)?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// The path, size, modification time and SHA-256 of `executable` as one
/// token, or `None` when it has no readable file. Evidence is keyed on it, and
/// the digest is read on every use, so a replacement that keeps the size and
/// the modification time still changes the token.
// shortcut: a macOS `.app` folder, which has no bytes to hash, reports its own
// size and modification time with no digest; upgrade to hashing its main
// executable if a bundle is replaced in place without touching them.
fn observe(executable: Option<&NativePath>) -> Option<String> {
    let path = executable?.to_path_buf().ok()?;
    let meta = std::fs::metadata(&path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    let digest = if meta.is_file() {
        let mut hasher = Sha256::new();
        std::io::copy(&mut std::fs::File::open(&path).ok()?, &mut hasher).ok()?;
        format!("{:x}", hasher.finalize())
    } else {
        "-".to_owned()
    };
    Some(format!("{}|{}|{modified}|{digest}", path.display(), meta.len()))
}

/// `evidence` for a replaced executable: the route and unsupported list only
/// when the update changed them from `current`; an echo of what the old
/// executable had is not an observation of the new one.
fn renewed_for_executable(current: &CapabilityEvidence, evidence: &mut CapabilityEvidence) {
    if evidence.correction_route == current.correction_route {
        evidence.correction_route = CorrectionRoute::default();
    }
    if evidence.unsupported == current.unsupported {
        evidence.unsupported.clear();
    }
}

/// The evidence a changed launch keeps: every non-Input proof the update
/// gives, and only the Input proofs it adds. With no new Input proof the
/// behaviour falls back to unknown, whatever label the update carries.
fn renewed_for_launch(
    current: &CapabilityEvidence,
    input: &CapabilityEvidence,
) -> CapabilityEvidence {
    let inherited: std::collections::BTreeSet<&str> = current
        .proofs
        .iter()
        .filter(|proof| proof.capability == Capability::Input)
        .map(|proof| proof.evidence.trim())
        .collect();
    // Padding is not an observation: compare the text without it.
    let proofs: Vec<_> = input
        .proofs
        .iter()
        .filter(|proof| {
            proof.capability != Capability::Input || !inherited.contains(proof.evidence.trim())
        })
        .cloned()
        .collect();
    let fresh = proofs.iter().any(|proof| proof.capability == Capability::Input);
    CapabilityEvidence {
        input_behavior: if fresh { input.input_behavior } else { InputBehavior::default() },
        proofs,
        ..input.clone()
    }
}
