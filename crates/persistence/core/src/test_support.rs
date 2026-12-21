// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Shared in-process test fixtures for persistence repository unit tests.
//!
//! Public so sub-crates can use `setup_db` in their own tests.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use tokio::sync::OnceCell;

use crate::{production_options, Database};

/// Test directory that holds the migrated template and the per-test copies.
/// Lives next to the test executables, so `cargo clean` removes it.
const FIXTURE_DIRECTORY: &str = "platevault-test-databases";

/// Copies older than this are leftovers of a crashed run or of a Windows
/// delete that failed; the first `setup_db` of a process sweeps them.
const STALE_COPY_AGE: Duration = Duration::from_hours(24);

/// Path of the migrated template for the embedded migration set, resolved once per process.
static SCHEMA_TEMPLATE: OnceCell<PathBuf> = OnceCell::const_new();

/// A file-backed [`Database`] with all migrations applied, ready for a single
/// repository unit test.
///
/// Running the embedded migrations costs about 100 ms in a debug build, which
/// dwarfs most tests. The migrations therefore run once per schema, into a
/// template file that every test process shares: processes that start together
/// take an exclusive file lock, and only the first one builds the template.
/// Each call copies that file into a directory of its own, so tests stay
/// isolated. The directory is deleted when the last clone of the pool is dropped.
///
/// # Panics
///
/// Panics if the template cannot be built or copied, or the pool cannot open.
pub async fn setup_db() -> Database {
    let template = SCHEMA_TEMPLATE
        .get_or_init(|| async { schema_template().await.expect("schema template") })
        .await;
    let copies = template.parent().expect("template directory").join("copies");
    let scratch = Arc::new(ScratchDirectory::create(&copies).expect("scratch directory"));
    let path = scratch.0.join("test.sqlite");
    std::fs::copy(template, &path).expect("copy schema template");
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        // Holds the directory for the pool's lifetime; the closure drops with the pool.
        .after_connect(move |_connection, _meta| {
            let _keep_alive = &scratch;
            Box::pin(async { Ok(()) })
        })
        .connect_with(production_options(SqliteConnectOptions::new().filename(&path)))
        .await
        .expect("open copied template");
    Database { pool }
}

/// A directory deleted on drop.
///
/// The last pool clone drops it without awaiting the connections' close, and on
/// Windows SQLite holds the file open without delete sharing until the worker
/// thread exits. A failed removal is therefore retried briefly, and anything
/// that still remains is swept by a later run.
struct ScratchDirectory(PathBuf);

impl ScratchDirectory {
    fn create(parent: &Path) -> std::io::Result<Self> {
        let directory = parent.join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&directory)?;
        Ok(Self(directory))
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The migrated template database for the embedded migration set, built if absent.
///
/// The file name carries the migrations' checksums, so editing the baseline
/// selects a new file. Every process that needs the template takes an exclusive
/// lock on a sibling lock file, rechecks for the template under the lock, and
/// otherwise builds it into a staging name and renames it into place. Exactly
/// one process migrates, the rename never replaces an existing file, and a
/// reader never sees a half-built template. The lock is released when the
/// process exits, so a crashed builder cannot block the others.
async fn schema_template() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut fingerprint = String::new();
    for migration in Database::migrator().iter() {
        write!(fingerprint, "{}-", migration.version)?;
        for byte in migration.checksum.iter().take(8) {
            write!(fingerprint, "{byte:02x}")?;
        }
        fingerprint.push('_');
    }
    let directory = std::env::current_exe()?
        .parent()
        .ok_or("test executable has no directory")?
        .join(FIXTURE_DIRECTORY);
    std::fs::create_dir_all(directory.join("copies"))?;
    sweep_stale_copies(&directory.join("copies"));

    let template = directory.join(format!("{fingerprint}.sqlite"));
    let lock: File = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join(format!("{fingerprint}.lock")))?;
    lock.lock()?;
    if !template.is_file() {
        build_schema_template(&template).await?;
    }
    lock.unlock()?;
    Ok(template)
}

/// Migrate a new database and rename it to `template`. The caller holds the lock.
async fn build_schema_template(template: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let building = template.with_extension("building");
    // A builder that crashed under the lock left these behind.
    remove_database(&building);
    let built = migrate_into(&building).await;
    if let Err(error) = built {
        remove_database(&building);
        return Err(error);
    }
    std::fs::rename(&building, template)?;
    Ok(())
}

async fn migrate_into(building: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let options =
        production_options(SqliteConnectOptions::new().filename(building)).create_if_missing(true);
    let pool = SqlitePoolOptions::new().max_connections(1).connect_with(options).await?;
    let database = Database { pool };
    database.migrate().await?;
    // Fold the WAL into the main file and close, so the file alone is the database.
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(database.pool()).await?;
    database.pool().close().await;
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = building.as_os_str().to_owned();
        sidecar.push(suffix);
        // Absent after a clean close.
        let _ = std::fs::remove_file(sidecar);
    }
    Ok(())
}

/// Remove a database file and its sidecars; a failed removal leaves a stray file only.
fn remove_database(database: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut file = database.as_os_str().to_owned();
        file.push(suffix);
        let _ = std::fs::remove_file(file);
    }
}

/// Remove private copies untouched for [`STALE_COPY_AGE`]; best effort.
fn sweep_stale_copies(copies: &Path) {
    let Ok(entries) = std::fs::read_dir(copies) else { return };
    for entry in entries.flatten() {
        let age = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok());
        if age.is_some_and(|age| age > STALE_COPY_AGE) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Insert a minimal `canonical_target` row sufficient to satisfy FK constraints.
///
/// # Panics
///
/// Panics on SQL failure.
pub async fn insert_target(pool: &SqlitePool, id: &str) {
    sqlx::query(
        "INSERT INTO canonical_target
         (id, simbad_oid, primary_designation, object_type, ra_deg, dec_deg, source, resolved_at)
         VALUES (?, NULL, 'Test Target', 'galaxy', 10.0, 20.0, 'seed', '2026-01-01T00:00:00Z')",
    )
    .bind(id)
    .execute(pool)
    .await
    .expect("insert_target failed");
}

/// Insert a minimal `projects` row sufficient to satisfy FK constraints.
///
/// # Panics
///
/// Panics on SQL failure.
pub async fn insert_project(pool: &SqlitePool, id: &str) {
    sqlx::query(
        "INSERT INTO projects \
         (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
         VALUES (?,?,?,?,?,?,?,?,?)",
    )
    .bind(id)
    .bind(format!("Project {id}"))
    .bind("PixInsight")
    .bind("ready")
    .bind(format!("projects/{id}"))
    .bind::<Option<String>>(None)
    .bind(false)
    .bind("2026-01-01T00:00:00Z")
    .bind("2026-01-01T00:00:00Z")
    .execute(pool)
    .await
    .expect("insert_project failed");
}
