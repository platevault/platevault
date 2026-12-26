#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Decide the verdict of a required aggregate job in ci.yml.
#
# The `verdict` job (published as "ci-gate / verdict") runs under `always()`, so it
# reports on every PR even when a lane is idle. It checks three groups of jobs in one
# call (GATE=integration,ui,supply-chain): the Linux gates, the heavy tier with the
# release scripts, and the supply-chain audit. Each group name alone also works, and
# is what the cases in test-check-gates.sh use.
# That makes "skipped" ambiguous: a job the change does not need is skipped on
# purpose, but a job it DOES need can also end up skipped (an `if:` that drifted,
# or an upstream job that never started), and a skipped job must not read as a
# pass. So the verdict is built from the lane decisions of `changes`:
#
#   1. a draft fails first, with its own message (the jobs behind it never ran);
#   2. `changes` must have succeeded, or the lane outputs below are empty and
#      every job would read as idle;
#   3. every lane output must be exactly 'true' or 'false': an empty or missing
#      one would read as an idle lane and admit an untested merge group;
#   4. each job the change needs ("expected") must have concluded `success`
#      (missing, empty, skipped, failed and cancelled all fail);
#   5. every other job must be `success` or `skipped`, never failed or cancelled.
#
# The expectation table below mirrors each job's own `if:` in ci.yml.
# scripts/ci/test-check-gates.sh evaluates those `if:` expressions for every lane
# combination and fails when the two disagree, so they cannot drift apart.
#
# Input (environment):
#   GATE            integration, ui and supply-chain, alone or as a comma-separated
#                   list. It names the groups whose jobs must all appear in NEEDS.
#   NEEDS           the aggregate's `needs` context as JSON (toJSON(needs))
#   DRAFT           'true' on a draft pull request
#   RUST FRONTEND SCRIPTS SPEC_CONTRACTS
#                   needs.changes.outputs.{rust,frontend,scripts,spec_contracts}
#   ALL_FILES       needs.changes.outputs.all_files (CSV of changed paths)
#   EVENT           github.event_name. Decides which jobs are queue lanes, from
#                   the event itself and not from a `changes` output that could
#                   come back empty: on merge_group and push every test lane (Rust
#                   and vitest tests, doctests, catalog Xvfb) is needed whatever
#                   the lanes, a docs-only change included, and the gate fails
#                   unless each one succeeded. On pull_request the Rust and vitest
#                   tests follow their lane and the doctests and catalog Xvfb are
#                   idle by design. Any other value, or none, fails.
#   QUEUE_COVERED   needs.changes.outputs.queue_covered. 'true' only on a push whose
#                   exact SHA already passed in the merge queue: the job that seeds
#                   no cache (frontend-workspace-tests) may then be skipped, never
#                   failed or cancelled. Empty or 'false' means it is needed as
#                   usual. Any other value, or 'true' on another event, fails.
#   HEAVY_TIER      needs.changes.outputs.heavy_tier: 'true' on a pull request with
#                   the `ci:heavy` label. The `heavy` job (heavy.yml) is then needed.
#                   Otherwise its `if:` skips it, and the gate accepts `skipped` or
#                   `success`, never a failure. It must be exactly 'true' or 'false',
#                   and 'true' only on pull_request.
#   DESKTOP_VITEST  needs.changes.outputs.desktop_vitest and ui_vitest: full, related
#   UI_VITEST       or none. On a pull request frontend-tests and
#                   frontend-workspace-tests are needed unless theirs is none (a
#                   docs-only change). The merge queue and main ignore them. Any
#                   other value fails.
#   DRIFT_CARGO     needs.changes.outputs.drift_cargo. 'false' only when a Rust change
#                   is confined to test files: `generated-drift` is then not needed
#                   and `contracts-drift` covers the declaration half. Anything but
#                   'false' (empty, unreadable) means a generator input changed.
#   EVENT also decides supply-chain-audit: it is needed on pull_request and
#                   merge_group and skipped by design on push (nightly.yml audits).
#   OS_MACOS        needs.changes.outputs.os_macos and os_windows: 'true' when a pull
#   OS_WINDOWS      request touches a crate with code for that OS, a shared driver or
#                   an unknown path. os-macos and os-windows are then needed. The
#                   merge queue and main need both whatever these say.
# Exit: 0 pass, 1 fail, 2 bad input.
set -euo pipefail

