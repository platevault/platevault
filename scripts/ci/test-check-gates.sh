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

INTEGRATION_JOBS="rust-guards clippy rust-tests rust-selection rust-doctests catalog-xvfb generated-drift contracts-drift frontend-lint frontend-typecheck frontend-tests frontend-workspace-tests catalog-copy"
UI_JOBS="heavy release-scripts"
UI_IDLE="heavy=skipped release-scripts=skipped"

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
  } | jq -Rn '[inputs | split("\t") | {key: .[0], value: (if .[1] == "__nokey__" then {} else {result: .[1]} end)}] | from_entries'
}

# case_ NAME EXPECT(pass|fail) GATE LANES JOBS DEFAULT OVERRIDES [DRAFT] [ALL_FILES] [EVENT] [QUEUE_COVERED] [HEAVY_TIER] [DRIFT_CARGO]
# LANES is "rust frontend scripts spec_contracts" as true/false (or any other word,
# to model a missing output). EVENT defaults to merge_group, HEAVY_TIER to false. A job result of
# __nokey__ drops the result field of that job in NEEDS.
case_() {
  local name="$1" expect="$2" gate="$3" lanes="$4" jobs="$5" default="$6" overrides="$7"
  local draft="${8:-false}" all_files="${9:-}" event="${10-merge_group}" queue_covered="${11-}" heavy_tier="${12-false}" drift_cargo="${13-}"
  local needs rust frontend scripts spec rc=0 out
  read -r rust frontend scripts spec <<<"$lanes"
  needs=$(needs_json "$jobs" "$default" "$overrides")
  out=$(GATE="$gate" NEEDS="$needs" DRAFT="$draft" RUST="$rust" FRONTEND="$frontend" EVENT="$event" QUEUE_COVERED="$queue_covered" HEAVY_TIER="$heavy_tier" DRIFT_CARGO="$drift_cargo" \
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
IDLE="rust-guards=skipped clippy=skipped rust-tests=skipped rust-selection=skipped rust-doctests=skipped catalog-xvfb=skipped generated-drift=skipped contracts-drift=skipped frontend-lint=skipped frontend-typecheck=skipped frontend-tests=skipped frontend-workspace-tests=skipped catalog-copy=skipped"
# With the Rust lane active, only the no-Rust drift job is idle, and so on.
RUST_ONLY_IDLE="contracts-drift=skipped frontend-lint=skipped frontend-typecheck=skipped frontend-tests=skipped frontend-workspace-tests=skipped catalog-copy=skipped"
FRONTEND_ONLY_IDLE="rust-guards=skipped clippy=skipped rust-tests=skipped rust-selection=skipped rust-doctests=skipped catalog-xvfb=skipped generated-drift=skipped"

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
# A Rust change confined to test files (drift_cargo=false): the cargo drift job is
# idle, and an empty or unreadable drift_cargo still needs it.
TEST_ONLY_IDLE="$RUST_ONLY_IDLE generated-drift=skipped"
case_ "integration: test-only Rust change, generated-drift skipped" pass integration "true false false false" "$INTEGRATION_JOBS" success "$TEST_ONLY_IDLE" false "" merge_group "" false false
case_ "integration: test-only Rust change, generated-drift ran anyway" pass integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE" false "" merge_group "" false false
case_ "integration: generator input changed, generated-drift skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$TEST_ONLY_IDLE" false "" merge_group "" false true
case_ "integration: empty drift_cargo, generated-drift skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$TEST_ONLY_IDLE" false "" merge_group "" false ""
case_ "integration: unreadable drift_cargo, generated-drift skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$TEST_ONLY_IDLE" false "" merge_group "" false "maybe"
case_ "integration: test-only Rust change with frontend, contracts-drift skipped" fail integration "true true false false" "$INTEGRATION_JOBS" success "generated-drift=skipped frontend-lint=skipped frontend-tests=skipped frontend-workspace-tests=skipped catalog-copy=skipped contracts-drift=skipped" false "" merge_group "" false false
case_ "integration: test-only Rust change with frontend, contracts-drift ran" pass integration "true true false false" "$INTEGRATION_JOBS" success "generated-drift=skipped frontend-lint=skipped catalog-copy=skipped" false "" merge_group "" false false
case_ "integration: frontend only, contracts-drift ran, Rust jobs idle" pass integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE"
case_ "integration: frontend only, contracts-drift skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE contracts-drift=skipped"
case_ "integration: frontend only, a frontend shard job skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-tests=skipped"
case_ "integration: spec contracts only, contracts-drift ran" pass integration "false false false true" "$INTEGRATION_JOBS" success "rust-guards=skipped clippy=skipped rust-tests=skipped rust-selection=skipped rust-doctests=skipped catalog-xvfb=skipped generated-drift=skipped frontend-lint=skipped frontend-typecheck=skipped frontend-tests=skipped frontend-workspace-tests=skipped catalog-copy=skipped"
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
PR_RUST_IDLE="$RUST_ONLY_IDLE rust-tests=skipped rust-selection=skipped rust-doctests=skipped catalog-xvfb=skipped"
PR_FRONTEND_IDLE="$FRONTEND_ONLY_IDLE frontend-tests=skipped frontend-workspace-tests=skipped"
case_ "integration: PR, Rust lane, heavy jobs skipped" pass integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE" false "" pull_request
case_ "integration: PR, Rust lane, clippy skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE clippy=skipped" false "" pull_request
case_ "integration: PR, Rust lane, rust-guards skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE rust-guards=skipped" false "" pull_request
case_ "integration: PR, generated-drift skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE generated-drift=skipped" false "" pull_request
case_ "integration: PR, a skipped heavy job that should have run was cancelled" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE rust-tests=cancelled" false "" pull_request
case_ "integration: PR, frontend lane, vitest skipped" pass integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE" false "" pull_request
case_ "integration: PR, frontend lane, frontend-lint skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-lint=skipped" false "" pull_request
case_ "integration: queue (heavy), Rust tests skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-tests=skipped" false "" merge_group
# Lint runs on the pull request only: the queue and main skip it, and a lint job that
# ran there and failed still fails the gate.
case_ "integration: PR, frontend lane, catalog-copy skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE catalog-copy=skipped" false "" pull_request
case_ "integration: PR, frontend lane, catalog-copy failed" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE catalog-copy=failure" false "" pull_request
case_ "integration: PR, frontend lane, catalog-copy left out of needs" fail integration "false true false false" "${INTEGRATION_JOBS/ catalog-copy/}" success "$PR_FRONTEND_IDLE" false "" pull_request
case_ "integration: PR, Rust lane only, catalog-copy idle" pass integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE" false "" pull_request
for event in merge_group push; do
  case_ "integration: $event, Rust lane, clippy skipped" pass integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE clippy=skipped" false "" "$event"
  case_ "integration: $event, Rust lane, clippy failed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE clippy=failure" false "" "$event"
  case_ "integration: $event, frontend lane, frontend-lint skipped" pass integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-lint=skipped" false "" "$event"
  case_ "integration: $event, frontend lane, catalog-copy skipped" pass integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-lint=skipped catalog-copy=skipped" false "" "$event"
  case_ "integration: $event, frontend lane, catalog-copy failed" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE catalog-copy=failure" false "" "$event"
  case_ "integration: $event, frontend lane, frontend-lint cancelled" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-lint=cancelled" false "" "$event"
done
case_ "integration: EVENT unset fails closed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE" false "" ""

# --- ui-e2e-gate ---
case_ "ui: frontend active, heavy tier off, heavy skipped" pass ui "false true false false" "$UI_JOBS" success "$UI_IDLE"
case_ "ui: docs-only, every job idle" pass ui "false false false false" "$UI_JOBS" success "$UI_IDLE"
case_ "ui: heavy tier off, heavy failed" fail ui "false true false false" "$UI_JOBS" success "heavy=failure release-scripts=skipped"
case_ "ui: heavy tier off, heavy cancelled" fail ui "false true false false" "$UI_JOBS" success "heavy=cancelled release-scripts=skipped"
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
case_ "ui: PR, frontend lane, heavy skipped" pass ui "false true false false" "$UI_JOBS" success "$UI_IDLE" false "" pull_request
case_ "ui: queue, frontend lane, heavy skipped" pass ui "false true false false" "$UI_JOBS" success "$UI_IDLE" false "" merge_group
case_ "ui: push, Rust lane, heavy skipped" pass ui "true false false false" "$UI_JOBS" success "$UI_IDLE" false "" push
# A PR with the ci:heavy label needs the heavy tier, whatever its lanes.
case_ "ui: ci:heavy PR, heavy succeeded" pass ui "false false false false" "$UI_JOBS" success "release-scripts=skipped" false "" pull_request false true
case_ "ui: ci:heavy PR, heavy skipped" fail ui "false false false false" "$UI_JOBS" success "$UI_IDLE" false "" pull_request false true
case_ "ui: ci:heavy PR, heavy failed" fail ui "false true false false" "$UI_JOBS" success "heavy=failure release-scripts=skipped" false "" pull_request false true
case_ "ui: ci:heavy PR, heavy cancelled" fail ui "true false false false" "$UI_JOBS" success "heavy=cancelled release-scripts=skipped" false "" pull_request false true
case_ "ui: ci:heavy PR, heavy result missing" fail ui "false false false false" "$UI_JOBS" success "heavy=__nokey__ release-scripts=skipped" false "" pull_request false true
case_ "ui: heavy left out of needs" fail ui "false false false false" "release-scripts" success "release-scripts=skipped" false "" pull_request false true
case_ "integration: ci:heavy PR, the integration gate does not wait for heavy" pass integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE" false "" pull_request false true
# HEAVY_TIER must be a clean boolean, and true only on a pull request.
for event in merge_group push; do
  case_ "ui: $event, HEAVY_TIER true is refused" fail ui "false false false false" "$UI_JOBS" success "release-scripts=skipped" false "" "$event" false true
done
case_ "ui: PR, HEAVY_TIER empty is refused" fail ui "false false false false" "$UI_JOBS" success "$UI_IDLE" false "" pull_request false ""
case_ "integration: PR, HEAVY_TIER garbage is refused" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE" false "" pull_request false yes
case_ "ui: PR, scripts lane, release-scripts skipped" fail ui "false false true false" "$UI_JOBS" success "$UI_IDLE" false "" pull_request

# --- fail-closed cases that the lane outputs alone cannot express ---
case_ "integration: catalog-xvfb left out of needs" fail integration "true false false false" "${INTEGRATION_JOBS/catalog-xvfb /}" success "$RUST_ONLY_IDLE"
# A missing lane decision must not read as an idle lane (review of 1190c2f1c).
for event in pull_request merge_group push; do
  for lane in rust frontend scripts spec; do
    lanes=(false false false false)
    case "$lane" in rust) i=0 ;; frontend) i=1 ;; scripts) i=2 ;; spec) i=3 ;; esac
    lanes[$i]=""
    case_ "integration: $event, $lane output empty, every job skipped" fail integration "${lanes[*]}" "$INTEGRATION_JOBS" success "$IDLE" false "a.rs" "$event"
    case_ "ui: $event, $lane output empty, every job skipped" fail ui "${lanes[*]}" "$UI_JOBS" success "$UI_IDLE" false "a.rs" "$event"
  done
