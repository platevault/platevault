# Pre-1.0 database release boundary

The pre-1.0 release ships a single SQLite baseline migration at version 1.
Development databases from before the current baseline are not supported upgrade
inputs.

## Release reset requirement

Before validating the release, stop the app and remove each development
database created before the baseline. Remove its `-wal` and `-shm` sidecars as
well. Launching the app against the same path recreates the file and applies the
baseline through the embedded migrator. Use `PV_DB_URL` to make the path
explicit in automated checks.

Do not ship a release validation result from a database that was upgraded from
a pre-baseline development file. Run the fresh-database first-run checks after
the reset.

## Baseline migration contract

The version 1 baseline shipped in the v0.7.0 release candidates and is frozen.
Later schema changes are additive migrations (`0002` and later). Release
validation covers the fresh-database path and the upgrade from each earlier
version, starting with a database a release candidate created.

See
[`docs/development/database-baseline-and-migrations.md`](../development/database-baseline-and-migrations.md).