: "${GATE:?GATE is required}"
: "${NEEDS:?NEEDS is required}"
DRAFT="${DRAFT:-false}"
RUST="${RUST:-}"
FRONTEND="${FRONTEND:-}"
SCRIPTS="${SCRIPTS:-}"
SPEC_CONTRACTS="${SPEC_CONTRACTS:-}"
ALL_FILES="${ALL_FILES:-}"
EVENT="${EVENT:-}"
QUEUE_COVERED="${QUEUE_COVERED:-false}"
HEAVY_TIER="${HEAVY_TIER:-}"
UI_VITEST="${UI_VITEST:-}"
DESKTOP_VITEST="${DESKTOP_VITEST:-}"
DRIFT_CARGO="${DRIFT_CARGO:-true}"
OS_MACOS="${OS_MACOS:-}"
OS_WINDOWS="${OS_WINDOWS:-}"
case "$DRIFT_CARGO" in
  true | false) ;;
  *) DRIFT_CARGO=true ;; # an unreadable output runs the check
esac
case "$EVENT" in
  pull_request) HEAVY=false ;;
  merge_group | push) HEAVY=true ;;
  *)
    echo "::error::EVENT is '$EVENT', expected pull_request, merge_group or push. Refusing to guess which jobs are heavy."
    exit 1 ;;
esac

case "$QUEUE_COVERED" in
  false) ;;
  true)
    if [ "$EVENT" != push ]; then
      echo "::error::QUEUE_COVERED is true on a '$EVENT' run; only a push can be covered by a queue run."
      exit 1
    fi ;;
  *)
    echo "::error::QUEUE_COVERED is '$QUEUE_COVERED', expected true or false. Running everything is the safe reading, so the gate refuses to guess."
    exit 1 ;;
esac

# 0 when `job` is needed by this change.
expected() {
  case "$1" in
    rust-guards) [ "$RUST" = true ] || [ "$SCRIPTS" = true ] ;;
    # The cargo half runs when a generator input changed. `${DRIFT_CARGO:-true}`:
    # an unset or empty value runs it, and the drift test sources this function alone.
    generated-drift)
      [ "$RUST" = true ] && [ "${DRIFT_CARGO:-true}" != false ] ;;
    # Lint runs on the pull request only: the merge queue and main do not lint again.
    # `${HEAVY:-}` because the drift test sources this function alone.
    clippy)
      [ "$RUST" = true ] && [ "${HEAVY:-}" != true ] ;;
    # The test lanes: every merge_group and push needs them whatever the lanes,
    # a pull request needs the Rust and vitest tests on their lane.
    rust-tests)
      [ "$HEAVY" = true ] || [ "$RUST" = true ] ;;
    rust-doctests | catalog-xvfb)
      [ "$HEAVY" = true ] ;;
    # The macOS and Windows jobs: every merge_group and push, and a pull request
    # on that OS's lane. `${OS_...:-}` because the drift test sources this alone.
    os-macos)
      [ "$HEAVY" = true ] || [ "${OS_MACOS:-}" = true ] ;;
    os-windows)
      [ "$HEAVY" = true ] || [ "${OS_WINDOWS:-}" = true ] ;;
    contracts-drift)
      { [ "$RUST" != true ] || [ "${DRIFT_CARGO:-true}" = false ]; } \
        && { [ "$FRONTEND" = true ] || [ "$SPEC_CONTRACTS" = true ]; } ;;
    frontend-lint | catalog-copy)
      [ "$FRONTEND" = true ] && [ "${HEAVY:-}" != true ] ;;
    frontend-typecheck)
      [ "$FRONTEND" = true ] ;;
    # On a pull request the planner's vitest scope decides: none only on a
    # docs-only change. `${..._VITEST:-}` because the drift test sources this alone.
    frontend-tests)
      [ "$HEAVY" = true ] || [ "${DESKTOP_VITEST:-}" != none ] ;;
    frontend-workspace-tests)
      # A push covered by a queue run on the same SHA skips it: it seeds no cache.
      # `${QUEUE_COVERED:-}` because the drift test sources this function alone.
      if [ "$HEAVY" = true ]; then
        [ "${QUEUE_COVERED:-}" != true ]
      else
        [ "${UI_VITEST:-}" != none ]
      fi ;;
    heavy)
      # The heavy tier (heavy.yml) runs in full on a `ci:heavy` PR, whatever the lanes.
      [ "${HEAVY_TIER:-}" = true ] ;;
    # The shared audit runs on every pull request and merge group once `changes`
    # succeeded (checked before the table is read), and is skipped on a push.
    # `${EVENT:-}` because the drift test sources this function alone.
    supply-chain-audit)
      [ "${EVENT:-}" != push ] ;;
    release-scripts)
      # Actions `contains()` ignores case, and this must decide exactly as the job's
      # own `if:` does, so both sides are lowercased before matching.
      local files="${ALL_FILES,,}"
      [ "$SCRIPTS" = true ] \
        || [[ "$files" == *".github/workflows/build-installers.yml"* ]] \
        || [[ "$files" == *".github/workflows/signed-build-check.yml"* ]] ;;
    *) return 2 ;;
  esac
}

