#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Scripted cases for scripts/ci/check-gates.sh, the verdict of the `integration`
# and `ui-e2e-gate` aggregates, plus a drift check against ci.yml's own job `if:`
# conditions. Offline. Needs bash, jq and python3.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
GATES=scripts/ci/check-gates.sh
fail=0

INTEGRATION_JOBS="rust-guards clippy release-check rust-tests rust-selection rust-doctests catalog-xvfb mcp-bridge generated-drift contracts-drift frontend-lint frontend-typecheck frontend-tests frontend-workspace-tests"
UI_JOBS="ui-e2e ui-e2e-desktop-ui release-scripts"
UI_IDLE="ui-e2e=skipped ui-e2e-desktop-ui=skipped release-scripts=skipped"

# needs_json "<jobs>" "<default result>" "job=result ..." -> NEEDS JSON
needs_json() {
  local jobs="$1" default="$2" overrides="$3" job
  {
    for job in changes $jobs; do
      printf '%s\t%s\n' "$job" "$default"
    done
    for pair in $overrides; do
      printf '%s\t%s\n' "${pair%%=*}" "${pair#*=}"
    done
  } | jq -Rn '[inputs | split("\t") | {key: .[0], value: {result: .[1]}}] | from_entries'
}

# case_ NAME EXPECT(pass|fail) GATE LANES JOBS DEFAULT OVERRIDES [DRAFT] [ALL_FILES] [HEAVY]
# LANES is "rust frontend scripts spec_contracts" as true/false words.
case_() {
  local name="$1" expect="$2" gate="$3" lanes="$4" jobs="$5" default="$6" overrides="$7"
  local draft="${8:-false}" all_files="${9:-}" heavy="${10:-true}"
  local needs rust frontend scripts spec rc=0 out
  read -r rust frontend scripts spec <<<"$lanes"
  needs=$(needs_json "$jobs" "$default" "$overrides")
  out=$(GATE="$gate" NEEDS="$needs" DRAFT="$draft" RUST="$rust" FRONTEND="$frontend" HEAVY="$heavy" \
    SCRIPTS="$scripts" SPEC_CONTRACTS="$spec" ALL_FILES="$all_files" bash "$GATES" 2>&1) || rc=$?
  if { [ "$expect" = pass ] && [ "$rc" -ne 0 ]; } || { [ "$expect" = fail ] && [ "$rc" -eq 0 ]; }; then
    echo "FAIL: $name (expected $expect, exit $rc)"
    printf '%s\n' "$out" | sed 's/^/    /'
    fail=1
  else
    echo "ok   $name"
  fi
}

# Jobs the integration gate sees as skipped when nothing is active.
IDLE="rust-guards=skipped clippy=skipped release-check=skipped rust-tests=skipped rust-selection=skipped rust-doctests=skipped catalog-xvfb=skipped mcp-bridge=skipped generated-drift=skipped contracts-drift=skipped frontend-lint=skipped frontend-typecheck=skipped frontend-tests=skipped frontend-workspace-tests=skipped"
# With the Rust lane active, only the no-Rust drift job is idle, and so on.
RUST_ONLY_IDLE="contracts-drift=skipped frontend-lint=skipped frontend-typecheck=skipped frontend-tests=skipped frontend-workspace-tests=skipped"
FRONTEND_ONLY_IDLE="rust-guards=skipped clippy=skipped release-check=skipped rust-tests=skipped rust-selection=skipped rust-doctests=skipped catalog-xvfb=skipped mcp-bridge=skipped generated-drift=skipped"

