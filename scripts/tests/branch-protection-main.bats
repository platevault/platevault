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

@test "the PUT body carries strict, an empty contexts list, checks and the top-level keys" {
  run jq -e '.required_status_checks.strict == false and .required_status_checks.contexts == [] and (.required_status_checks.checks | length) == 7 and has("enforce_admins") and has("required_pull_request_reviews") and has("restrictions")' "$CONFIG"
  [ "$status" -eq 0 ]
}

@test "a PUT body without contexts fails verify" {
  jq 'del(.required_status_checks.contexts)' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
  [[ "$output" == *"contexts must be []"* ]]
}

@test "a PUT body with names in contexts fails verify (they would carry no app binding)" {
  jq '.required_status_checks.contexts = ["license/cla"]' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
}

@test "a PUT body without strict fails verify" {
  jq 'del(.required_status_checks.strict)' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
  [[ "$output" == *"strict must be a boolean"* ]]
}

@test "apply refuses a PUT body without contexts before it calls gh" {
  jq 'del(.required_status_checks.contexts)' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  mkdir -p "$TEST_ROOT/bin"
  printf '#!/usr/bin/env bash\necho gh-called >>"%s/gh.log"\nexit 1\n' "$TEST_ROOT" >"$TEST_ROOT/bin/gh"
  chmod +x "$TEST_ROOT/bin/gh"
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" apply
  [ "$status" -ne 0 ]
  [ ! -f "$TEST_ROOT/gh.log" ]
}

# verify-live reads both layers through a gh stub that serves the two documents.
live_stub() {
  local classic_extra="$1" ruleset_extra="$2"
  mkdir -p "$TEST_ROOT/bin"
  jq -n --argjson extra "$classic_extra" --slurpfile cfg "$CONFIG" \
    '{required_status_checks: {checks: ($cfg[0].required_status_checks.checks | map(if .app_id == -1 then .app_id = null else . end)) + $extra}}' \
    >"$TEST_ROOT/classic.json"
  jq -n --argjson extra "$ruleset_extra" --slurpfile cfg "$CONFIG" \
    '{rules: [{type: "required_status_checks", parameters: {required_status_checks: (($cfg[0].required_status_checks.checks | map({context, integration_id: (if .app_id == -1 then null else .app_id end)})) + $extra)}}]}' \
    >"$TEST_ROOT/ruleset.json"
  cat >"$TEST_ROOT/bin/gh" <<STUB
#!/usr/bin/env bash
case "\$2" in
  *branches/*/protection) f="$TEST_ROOT/classic.json" ;;
  *rulesets/*) f="$TEST_ROOT/ruleset.json" ;;
  *) exit 2 ;;
esac
shift 2
while [ \$# -gt 0 ]; do
  if [ "\$1" = --jq ]; then jq -r "\$2" "\$f"; exit; fi
  shift
done
cat "\$f"
STUB
  chmod +x "$TEST_ROOT/bin/gh"
}

@test "verify-live passes when the classic protection and the ruleset both match the file" {
  live_stub '[]' '[]'
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" verify-live
  [ "$status" -eq 0 ]
  [[ "$output" == *"classic: matches the file (7 checks)"* ]]
  [[ "$output" == *"ruleset: matches the file (7 checks)"* ]]
}

@test "verify-live fails when only the classic layer still has the Windows context" {
  live_stub '[{"context": "Unit + integration (L1+L2) — windows-latest", "app_id": 15368}]' '[]'
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" verify-live
  [ "$status" -ne 0 ]
  [[ "$output" == *"classic differs from the file"* ]]
  [[ "$output" == *"extra live:"*"windows-latest"* ]]
  [[ "$output" == *"ruleset: matches the file"* ]]
}

@test "verify-live fails when only the ruleset still has the Windows context" {
  live_stub '[]' '[{"context": "Unit + integration (L1+L2) — windows-latest", "integration_id": 15368}]'
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" verify-live
  [ "$status" -ne 0 ]
  [[ "$output" == *"ruleset differs from the file"* ]]
  [[ "$output" == *"classic: matches the file"* ]]
}
