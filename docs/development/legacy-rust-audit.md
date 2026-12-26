# Legacy Rust audit

Bead: astro_plan-jpak2.13. It feeds astro_plan-jpak2.14, the delete of the legacy Rust shell layer and the `app_*` and `persistence_*` crates. This file deletes nothing. Base: `origin/main` at `b68836ad9`.

## What the audit found about the method

The bead proposed `cargo tree -p desktop_shell --bin platevault-library` against `--bin desktop_shell`. `cargo tree` has no `--bin` flag. Running it prints `Usage: cargo tree --edges <KINDS> --package [<SPEC>]` and a usage error. Both binaries belong to one package, `desktop_shell`, and cargo resolves dependencies per package. The crate graph of the two binaries is therefore the same, and no crate-level command can tell them apart.

Cargo's unit graph is per binary, but it also contains every crate the package links. Run for `platevault-library`, it lists all nine `app_core*` crates and `persistence_inbox`, `persistence_plans`, `persistence_targets`, `persistence_calibration`, `persistence_sessions` and `persistence_topology`, because `desktop_shell`'s `lib.rs` declares the legacy modules too:

```
cd <repo root>
RUSTC_BOOTSTRAP=1 cargo build -p desktop_shell --bin platevault-library --unit-graph -Z unstable-options --offline 2>/dev/null \
  | jq -r '[.units[] | select(.pkg_id|contains("path+")) | .target.name] | unique | map(select(startswith("app_core") or startswith("persistence_"))) | join(" ")'
```

Output on `b68836ad9`:

```
app_core app_core_cache app_core_calibration app_core_errors app_core_inbox app_core_lifecycle app_core_projects app_core_settings app_core_targets persistence_calibration persistence_core persistence_inbox persistence_library persistence_lifecycle persistence_plans persistence_sessions persistence_targets persistence_topology
```

`RUSTC_BOOTSTRAP=1` enables the unstable `--unit-graph` flag on the stable toolchain. The command compiles nothing.

So the audit uses two steps instead:

1. **Module reach.** Starting at `apps/desktop/src-tauri/src/library_shell.rs`, follow every `crate::` path that is not in a comment or a `#[cfg(test)]` block. This gives the modules the rebuilt shell uses. The follow-up was done with a throwaway script, not committed. It reads `crate::commands::<name>` and `crate::<name>` paths and grouped `use crate::{...}` forms. It does not follow macros. The first version also skipped `super::` paths and `#[cfg(feature = ...)]` blocks, which wrongly put four modules in the Delete set. A second pass searched every kept command module and `library_shell.rs` for `super::<name>`, `self::<name>`, `commands::<name>` and grouped `use super::{...}` forms of each Delete name, with comments stripped and `cfg` blocks included. Both rules apply to the lists below.
2. **Crate closure of the keep side.** For every workspace crate the reachable modules name in a `crate_name::` path, take the closure of its dependencies from the unit graph:

```
RUSTC_BOOTSTRAP=1 cargo build -p contracts_core -p desktop_services -p persistence_library -p platevault_core -p platevault_solver_seiza --lib --unit-graph -Z unstable-options --offline 2>/dev/null \
  | jq -r '[.units[] | select(.pkg_id|contains("path+")) | .target.name] | unique | map(select(startswith("app_core") or startswith("persistence_") or .=="fs_executor" or .=="targeting_resolver" or .=="project_structure" or .=="metadata_video")) | join(" ")'
```

Output on `b68836ad9`:

```
persistence_core persistence_library persistence_lifecycle
```

The five `-p` crates are exactly the workspace crates that the reachable shell modules name: `contracts_core`, `desktop_services`, `persistence_library`, `platevault_core`, `platevault_solver_seiza`. A crate absent from this output is not needed by the rebuilt shell's source. A crate present is kept.

Reverse dependencies and line counts come from `cargo metadata --no-deps --offline`. Line counts are `.rs` lines under the crate directory.

## Verdicts: crates

`Delete` means: nothing on the keep side depends on it, so it can go with the legacy layer. It is a candidate for astro_plan-jpak2.14, not a decision to delete before that bead's own checks.