# --- integration ---
case_ "integration: every lane active, all succeeded" pass integration "true true true false" "$INTEGRATION_JOBS" success "contracts-drift=skipped"
case_ "integration: docs-only, every job idle" pass integration "false false false false" "$INTEGRATION_JOBS" success "$IDLE"
case_ "integration: Rust lane active, rust-tests skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-tests=skipped"
case_ "integration: Rust lane active, rust-tests failed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-tests=failure"
case_ "integration: Rust lane active, rust-tests cancelled" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-tests=cancelled"
case_ "integration: Rust lane active, rust-selection failed (empty full selection)" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-selection=failure"
case_ "integration: Rust lane active, rust-selection skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-selection=skipped"
case_ "integration: Rust lane active, clippy failed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE clippy=failure"
case_ "integration: Rust lane only, the rest idle" pass integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE"
case_ "integration: frontend only, contracts-drift ran, Rust jobs idle" pass integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE"
case_ "integration: frontend only, contracts-drift skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE contracts-drift=skipped"
case_ "integration: frontend only, a frontend shard job skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-tests=skipped"
case_ "integration: spec contracts only, contracts-drift ran" pass integration "false false false true" "$INTEGRATION_JOBS" success "rust-guards=skipped clippy=skipped release-check=skipped rust-tests=skipped rust-selection=skipped rust-doctests=skipped catalog-xvfb=skipped mcp-bridge=skipped generated-drift=skipped frontend-lint=skipped frontend-typecheck=skipped frontend-tests=skipped frontend-workspace-tests=skipped"
case_ "integration: scripts only, rust-guards ran" pass integration "false false true false" "$INTEGRATION_JOBS" success "$IDLE rust-guards=success"
case_ "integration: scripts only, rust-guards skipped" fail integration "false false true false" "$INTEGRATION_JOBS" success "$IDLE"
case_ "integration: a job outside its lane that ran and passed" pass integration "false false false false" "$INTEGRATION_JOBS" success "$IDLE clippy=success"
case_ "integration: a job outside its lane that failed" fail integration "false false false false" "$INTEGRATION_JOBS" success "$IDLE clippy=failure"
case_ "integration: draft" fail integration "" "$INTEGRATION_JOBS" skipped "changes=skipped" true
case_ "integration: change detection failed" fail integration "" "$INTEGRATION_JOBS" skipped "changes=failure"
case_ "integration: change detection cancelled" fail integration "true true true false" "$INTEGRATION_JOBS" success "changes=cancelled"
case_ "integration: a gate job missing from needs" fail integration "false false false false" "${INTEGRATION_JOBS/clippy /}" success "${IDLE/clippy=skipped /}"
case_ "integration: a job the table does not know" fail integration "false false false false" "$INTEGRATION_JOBS brand-new-job" success "$IDLE"
# Pull request: heavy jobs idle by design, the fast gates still have to pass.
PR_RUST_IDLE="$RUST_ONLY_IDLE rust-tests=skipped rust-selection=skipped rust-doctests=skipped catalog-xvfb=skipped mcp-bridge=skipped release-check=skipped"
PR_FRONTEND_IDLE="$FRONTEND_ONLY_IDLE frontend-tests=skipped frontend-workspace-tests=skipped"
case_ "integration: PR, Rust lane, heavy jobs skipped" pass integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE" false "" false
case_ "integration: PR, Rust lane, clippy skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE clippy=skipped" false "" false
case_ "integration: PR, Rust lane, rust-guards skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE rust-guards=skipped" false "" false
case_ "integration: PR, generated-drift skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE generated-drift=skipped" false "" false
case_ "integration: PR, a skipped heavy job that should have run was cancelled" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE rust-tests=cancelled" false "" false
case_ "integration: PR, frontend lane, vitest skipped" pass integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE" false "" false
case_ "integration: PR, frontend lane, frontend-lint skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-lint=skipped" false "" false
case_ "integration: queue (heavy), Rust tests skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-tests=skipped" false "" true
case_ "integration: HEAVY unset fails closed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE" false "" ""

