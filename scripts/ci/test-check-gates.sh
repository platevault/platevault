#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Scripted cases for scripts/ci/check-gates.sh, the logic of the `verdict` job
# ("ci-gate / verdict"): the integration, ui and supply-chain groups, alone and
# together, plus a drift check against ci.yml's own job `if:` conditions.
# Offline. Needs bash, jq and python3.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
GATES=scripts/ci/check-gates.sh
fail=0

INTEGRATION_JOBS="rust-guards clippy rust-tests rust-doctests catalog-xvfb generated-drift contracts-drift frontend-lint frontend-typecheck frontend-tests frontend-workspace-tests catalog-copy os-macos os-windows"
UI_JOBS="heavy release-scripts"
SUPPLY_JOBS="supply-chain-audit"
VERDICT_GATE="integration,ui,supply-chain"
ALL_JOBS="$INTEGRATION_JOBS $UI_JOBS $SUPPLY_JOBS"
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

# case_ NAME EXPECT(pass|fail) GATE LANES JOBS DEFAULT OVERRIDES [DRAFT] [ALL_FILES] [EVENT] [QUEUE_COVERED] [HEAVY_TIER] [DRIFT_CARGO] [UI_VITEST] [DESKTOP_VITEST]
# UI_VITEST and DESKTOP_VITEST default to what the planner prints for the lanes:
# related when the Rust or frontend lane is active, else none.
# LANES is "rust frontend scripts spec_contracts" as true/false (or any other word,
# to model a missing output). EVENT defaults to merge_group, HEAVY_TIER to false. A job result of
# __nokey__ drops the result field of that job in NEEDS. The OS lanes come from
# CASE_OS_MACOS and CASE_OS_WINDOWS, false unless a case sets them.
case_() {
  local name="$1" expect="$2" gate="$3" lanes="$4" jobs="$5" default="$6" overrides="$7"
  local draft="${8:-false}" all_files="${9:-}" event="${10-merge_group}" queue_covered="${11-}" heavy_tier="${12-false}" drift_cargo="${13-}" ui_vitest="${14-auto}" desktop_vitest="${15-auto}"
  local needs rust frontend scripts spec rc=0 out
  read -r rust frontend scripts spec <<<"$lanes"
  local scope=none
  if [ "$rust" = true ] || [ "$frontend" = true ]; then scope=related; fi
  [ "$ui_vitest" = auto ] && ui_vitest=$scope
  [ "$desktop_vitest" = auto ] && desktop_vitest=$scope
  needs=$(needs_json "$jobs" "$default" "$overrides")
  out=$(GATE="$gate" NEEDS="$needs" DRAFT="$draft" RUST="$rust" FRONTEND="$frontend" EVENT="$event" QUEUE_COVERED="$queue_covered" HEAVY_TIER="$heavy_tier" DRIFT_CARGO="$drift_cargo" UI_VITEST="$ui_vitest" DESKTOP_VITEST="$desktop_vitest" \
    SCRIPTS="$scripts" SPEC_CONTRACTS="$spec" ALL_FILES="$all_files" \
    OS_MACOS="${CASE_OS_MACOS-false}" OS_WINDOWS="${CASE_OS_WINDOWS-false}" bash "$GATES" 2>&1) || rc=$?
  if { [ "$expect" = pass ] && [ "$rc" -ne 0 ]; } || { [ "$expect" = fail ] && [ "$rc" -eq 0 ]; }; then
    echo "FAIL: $name (expected $expect, exit $rc)"
    printf '%s\n' "$out" | sed 's/^/    /'
    fail=1
  else
    echo "ok   $name"
  fi
}

# Jobs the integration gate sees as skipped when nothing is active (a docs-only
# pull request).
IDLE="rust-guards=skipped clippy=skipped rust-tests=skipped rust-doctests=skipped catalog-xvfb=skipped generated-drift=skipped contracts-drift=skipped frontend-lint=skipped frontend-typecheck=skipped frontend-tests=skipped frontend-workspace-tests=skipped catalog-copy=skipped"
# The test lanes run on every merge_group and push, so a docs-only change there
# leaves only the other jobs idle.
QUEUE_IDLE="rust-guards=skipped clippy=skipped generated-drift=skipped contracts-drift=skipped frontend-lint=skipped frontend-typecheck=skipped catalog-copy=skipped"
# With the Rust lane active in the queue, only the no-Rust drift job and the
# frontend gates are idle, and so on. The PR_ sets below add the test lanes that
# a pull request leaves idle.
RUST_ONLY_IDLE="contracts-drift=skipped frontend-lint=skipped frontend-typecheck=skipped catalog-copy=skipped"
FRONTEND_ONLY_IDLE="rust-guards=skipped clippy=skipped generated-drift=skipped"