| Crate | Path | Lines | Dependents (kind) | Evidence | Verdict |
| --- | --- | --- | --- | --- | --- |
| `app_core` | `crates/app/core` | 43462 | `desktop_shell` (normal), `perf-bench` (normal) | not in the keep closure output; no reachable module names `app_core::` | Delete |
| `app_core_cache` | `crates/app/cache` | 677 | `app_core*` only | not in the keep closure output | Delete |
| `app_core_calibration` | `crates/app/calibration` | 4586 | `app_core`, `app_core_inbox`, `app_core_settings` | same | Delete |
| `app_core_errors` | `crates/app/errors` | 276 | `app_core*` only | same | Delete |
| `app_core_inbox` | `crates/app/inbox` | 26032 | `app_core`, `perf-bench` | same | Delete |
| `app_core_lifecycle` | `crates/app/lifecycle` | 3180 | `app_core`, `app_core_inbox` | same | Delete |
| `app_core_projects` | `crates/app/projects` | 20203 | `app_core` | same | Delete |
| `app_core_settings` | `crates/app/settings` | 4780 | `app_core` | same | Delete |
| `app_core_targets` | `crates/app/targets` | 6173 | `app_core`, `app_core_inbox`, `app_core_projects`, `perf-bench` | same | Delete |
| `persistence_calibration` | `crates/persistence/calibration` | 2494 | `app_core*`, `perf-bench` | same | Delete |
| `persistence_inbox` | `crates/persistence/inbox` | 6231 | `app_core*`, `desktop_shell` (normal), `perf-bench`, `persistence_lifecycle` (dev) | same; the `desktop_shell` use is in legacy modules only | Delete |
| `persistence_plans` | `crates/persistence/plans` | 9333 | `app_core*`, `desktop_shell` (normal), `perf-bench`, `persistence_inbox` (dev) | same | Delete |
| `persistence_sessions` | `crates/persistence/sessions` | 6067 | `app_core_calibration`, `app_core_inbox`, `app_core_projects`, `app_core_targets` | same | Delete |
| `persistence_topology` | `crates/persistence/topology` | 7688 | `app_core_inbox`, `app_core_projects` | same | Delete |
| `persistence_targets` | `crates/persistence/targets` | 4324 | `app_core*`, `desktop_shell`, `perf-bench`, `targeting_resolver` (normal) | not in the keep closure output | Delete, but see `targeting_resolver` below: it stays while that crate stays |
| `project_structure` | `crates/project/structure` | 874 | `app_core`, `app_core_projects`, `fs_executor`, `workflow_profiles` (dev) | not in the keep closure output | Delete. The `workflow_profiles` dev-dependency needs an edit first |
| `metadata_video` | `crates/metadata/video` | 66 | `app_core_inbox` only | not in the keep closure output | Delete |
| `fs_executor` | `crates/fs/executor` | 7298 | `app_core`, `app_core_projects`, `desktop_shell` (dev) | not in the keep closure output; no module in `apps/desktop/src-tauri/src` names `fs_executor::`; the dev-dependency feeds `tests/backend_journeys.rs` | Delete. The bead expected it to stay; the code gives no keep-side user. See Differences from the bead |
| `targeting_resolver` | `crates/targeting/resolver` | 4326 | `app_core_inbox`, `app_core_targets`, `desktop_shell`, `e2e_tests` (dev), `seed-builder` | not in the keep closure output. In `desktop_shell` only `resolve_cache.rs`, `lib.rs`, `bootstrap/background.rs`, `commands/lifecycle.rs` and `commands/target_lookup.rs` name it, all legacy | Keep while `seed-builder` stays. See perf-bench and seed-builder |
| `persistence_lifecycle` | `crates/persistence/lifecycle` | 9148 | includes `audit` (normal), `desktop_services` (normal) | in the keep closure output | Keep |
| `persistence_core` | `crates/persistence/core` | 4860 | most crates | in the keep closure output | Keep |
| `persistence_library` | `crates/persistence/library` | not counted | named in 12 reachable modules | it is a `-p` root of the closure | Keep |
| `targeting` | `crates/targeting` | 6443 | includes `platevault_core` (normal) | `platevault_core` depends on it | Keep |
| `platevault_eject_windows`, `platevault_picker_windows` | `crates/platevault-eject-windows`, `crates/platevault-picker-windows` | not counted | `desktop_shell` (Windows target) | `eject.rs` is reached from `library_shell.rs`; `commands/library_dialogs.rs:457` calls `platevault_picker_windows::pick_folder` | Keep |

