---
title: Drop the legacy app after the rebuilt shell ships in a release candidate
status: proposed
date: 2026-12-24
---

# Drop the legacy app after the rebuilt shell ships in a release candidate

## Status

Proposed. The owner confirms the layout and the Rust scope in the pull request that adds this ADR. The text below states a default for each and marks it. The no-upgrade ruling below is the owner's, given on 2026-12-24.

## Context

Two applications are in the repository at `b68836ad9`.

- The legacy app: the frontend in `apps/desktop/src`, the `desktop_shell` binary in `apps/desktop/src-tauri/src/main.rs`, and the Rust layer behind it (`app_core*`, `persistence_*`, the legacy command modules in `apps/desktop/src-tauri/src/commands`). `apps/desktop/src-tauri/tauri.conf.json` serves `apps/desktop/dist` and `Cargo.toml` sets `default-run = "desktop_shell"`.
- The rebuilt app: the frontend in `apps/desktop-ui` and the `platevault-library` binary (`apps/desktop/src-tauri/src/bin/platevault-library.rs`, calling `library_shell::run`). Its Tauri config is `apps/desktop/src-tauri/library/tauri.conf.json`, which serves `../../../desktop-ui/dist` and uses the same bundle identifier as the legacy config, `dev.astro-plan.astro-library-manager`.

`docs/development/frontend-transition.md` says the replacement is promoted from `apps/desktop-ui/src` to `apps/desktop/src` at the `astro-plan-qnv6v` cutover, and names the tag `legacy-ui-before-rebuild` (commit `3bb56c5909263920f840e8b48a4620c450f4265b`) as the recovery point. That tag predates the rebuild's work on both trees. The audit in `docs/development/legacy-rust-audit.md` lists which Rust is legacy-only.

Spec 063 states that the rebuild starts from a fresh catalog, with no catalog migration and no requirement to read or upgrade an earlier catalog (`specs/063-clean-rebuild-contract/spec.md`, D-W115). ADR 0003 allows the reset.

## Decision

### No upgrade story

No install base exists, so the drop has no upgrade story. No installer, migration, backup or in-app notice is added for users of the legacy app. This is the owner's ruling of 2026-12-24. It matches D-W115 in spec 063. If an install base appears before the drop, this ruling reopens.

### Order: switch, one release candidate, then delete

1. Move the library bindings output under `apps/desktop-ui/src/api/generated` (astro_plan-jpak2.2).
2. Move the release gate and the dev-route check onto `apps/desktop-ui/dist` (astro_plan-jpak2.3). This lands before the switch.
3. Re-home the legacy journeys on the rebuilt shell (astro_plan-jpak2.4 to astro_plan-jpak2.7).
4. Cut the tag below (astro_plan-jpak2.10). Pushing the tag is the owner's step: a tag push is hard to undo, and jpak2.10 says to confirm it with the owner.
5. Switch the default application to the rebuilt shell (`astro-plan-qnv6v`). The switch changes the default runtime, build and validation selection. It deletes and replaces no legacy file, so reverting it restores the legacy default.
6. Ship at least one release candidate with the switch. Delete nothing before that release candidate has been published. The owner ruled on 2026-12-23 that nothing is deleted until the switch has shipped in a release candidate.
7. Delete the legacy frontend, its ratchets and CI jobs (astro_plan-jpak2.12), then the legacy Rust (astro_plan-jpak2.14), then clean up the docs (astro_plan-jpak2.15).

Release candidates follow `docs/release/release-candidates.md`: a tag `rc/vX.Y.Z-rc.N` on a commit of main.

### Tag policy

An annotated tag `legacy-app-before-drop` is cut on main before the switch and is not moved afterwards. It marks the last commit that holds both applications in a working state. It replaces `legacy-ui-before-rebuild` as the recovery point for legacy source. `frontend-transition.md` names both. The old tag stays and is not changed.

### Layout (needs owner confirmation)

Default (pending owner confirmation): keep `apps/desktop-ui` and delete `apps/desktop/src` only (step 7, astro_plan-jpak2.12), leaving `apps/desktop` as the Tauri host. No bead moves the frontend directory. This matches astro_plan-jpak2.2 (bindings in `apps/desktop-ui/src/api/generated`) and astro_plan-jpak2.12 (deletes `apps/desktop/src` and keeps `@astro-plan/desktop` as a minimal shell). The package that holds the frontend keeps a different name from the directory that holds the Tauri config.

Alternative: follow `frontend-transition.md`. The rebuilt frontend moves from `apps/desktop-ui` to `apps/desktop`, replacing the legacy frontend, and `apps/desktop-ui` is removed. The move replaces the legacy frontend, so it would be the delete. It therefore happens after the release candidate, in step 7 and not at the switch, and the switch only repoints the default. The `astro-plan-qnv6v` bead text ("final apps/desktop-ui to apps/desktop promotion") would then have to change, and no bead owns the move yet: one would be added to astro_plan-jpak2.

### Rust scope (needs owner confirmation)

Default (pending owner confirmation): every Delete row of the audit, deleted in astro_plan-jpak2.14 after the frontend delete. The legacy Rust layer is in scope for deletion, after the frontend delete. The candidate list is the Delete rows of `docs/development/legacy-rust-audit.md`. That audit decides each crate and module, and astro_plan-jpak2.14 re-checks each with a build before removal. Crates that the rebuilt shell uses stay.

Two open points sit in the audit and are not decided here: whether `crates/tools/perf-bench` is retired with `app_core`, and whether `targeting_resolver` stays for `crates/tools/seed-builder`.

### Required check names

The merge queue's required check names keep their names. A job's content may change, but a name does not disappear until the owner edits the ruleset. This follows the delivery plan for the drop (astro_plan-jpak2).

## Consequences

- Reverting the switch before the delete restores the legacy app as the default, because the switch deletes and replaces nothing (steps 5 and 6) under either layout. After the delete, recovery is `git revert` of the deleting commit, or a checkout of `legacy-app-before-drop`.
- The catalogue is separate from the source tree, so a source revert does not touch it. The legacy app and the rebuilt app use separate catalogues (`frontend-transition.md`). The legacy runtime never opens the rebuilt catalogue.
- Threat model: ADR 0010 applies. The risk of this change is an honest mistake, such as deleting something the rebuilt shell still uses or removing a required CI check name. Both are caught by the audit, the build after each removal and the unchanged check names. Nothing here adds protection against a deliberate local actor.
- Specs and docs that name `apps/desktop/src` change in astro_plan-jpak2.15.

## Not decided here

- The layout and Rust scope above, until the owner confirms them.
- Which legacy-only features are ported or dropped. That was astro_plan-jpak2.8.