done
case_ "integration: merge_group, Rust output garbage" fail integration "yes false false false" "$INTEGRATION_JOBS" success "$IDLE" false "a.rs" merge_group
for event in "" workflow_dispatch schedule; do
  case_ "integration: event '$event' is refused" fail integration "false false false false" "$INTEGRATION_JOBS" success "$IDLE" false "" "$event"
  case_ "ui: event '$event' is refused" fail ui "false false false false" "$UI_JOBS" success "$UI_IDLE" false "" "$event"
done

# --- a push whose exact SHA already passed in the merge queue ---
# The three jobs that seed no cache may be skipped; everything else stays needed.
case_ "covered push: workspace tests skipped" pass integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-workspace-tests=skipped" false "" push true
case_ "covered push: workspace tests succeeded anyway" pass integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE" false "" push true
case_ "covered push: workspace tests failed" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-workspace-tests=failure" false "" push true
case_ "covered push: workspace tests cancelled" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-workspace-tests=cancelled" false "" push true
case_ "covered push: vitest shards still needed" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-tests=skipped" false "" push true
case_ "covered push: Rust tests still needed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-tests=skipped" false "" push true
case_ "uncovered push: workspace tests skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-workspace-tests=skipped" false "" push false
case_ "push, QUEUE_COVERED unset: workspace tests skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-workspace-tests=skipped" false "" push ""
case_ "merge_group: QUEUE_COVERED true is refused" fail ui "false true false false" "$UI_JOBS" success "$UI_IDLE" false "" merge_group true
case_ "pull_request: QUEUE_COVERED true is refused" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE" false "" pull_request true
case_ "push: QUEUE_COVERED garbage is refused" fail ui "false true false false" "$UI_JOBS" success "$UI_IDLE" false "" push yes