# --- integration ---
case_ "integration: every lane active, all succeeded" pass integration "true true true false" "$INTEGRATION_JOBS" success "contracts-drift=skipped"
case_ "integration: docs-only, the fast gates idle, the test lanes ran" pass integration "false false false false" "$INTEGRATION_JOBS" success "$QUEUE_IDLE"
case_ "integration: docs-only PR, every job idle" pass integration "false false false false" "$INTEGRATION_JOBS" success "$IDLE" false "" pull_request
# The queue and main run the whole Rust and vitest suites on a docs-only change
# too: skipping either fails the gate.
for event in merge_group push; do
  case_ "integration: $event, docs-only, every job idle" fail integration "false false false false" "$INTEGRATION_JOBS" success "$IDLE" false "" "$event"
  for job in rust-tests frontend-tests rust-doctests catalog-xvfb frontend-workspace-tests; do
    case_ "integration: $event, docs-only, $job skipped" fail integration "false false false false" "$INTEGRATION_JOBS" success "$QUEUE_IDLE $job=skipped" false "" "$event"
  done
  # A failed planner fails the gate even though every test lane ran.
  case_ "integration: $event, change detection failed, the test lanes ran" fail integration "" "$INTEGRATION_JOBS" success "changes=failure $QUEUE_IDLE" false "" "$event"
done
case_ "integration: Rust lane active, rust-tests skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-tests=skipped"
case_ "integration: Rust lane active, rust-tests failed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-tests=failure"
case_ "integration: Rust lane active, rust-tests cancelled" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE rust-tests=cancelled"
case_ "integration: Rust lane active, clippy failed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE clippy=failure"
case_ "integration: Rust lane only, the rest idle" pass integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE"
# The macOS and Windows jobs. The queue and main need both whatever the lanes; a
# pull request needs each on its own lane, and a skip there is a pass.
for event in merge_group push; do
  for job in os-macos os-windows; do
    case_ "integration: $event, $job skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE $job=skipped" false "" "$event"
    case_ "integration: $event, $job failed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE $job=failure" false "" "$event"
  done
done
case_ "integration: PR outside both OS surfaces, OS jobs skipped" pass integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE os-macos=skipped os-windows=skipped" false "" pull_request
CASE_OS_MACOS=true case_ "integration: PR on the macOS lane, os-macos skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE os-macos=skipped os-windows=skipped" false "" pull_request
CASE_OS_MACOS=true case_ "integration: PR on the macOS lane, os-macos ran" pass integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE os-windows=skipped" false "" pull_request
CASE_OS_WINDOWS=true case_ "integration: PR on the Windows lane, os-windows failed" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE os-macos=skipped os-windows=failure" false "" pull_request
CASE_OS_WINDOWS=true case_ "integration: PR on the Windows lane, os-windows ran" pass integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE os-macos=skipped" false "" pull_request
CASE_OS_MACOS='' case_ "integration: empty os_macos output" fail integration "true false false false" "$INTEGRATION_JOBS" success "$RUST_ONLY_IDLE" false "" pull_request
case_ "integration: os-windows missing from needs" fail integration "true false false false" "${INTEGRATION_JOBS% os-windows}" success "$RUST_ONLY_IDLE"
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
case_ "integration: spec contracts only, contracts-drift ran" pass integration "false false false true" "$INTEGRATION_JOBS" success "rust-guards=skipped clippy=skipped generated-drift=skipped frontend-lint=skipped frontend-typecheck=skipped catalog-copy=skipped"
case_ "integration: scripts only, rust-guards ran" pass integration "false false true false" "$INTEGRATION_JOBS" success "$QUEUE_IDLE rust-guards=success"
case_ "integration: scripts only, rust-guards skipped" fail integration "false false true false" "$INTEGRATION_JOBS" success "$QUEUE_IDLE"
case_ "integration: a job outside its lane that ran and passed" pass integration "false false false false" "$INTEGRATION_JOBS" success "$QUEUE_IDLE clippy=success"
case_ "integration: a job outside its lane that failed" fail integration "false false false false" "$INTEGRATION_JOBS" success "$QUEUE_IDLE clippy=failure"
case_ "integration: draft" fail integration "" "$INTEGRATION_JOBS" skipped "changes=skipped" true
case_ "integration: change detection failed" fail integration "" "$INTEGRATION_JOBS" skipped "changes=failure"
case_ "integration: change detection cancelled" fail integration "true true true false" "$INTEGRATION_JOBS" success "changes=cancelled"
case_ "integration: a gate job missing from needs" fail integration "false false false false" "${INTEGRATION_JOBS/clippy /}" success "${QUEUE_IDLE/clippy=skipped /}"
case_ "integration: a job the table does not know" fail integration "false false false false" "$INTEGRATION_JOBS brand-new-job" success "$QUEUE_IDLE"
# Pull request: the Rust and vitest tests follow their lane (scoped to the
# change), the doctests and catalog Xvfb run in the queue only.
# A Rust-only pull request still runs both vitest jobs in related mode: the
# specs that read files from disk (first-frame.test.ts reads a src-tauri file).
PR_RUST_IDLE="$RUST_ONLY_IDLE rust-doctests=skipped catalog-xvfb=skipped"
PR_FRONTEND_IDLE="$FRONTEND_ONLY_IDLE rust-tests=skipped rust-doctests=skipped catalog-xvfb=skipped"
case_ "integration: PR, Rust lane, doctests and Xvfb skipped" pass integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE" false "" pull_request
case_ "integration: PR, Rust lane, rust-tests skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE rust-tests=skipped" false "" pull_request
case_ "integration: PR, Rust lane, clippy skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE clippy=skipped" false "" pull_request
case_ "integration: PR, Rust lane, rust-guards skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE rust-guards=skipped" false "" pull_request
case_ "integration: PR, generated-drift skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE generated-drift=skipped" false "" pull_request
case_ "integration: PR, an idle queue-only job was cancelled" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE rust-doctests=cancelled" false "" pull_request
case_ "integration: PR, frontend lane, vitest ran" pass integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE" false "" pull_request
case_ "integration: PR, frontend lane, frontend-tests skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-tests=skipped" false "" pull_request
case_ "integration: PR, frontend lane, workspace tests skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-workspace-tests=skipped" false "" pull_request
# ui_vitest none: no desktop-ui spec can be affected, so the workspace tests may skip.
case_ "integration: PR, ui_vitest none, workspace tests skipped" pass integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-workspace-tests=skipped" false "" pull_request "" false "" none
case_ "integration: PR, ui_vitest none, workspace tests failed" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-workspace-tests=failure" false "" pull_request "" false "" none
case_ "integration: PR, ui_vitest full, workspace tests skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-workspace-tests=skipped" false "" pull_request "" false "" full
for event in merge_group push; do
  case_ "integration: $event, ui_vitest none, workspace tests still needed" fail integration "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE frontend-workspace-tests=skipped" false "" "$event" "" false "" none