# --- ui-e2e-gate ---
case_ "ui: frontend active, both Playwright jobs succeeded" pass ui "false true false false" "$UI_JOBS" success "release-scripts=skipped"
case_ "ui: docs-only, every job idle" pass ui "false false false false" "$UI_JOBS" success "$UI_IDLE"
case_ "ui: frontend active, ui-e2e skipped" fail ui "false true false false" "$UI_JOBS" success "ui-e2e=skipped release-scripts=skipped"
case_ "ui: frontend active, desktop-ui job failed" fail ui "false true false false" "$UI_JOBS" success "ui-e2e-desktop-ui=failure release-scripts=skipped"
case_ "ui: frontend active, ui-e2e cancelled" fail ui "false true false false" "$UI_JOBS" success "ui-e2e=cancelled release-scripts=skipped"
case_ "ui: change detection failed" fail ui "" "$UI_JOBS" skipped "changes=failure"
case_ "ui: draft" fail ui "" "$UI_JOBS" skipped "changes=skipped" true
case_ "ui: scripts lane active, release-scripts skipped" fail ui "false false true false" "$UI_JOBS" success "$UI_IDLE"
case_ "ui: scripts lane active, release-scripts succeeded" pass ui "false false true false" "$UI_JOBS" success "${UI_IDLE/release-scripts=skipped/release-scripts=success}"
case_ "ui: scripts lane active, release-scripts failed" fail ui "false false true false" "$UI_JOBS" success "${UI_IDLE/release-scripts=skipped/release-scripts=failure}"
case_ "ui: installer workflow changed, release-scripts skipped" fail ui "false false false false" "$UI_JOBS" success "$UI_IDLE" false "a.md,.github/workflows/build-installers.yml"
case_ "ui: installer workflow changed, release-scripts succeeded" pass ui "false false false false" "$UI_JOBS" success "${UI_IDLE/release-scripts=skipped/release-scripts=success}" false "a.md,.github/workflows/build-installers.yml"
case_ "ui: release-scripts not needed and failed" fail ui "false false false false" "$UI_JOBS" success "${UI_IDLE/release-scripts=skipped/release-scripts=failure}"
case_ "ui: installer workflow in mixed case, release-scripts skipped" fail ui "false false false false" "$UI_JOBS" success "$UI_IDLE" false "a.md,.github/workflows/BUILD-INSTALLERS.yml"
case_ "ui: signed-build-check in mixed case, release-scripts skipped" fail ui "false false false false" "$UI_JOBS" success "$UI_IDLE" false ".GitHub/Workflows/Signed-Build-Check.yml"
case_ "ui: installer workflow in mixed case, release-scripts succeeded" pass ui "false false false false" "$UI_JOBS" success "${UI_IDLE/release-scripts=skipped/release-scripts=success}" false "a.md,.github/workflows/BUILD-INSTALLERS.yml"
case_ "ui: PR, frontend lane, both Playwright jobs skipped" pass ui "false true false false" "$UI_JOBS" success "$UI_IDLE" false "" false
case_ "ui: queue, frontend lane, Playwright jobs skipped" fail ui "false true false false" "$UI_JOBS" success "$UI_IDLE" false "" true
case_ "ui: PR, scripts lane, release-scripts skipped" fail ui "false false true false" "$UI_JOBS" success "$UI_IDLE" false "" false

# --- drift: every job's own `if:` against the expectation table ---
# For each combination of lane outputs, the jobs whose `if:` is true must be the
# jobs check-gates.sh expects, for the jobs both name.
drift=0
bools="true false"
for rust in $bools; do for frontend in $bools; do for scripts in $bools; do for spec in $bools; do for heavy in $bools; do
  for all_files in "docs/a.md" "docs/a.md,.github/workflows/signed-build-check.yml" "docs/a.md,.GitHub/Workflows/BUILD-Installers.yml"; do
    evaluated=$(python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml \
      "rust=$rust" "frontend=$frontend" "scripts=$scripts" "spec_contracts=$spec" "heavy=$heavy" "all_files=$all_files")
    while IFS=$'\t' read -r job cond; do
      case " $INTEGRATION_JOBS $UI_JOBS " in *" $job "*) ;; *) continue ;; esac
      want=false
      if RUST="$rust" FRONTEND="$frontend" SCRIPTS="$scripts" SPEC_CONTRACTS="$spec" HEAVY="$heavy" ALL_FILES="$all_files" \
        bash -c 'source <(sed -n "/^expected() {/,/^}/p" scripts/ci/check-gates.sh); expected "$1"' _ "$job"; then
        want=true
      fi
      if [ "$cond" != "$want" ]; then
        echo "FAIL: $job: its if: is $cond, check-gates.sh expects $want (rust=$rust frontend=$frontend scripts=$scripts spec_contracts=$spec heavy=$heavy all_files=$all_files)"
        drift=1
      fi
    done <<<"$evaluated"
  done
done; done; done; done; done
if [ "$drift" -eq 0 ]; then
  echo "ok   every gated job's if: matches the expectation table in all 96 lane and file combinations"
else
  fail=1
fi

# Every job named in a gate's needs: list must be one the drift check evaluated.
for job in $INTEGRATION_JOBS $UI_JOBS; do
  if ! python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml rust=true | cut -f1 | grep -qx "$job"; then
    echo "FAIL: $job has no readable if: in ci.yml, so the drift check did not cover it"
    fail=1
  fi
done

exit "$fail"
