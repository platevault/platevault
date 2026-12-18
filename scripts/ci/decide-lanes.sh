#!/usr/bin/env bash
# Decide the CI lanes from the paths-filter booleans of the `changes` job in
# ci.yml. Each input is an env var named after its filter (ALL, RUST, DOCS,
# UNCLASSIFIED, ...), exactly "true" or "false"; anything else (empty, missing)
# fails the run rather than reading as false. The workflow's own
# matcher does all path matching; this script only combines its answers.
# Prints rust=, frontend=, frontend_full=, docs_only= lines.
set -euo pipefail

is() { [ "${!1:-}" = true ]; }

# Every raw filter boolean must be exactly 'true' or 'false'. An empty or missing
# value (a filter step that did not run, an output renamed away) would otherwise
# read as false and turn a Rust edit into a valid-looking docs-only change.
validate_inputs() {
  local v bad=0
  for v in ALL FORCE_FULL_SHARED FORCE_FULL_RUST FORCE_FULL_FRONTEND FRONTEND_FULL \
    RUST FRONTEND SCRIPTS DOCS UNCLASSIFIED; do
    case "${!v:-}" in
      true | false) ;;
      *) echo "::error::paths-filter output '$v' is '${!v:-}', expected true or false." >&2; bad=1 ;;
    esac
  done
  return "$bad"
}

decide() {
  local rust=false frontend=false frontend_full=false docs_only=false
  if is FORCE_FULL_SHARED || is FORCE_FULL_RUST || is RUST; then rust=true; fi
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
    rust=true frontend=true
  elif is ALL && ! is RUST && ! is FRONTEND && ! is FRONTEND_FULL && ! is FORCE_FULL_SHARED \
    && ! is FORCE_FULL_RUST && ! is FORCE_FULL_FRONTEND && ! is SCRIPTS && ! is DOCS; then
    echo "::notice::No path filter matched this change; running both lanes rather than assuming it is inert." >&2
    rust=true frontend=true
  fi
  # Run every vitest spec rather than the `related` subset.
  if is FORCE_FULL_SHARED || is FORCE_FULL_FRONTEND || is FRONTEND_FULL; then frontend_full=true; fi
  # At least one doc changed and nothing else.
  if [ "$rust" = false ] && [ "$frontend" = false ] && is DOCS && ! is UNCLASSIFIED; then
    docs_only=true
  fi
  printf 'rust=%s\nfrontend=%s\nfrontend_full=%s\ndocs_only=%s\n' \
    "$rust" "$frontend" "$frontend_full" "$docs_only"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  validate_inputs
  decide
fi