Lines of crates not in this table were not counted.

## perf-bench and seed-builder

- **`crates/tools/perf-bench`** depends on `app_core`, `app_core_inbox`, `app_core_targets`, `persistence_calibration`, `persistence_inbox`, `persistence_plans`, `persistence_targets`, `persistence_lifecycle`, `persistence_core` and `domain_core` (`crates/tools/perf-bench/Cargo.toml` lines 13 to 24). It cannot build once `app_core` is gone. Its scenarios are `calibration_suggest.rs`, `plan_progress.rs`, `reconcile.rs` and `support.rs` under `src/`. It is run by `Taskfile.yml` (`perf-bench`, lines 479 to 489), by `scripts/check-perf-baseline.sh`, which reads `scripts/perf-baseline.json`, and by the `Perf baseline (perf-bench scenarios)` job in `.github/workflows/heavy.yml`. `scripts/check-db-boundary.sh` also names it in a comment. **Verdict: retire with `app_core`.** The Taskfile task, the script, the baseline file and the heavy job go with it. If the owner wants the perf gate kept, it needs a new harness on the rebuilt crates, which is new work and not part of the drop.
- **`crates/tools/seed-builder`** depends on `targeting_resolver` and `domain_core` only (`crates/tools/seed-builder/Cargo.toml` lines 23 and 24). It does not touch `app_core` or `persistence_*`. `crates/targeting/resolver/src/seed.rs` documents it as the tool that builds the bundled seed asset. **Verdict: keep working.** It pins `targeting_resolver` and, through that crate's normal dependency, `persistence_targets` (`crates/targeting/resolver/Cargo.toml` line 46).

Open consequence for the owner: the rebuilt shell does not use `targeting_resolver`, and only `seed-builder` and the legacy e2e pre-warm (`crates/e2e-tests/Cargo.toml`, dev-dependency) use it. Keeping the seed tool keeps two extra crates (`targeting_resolver`, `persistence_targets`). Retiring the tool lets both go.

## Verdicts: `desktop_shell` modules

`apps/desktop/src-tauri/src/library_shell.rs` reaches these 37 command modules by `crate::` paths: `appearance`, `archive_destinations`, `calibration_inputs`, `calibration_process`, `frame_review`, `frame_type_suggestion`, `home`, `import`, `import_devices`, `issues`, `library`, `library_cleanup`, `library_dialogs`, `library_update`, `lookup_provider`, `naming`, `observing_plans`, `plan_criteria`, `plate_solve`, `profiles`, `project_apply`, `project_goals`, `project_inputs`, `project_output`, `project_picker`, `project_progress`, `project_wrap_up`, `rigs`, `session_calibration`, `session_filters`, `sessions_archive`, `sessions_browse`, `settings_activity`, `setup`, `targets_list`, `view_previous`, `workflow_settings`. **Keep.**

Three more command modules are used by kept code through `super::` or a `cfg` block, so they are **Keep** too:

| Module | Used from | Lines |
| --- | --- | --- |
| `update` | `commands/library_update.rs:17` (`use super::update;`) | 183 |
| `stops` | `commands/project_wrap_up.rs:47` (`use super::stops::{Entered, Stops};`) | 83 |
| `e2e_window` | `library_shell.rs:1156` (`crate::commands::e2e_window::with_e2e_commands`, under `#[cfg(feature = "e2e")]`). Needed by the rebuilt shell's e2e build only | 165 |

One module is **Needs a decision**: `native` (205 lines). `commands/library_dialogs.rs:22` and `commands/profiles.rs:28` (both Keep) use `super::native::TauriRevealOpener` (defined at `native.rs:144`). The rest of `native.rs` takes `crate::commands::lifecycle::AppState` (`native.rs:21`), and `lifecycle.rs` uses `app_core` and `persistence_lifecycle`. Keeping `native` whole therefore keeps `lifecycle` and `app_core`. Moving `TauriRevealOpener` into a kept module and deleting the rest of `native.rs` avoids that. astro_plan-jpak2.14 chooses.