# --- matrix: event x lane x heavy job x result ---
# For every event, every heavy job takes each of success, skipped, failure,
# cancelled, empty and a result field missing, with every other job at its
# correct result. The expected verdict is computed here from the event and the
# lane, not from check-gates.sh: a heavy job is required to succeed exactly when
# its lane is active on merge_group or push. On a pull request it may be skipped,
# but never failed, cancelled, empty or missing.
RUST_HEAVY="rust-tests rust-selection rust-doctests catalog-xvfb"
FRONTEND_HEAVY_INTEGRATION="frontend-tests frontend-workspace-tests"
# `heavy` (heavy.yml) follows the ci:heavy label, which is off throughout this matrix:
# it may be skipped or succeed, never fail. The cases above cover the label.
HEAVY_TIER_UI="heavy"
# Correct results for a lane combination on the given event: heavy jobs succeed
# only on merge_group and push, the fast jobs follow their lane.
baseline() { # gate event rust frontend -> "job=result ..." for every job but `changes`
  local gate=$1 event=$2 rust=$3 frontend=$4 job jobs out="" res
  if [ "$gate" = integration ]; then jobs=$INTEGRATION_JOBS; else jobs=$UI_JOBS; fi
  for job in $jobs; do
    res=skipped
    case "$job" in
      rust-guards | generated-drift) [ "$rust" = true ] && res=success ;;
      clippy) [ "$rust" = true ] && [ "$event" = pull_request ] && res=success ;;
      rust-tests | rust-selection | rust-doctests | catalog-xvfb)
        [ "$rust" = true ] && [ "$event" != pull_request ] && res=success ;;
      contracts-drift) [ "$rust" != true ] && [ "$frontend" = true ] && res=success ;;
      frontend-lint | catalog-copy) [ "$frontend" = true ] && [ "$event" = pull_request ] && res=success ;;
      frontend-typecheck) [ "$frontend" = true ] && res=success ;;
      frontend-tests | frontend-workspace-tests)
        [ "$frontend" = true ] && [ "$event" != pull_request ] && res=success ;;
    esac
    out="$out $job=$res"
  done
  printf '%s' "${out# }"
}
matrix_cases=0
for event in pull_request merge_group push; do
  for lane in "true false" "false true" "true true" "false false"; do
    read -r rust frontend <<<"$lane"
    for gate in integration ui; do
      if [ "$gate" = integration ]; then
        jobs=$INTEGRATION_JOBS; heavy_jobs="$RUST_HEAVY $FRONTEND_HEAVY_INTEGRATION"
      else
        jobs=$UI_JOBS; heavy_jobs=$HEAVY_TIER_UI
      fi
      base=$(baseline "$gate" "$event" "$rust" "$frontend")
      case_ "matrix: $gate $event rust=$rust frontend=$frontend, every job correct" pass "$gate" "$rust $frontend false false" "$jobs" success "$base" false "" "$event"
      for job in $heavy_jobs; do
        case "$job" in
          rust-tests | rust-selection | rust-doctests | catalog-xvfb) lane_on=$rust ;;
          heavy) lane_on=false ;;
          *) lane_on=$frontend ;;
        esac
        for result in success skipped failure cancelled "" __nokey__; do
          want=fail
          if [ "$result" = success ]; then
            want=pass
          elif [ "$result" = skipped ] && { [ "$event" = pull_request ] || [ "$lane_on" != true ]; }; then
            want=pass
          fi
          case_ "matrix: $gate $event rust=$rust frontend=$frontend, $job=${result:-empty}" "$want" "$gate" "$rust $frontend false false" "$jobs" success "$base $job=${result:-}" false "" "$event"
          matrix_cases=$((matrix_cases + 1))
        done
      done
    done
  done
