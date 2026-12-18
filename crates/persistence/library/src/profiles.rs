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
            // What the update echoes is compared with what the catalog
            // stored, not with `current`: a read already dropped the evidence
            // of a replaced file, so an echo of the old observation would
            // otherwise look new. See `profile_row` for the evidence model.
            let stored = stored_evidence(conn, id).await?;
            let observed = observe(input.executable.as_ref());
            let mut evidence = if launch_changed {
                renewed_for_launch(&stored, &input.capability_evidence)
            } else {
                input.capability_evidence.clone()
            };
            if !holds(stored.observed_on.as_deref(), observed.as_deref()) {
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
    // Evidence model (PREP-FR-02/03, D04). One observation: the executable's
    // token from `observe` (path, whether it is a symlink, the file it
    // resolves to, that file's identity, size, modification time and
    // SHA-256, under a format version). Everything in the evidence is derived
    // from it: the input behaviour and its Input proofs (`inputs_read_only`,
    // which lets Apply plan and Open hand over a View linking originals), the
    // Layout, Configuration and RecognizedOutput proofs, the correction route
    // and the unsupported list. It holds only while the token stored with it
    // equals one taken now; a mismatch, or no token on either side, holds
    // nothing, so every derived fact reads as unknown.
    if !holds(evidence.observed_on.as_deref(), observe(executable.as_ref()).as_deref()) {
        evidence = CapabilityEvidence::default();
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

/// Whether evidence stamped with `stored` holds for the executable observed
/// as `now`: both tokens present and equal. No observation on either side is
/// not a match, so two missing files never vouch for each other.
fn holds(stored: Option<&str>, now: Option<&str>) -> bool {
    matches!((stored, now), (Some(stored), Some(now)) if stored == now)
}

/// The format of the token `observe` writes. A token of another format, such
/// as one stored before the digest was taken, never matches.
const OBSERVATION: &str = "v3";

/// The executable at `executable` as one token: its path, whether the path is
/// a symlink, the file it resolves to, that file's identity, size,
/// modification time and SHA-256, all read from one open handle. `None` when
/// any part can't be read, the path is not a regular file, or the file
/// changed while it was read: a partial observation proves nothing. Read on
/// every use, so a replacement keeping size and modification time still
/// changes the token.
// shortcut: a regular file the configured path resolves to is all that is
// observed; a launcher script that `exec`s another binary, or an interpreter
// whose script is a launch argument, keeps its token when that other file
// changes. Upgrade to observing `#!` targets and file arguments when Generic
// profiles carry read-only proofs for such launches.
// shortcut: a macOS `.app` folder is not a regular file, so it holds no
// evidence; upgrade to hashing the bundle's main executable when macOS
// profiles need read-only proofs.
fn observe(executable: Option<&NativePath>) -> Option<String> {
    let path = executable?.to_path_buf().ok()?;
    let link = std::fs::symlink_metadata(&path).ok()?.file_type().is_symlink();
    let resolved = std::fs::canonicalize(&path).ok()?;
    let mut file = std::fs::File::open(&resolved).ok()?;
    let before = file.metadata().ok()?;
    if !before.is_file() {
        return None;
    }
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).ok()?;
    let after = file.metadata().ok()?;
    let (size, modified) = (after.len(), modified_at(&after)?);
    if (before.len(), modified_at(&before)?) != (size, modified) {
        return None;
    }
    Some(format!(
        "{OBSERVATION}|{}|{link}|{}|{}|{size}|{modified}|{:x}",
        path.display(),
        resolved.display(),
        file_identity(&after),
        hasher.finalize()
    ))
}

fn modified_at(meta: &std::fs::Metadata) -> Option<u128> {
    Some(meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos())
}

#[cfg(unix)]
fn file_identity(meta: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", meta.dev(), meta.ino())
}

// shortcut: no stable file id outside unix; the resolved path, size,
// modification time and digest stand for it.
#[cfg(not(unix))]
fn file_identity(_: &std::fs::Metadata) -> String {
    "-".to_owned()
}

/// `evidence` for an executable the stored evidence no longer holds for:
/// only what the update adds to `stored` is an observation of this one. An
/// echoed proof, route or unsupported list is the old executable's, so it is
/// dropped, and a claim left without its proof falls back to unknown.
fn renewed_for_executable(stored: &CapabilityEvidence, evidence: &mut CapabilityEvidence) {
    // Padding is not an observation: compare the text without it.
    let inherited: std::collections::BTreeSet<(Capability, &str)> =
        stored.proofs.iter().map(|proof| (proof.capability, proof.evidence.trim())).collect();
    evidence.proofs.retain(|proof| !inherited.contains(&(proof.capability, proof.evidence.trim())));
    let proves = |capability| evidence.proofs.iter().any(|proof| proof.capability == capability);
    let (input, configuration) = (proves(Capability::Input), proves(Capability::Configuration));
    if !input {
        evidence.input_behavior = InputBehavior::default();
    }
    if evidence.correction_route == stored.correction_route || !configuration {
        evidence.correction_route = CorrectionRoute::default();
    }
    // Each listed capability on its own: a list the update trimmed still
    // echoes the entries it kept.
    evidence.unsupported.retain(|capability| !stored.unsupported.contains(capability));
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
