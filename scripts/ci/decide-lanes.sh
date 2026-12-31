#!/usr/bin/env bash
# Decide the CI lanes from the paths-filter booleans of the `changes` job in
# ci.yml. Each input is an env var named after its filter (ALL, RUST, DOCS,
# UNCLASSIFIED, ...), exactly "true" or "false"; anything else (empty, missing)
# fails the run rather than reading as false. The workflow's own
# matcher does all path matching; this script only combines its answers.
# Prints rust=, frontend=, frontend_full=, full_suite=, docs_only=, drift_cargo= lines.
# full_suite=true means a full-suite trigger (FORCE_FULL_SHARED: the lockfiles,
# root manifests, Taskfile.yml, scripts, ci.yml) or an unknown path changed: both
# consumers must run their whole suite (cargo test --workspace, vitest run) and
# not scope to the other changed files. frontend_full is true whenever full_suite is.
# Then desktop_vitest= and ui_vitest= lines (vitest_scope below): how a pull
# request scopes the two vitest jobs. Then os_macos= and os_windows= lines
# (os_lanes below): whether a pull request runs the macOS and Windows jobs.
set -euo pipefail

is() { [ "${!1:-}" = true ]; }

# Every raw filter boolean must be exactly 'true' or 'false'. An empty or missing
# value (a filter step that did not run, an output renamed away) would otherwise
# read as false and turn a Rust edit into a valid-looking docs-only change.
INPUTS=(ALL FORCE_FULL_SHARED FORCE_FULL_RUST FORCE_FULL_FRONTEND FRONTEND_FULL
  RUST FRONTEND SCRIPTS DOCS UNCLASSIFIED DRIFT_INPUTS SPEC_CONTRACTS DESKTOP_OTHER DESKTOP_UI_OTHER DESKTOP_UI_SETUP
  OS_MACOS OS_WINDOWS)

# QUEUE_FULL=true: the merge queue could not read its base, so the filter did not
# run and every input is empty. Read every one as true, which turns every lane on
# (fail closed). Skipping the filter alone would leave the gates' `if:` empty.
force_inputs() {
  local v
  if [ "${QUEUE_FULL:-}" = true ]; then
    echo "::notice::Queue base unreadable; every lane runs." >&2
    for v in "${INPUTS[@]}"; do export "$v=true"; done
  fi
}

validate_inputs() {
  local v bad=0
  for v in "${INPUTS[@]}"; do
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
  # The cargo half of the generated-artifact check (`task check-generated`) can
  # only change when a generator input changed: Rust outside the test files, a
  # manifest or lockfile, or a shared driver (Taskfile.yml, scripts, ci.yml). A Rust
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
# in full and never read this. Arguments: the frontend_full, rust and frontend
# values that decide printed. Each output is full, related or none.
#   full     the job runs its whole suite, four shards. desktop_vitest: on
#            frontend_full or a desktop file outside its source modules and the
#            Rust crate (DESKTOP_OTHER). ui_vitest: on frontend_full, a desktop-ui
#            file outside its source modules, the desktop-ui setup file, or a spec
#            contract, which the contracts package tests read from disk.
#   related  one job runs `vitest related` over the changed source modules plus
#            every spec that reads files from disk, which the import graph cannot
#            see (scripts/ci/vitest-related-args.sh). Any other change on the Rust
#            or frontend lane, a Rust-only one included: such a spec can read a
#            file outside both apps (first-frame.test.ts reads
#            src-tauri/src/commands/first_frame.js).
#   none     no Rust, frontend or spec-contract change (a docs-only change): the
#            job skips.
vitest_scope() {
  local frontend_full=$1 rust=$2 frontend=$3 desktop_vitest=none ui_vitest=none lanes=false
  if [ "$rust" = true ] || [ "$frontend" = true ] || is SPEC_CONTRACTS; then lanes=true; fi
  if [ "$lanes" = true ]; then
    desktop_vitest=related ui_vitest=related
    if [ "$frontend_full" = true ] || is DESKTOP_OTHER; then desktop_vitest=full; fi
    if [ "$frontend_full" = true ] || is DESKTOP_UI_OTHER || is DESKTOP_UI_SETUP || is SPEC_CONTRACTS; then
      ui_vitest=full
    fi
  fi
  printf 'desktop_vitest=%s\nui_vitest=%s\n' "$desktop_vitest" "$ui_vitest"
}

# Whether a pull request runs the macOS and Windows jobs (os-macos, os-windows);
# the merge queue and main always run them and never read this. Argument: the
# full_suite value that decide printed, true for a shared driver (lockfiles,
# root manifests, Taskfile.yml, scripts, ci.yml) and for an unknown path, which
# covers every other workflow file and root config (rust-toolchain.toml,
# clippy.toml, .config/nextest.toml). A crate manifest (FORCE_FULL_RUST) can move
# an OS-gated dependency, so it runs both. Otherwise each runs only when a changed
# file is in a crate with code for that OS (OS_MACOS, OS_WINDOWS: the `os_macos`
# and `os_windows` filters in ci.yml).
os_lanes() {
  local full_suite=$1 macos=false windows=false
  if [ "$full_suite" = true ] || is FORCE_FULL_RUST || is OS_MACOS; then macos=true; fi
  if [ "$full_suite" = true ] || is FORCE_FULL_RUST || is OS_WINDOWS; then windows=true; fi
  printf 'os_macos=%s\nos_windows=%s\n' "$macos" "$windows"
}

# The lane block, then the vitest scope block, then the OS block.
plan() {
  local lanes
  lanes=$(decide)
  printf '%s\n' "$lanes"
  vitest_scope "$(sed -n 's/^frontend_full=//p' <<<"$lanes")" \
    "$(sed -n 's/^rust=//p' <<<"$lanes")" "$(sed -n 's/^frontend=//p' <<<"$lanes")"
  os_lanes "$(sed -n 's/^full_suite=//p' <<<"$lanes")"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  force_inputs
  validate_inputs
  plan
fi