done
case_ "integration: PR, Rust lane only, frontend-tests skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE frontend-tests=skipped" false "" pull_request
case_ "integration: PR, Rust lane only, workspace tests skipped" fail integration "true false false false" "$INTEGRATION_JOBS" success "$PR_RUST_IDLE frontend-workspace-tests=skipped" false "" pull_request
case_ "integration: PR, desktop_vitest none, frontend-tests skipped" pass integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-tests=skipped" false "" pull_request "" false "" related none
case_ "integration: PR, desktop_vitest full, frontend-tests skipped" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-tests=skipped" false "" pull_request "" false "" related full
case_ "integration: PR, desktop_vitest none, frontend-tests cancelled" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE frontend-tests=cancelled" false "" pull_request "" false "" related none
for bad in "" maybe; do
  case_ "integration: PR, desktop_vitest '$bad' is refused" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE" false "" pull_request "" false "" related "$bad"
  case_ "integration: PR, ui_vitest '$bad' is refused" fail integration "false true false false" "$INTEGRATION_JOBS" success "$PR_FRONTEND_IDLE" false "" pull_request "" false "" "$bad"
  case_ "ui: merge_group, ui_vitest '$bad' is refused" fail ui "false true false false" "$UI_JOBS" success "$UI_IDLE" false "" merge_group "" false "" "$bad"
done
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

# --- supply-chain: the shared audit must succeed on a pull request and in the queue ---
for event in pull_request merge_group; do
  case_ "supply-chain: $event, audit succeeded" pass supply-chain "false true false false" "$SUPPLY_JOBS" success "" false "" "$event"
  case_ "supply-chain: $event, audit failed" fail supply-chain "false true false false" "$SUPPLY_JOBS" success "supply-chain-audit=failure" false "" "$event"
  case_ "supply-chain: $event, audit cancelled" fail supply-chain "false true false false" "$SUPPLY_JOBS" success "supply-chain-audit=cancelled" false "" "$event"
  case_ "supply-chain: $event, audit skipped" fail supply-chain "false true false false" "$SUPPLY_JOBS" success "supply-chain-audit=skipped" false "" "$event"
  case_ "supply-chain: $event, audit result missing" fail supply-chain "false true false false" "$SUPPLY_JOBS" success "supply-chain-audit=__nokey__" false "" "$event"