done
echo "ok   $matrix_cases matrix cases ran (event x lane x heavy job x result)"

# --- drift: every job's own `if:` against the expectation table ---
# For each combination of lane outputs, the jobs whose `if:` is true must be the
# jobs check-gates.sh expects, for the jobs both name.
drift=0
bools="true false"
for rust in $bools; do for frontend in $bools; do for scripts in $bools; do for spec in $bools; do for heavy in $bools; do for covered in $bools; do for dcargo in $bools; do
  for all_files in "docs/a.md" "docs/a.md,.github/workflows/signed-build-check.yml" "docs/a.md,.GitHub/Workflows/BUILD-Installers.yml"; do
    evaluated=$(python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml \
      "rust=$rust" "frontend=$frontend" "scripts=$scripts" "spec_contracts=$spec" "heavy=$heavy" "queue_covered=$covered" "drift_cargo=$dcargo" "all_files=$all_files")
    while IFS=$'\t' read -r job cond; do
      case " $INTEGRATION_JOBS $UI_JOBS " in *" $job "*) ;; *) continue ;; esac
      want=false
      if RUST="$rust" FRONTEND="$frontend" SCRIPTS="$scripts" SPEC_CONTRACTS="$spec" HEAVY="$heavy" HEAVY_TIER=false QUEUE_COVERED="$covered" DRIFT_CARGO="$dcargo" ALL_FILES="$all_files" \
        bash -c 'source <(sed -n "/^expected() {/,/^}/p" scripts/ci/check-gates.sh); expected "$1"' _ "$job"; then
        want=true
      fi
      if [ "$cond" != "$want" ]; then
        echo "FAIL: $job: its if: is $cond, check-gates.sh expects $want (rust=$rust frontend=$frontend scripts=$scripts spec_contracts=$spec heavy=$heavy queue_covered=$covered drift_cargo=$dcargo all_files=$all_files)"
        drift=1
      fi
    done <<<"$evaluated"
  done
