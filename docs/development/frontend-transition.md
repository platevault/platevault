# Frontend transition and recovery

## Temporary production frontend

The production rebuild lives in the frontend-only workspace `apps/desktop-ui`, package `@platevault/desktop-ui`. It keeps the approved v5 React, Tailwind v4, base-nova/Base UI, and DTCG stack separate from `apps/desktop`. The legacy app's Vite config, scripts, runtime default, and test gates stay unchanged. This is a temporary location, not a finished product shell.

[ADR 0013](../adr/0013-drop-legacy-app.md) fixes the drop order and the layout. It is proposed until the owner confirms the layout. The ADR's default keeps `apps/desktop-ui` and deletes `apps/desktop/src` only. The promotion below applies only if the owner picks the alternative layout, and then it happens after the release candidate, not at the switch.

At the `astro-plan-qnv6v` cutover, promote the replacement from `apps/desktop-ui/src` to `apps/desktop/src`. The cutover changes the default runtime, build, and validation selection. It also removes the temporary package. Until that change lands, legacy desktop commands and runtime remain unchanged. The initial `src/` entry exists only to compile and exercise the configuration; it is not an accepted product shell.

The bootstrap manifest owner maintains the `apps/desktop-ui` manifest and its root `pnpm-lock.yaml` importer. Request additional direct dependencies or version changes from that owner. Include the package, requested range, consumer, and reason. Feature workers do not edit the manifest or lockfile. The owner checks each request against existing workspace and prototype dependencies. The owner publishes any lockfile update the request needs.

The initial configuration and port anchor is prototype branch `ui-harness-v5` at commit `5dc24524434a6ce15ed8ebfd1422267a64f21311`.

The `census` script in `apps/desktop-ui/package.json` measures composition per route.

## Legacy recovery reference

The annotated tag `legacy-ui-before-rebuild` points to commit `3bb56c5909263920f840e8b48a4620c450f4265b`. The epic `astro-plan-ocyuc` records it as `legacy_ui_ref`. Use this tag to recover legacy source. It does not copy catalogue data.

The legacy app and the rebuilt app open the same catalogue file, `<data dir>/alm.db` (`apps/desktop/src-tauri/src/main.rs:65-73`). Restoring legacy source does not revert catalogue decisions or restore files moved by new filesystem operations. The reference does not contain work that was uncommitted at the anchor. Preserve any such work separately before cutover. Use the Apply journals described in [f4-library-recovery.md](f4-library-recovery.md) or an explicit data-restore procedure for later catalogue or filesystem changes. Back up `alm.db` before the switch, and do not run a legacy build against a catalogue the rebuilt app has written until you have read the migration note below.

The ADR adds a second tag, `legacy-app-before-drop`, cut on main before the switch. It replaces `legacy-ui-before-rebuild` as the recovery point once it exists, because that tag predates the rebuild's work on both trees. The old tag stays. The same recovery rules apply: a tag restores source and does not touch `alm.db`.

### Recovering the legacy app from `legacy-app-before-drop`

The annotated tag `legacy-app-before-drop` is on origin. It points to main commit `a06f69c3c4252a9eac4eb486a9149650a1df2269` (tag object `fc9fa67491ce1b58654221343a6fdc6526fbd4c8`), cut on 2026-12-25 before the switch (step 5) and the legacy delete (step 7) of [ADR 0013](../adr/0013-drop-legacy-app.md). That tree still contains `apps/desktop/src` and `apps/desktop/src-tauri/src`.