done
case_ "supply-chain: push, audit skipped by design" pass supply-chain "false true false false" "$SUPPLY_JOBS" success "supply-chain-audit=skipped" false "" push
case_ "supply-chain: push, audit ran and succeeded" pass supply-chain "false true false false" "$SUPPLY_JOBS" success "" false "" push
case_ "supply-chain: push, audit failed" fail supply-chain "false true false false" "$SUPPLY_JOBS" success "supply-chain-audit=failure" false "" push
case_ "supply-chain: audit left out of needs" fail supply-chain "false true false false" "heavy" success "" false "" pull_request
case_ "supply-chain: change detection failed" fail supply-chain "" "$SUPPLY_JOBS" success "changes=failure" false "" pull_request
case_ "supply-chain: draft" fail supply-chain "" "$SUPPLY_JOBS" skipped "changes=skipped" true
case_ "gate list: unknown group is refused" fail "integration,nonsense" "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE" false "" pull_request
case_ "gate list: empty list is refused" fail "," "false true false false" "$INTEGRATION_JOBS" success "$FRONTEND_ONLY_IDLE" false "" pull_request

# --- verdict: every group in one call, as ci.yml's `verdict` job runs it ---
VERDICT_PR_IDLE="$PR_FRONTEND_IDLE heavy=skipped release-scripts=skipped os-macos=skipped os-windows=skipped"
case_ "verdict: PR, frontend lane, every group correct" pass "$VERDICT_GATE" "false true false false" "$ALL_JOBS" success "$VERDICT_PR_IDLE" false "" pull_request
case_ "verdict: PR, a frontend job failed" fail "$VERDICT_GATE" "false true false false" "$ALL_JOBS" success "$VERDICT_PR_IDLE frontend-lint=failure" false "" pull_request
case_ "verdict: PR, the heavy tier failed" fail "$VERDICT_GATE" "false true false false" "$ALL_JOBS" success "$VERDICT_PR_IDLE heavy=failure" false "" pull_request
case_ "verdict: PR, the supply-chain audit failed" fail "$VERDICT_GATE" "false true false false" "$ALL_JOBS" success "$VERDICT_PR_IDLE supply-chain-audit=failure" false "" pull_request
case_ "verdict: PR, the supply-chain audit skipped" fail "$VERDICT_GATE" "false true false false" "$ALL_JOBS" success "$VERDICT_PR_IDLE supply-chain-audit=skipped" false "" pull_request
case_ "verdict: PR, release-scripts left out of needs" fail "$VERDICT_GATE" "false true false false" "${ALL_JOBS/release-scripts /}" success "${VERDICT_PR_IDLE/release-scripts=skipped/}" false "" pull_request
case_ "verdict: PR, docs-only, every job idle but the audit" pass "$VERDICT_GATE" "false false false false" "$ALL_JOBS" success "$IDLE heavy=skipped release-scripts=skipped" false "" pull_request
case_ "verdict: push, docs-only, audit skipped, test lanes ran" pass "$VERDICT_GATE" "false false false false" "$ALL_JOBS" success "$QUEUE_IDLE heavy=skipped release-scripts=skipped supply-chain-audit=skipped" false "" push
# The OS lanes through the verdict job: a selected OS job that did not succeed refuses,
# an unselected one may be skipped.
VERDICT_RUST_IDLE="$RUST_ONLY_IDLE heavy=skipped release-scripts=skipped os-macos=skipped os-windows=skipped"
case_ "verdict: PR, no OS lane selected, both OS jobs skipped" pass "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "$VERDICT_RUST_IDLE" false "" pull_request
CASE_OS_MACOS=true case_ "verdict: PR, macOS lane selected, os-macos skipped" fail "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "$VERDICT_RUST_IDLE" false "" pull_request
CASE_OS_MACOS=true case_ "verdict: PR, macOS lane selected, os-macos failed" fail "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "$VERDICT_RUST_IDLE os-macos=failure" false "" pull_request
CASE_OS_MACOS=true case_ "verdict: PR, macOS lane selected, os-macos cancelled" fail "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "$VERDICT_RUST_IDLE os-macos=cancelled" false "" pull_request
CASE_OS_MACOS=true case_ "verdict: PR, macOS lane selected, os-macos ran" pass "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "${VERDICT_RUST_IDLE/os-macos=skipped/}" false "" pull_request
CASE_OS_WINDOWS=true case_ "verdict: PR, Windows lane selected, os-windows skipped" fail "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "$VERDICT_RUST_IDLE" false "" pull_request
CASE_OS_WINDOWS=true case_ "verdict: PR, Windows lane selected, os-windows failed" fail "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "$VERDICT_RUST_IDLE os-windows=failure" false "" pull_request
CASE_OS_WINDOWS=true case_ "verdict: PR, Windows lane selected, os-windows ran" pass "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "${VERDICT_RUST_IDLE/os-windows=skipped/}" false "" pull_request
CASE_OS_MACOS=true CASE_OS_WINDOWS=true case_ "verdict: PR, both lanes selected, both ran" pass "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "${VERDICT_RUST_IDLE/os-macos=skipped os-windows=skipped/}" false "" pull_request
case_ "verdict: merge_group, os-macos skipped" fail "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "$RUST_ONLY_IDLE heavy=skipped release-scripts=skipped os-macos=skipped" false "" merge_group
case_ "verdict: merge_group, os-windows failed" fail "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "$RUST_ONLY_IDLE heavy=skipped release-scripts=skipped os-windows=failure" false "" merge_group
case_ "verdict: os-macos left out of needs" fail "$VERDICT_GATE" "true false false false" "${ALL_JOBS/os-macos /}" success "${VERDICT_RUST_IDLE/os-macos=skipped/}" false "" pull_request
case_ "verdict: os-windows left out of needs" fail "$VERDICT_GATE" "true false false false" "${ALL_JOBS/os-windows /}" success "${VERDICT_RUST_IDLE/os-windows=skipped/}" false "" pull_request
CASE_OS_MACOS='' case_ "verdict: empty os_macos output" fail "$VERDICT_GATE" "true false false false" "$ALL_JOBS" success "$VERDICT_RUST_IDLE" false "" pull_request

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