done; done; done; done; done; done; done
# The `heavy` job reads only heavy_tier, so two evaluations cover it; the grid above
# runs with heavy_tier false.
for heavy_tier in $bools; do
  cond=$(python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml rust=true frontend=true scripts=true spec_contracts=true \
    "heavy_tier=$heavy_tier" all_files=docs/a.md | awk -F'\t' '$1 == "heavy" {print $2}')
  want=false
  if HEAVY_TIER="$heavy_tier" bash -c 'source <(sed -n "/^expected() {/,/^}/p" scripts/ci/check-gates.sh); expected heavy'; then
    want=true
  fi
  if [ "$cond" != "$want" ]; then
    echo "FAIL: heavy: its if: is '$cond', check-gates.sh expects $want (heavy_tier=$heavy_tier)"
    drift=1
  fi
done
if [ "$drift" -eq 0 ]; then
  echo "ok   every gated job's if: matches the expectation table in all 384 lane, queue-coverage, drift and file combinations, and on both heavy-tier values"
else
  fail=1
fi

# --- routed jobs: the `!cancelled()` guard and the selector wiring ---
# frontend-lint reads the draft flag and the `changes` result besides the lane
# output. Its `if:` does not read the selector result: a failed or skipped
# selector must not stop it, which `!cancelled()` provides.
lint_if() {
  python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml frontend="$1" draft="$2" \
    changes_result="$3" "result.select-runner-light=$4" heavy="${5:-false}" | awk -F'\t' '$1 == "frontend-lint" {print $2}'
}
lint_case() {
  local name="$1" want="$2" got
  shift 2
  got=$(lint_if "$@")
  if [ "$got" = "$want" ]; then
    echo "ok   frontend-lint if: $name"
  else
    echo "FAIL: frontend-lint if: $name (want '$want', got '$got')"
    fail=1
  fi
}
lint_case "selector succeeded" true true false success success
lint_case "selector failed" true true false success failure
lint_case "selector skipped" true true false success skipped
lint_case "draft" false true true success skipped
lint_case "change detection failed" false true false failure success
lint_case "change detection skipped" false true false skipped skipped
lint_case "no frontend changes" false false false success success
lint_case "merge queue or main: lint is not repeated" false true false success success true

# gate-if-eval.py strips a leading `!cancelled() &&` and nothing else.
eval_dir=$(mktemp -d)
trap 'rm -rf "$eval_dir"' EXIT
cat >"$eval_dir/guard.yml" <<'YAML'
jobs:
  plain:
    needs: [changes]
    if: needs.changes.outputs.rust == 'true'
  guarded:
    needs: [changes]
    if: ${{ !cancelled() && needs.changes.outputs.rust == 'true' }}
  guarded-folded:
    needs: [changes]
    if: >-
      ${{ !cancelled()
      && needs.changes.result == 'success'
      && (needs.changes.outputs.rust == 'true' || needs.changes.outputs.scripts == 'true') }}
  cancelled-not-leading:
    needs: [changes]
    if: ${{ needs.changes.outputs.rust == 'true' && !cancelled() }}
  cancelled-or:
    needs: [changes]
    if: ${{ !cancelled() || needs.changes.outputs.rust == 'true' }}
YAML
eval_case() { # name want-for-rust=true want-for-rust=false job
  local name="$1" want_true="$2" want_false="$3" job="$4" got_true got_false
  got_true=$(python3 scripts/ci/gate-if-eval.py "$eval_dir/guard.yml" rust=true scripts=false | awk -F'\t' -v j="$job" '$1 == j {print $2}')
  got_false=$(python3 scripts/ci/gate-if-eval.py "$eval_dir/guard.yml" rust=false scripts=false | awk -F'\t' -v j="$job" '$1 == j {print $2}')
  if [ "$got_true" = "$want_true" ] && [ "$got_false" = "$want_false" ]; then
    echo "ok   gate-if-eval: $name"
  else
    echo "FAIL: gate-if-eval: $name (rust=true want '$want_true' got '$got_true'; rust=false want '$want_false' got '$got_false')"
    fail=1
  fi
}
eval_case "plain if: still evaluated" true false plain
eval_case "leading !cancelled() && is stripped" true false guarded
eval_case "folded guard with the changes result and a group" true false guarded-folded
eval_case "!cancelled() that is not leading is left out" "" "" cancelled-not-leading
eval_case "!cancelled() under || is left out" "" "" cancelled-or