These 36 command modules are not reached from kept code by any of the forms above. Each is a **Delete** candidate: `artifacts`, `audit`, `calibration`, `calibration_tolerances`, `cleanup`, `dev`, `dev_digest`, `envelope`, `equipment`, `firstrun`, `inbox`, `ingestion`, `inventory`, `inventory_frame`, `lifecycle`, `log`, `manifests`, `onboarding`, `patterns`, `plan_apply`, `plans`, `preferences`, `prepared_views`, `projects`, `protection`, `recovery`, `review`, `roots`, `search`, `sessions` (with `sessions/groups.rs`), `settings`, `status`, `target_favourites`, `target_lookup`, `target_management`, `tools`. They total 8513 lines. `commands/plan_criteria/wire.rs` is a submodule of a kept module and stays.

The 77 modules declared in `commands/mod.rs` (78 `.rs` files including `mod.rs`, plus the `sessions/` and `plan_criteria/` directories) split into 37 reached by `crate::` paths, 3 kept through `super::` or `cfg` use, 1 needing a decision and 36 Delete. The bead's "about 40 of 81 modules" is close to the 36 plus 1.

Other top-level modules, each checked with `rg` for references outside `lib.rs`:

| Module | Referenced from | Verdict |
| --- | --- | --- |
| `bootstrap/background.rs`, `bootstrap/notify.rs`, `bootstrap/window.rs` | `lib.rs` (`notify.rs` also `background.rs`) | Delete with the legacy half of `lib.rs` |
| `bootstrap/menu.rs` | `native_shell_surfaces.rs`, `bootstrap/specta.rs`, `lib.rs` | Keep. `native_shell_surfaces` is reached from `library_shell.rs` |
| `bootstrap/specta.rs` | the legacy command list and `commands/*.rs` | Needs a per-item check. It holds the legacy `specta_builder()` that `tests/bindings.rs` calls, and the `collect_commands` list for the legacy commands. Trim it, do not delete it whole, while the library bindings still read from it |
| `bootstrap/feeds.rs` | `library_shell.rs`, `updater.rs`, `lib.rs` | Keep |
| `watcher.rs`, `frame_watcher.rs` | `lib.rs`; `frame_watcher.rs` also from `commands/inventory_frame.rs`; `watcher.rs` also from `commands/artifacts.rs` | Delete |
| `resolve_cache.rs` | `lib.rs`, `commands/lifecycle.rs`, `commands/target_lookup.rs` | Delete |
| `startup_failure.rs` | `lib.rs` | Delete |
| `clean_shutdown.rs` | `lib.rs`, `commands/recovery.rs` | Delete |
| `data_dir.rs` | `lib.rs`, `main.rs`. `library_shell.rs` has a local `data_dir` variable, not this module | Delete |
| `main.rs` (the `desktop_shell` binary) | not applicable | Delete. The `platevault-library` binary is `src/bin/platevault-library.rs` |
| `lib.rs` | 1363 lines | Split. `lib.rs` holds `build_app`, `run_app` and the legacy setup, and also declares the kept modules. Not edited here |
| `updater.rs`, `build_identity.rs`, `library_notifier.rs`, `native_shell_surfaces.rs`, `eject.rs`, `mcp_bridge_endpoint.rs` | `library_shell.rs` | Keep |
| `macos_quit.rs` | `native_shell_surfaces.rs` | Keep |
| `build_kind.rs` | no reference found with `rg` | Not decided. Check in astro_plan-jpak2.14 |

## Verdicts: `apps/desktop/src-tauri/tests`

There are 28 `.rs` files and a `support/` directory. The split follows what each file imports from `desktop_shell`, checked by reading its `use` lines.

