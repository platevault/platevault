# Pre-release database baseline

PlateVault is not released, so every SQLite database uses schema version 1.
A schema change edits version 1 in place. There are no migrations beyond it, no
upgrade steps and no upgrade-from-N tests. This rule ends at the first release
(see the end of this page).

## Where version 1 lives

- Core database (`persistence_core`): `crates/persistence/core/migrations/0001_initial_schema.sql`,
  applied by the embedded sqlx migrator. The relation evidence and proposal
  provenance tables are part of this one file.
- Library catalog (`persistence_library`): `crates/persistence/library/src/schema.sql`
  and the per-module `*.sql` scripts listed in `SCHEMA` (`lib.rs`). Every
  statement is `IF NOT EXISTS`; `catalog_meta.schema_version` records
  `SCHEMA_VERSION`, which is 1.

## Changing the schema

1. Edit the SQL in place, with the repository queries and tests in the same
   change.
2. Do not add a migration file, change `SCHEMA_VERSION`, add an upgrade step or
   keep a fixture of an older schema.
3. Tell reviewers that existing development databases need a reset.

Two tests guard this: `migration_set_is_the_single_baseline`
(`crates/persistence/core/tests/baseline_invariants.rs`) fails when a second
migration file appears, and `a_fresh_catalog_records_the_f4_schema_version_and_tables`
(`crates/persistence/library/tests/f4_schema.rs`) fails when `SCHEMA_VERSION`
moves off 1.

## An existing development database

A database written before an in-place edit is not upgraded.

- Core database: sqlx compares the recorded checksum of version 1 with the
  embedded script on every start. A mismatch stops boot with the message built
  by `persistence_core::migration_divergence_detail`.
- Library catalog: a recorded version other than 1 (including every version
  from the earlier 1 to 43 chain) is refused with `unsupported catalog schema
  version N ... delete this catalog file`. An in-place edit that keeps version 1
  is not detected; reset the database whenever the schema changes.

## Reset procedure

1. Stop the desktop app and any process using the database.
2. Determine the database URL. `PV_DB_URL` takes precedence. Without it,
   the app creates `alm.db` under Tauri's app-data directory.
3. Remove the selected file and its SQLite sidecars (`<file>-wal` and
   `<file>-shm`) if present. Preserve fixtures or exports outside the file
   first: the reset is destructive.
4. Start the app or test command. It creates the file and applies version 1.
5. Confirm the first-run flow or test fixture creates the expected seed data.

For the Windows native development checkout, the default file is:

```powershell
$db = "$env:APPDATA\dev.astro-plan.astro-library-manager\alm.db"
Remove-Item -LiteralPath $db, "$db-wal", "$db-shm" -Force -ErrorAction SilentlyContinue
```

For an explicit development URL, remove the path named by `PV_DB_URL` after
stripping the `sqlite://` prefix and query string. Use a path-specific remove
command; never delete an entire app-data directory.

## When this rule ends

At the first release, version 1 is frozen. Each later schema change is then a
new version with an additive step and an upgrade test. The test starts from a
populated database at the prior version. Change the two guard tests to match in
the release-preparation change, not before.