# Every routed job must run when its selector failed or was skipped, exactly as when it
# succeeded: its `if:` reads no selector result and has no implicit success().
routed_jobs="rust-guards:light contracts-drift:light frontend-lint:light frontend-typecheck:light release-scripts:light"
routed_eval() { # rust-lane selector-result -> "job<TAB>value" for the routed jobs
  python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml "rust=$1" frontend=true scripts=true \
    spec_contracts=true heavy=false all_files=docs/a.md "result.select-runner-light=$2" \
    | grep -E "^($(echo "$routed_jobs" | sed -E 's/:[a-z]+//g; s/ /|/g'))	"
}
for rust in true false; do
  base=$(routed_eval "$rust" success)
  for result in failure skipped; do
    if [ "$(routed_eval "$rust" "$result")" = "$base" ]; then
      echo "ok   routed jobs ignore a $result selector (rust=$rust)"
    else
      echo "FAIL: a $result selector changes a routed job's if: (rust=$rust)"
      fail=1
    fi
  done
done
seen_true=$(routed_eval true success; routed_eval false success)
for pair in $routed_jobs; do
  job=${pair%%:*}
  if ! grep -q "^$job	true" <<<"$seen_true"; then
    echo "FAIL: routed job $job is never true in the selector check, so it was not covered"
    fail=1
  fi
done

# rust-selection sits behind rust-tests. It runs when the shards passed and does not
# run when a shard failed or was skipped.
selection_case() { # name want result.rust-tests value
  local name="$1" want="$2" shard="$3" got
  got=$(python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml rust=true "result.rust-tests=$shard" | awk -F'\t' '$1 == "rust-selection" {print $2}')
  if [ "$got" = "$want" ]; then
    echo "ok   rust-selection if: $name"
  else
    echo "FAIL: rust-selection if: $name (want '$want' got '$got')"
    fail=1
  fi
}
selection_case "shards passed" true success
selection_case "a shard failed" false failure
selection_case "the shards were skipped" false skipped

# Routing applies to every event: no `merge_group` literal pins a runner and no
# selector is skipped on merge_group.
if grep -vE '^\s*cancel-in-progress:' .github/workflows/ci.yml \
  | grep -qE "merge_group'\s*&&\s*'ubuntu-latest'|event_name\s*!=\s*'merge_group'"; then
  echo "FAIL: ci.yml pins a runner or skips a selector on merge_group"
  fail=1
else
  echo "ok   no merge_group literal-hosted pin and no selector skipped on merge_group"
fi
# Every job that reads a selector output has the selector in needs, runs under
# !cancelled(), and defaults to a hosted label; no required aggregate needs a selector.
if routing=$(python3 scripts/ci/check-routing.py .github/workflows/ci.yml); then
  echo "ok   routed jobs need their selector, run under !cancelled() and default to hosted; gates never need a selector"
else
  printf 'FAIL: %s\n' "$routing"
  fail=1
fi

# Negative cases: the check reads the job's own `if:`, never its comments. Each mutant
# is a copy of ci.yml and must be rejected, naming the mutated job.
scratch=$(mktemp -d)
trap 'rm -rf "$eval_dir" "$scratch"' EXIT
routing_mutant() { # name job python-edit-expression (on variable s, the file text)
  local name="$1" job="$2" edit="$3" out
  python3 - "$scratch/ci.yml" "$job" "$edit" <<'PY'
import re, sys
dst, job, edit = sys.argv[1:4]
s = open(".github/workflows/ci.yml", encoding="utf-8").read()
m = re.search(r"^  %s:\n(.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)" % re.escape(job), s, re.M | re.S)
if not m:
    raise SystemExit("no job %s" % job)
body = m.group(1)
new = eval(edit, {"re": re}, {"body": body})
if new == body:
    raise SystemExit("mutation changed nothing for %s" % job)
open(dst, "w", encoding="utf-8").write(s[: m.start(1)] + new + s[m.end(1):])
PY
  if out=$(python3 scripts/ci/check-routing.py "$scratch/ci.yml") ; then
    echo "FAIL: routing check accepted a mutant: $name"
    fail=1
  elif grep -q "^$job " <<<"$out"; then
    echo "ok   routing check rejects: $name"
  else
    echo "FAIL: routing check rejected '$name' without naming $job: $out"
    fail=1
  fi
}
# The guard is removed from the `if:` of a routed job.
routing_mutant "guard removed from rust-guards if:" rust-guards \
  're.sub(r"(?ms)(^    if: >-\n.*?)!cancelled\(\)(?=.*?^    [a-z-]+:)", r"\1true", body, count=1)'
