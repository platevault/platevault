# Contributing

Contributions are welcome! By submitting a pull request, you agree to the terms
below.

## Contributor License Agreement (CLA)

This project requires a CLA for all contributions. When you open your first pull
request, the CLA Assistant bot will comment with a link to review and sign the
agreement. You only need to sign once — it covers all future contributions to
the platevault repositories. The agreement text is in [`CLA.md`](CLA.md) and in a
[public gist](https://gist.github.com/srobroek/a68b9d1b5e78409bedcd612eb530c79f) that CLA Assistant reads. A change to `CLA.md`
must update the gist in the same change.

**Why?** The CLA ensures the project maintainer retains the ability to offer the
code under alternative licensing terms (e.g., a commercial license) without
needing to track down every contributor individually. Your contribution remains
publicly available under the project's open-source license (AGPL-3.0) regardless.

## How to contribute

1. Fork the repository
2. Create a feature branch from `main`
3. Make your changes
4. Ensure tests pass (if applicable). The repository's commands live in
   `Taskfile.yml`: `task --list` shows them, `task check` is the full gate, and
   `mise install` installs [Task](https://taskfile.dev).
5. Open a pull request with a clear description of the change

## Database schema (pre-release)

PlateVault has no release, so each SQLite database has exactly one schema
version, 1. Change the schema by editing version 1 in place: the SQL in
`crates/persistence/core/migrations/0001_initial_schema.sql` and the library
catalog scripts under `crates/persistence/library/src/` (`SCHEMA_VERSION` stays
1). Never add a migration file, a version bump, an upgrade step or an
upgrade-from-N test. A developer database written before your edit is
refused; delete it and its `-wal` and `-shm` files (see
`docs/development/database-baseline-and-migrations.md`). Tests fail if a second
migration appears or `SCHEMA_VERSION` moves. This rule ends at the first
release, which freezes version 1; later changes are then new versions with
upgrade tests.

## Verifying gates

A green `pre-commit` run is not by itself evidence that your files were checked,
and neither is a clean commit.

- `pre-commit run --files <paths>` exits 0 when no hook looked at any of those
  paths. The global `exclude:` in `.pre-commit-config.yaml` drops whole trees
  (including `specs/`, `.claude/` and `.specify/`) from every hook's file list,
  and the run then reports success having checked nothing. Use
  `task precommit -- <paths>` instead: it fails when no hook ran and prints how
  many did.
- Some machines set `core.hooksPath` outside the repository, in which case git
  never runs this repo's pre-commit hooks at all and a successful commit proves
  nothing. Check with `git config --get core.hooksPath`.

- `pre-commit install` (or `prek install`) installs the pre-commit hooks and a
  pre-push hook that runs `task check-generated`. That gate regenerates every
  committed generated artifact (the library-shell bindings from
  `apps/desktop/src-tauri/examples/library_bindings.rs` among them) and rejects
  the push when one differs from the tree. It builds the desktop crate, so
  expect a slow first push.

### Regenerating bindings without the GUI stack

Never hand-edit a generated file (`apps/desktop/src/bindings/*`). The
generators live in `desktop_shell`, which needs glib/gio-2.0 and does not build
on hosts without them. On such a host, run them in a container that has the
system libraries. Build the image once from the repo root (Ubuntu 24.04, the
Rust toolchain pinned in `rust-toolchain.toml`, and the Tauri/GTK/WebKit
development packages; see `scripts/docker/desktop-shell.Dockerfile`):

```sh
docker build -t pv-desktop-shell:1 -f scripts/docker/desktop-shell.Dockerfile .
```

Then run the generators. The script works in bash and fish (run it as a
program, not with `source`). It creates a scratch directory with `mktemp -d`,
creates the cargo and target mount directories as you (Docker would create
them root-owned and the build fails with `Permission denied`), runs the two
steps and removes the scratch directory:

```sh
scripts/regen-bindings-docker.sh
git diff apps/desktop/src/bindings   # review and commit
```

The first run compiles the workspace (about 5 minutes). Set
`PV_REGEN_CACHE=<dir>` to keep the caches for later runs; if a failed run left
a root-owned `<dir>`, remove it first. `PV_IMAGE` overrides the image name.
These are the same two bindings steps that `just check-generated` runs; it
also runs the contracts and token generators and
`scripts/check-generated-drift.sh`, which this script does not.

So when you report a check as passing, say which hooks ran, not which command
exited 0. When you review, ask for that.

## Code of conduct

Be respectful. Contributions are evaluated on technical merit.