- **Check out the source.** `git fetch origin tag legacy-app-before-drop`, then `git switch --detach legacy-app-before-drop`. Use `git worktree add <path> legacy-app-before-drop` to keep your current checkout. Verify with `git rev-parse legacy-app-before-drop^{}`, which prints the commit above.
- **Restore single paths.** `git restore --source legacy-app-before-drop -- apps/desktop/src` brings back the legacy frontend without moving the branch.
- **The catalogue is shared, not separate.** Both builds open `<data dir>/alm.db`: `main.rs:65-73` uses `PV_DATA_DIR` if set, else the platform app data dir, and `PV_DB_URL` overrides the database URL outright. A source checkout does not touch `alm.db`, undo catalogue decisions or restore moved files. To run the legacy build against a copy, copy `alm.db` first and set `PV_DB_URL` (or `PV_DATA_DIR`) for that run.
- **Migrations are forward-only.** On start the app runs the embedded sqlx migrator (`crates/persistence/core/src/lib.rs:240-244`). `crates/persistence/core/migrations/` holds only `0001_initial_schema.sql`, with no down scripts, and it is byte-identical at the tag and at this branch. Today a source revert therefore meets the same schema. If a later build adds a migration and applies it, an older build opening that file fails with `VersionMissing` or `VersionNotPresent` (`migration_divergence_detail`, `lib.rs:262-277`), and nothing rolls the schema back. Restore the `alm.db` backup taken before that build ran. Edits made after the backup are lost.
  A catalogue written by `rc/v0.7.0-rc.4` does not open in a build of `legacy-app-before-drop`. Migration `0001_initial_schema.sql` was edited after rc.4 (#2788, dark-flat kinds dropped from the baseline), so the migrator stops with "migration 1 was already applied to this database, but its script differs from the one in this build". Do not point the recovered build at an rc.4 catalogue. Start it on a fresh data directory, or recover from a backup taken by a build that has the tag's migration.
- **Data recovery.** For interrupted Project Apply operations use [f4-library-recovery.md](f4-library-recovery.md). It covers only Apply journals.
- **Rebuild the legacy app.** `README.md` and the `Taskfile.yml` `build` task (`cargo build --workspace` plus `pnpm -r --if-present build`) give no bundle command, and the tag's `desktop_shell` crate does not compile without the `apps/desktop-ui` build. Run these in the checked-out tag (the first two are the install and desktop-ui steps of `.github/workflows/build-installers.yml`; the third is the bundle step run on macOS 26.7.3 arm64 against the tag, bead `astro_plan-jpak2.10`):

  ```sh
  pnpm install --frozen-lockfile
  pnpm --filter @platevault/desktop-ui build
  pnpm --dir apps/desktop exec tauri build
  ```

  - **The desktop-ui step is required.** `library/tauri.conf.json` sets `frontendDist` to `../../../desktop-ui/dist`. Without that step the build stops with `proc macro panicked ... The frontendDist configuration is set to "../../../desktop-ui/dist" but this path doesn't exist` (`library_shell.rs:1212`, `generate_context!`).
  - **Output.** `target/release/bundle/macos/PlateVault.app` and `target/release/bundle/dmg/PlateVault_0.6.0_aarch64.dmg`, ad-hoc signed.
  - **Expect exit code 1 at the end.** `createUpdaterArtifacts` is on, and signing the updater archive needs `TAURI_SIGNING_PRIVATE_KEY`, a CI secret. The `.app` and `.dmg` are written before that error, so a local build is usable but yields no signed update artifact.
  - **Isolate the run.** Launch with a fresh `PV_DATA_DIR` and `PV_LIBRARY_DATA_DIR` (see the catalogue bullet above). The legacy build started into the first-run setup wizard on an empty directory.
- **Keep the tag valid.** Before the legacy delete (step 7) starts, re-confirm that the tag still resolves to a commit containing `apps/desktop/src`: `git ls-remote --tags origin 'legacy-app-before-drop*'` and `git ls-tree <commit> apps/desktop/src`. Move the tag only with owner approval. Never force-push it silently.

The map from UI requirements to rebuilt surfaces and validators is [frontend-requirement-map.md](frontend-requirement-map.md).

## Cutover checklist

Each item below is checked on the cutover PR (bead `astro_plan-ubxxm`, epic `astro_plan-uev2y`). The registry plan found them while it unified the constants the new stack owns. Nothing here is done before the cutover, because each item touches the legacy stack that the cutover deletes.

- [ ] **Inbox reads `SplitLimits`.** The legacy Inbox clusters with `framing_rotation_tolerance_deg`, which defaults to 3 degrees (`crates/domain/core/src/settings.rs`, read in `crates/app/inbox/src/attribution.rs`). The new store splits a session with `SplitLimits`, which defaults to 5 arcminutes for the centre offset and 5 degrees for the rotation (`crates/platevault-model/src/workflow_settings.rs`). When the Inbox moves to the new store, it reads `SplitLimits`, so the two stacks stop disagreeing about the same frames.
- [ ] **Installer privacy notice names Nominatim.** `apps/desktop/src-tauri/installer/privacy-notice.txt` section 3 names only `tile.openstreetmap.org`. The place search sends the typed text and the app language to `nominatim.openstreetmap.org` (`docs/manual/22-privacy.md` lists it). Add the line when `desktop-ui` ships. Add any later host to the allowlist in `apps/desktop-ui/src/lib/external.ts` (added by #2816) and to both texts, by hand.
- [ ] **The generated bindings file leaves `apps/desktop/src/bindings/`.** `library-index.ts` is written by `examples/library_bindings.rs` and regenerated by the `library-bindings` task in `Taskfile.yml`. Only the output path changes. Move the file with the promotion of `apps/desktop-ui/src`, and update the `desktop-ui` import of `../../../desktop/src/bindings/library-index` in `src/api/ipc.ts`.
- [ ] **`packages/contracts` loses its TS surface.** No TypeScript imports it. Verify the dev bridge first, then delete the TS surface. Its schemas still back the Rust contract tests, so keep them or move them with those tests.
- [ ] **`routeLink` is deleted.** `apps/desktop-ui/src/lib/route-contract.ts` defines it and only its test calls it.