# Same on a routed job, with a new comment naming the guard above the `if:`.
routing_mutant "guard replaced by a comment on rust-guards" rust-guards \
  're.sub(r"(?ms)^(    if: >-\n.*?)!cancelled\(\)", r"    # !cancelled() is not here\n\1true", body, count=1)'
# A required aggregate with a block-list `needs:` loses `if: always()`: its selector
# ancestor is several entries deep in the list.
routing_mutant "always() removed from the integration gate" integration \
  're.sub(r"(?m)^    if: always\(\)\n", "", body, count=1)'
# `needs:` carries a comment after the key, so the list starts on the next line.
routing_mutant "commented block-list needs: with always() removed from integration" integration \
  're.sub(r"(?m)^    if: always\(\)\n", "", re.sub(r"(?m)^    needs:\n", "    needs: # required jobs\n", body, count=1), count=1)'
# The ubuntu-latest fallback appears only in a trailing comment on runs-on.
routing_mutant "fallback only in a runs-on comment" rust-guards \
  're.sub(r"(?m)^(    runs-on: .*)ubuntu-latest(.*)$", lambda m: m.group(1) + "self-hosted" + m.group(2) + " # ubuntu-latest", body, count=1)'
# An `if:` that reads a selector which is not in the job's needs: sees an empty result.
cat >"$scratch/stale.yml" <<'YAML'
jobs:
  changes:
    runs-on: ubuntu-latest
  frontend-lint:
    needs: [changes]
    if: ${{ !cancelled() && needs.select-runner.result == 'success' }}
    runs-on: ubuntu-latest
YAML
stale=$(python3 scripts/ci/gate-if-eval.py "$scratch/stale.yml" | awk -F'\t' '$1 == "frontend-lint" {print $2}')
if [ "$stale" = false ]; then
  echo "ok   gate-if-eval: a result read of a job outside needs: is empty, not success"
else
  echo "FAIL: gate-if-eval treats an undeclared needs.<job>.result as success (got '$stale')"
  fail=1
fi
# A routed job is reverted to a literal runner, so its routing is off on every event.
routing_mutant "frontend-typecheck reverted to a literal runs-on" frontend-typecheck \
  're.sub(r"(?m)^    runs-on: \$\{\{.*$", "    runs-on: ubuntu-latest", body, count=1)'
# A routed job loses its `if:` altogether.
routing_mutant "if: removed from a routed job" rust-guards \
  're.sub(r"(?ms)^    if: .*?(?=^    [a-z-]+:)", "", body, count=1)'
# The fallback names the pool instead of a hosted runner.
routing_mutant "fallback label is the pool" rust-guards \
  're.sub(r"\x27\"ubuntu-latest\"\x27", "\x27\"self-hosted\"\x27", body, count=1)'
# A routed job loses the hosted default.
routing_mutant "hosted default removed" rust-guards \
  're.sub(r"\s*\|\|\s*\x27\"[^\"]+\"\x27", "", body, count=1)'

# The Rust test shards are the heavy class, one selector per shard. Each mutant
# breaks that routing, and the routing check must name rust-tests.
routing_mutant "rust-tests reverted to a literal ubuntu-latest" rust-tests \
  're.sub(r"(?m)^    runs-on: .*$", "    runs-on: ubuntu-latest", body, count=1)'
routing_mutant "rust-tests on a literal pool label" rust-tests \
  're.sub(r"(?m)^    runs-on: .*$", "    runs-on: [self-hosted, linux, x64, pool-x86-large]", body, count=1)'
routing_mutant "rust-tests on the light selector" rust-tests \
  're.sub(r"(?m)^    runs-on: .*$", "    runs-on: ${{ fromJSON(needs.select-runner-light.outputs.runs-on || \x27\"ubuntu-latest\"\x27) }}", body, count=1)'
routing_mutant "rust-tests no longer needs shard 2's selector" rust-tests \
  're.sub(r"select-runner-shard-2, ", "", body, count=1)'
routing_mutant "rust-tests loses the hosted default" rust-tests \
  're.sub(r"\s*\|\|\s*\x27\"[^\"]+\"\x27", "", body, count=1)'