# --- matrix: event x lane x test-lane job x result ---
# For every event, every test-lane job takes each of success, skipped, failure,
# cancelled, empty and a result field missing, with every other job at its
# correct result. The expected verdict is computed here from the event and the
# lane, not from check-gates.sh: on merge_group and push every test lane is
# required to succeed whatever the lanes; on a pull request the Rust and vitest
# tests are required on their lane, and the doctests and catalog Xvfb may be
# skipped. An idle job may be skipped, but never failed, cancelled, empty or
# missing.
RUST_HEAVY="rust-tests rust-doctests catalog-xvfb"
FRONTEND_HEAVY_INTEGRATION="frontend-tests frontend-workspace-tests"
# `heavy` (heavy.yml) follows the ci:heavy label, which is off throughout this matrix:
# it may be skipped or succeed, never fail. The cases above cover the label.
HEAVY_TIER_UI="heavy"
# needed_test_lane event rust frontend job -> 0 when the job must succeed
needed_test_lane() {
  case "$4" in
    rust-tests | rust-doctests | catalog-xvfb | frontend-tests | frontend-workspace-tests) ;;
    *) return 1 ;;
  esac
  [ "$1" != pull_request ] && return 0
  case "$4" in
    rust-tests) [ "$2" = true ] ;;
    # The planner scopes both vitest jobs to related, not none, on either lane.
    frontend-tests | frontend-workspace-tests) [ "$2" = true ] || [ "$3" = true ] ;;
    *) return 1 ;;
  esac
}
# Correct results for a lane combination on the given event.
baseline() { # gate event rust frontend -> "job=result ..." for every job but `changes`
  local gate=$1 event=$2 rust=$3 frontend=$4 job jobs out="" res
  if [ "$gate" = integration ]; then jobs=$INTEGRATION_JOBS; else jobs=$UI_JOBS; fi
  for job in $jobs; do
    res=skipped
    case "$job" in
      rust-guards | generated-drift) [ "$rust" = true ] && res=success ;;
      clippy) [ "$rust" = true ] && [ "$event" = pull_request ] && res=success ;;
      rust-tests | rust-doctests | catalog-xvfb | frontend-tests | frontend-workspace-tests)
        needed_test_lane "$event" "$rust" "$frontend" "$job" && res=success ;;
      contracts-drift) [ "$rust" != true ] && [ "$frontend" = true ] && res=success ;;
      frontend-lint | catalog-copy) [ "$frontend" = true ] && [ "$event" = pull_request ] && res=success ;;
      frontend-typecheck) [ "$frontend" = true ] && res=success ;;
      # The OS lanes are off throughout this matrix (CASE_OS_* unset), so only
      # the queue and main need these; the os cases above cover the lanes.
      os-macos | os-windows) [ "$event" != pull_request ] && res=success ;;
    esac
    out="$out $job=$res"
  done
  printf '%s' "${out# }"
}
matrix_cases=0
# On merge_group and push every test lane is required whatever the lanes (see
# needed_test_lane), so two lane combinations stand for the four there: both
# lanes active and neither. A pull request keeps all four, which differ.
for event in pull_request merge_group push; do
  lane_combinations=("true false" "false true" "true true" "false false")
  [ "$event" = pull_request ] || lane_combinations=("true true" "false false")
  for lane in "${lane_combinations[@]}"; do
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
        for result in success skipped failure cancelled "" __nokey__; do
          want=fail
          if [ "$result" = success ]; then
            want=pass
          elif [ "$result" = skipped ] && ! needed_test_lane "$event" "$rust" "$frontend" "$job"; then
            want=pass
          fi
          case_ "matrix: $gate $event rust=$rust frontend=$frontend, $job=${result:-empty}" "$want" "$gate" "$rust $frontend false false" "$jobs" success "$base $job=${result:-}" false "" "$event"
          matrix_cases=$((matrix_cases + 1))
        done
      done
    done
  done
