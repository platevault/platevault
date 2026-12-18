#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Decide the verdict of a required aggregate job in ci.yml.
#
# The aggregates (`integration`, published as "Unit + integration (L1+L2) —
# ubuntu-latest", and `ui-e2e-gate`, published as "UI mock-mode (Playwright)")
# run under `always()`, so they report on every PR even when their lane is idle.
# That makes "skipped" ambiguous: a job the change does not need is skipped on
# purpose, but a job it DOES need can also end up skipped (an `if:` that drifted,
# or an upstream job that never started), and a skipped job must not read as a
# pass. So the verdict is built from the lane decisions of `changes`:
#
#   1. a draft fails first, with its own message (the jobs behind it never ran);
#   2. `changes` must have succeeded, or the lane outputs below are empty and
#      every job would read as idle;
#   3. each job the change needs ("expected") must have concluded `success`;
#   4. every other job must be `success` or `skipped`, never failed or cancelled.
#
# The expectation table below mirrors each job's own `if:` in ci.yml.
# scripts/ci/test-check-gates.sh evaluates those `if:` expressions for every lane
# combination and fails when the two disagree, so they cannot drift apart.
#
# Input (environment):
#   GATE            integration | ui
#   NEEDS           the aggregate's `needs` context as JSON (toJSON(needs))
#   DRAFT           'true' on a draft pull request
#   RUST FRONTEND SCRIPTS SPEC_CONTRACTS
#                   needs.changes.outputs.{rust,frontend,scripts,spec_contracts}
#   ALL_FILES       needs.changes.outputs.all_files (CSV of changed paths)
#   HEAVY           needs.changes.outputs.heavy: 'false' on a pull request, where
#                   the heavy jobs (tests, Playwright) are idle by design; they run
#                   in the merge queue and on main. Unset means 'true' (fail closed).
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
HEAVY="${HEAVY:-true}"

# 0 when `job` is needed by this change.
expected() {
  case "$1" in
    rust-guards) [ "$RUST" = true ] || [ "$SCRIPTS" = true ] ;;
    clippy | generated-drift)
      [ "$RUST" = true ] ;;
    release-check | rust-tests | rust-selection | rust-doctests | catalog-xvfb | mcp-bridge)
      [ "$RUST" = true ] && [ "$HEAVY" = true ] ;;
    contracts-drift)
      [ "$RUST" != true ] && { [ "$FRONTEND" = true ] || [ "$SPEC_CONTRACTS" = true ]; } ;;
    frontend-lint | frontend-typecheck)
      [ "$FRONTEND" = true ] ;;
    frontend-tests | frontend-workspace-tests | ui-e2e | ui-e2e-desktop-ui)
      [ "$FRONTEND" = true ] && [ "$HEAVY" = true ] ;;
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

case "$GATE" in
  integration | ui) ;;
  *) echo "::error::GATE must be integration or ui, got '$GATE'." >&2; exit 2 ;;
esac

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
# A job dropped from `needs` would never be inspected, so the gate names the jobs
# it has to see.
case "$GATE" in
  integration)
    must_need="rust-guards clippy release-check rust-tests rust-selection rust-doctests catalog-xvfb mcp-bridge generated-drift contracts-drift frontend-lint frontend-typecheck frontend-tests frontend-workspace-tests" ;;
  ui) must_need="ui-e2e ui-e2e-desktop-ui release-scripts" ;;
esac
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