heavy_dir=$(mktemp -d)
{
  cat .github/workflows/ci.yml
  printf '\n  select-runner-heavy:\n    runs-on: ubuntu-latest\n'
} >"$heavy_dir/ci.yml"
if out=$(python3 scripts/ci/check-routing.py "$heavy_dir/ci.yml"); then
  echo "FAIL: routing check accepted a re-added select-runner-heavy job"
  fail=1
elif grep -q "^select-runner-heavy: unexpected selector" <<<"$out"; then
  echo "ok   routing check rejects: a select-runner-heavy job is added back"
else
  echo "FAIL: routing check rejected a select-runner-heavy job without naming it: $out"
  fail=1
fi
rm -rf "$heavy_dir"
# The real ci.yml: rust-tests reads its own shard's heavy selector, needs all three,
# and all three shards are in the matrix the gate waits for.
rust_tests_job=$(python3 -c '
import re
s = open(".github/workflows/ci.yml", encoding="utf-8").read()
m = re.search(r"^  rust-tests:\n(.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)", s, re.M | re.S)
print(m.group(1) if m else "")
')
if grep -qF "    runs-on: \${{ fromJSON(needs[format('select-runner-shard-{0}', matrix.shard)].outputs.runs-on || '\"ubuntu-latest\"') }}" <<<"$rust_tests_job" \
  && grep -qE '^    needs: \[changes, select-runner-shard-1, select-runner-shard-2, select-runner-shard-3\]$' <<<"$rust_tests_job" \
  && ! grep -qE '^    runs-on:.*(self-hosted|pool-x86)' <<<"$rust_tests_job"; then
  echo "ok   rust-tests reads its shard's heavy selector, needs all three, no literal pool label"
else
  echo "FAIL: rust-tests does not read its shard's selector with the hosted default, or misses a shard selector"
  fail=1
fi
# On the pool the job is root: nextest must run without the capabilities that
# bypass file modes, or the permission tests fail there.
if grep -qF '"${as_tester[@]}" cargo nextest run' <<<"$rust_tests_job" \
  && grep -qF "as_tester=(setpriv --bounding-set '-dac_override,-dac_read_search,-fowner' --)" <<<"$rust_tests_job"; then
  echo "ok   rust-tests runs nextest without cap_dac_override, cap_dac_read_search and cap_fowner as root"
else
  echo "FAIL: rust-tests no longer drops the file-mode capabilities before nextest when root"
  fail=1
fi
if grep -qE '^        shard: \[1, 2, 3\]$' <<<"$rust_tests_job"; then
  echo "ok   rust-tests still runs three shards"
else
  echo "FAIL: rust-tests no longer has the three-shard matrix"
  fail=1
fi
# release-scripts runs every script test that `just test` runs and that no other
# job runs. Dropping one from the job would silently stop testing it in CI.
release_scripts_job=$(python3 -c '
import re
s = open(".github/workflows/ci.yml", encoding="utf-8").read()
m = re.search(r"^  release-scripts:\n(.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)", s, re.M | re.S)
print(m.group(1) if m else "")
')
release_scripts_missing=""
for script_test in \
  scripts/check-eslint-baseline.test.mjs \
  scripts/check-mock-baseline.test.mjs \
  scripts/precommit-verify.test.mjs \
  scripts/assemble-updater-manifest.test.mjs \
  scripts/release/check-rc-provenance.test.mjs \
  scripts/release/stamp-candidate-version.test.mjs \
  scripts/release/release-publish.test.mjs \
  scripts/release/verify-updater-signatures.test.mjs \
  scripts/release/macos-check-app-signature.test.mjs; do
  grep -qF "run: node $script_test" <<<"$release_scripts_job" || release_scripts_missing="$release_scripts_missing $script_test"
done
if [ -z "$release_scripts_missing" ]; then
  echo "ok   release-scripts runs every script test"
else
  echo "FAIL: release-scripts does not run:$release_scripts_missing"
  fail=1
fi
# The integration gate still requires every shard: rust-tests is listed in its
# `needs` and its result must be success when the Rust lane is active (the cases
# above: skipped, failed and cancelled all fail the gate).
if grep -qE 'must_need=.*\brust-tests\b' scripts/ci/check-gates.sh; then
  echo "ok   the integration gate requires rust-tests in its needs"
else
  echo "FAIL: check-gates.sh no longer requires rust-tests in the integration needs"
  fail=1
fi
if python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml rust=true heavy=true changes_result=success \
  | grep -qx $'rust-tests\ttrue'; then
  echo "ok   rust-tests runs on a Rust change in the queue without any selector result"
else
  echo "FAIL: rust-tests does not run on a Rust change in the queue"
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