done
echo "ok   $matrix_cases matrix cases ran (event x lane x test-lane job x result)"

# --- drift: every job's own `if:` against the expectation table ---
# For each combination of lane outputs and event, the jobs whose `if:` is true
# must be the jobs check-gates.sh expects, for the jobs both name. `heavy` is the
# `changes` output, true on every event but pull_request. queue_covered=true is
# evaluated on push only: check-gates.sh refuses it on the other events.
# On pull_request each vitest job's scope takes all three values, in three
# (desktop_vitest, ui_vitest) pairs: each job's guard reads only its own. The
# queue and main ignore both.
# expected() is sourced once and called in this shell, with the lane values as
# temporary assignments. The grid is listed first and ci.yml is read and its `if:`
# expressions are translated once for all of it (`gate-if-eval.py --batch`).
# shellcheck source=/dev/null
source <(sed -n "/^expected() {/,/^}/p" scripts/ci/check-gates.sh)
drift=0
combos=0
bools="true false"
grid_args=()
grid_lanes=()
for rust in $bools; do for frontend in $bools; do for scripts in $bools; do for spec in $bools; do for event in pull_request merge_group push; do for covered in $bools; do for dcargo in $bools; do
  [ "$covered" = true ] && [ "$event" != push ] && continue
  heavy=true
  [ "$event" = pull_request ] && heavy=false
  pairs=related:related
  [ "$event" = pull_request ] && pairs="full:related related:none none:full"
  for pair in $pairs; do
  desktop_vitest=${pair%%:*} ui_vitest=${pair#*:}
  for all_files in "docs/a.md" "docs/a.md,.github/workflows/signed-build-check.yml" "docs/a.md,.GitHub/Workflows/BUILD-Installers.yml"; do
    grid_args+=("rust=$rust frontend=$frontend scripts=$scripts spec_contracts=$spec event=$event heavy=$heavy queue_covered=$covered drift_cargo=$dcargo ui_vitest=$ui_vitest desktop_vitest=$desktop_vitest all_files=$all_files")
    grid_lanes+=("$rust $frontend $scripts $spec $heavy $covered $dcargo $ui_vitest $desktop_vitest $event $all_files")
  done
  done
done; done; done; done; done; done; done
combos=${#grid_args[@]}
evaluated=$(printf '%s\n' "${grid_args[@]}" | python3 scripts/ci/gate-if-eval.py --batch .github/workflows/ci.yml)
while IFS=$'\t' read -r index job cond; do
  case " $ALL_JOBS " in *" $job "*) ;; *) continue ;; esac
  read -r rust frontend scripts spec heavy covered dcargo ui_vitest desktop_vitest event all_files <<<"${grid_lanes[$index]}"
  want=false
  # OS_MACOS and OS_WINDOWS are pinned empty, as gate-if-eval.py reads them here:
  # ci.yml's `changes` step runs this file with the real paths-filter values in
  # its environment, and expected() would read those instead.
  if RUST="$rust" FRONTEND="$frontend" SCRIPTS="$scripts" SPEC_CONTRACTS="$spec" HEAVY="$heavy" HEAVY_TIER=false QUEUE_COVERED="$covered" DRIFT_CARGO="$dcargo" UI_VITEST="$ui_vitest" DESKTOP_VITEST="$desktop_vitest" ALL_FILES="$all_files" EVENT="$event" \
    OS_MACOS='' OS_WINDOWS='' expected "$job"; then
    want=true
  fi
  if [ "$cond" != "$want" ]; then
    echo "FAIL: $job: its if: is $cond, check-gates.sh expects $want (${grid_args[$index]})"
    drift=1
  fi
