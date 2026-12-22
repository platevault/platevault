#!/usr/bin/env bash
# Decide the CI lanes from the paths-filter booleans of the `changes` job in
# ci.yml. Each input is an env var named after its filter (ALL, RUST, DOCS,
# UNCLASSIFIED, ...), exactly "true" or "false"; anything else (empty, missing)
# fails the run rather than reading as false. The workflow's own
# matcher does all path matching; this script only combines its answers.
# Prints rust=, frontend=, frontend_full=, full_suite=, docs_only=, drift_cargo= lines.
# full_suite=true means a full-suite trigger (FORCE_FULL_SHARED: the lockfiles,
# root manifests, justfile, scripts, ci.yml) or an unknown path changed: both
# consumers must run their whole suite (cargo test --workspace, vitest run) and
# not scope to the other changed files. frontend_full is true whenever full_suite is.
# Then desktop_vitest= and ui_vitest= lines (vitest_scope below): how a pull
# request scopes the two vitest jobs.
set -euo pipefail

is() { [ "${!1:-}" = true ]; }

# Every raw filter boolean must be exactly 'true' or 'false'. An empty or missing
# value (a filter step that did not run, an output renamed away) would otherwise
# read as false and turn a Rust edit into a valid-looking docs-only change.
validate_inputs() {
  local v bad=0
  for v in ALL FORCE_FULL_SHARED FORCE_FULL_RUST FORCE_FULL_FRONTEND FRONTEND_FULL \
    RUST FRONTEND SCRIPTS DOCS UNCLASSIFIED DRIFT_INPUTS DESKTOP_SRC DESKTOP_UI_SRC DESKTOP_UI_OTHER; do
    case "${!v:-}" in
      true | false) ;;
      *) echo "::error::paths-filter output '$v' is '${!v:-}', expected true or false." >&2; bad=1 ;;
    esac
  done
  return "$bad"
}

decide() {
  local rust=false frontend=false frontend_full=false full_suite=false docs_only=false drift_cargo=false
  if is FORCE_FULL_SHARED || is FORCE_FULL_RUST || is RUST; then rust=true; fi
  # A shared driver moves both lanes at once (a lockfile bump can change any
  # crate or package), so neither can be scoped to the other changed files.
  if is FORCE_FULL_SHARED; then full_suite=true; fi
  # `frontend_full` activates the frontend lane as well as widening it: an i18n
  # catalogue change matches only frontend_full, and must still run a lane.
  if is FORCE_FULL_SHARED || is FORCE_FULL_FRONTEND || is FRONTEND || is FRONTEND_FULL; then
    frontend=true
  fi
  # Fail closed on paths no filter recognises: run both lanes rather than
  # assume the change is inert. `unclassified` is true when some changed file
  # matches no pattern, even beside a doc or a Rust edit (.config/nextest.toml
  # lands here). The second test is main's original check, for when no filter
  # matched at all.
  if is UNCLASSIFIED; then
    echo "::notice::A changed file matches no path filter; running both lanes rather than assuming it is inert." >&2
    rust=true frontend=true drift_cargo=true full_suite=true
  elif is ALL && ! is RUST && ! is FRONTEND && ! is FRONTEND_FULL && ! is FORCE_FULL_SHARED \
    && ! is FORCE_FULL_RUST && ! is FORCE_FULL_FRONTEND && ! is SCRIPTS && ! is DOCS; then
    echo "::notice::No path filter matched this change; running both lanes rather than assuming it is inert." >&2
    rust=true frontend=true drift_cargo=true full_suite=true
  fi
  # The cargo half of the generated-artifact check (`just check-generated`) can
  # only change when a generator input changed: Rust outside the test files, a
  # manifest or lockfile, or a shared driver (justfile, scripts, ci.yml). A Rust
  # change confined to test files skips it. `DRIFT_INPUTS` is the paths-filter
  # answer for the first of these; the force_full filters cover the rest.
  if is FORCE_FULL_SHARED || is FORCE_FULL_RUST || is DRIFT_INPUTS; then drift_cargo=true; fi
  # Run every vitest spec rather than the `related` subset. An unknown path
  # beside a desktop module must not reach `vitest related`, which cannot see it.
  if is FORCE_FULL_SHARED || is FORCE_FULL_FRONTEND || is FRONTEND_FULL || [ "$full_suite" = true ]; then
    frontend_full=true
  fi
  # At least one doc changed and nothing else.
  if [ "$rust" = false ] && [ "$frontend" = false ] && is DOCS && ! is UNCLASSIFIED; then
    docs_only=true
  fi
  printf 'rust=%s\nfrontend=%s\nfrontend_full=%s\nfull_suite=%s\ndocs_only=%s\ndrift_cargo=%s\n' \
    "$rust" "$frontend" "$frontend_full" "$full_suite" "$docs_only" "$drift_cargo"
}

# How a pull request scopes the two vitest jobs; the merge queue and main run both
# in full and never read this. Argument: the frontend_full that decide printed.
#   desktop_vitest  `related` when a desktop source module changed and nothing
#                   widens the run (shard 1 runs `vitest related`), else `full`.
#                   The job itself still follows the frontend lane.
#   ui_vitest       `full` on frontend_full or any desktop-ui file outside its
#                   source modules (config, setup, messages, tokens, scripts);
#                   `related` when a desktop or desktop-ui source module changed
#                   (desktop-ui imports the desktop bindings); else `none`, which
#                   skips the desktop-ui job: no desktop-ui spec can be affected.
vitest_scope() {
  local frontend_full=$1 desktop_vitest=full ui_vitest=none
  if [ "$frontend_full" != true ] && is DESKTOP_SRC; then desktop_vitest=related; fi
  if [ "$frontend_full" = true ] || is DESKTOP_UI_OTHER; then
    ui_vitest=full
  elif is DESKTOP_SRC || is DESKTOP_UI_SRC; then
    ui_vitest=related
  fi
  printf 'desktop_vitest=%s\nui_vitest=%s\n' "$desktop_vitest" "$ui_vitest"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  validate_inputs
  lanes=$(decide)
  printf '%s\n' "$lanes"
  vitest_scope "$(sed -n 's/^frontend_full=//p' <<<"$lanes")"
fi
