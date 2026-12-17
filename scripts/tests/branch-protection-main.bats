#!/usr/bin/env bats
# `branch-protection-main.sh verify` must keep external app checks (license/cla,
# app 128106) in the protection file and must not look for them in a workflow.

setup() {
  export TEST_ROOT
  TEST_ROOT=$(mktemp -d)
  local repo="$BATS_TEST_DIRNAME/../.."
  mkdir -p "$TEST_ROOT/scripts"
  cp "$repo/scripts/branch-protection-main.sh" "$repo/scripts/branch-protection-main.json" "$TEST_ROOT/scripts/"
  ln -s "$repo/.github" "$TEST_ROOT/.github"
  export CONFIG="$TEST_ROOT/scripts/branch-protection-main.json"
  export SCRIPT="$TEST_ROOT/scripts/branch-protection-main.sh"
}

teardown() {
  rm -rf -- "$TEST_ROOT"
}

@test "the checked-in file verifies and carries the seven checks" {
  run bash "$SCRIPT" verify
  [ "$status" -eq 0 ]
  [[ "$output" == *"license/cla keeps its app binding"* ]]
  [ "$(jq '.required_status_checks.checks | length' "$CONFIG")" -eq 7 ]
}

@test "license/cla is bound to the CLA app, the rest to Actions or any app" {
  run jq -r '.required_status_checks.checks[] | "\(.context)=\(.app_id)"' "$CONFIG"
  [ "$status" -eq 0 ]
  [[ "$output" == *"license/cla=128106"* ]]
  [[ "$output" == *"Unit + integration (L1+L2) — ubuntu-latest=15368"* ]]
  [[ "$output" == *"Real-UI smoke (L3) — ubuntu-latest=-1"* ]]
  [[ "$output" != *"windows-latest"* ]]
}

@test "a file without license/cla fails verify" {
  jq '.required_status_checks.checks |= map(select(.context != "license/cla"))' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
  [[ "$output" == *"license/cla (app 128106) is missing"* ]]
}

@test "license/cla bound to another app fails verify" {
  jq '.required_status_checks.checks |= map(if .context == "license/cla" then .app_id = 15368 else . end)' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
}

@test "a check without an app id fails verify instead of letting GitHub pick one" {
  jq '.required_status_checks.checks |= map(del(.app_id))' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
  [[ "$output" == *"no integer app_id"* ]]
}

@test "an Actions context no workflow publishes fails verify" {
  jq '.required_status_checks.checks += [{"context": "Nothing publishes this", "app_id": 15368}]' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
  [[ "$output" == *"no workflow job matches 'Nothing publishes this'"* ]]
}