done <<<"$evaluated"
# The OS jobs read their own lane on a pull request; the grid above leaves both
# lanes empty, so each value is checked here, on each event.
for event in pull_request merge_group push; do for mac_lane in true false; do for win_lane in true false; do
  heavy=true
  [ "$event" = pull_request ] && heavy=false
  evaluated=$(python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml rust=true frontend=false scripts=false spec_contracts=false \
    "event=$event" "heavy=$heavy" "os_macos=$mac_lane" "os_windows=$win_lane" all_files=crates/a.rs)
  for job in os-macos os-windows; do
    cond=$(awk -F'\t' -v j="$job" '$1 == j {print $2}' <<<"$evaluated")
    want=false
    if HEAVY="$heavy" OS_MACOS="$mac_lane" OS_WINDOWS="$win_lane" expected "$job"; then want=true; fi
    if [ "$cond" != "$want" ]; then
      echo "FAIL: $job: its if: is '$cond', check-gates.sh expects $want (event=$event os_macos=$mac_lane os_windows=$win_lane)"
      drift=1
    fi
  done
done; done; done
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
  echo "ok   every gated job's if: matches the expectation table in all $combos lane, event, queue-coverage, drift, vitest-scope and file combinations, and on both heavy-tier values"
else
  fail=1
fi