for group in ${GATE//,/ }; do
  case "$group" in
    integration | ui | supply-chain) ;;
    *) echo "::error::GATE must list integration, ui or supply-chain, got '$group'." >&2; exit 2 ;;
  esac
done

jq -r 'to_entries[] | "\(.key)=\(.value.result)"' <<<"$NEEDS"

if [ "$DRAFT" = true ]; then
  echo "::error::draft: CI did not run. Mark the PR ready."
  exit 1
fi

changes_result=$(jq -r '.changes.result // "absent"' <<<"$NEEDS")
if [ "$changes_result" != success ]; then
  echo "::error::Detect changes (CI) concluded '$changes_result', so no lane decision can be trusted."
  exit 1
fi

failed=0
for lane in RUST FRONTEND SCRIPTS SPEC_CONTRACTS HEAVY_TIER OS_MACOS OS_WINDOWS; do
  case "${!lane}" in
    true | false) ;;
    *) echo "::error::lane output $lane is '${!lane}', expected true or false, so no lane decision can be trusted."; failed=1 ;;
  esac
done
for scope in DESKTOP_VITEST UI_VITEST; do
  case "${!scope}" in
    full | related | none) ;;
    *) echo "::error::${scope,,} is '${!scope}', expected full, related or none, so no lane decision can be trusted."; failed=1 ;;
  esac
done
if [ "$failed" -ne 0 ]; then
  exit 1
fi
if [ "$HEAVY_TIER" = true ] && [ "$EVENT" != pull_request ]; then
  echo "::error::HEAVY_TIER is true on a '$EVENT' run; only a pull request with the ci:heavy label runs the heavy tier in ci.yml."
  exit 1
fi
# A job dropped from `needs` would never be inspected, so the gate names the jobs
# it has to see.
must_need=""
for group in ${GATE//,/ }; do
  case "$group" in
    integration)
      must_need="$must_need rust-guards clippy rust-tests rust-doctests catalog-xvfb generated-drift contracts-drift frontend-lint frontend-typecheck frontend-tests frontend-workspace-tests catalog-copy os-macos os-windows" ;;
    ui) must_need="$must_need heavy release-scripts" ;;
    supply-chain) must_need="$must_need supply-chain-audit" ;;
  esac
done
if [ -z "${must_need// /}" ]; then
  echo "::error::GATE '$GATE' names no group, so no job would be checked." >&2
  exit 2
fi
for job in $must_need; do
  if [ "$(jq -r --arg j "$job" 'has($j)' <<<"$NEEDS")" != true ]; then
    echo "::error::the $GATE gate does not list '$job' in its needs, so it would never be checked."
    failed=1
  fi
done
while IFS=$'\t' read -r job result; do
  [ "$job" = changes ] && continue
  rc=0
  expected "$job" || rc=$?
  if [ "$rc" -eq 2 ]; then
    echo "::error::'$job' is in the needs of the $GATE gate but not in the expectation table of scripts/ci/check-gates.sh."
    failed=1
  elif [ "$rc" -eq 0 ]; then
    if [ "$result" != success ]; then
      echo "::error::$job is needed by this change and concluded '$result'."
      failed=1
    fi
  else
    case "$result" in
      success | skipped) ;;
      *) echo "::error::$job concluded '$result'."; failed=1 ;;
    esac
  fi
done < <(jq -r 'to_entries[] | "\(.key)\t\(.value.result)"' <<<"$NEEDS")

if [ "$failed" -ne 0 ]; then
  exit 1
fi
echo "Every job this change needs succeeded, and the rest were idle."