Legacy (13 files, 4946 lines). Each names a legacy module or crate: `artifact_watcher_concurrency.rs`, `artifact_watcher_live_drop.rs`, `artifact_watcher_missing_reconciliation.rs`, `artifact_watcher_subfolder_reconciliation.rs` and `artifact_watcher_unreadable_subdir.rs` (all `desktop_shell::watcher`), `frame_watcher_live_event.rs` and `frame_watcher_symlink_gate.rs` (`desktop_shell::frame_watcher`), `groups_ipc.rs` (`commands::sessions::groups`, `commands::lifecycle::AppState`), `onboarding_subscriber_integration.rs` (`commands::onboarding`), `bindings.rs` (`desktop_shell::specta_builder()`, the legacy builder), `backend_journeys.rs`, `commands.rs` and `inbox_scan_legacy_rows.rs`. The last three were classified by a grep for `app_core`, `persistence_*`, `build_app`, `AppState` and legacy command paths (16, 92 and 11 matching lines) and by the absence of any `library_shell`, `platevault_core` or `persistence_library` line. They were not read in full.

Keep (the other 15 files): `calibration_restore_ipc.rs`, `catalog_owner_process.rs`, `frame_type_suggestion_ipc.rs`, `import_commands.rs`, `library_commands.rs`, `library_content_verify.rs`, `library_controls.rs`, `library_e2e_trash.rs`, `library_errors.rs`, `library_reregister.rs`, `library_restart.rs`, `library_updates.rs`, `mcp_bridge_endpoints.rs`, `plan_criteria_commands.rs` and `settings_activity.rs`, plus `tests/support/mod.rs`. `support/mod.rs` names `desktop_shell::` three times and `platevault_core::` once; which side uses it was not traced.

`mcp_bridge_endpoints.rs` imports from `desktop_shell::library_shell` and `desktop_shell::mcp_bridge_endpoint`.

## `crates/e2e-tests`

The crate has no `common` directory at its root. The shared code is `crates/e2e-tests/tests/common/` (`app.rs`, `boot.rs`, `fixtures.rs`, `guard.rs`, `helpers.rs`, `library.rs`, `mod.rs`). Of 15 test files, `library_rebuild_journeys.rs` and `library_shell_harness.rs` mention `platevault-library`, `library_shell` or the desktop-ui frontend URL, and `library_shell_harness.rs` documents running against `platevault-library`. The other 13 contain no such token. Whether the 13 drive the legacy app was not traced. That is the work of astro_plan-jpak2.4 to 2.7, which re-home these journeys. `common/library.rs` is used by the two library files and `common/app.rs` was not checked for its callers.

## Differences from the bead

- `cargo tree --bin` does not exist, so the verdicts rest on the unit graph plus module reach, not on two `cargo tree` runs.
- `fs_executor`: the bead said it stays. No module in the rebuilt shell names it, and no crate in the keep closure depends on it. Only `app_core`, `app_core_projects` and the shell's dev-dependency (`e2e-trash-fake`, for the legacy `backend_journeys.rs`) use it. If the owner knows of a keep-side user that does not exist yet, that changes this row.
- `targeting_resolver`: the bead said it stays. The shell's code uses it only in legacy modules. It stays only because `seed-builder` and the legacy e2e pre-warm depend on it.
- `seed-builder` does not depend on `app_core` or `persistence_*`. The bead listed it with `perf-bench` as a dependent of both.
- `crates/e2e-tests/common` does not exist; the path is `crates/e2e-tests/tests/common`.
- The bead gave about 110k lines for `app_core*` and about 36k for `persistence_*`. The counts here are 109,369 for the nine `app_core*` crates and 36,137 for the six legacy `persistence_*` crates, as the sum of the table's line column.

## Not checked

- Whether the rebuilt shell compiles with each Delete candidate removed. `cargo check` after removal is jpak2.14's gate.
- Macro-generated paths in the module reach. `super::` and `cfg` use was checked for the command modules and the top-level modules in the table above, not for each file of the crates.
- Feature-gated dependencies other than the default and `--offline` resolution. The `dev-tools` and `e2e` features of `desktop_shell` were not run through the unit graph.
- Crates not named in the table, such as `workflow_artifacts`, `workflow_profiles`, `calibration_*`, `sessions`, `patterns` and `subframe_metrics`. The first two appear in the keep closure output; no verdict is given for any of them.
- The remaining `crates/e2e-tests/tests` files and the `apps/desktop/scripts` files.