# --- frontend-lint: the draft flag and the `changes` result ---
# frontend-lint reads the draft flag and the `changes` result besides the lane output.
lint_if() {
  python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml frontend="$1" draft="$2" \
    changes_result="$3" heavy="${4:-false}" | awk -F'\t' '$1 == "frontend-lint" {print $2}'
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
lint_case "change detection succeeded" true true false success
lint_case "draft" false true true success
lint_case "change detection failed" false true false failure
lint_case "change detection skipped" false true false skipped
lint_case "no frontend changes" false false false success
lint_case "merge queue or main: lint is not repeated" false true false success true

# --- the test lanes: the event decides, not the planner ---
# In the merge queue and on main every test lane runs when `changes` failed or
# said docs-only; on a pull request a failed planner or a draft runs none.
test_lane_ifs() { # event changes_result draft lane-args... -> "job=bool ..."
  local event=$1 result=$2 draft=$3
  shift 3
  python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml "event=$event" "changes_result=$result" "draft=$draft" "$@" \
    | awk -F'\t' '$1 ~ /^(rust-tests|rust-doctests|catalog-xvfb|frontend-tests|frontend-workspace-tests)$/ { printf "%s=%s ", $1, $2 }'
}
test_lane_case() { # name want event changes_result draft lane-args...
  local name="$1" want="$2" got
  shift 2
  got=$(test_lane_ifs "$@"); got=${got% }
  if [ "$got" = "$want" ]; then
    echo "ok   test-lane if: $name"
  else
    echo "FAIL: test-lane if: $name (want '$want', got '$got')"
    fail=1
  fi
}
all_on="rust-tests=true rust-doctests=true catalog-xvfb=true frontend-tests=true frontend-workspace-tests=true"
all_off="rust-tests=false rust-doctests=false catalog-xvfb=false frontend-tests=false frontend-workspace-tests=false"
no_lanes=(rust= frontend= scripts= spec_contracts= queue_covered= desktop_vitest= ui_vitest=)
docs_lanes=(rust=false frontend=false scripts=false spec_contracts=false queue_covered=false desktop_vitest=none ui_vitest=none)
for event in merge_group push; do
  test_lane_case "$event, change detection failed" "$all_on" "$event" failure false "${no_lanes[@]}"
  test_lane_case "$event, change detection cancelled" "$all_on" "$event" cancelled false "${no_lanes[@]}"
  test_lane_case "$event, docs-only" "$all_on" "$event" success false "${docs_lanes[@]}"
done
# queue_covered counts only from a planner that succeeded.
test_lane_case "push covered by the queue, change detection failed" "$all_on" push failure false rust= frontend= queue_covered=true
test_lane_case "push covered by the queue skips only the workspace tests" \
  "rust-tests=true rust-doctests=true catalog-xvfb=true frontend-tests=true frontend-workspace-tests=false" \
  push success false rust=false frontend=false queue_covered=true
test_lane_case "pull_request, change detection failed" "$all_off" pull_request failure false "${no_lanes[@]}"
test_lane_case "pull_request, draft (change detection skipped)" "$all_off" pull_request skipped true "${no_lanes[@]}"
test_lane_case "pull_request, docs-only" "$all_off" pull_request success false "${docs_lanes[@]}"
test_lane_case "pull_request, Rust and frontend lanes" \
  "rust-tests=true rust-doctests=false catalog-xvfb=false frontend-tests=true frontend-workspace-tests=true" \
  pull_request success false rust=true frontend=true queue_covered=false desktop_vitest=related ui_vitest=related
test_lane_case "pull_request, frontend lane, no desktop-ui spec affected" \
  "rust-tests=false rust-doctests=false catalog-xvfb=false frontend-tests=true frontend-workspace-tests=false" \
  pull_request success false rust=false frontend=true queue_covered=false desktop_vitest=related ui_vitest=none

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
# Without `!cancelled()` Actions adds an implicit success(): a failed `changes`
# skips the job whatever its lane outputs say. So the failed-planner cases above
# would fail if a test lane lost its guard.
for job_want in "plain:false" "guarded:true" "guarded-folded:false"; do
  job=${job_want%%:*} want=${job_want#*:}
  got=$(python3 scripts/ci/gate-if-eval.py "$eval_dir/guard.yml" rust=true scripts=false changes_result=failure | awk -F'\t' -v j="$job" '$1 == j {print $2}')
  if [ "$got" = "$want" ]; then
    echo "ok   gate-if-eval: $job after a failed changes is $want"
  else
    echo "FAIL: gate-if-eval: $job after a failed changes (want '$want', got '$got')"
    fail=1
  fi
done

# gate-if-eval.py reads a `needs.<job>.result` of a job outside `needs:` as empty.
scratch=$(mktemp -d)
trap 'rm -rf "$eval_dir" "$scratch"' EXIT
# An `if:` that reads the result of a job outside `needs:` sees an empty result.
cat >"$scratch/stale.yml" <<'YAML'
jobs:
  changes:
    runs-on: ubuntu-latest
  frontend-lint:
    needs: [changes]
    if: ${{ !cancelled() && needs.upstream.result == 'success' }}
    runs-on: ubuntu-latest
YAML
stale=$(python3 scripts/ci/gate-if-eval.py "$scratch/stale.yml" | awk -F'\t' '$1 == "frontend-lint" {print $2}')
if [ "$stale" = false ]; then
  echo "ok   gate-if-eval: a result read of a job outside needs: is empty, not success"
else
  echo "FAIL: gate-if-eval treats an undeclared needs.<job>.result as success (got '$stale')"
  fail=1
fi
# The Rust test shards: six of them, the matrix the counts check expects.
rust_tests_job=$(python3 -c '
import re
s = open(".github/workflows/ci.yml", encoding="utf-8").read()
m = re.search(r"^  rust-tests:\n(.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)", s, re.M | re.S)
print(m.group(1) if m else "")
')
if grep -qE '^        shard: \[1, 2, 3, 4, 5, 6\]$' <<<"$rust_tests_job"; then
  echo "ok   rust-tests still runs six shards"
else
  echo "FAIL: rust-tests no longer has the six-shard matrix"
  fail=1
fi
# release-scripts runs every script test that `task test` runs and that no other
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
  echo "ok   rust-tests runs on a Rust change in the queue"
else
  echo "FAIL: rust-tests does not run on a Rust change in the queue"
  fail=1
fi

# Every job named in a gate's needs: list must be one the drift check evaluated.
for job in $ALL_JOBS; do
  if ! python3 scripts/ci/gate-if-eval.py .github/workflows/ci.yml rust=true | cut -f1 | grep -qx "$job"; then
    echo "FAIL: $job has no readable if: in ci.yml, so the drift check did not cover it"
    fail=1
  fi
done

# Every ci.yml step that runs check-gates.sh wires each lane it validates to the
# `changes` output of the same name: OS_MACOS to outputs.os_macos, OS_WINDOWS to
# outputs.os_windows, and so on. A lane left unset reads as '' and fails the gate on
# every change; a lane wired to another lane's output (OS_MACOS to os_windows) passes
# the gate but decides with the wrong lane. The step's env is read with the standard
# library only: the `changes` job runs this file on a plain runner.
gate_lanes=$(sed -n 's/^for lane in \(.*\); do$/\1/p' scripts/ci/check-gates.sh)
miswired_lanes=$(LANES="$gate_lanes" python3 -c '
import os, re
s = open(".github/workflows/ci.yml", encoding="utf-8").read()
steps = re.findall(r"\n      - name: [^\n]*\n(?:        [^\n]*\n)*?        run: bash scripts/ci/check-gates\.sh\n", s)
if not steps:
    print("no-check-gates-step")
for step in steps:
    gate = re.search(r"GATE: (\S+)", step)
    for lane in os.environ["LANES"].split():
        want = "${{ needs.changes.outputs." + lane.lower() + " }}"
        got = re.search(r"\n          " + lane + r": (.*)\n", step)
        if not got or got.group(1).strip() != want:
            print((gate.group(1) if gate else "?") + ":" + lane + "=" + (got.group(1).strip() if got else "unset"))
')
if [ -n "$gate_lanes" ] && [ -z "$miswired_lanes" ]; then
  echo "ok   every check-gates.sh step wires each lane to its own changes output ($gate_lanes)"
else
  echo "FAIL: a check-gates.sh step leaves a lane unset or wired to another lane's output: ${miswired_lanes:-no lanes read}"
  fail=1
fi

exit "$fail"
