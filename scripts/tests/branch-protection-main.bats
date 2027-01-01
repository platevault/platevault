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

@test "the checked-in file verifies and carries the three checks" {
  run bash "$SCRIPT" verify
  [ "$status" -eq 0 ]
  [[ "$output" == *"license/cla keeps its app binding"* ]]
  [ "$(jq '.required_status_checks.checks | length' "$CONFIG")" -eq 3 ]
}

@test "license/cla is bound to the CLA app, the rest to Actions" {
  run jq -r '.required_status_checks.checks[] | "\(.context)=\(.app_id)"' "$CONFIG"
  [ "$status" -eq 0 ]
  [[ "$output" == *"license/cla=128106"* ]]
  [[ "$output" == *"ci-gate / verdict=15368"* ]]
  [[ "$output" != *"Real-UI smoke"* ]]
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

@test "the file carries strict and the checks, and no classic-only key" {
  run jq -e '(keys == ["required_status_checks"]) and .required_status_checks.strict == false and (.required_status_checks | has("contexts") | not) and (.required_status_checks.checks | length) == 3' "$CONFIG"
  [ "$status" -eq 0 ]
}

@test "a file with a classic contexts list fails verify" {
  jq '.required_status_checks.contexts = []' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
  [[ "$output" == *"contexts is classic-only"* ]]
}

@test "a file with a classic top-level key fails verify" {
  jq '.enforce_admins = false' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
  [[ "$output" == *"unexpected top-level keys"* ]]
}

@test "a file without strict fails verify" {
  jq 'del(.required_status_checks.strict)' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  run bash "$SCRIPT" verify
  [ "$status" -ne 0 ]
  [[ "$output" == *"strict must be a boolean"* ]]
}

@test "apply refuses a file without strict before it calls gh" {
  jq 'del(.required_status_checks.strict)' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  mkdir -p "$TEST_ROOT/bin"
  printf '#!/usr/bin/env bash\necho gh-called >>"%s/gh.log"\nexit 1\n' "$TEST_ROOT" >"$TEST_ROOT/bin/gh"
  chmod +x "$TEST_ROOT/bin/gh"
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" apply
  [ "$status" -ne 0 ]
  [ ! -f "$TEST_ROOT/gh.log" ]
}

# A gh stub that serves the ruleset, and the classic protection when $2 is "classic"
# (otherwise the 404 GitHub returns for an unprotected branch). A PUT to the ruleset
# is saved to put.json, and later reads of the ruleset serve put.json. rules/branches
# serves the rules of the ruleset while its enforcement is active, as GitHub does.
live_stub() {
  local ruleset_extra="$1" classic="${2:-none}"
  mkdir -p "$TEST_ROOT/bin"
  jq -n --argjson extra "$ruleset_extra" --slurpfile cfg "$CONFIG" \
    '{name: "main", target: "branch", enforcement: "active", conditions: {ref_name: {include: ["~DEFAULT_BRANCH"], exclude: []}}, bypass_actors: [],
      rules: [{type: "deletion"},
              {type: "required_status_checks", parameters: {strict_required_status_checks_policy: false, do_not_enforce_on_create: false,
                required_status_checks: (($cfg[0].required_status_checks.checks | map(if .app_id == -1 then {context} else {context, integration_id: .app_id} end)) + $extra)}}]}' \
    >"$TEST_ROOT/ruleset.json"
  if [ "$classic" = classic ]; then
    echo '{"required_status_checks": {"checks": []}}' >"$TEST_ROOT/classic.json"
  fi
  cat >"$TEST_ROOT/bin/gh" <<STUB
#!/usr/bin/env bash
if [ "\$2" = -X ] && [ "\$3" = PUT ]; then cat >"$TEST_ROOT/put.json"; exit 0; fi
case "\$2" in
  *branches/*/protection)
    if [ -f "$TEST_ROOT/classic.json" ]; then f="$TEST_ROOT/classic.json"
    else echo '{"message":"Branch not protected","status":"404"}'; echo 'gh: Branch not protected (HTTP 404)' >&2; exit 1; fi ;;
  *rulesets/*)
    if [ -f "$TEST_ROOT/put.json" ]; then f="$TEST_ROOT/put.json"; else f="$TEST_ROOT/ruleset.json"; fi ;;
  *rules/branches/*)
    if [ -f "$TEST_ROOT/put.json" ]; then src="$TEST_ROOT/put.json"; else src="$TEST_ROOT/ruleset.json"; fi
    jq '[if .enforcement == "active" then .rules[] | . + {ruleset_source_type: "Repository", ruleset_source: "platevault/platevault", ruleset_id: 29349839} else empty end]' "\$src" >"$TEST_ROOT/effective.json"
    f="$TEST_ROOT/effective.json" ;;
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

@test "verify-live passes when the ruleset matches the file and no classic layer exists" {
  live_stub '[]'
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" verify-live
  [ "$status" -eq 0 ]
  [[ "$output" == *"ruleset: matches the file (3 checks)"* ]]
  [[ "$output" == *"classic: none"* ]]
}

@test "verify-live fails when the ruleset still has the Windows context" {
  live_stub '[{"context": "Unit + integration (L1+L2) — windows-latest", "integration_id": 15368}]'
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" verify-live
  [ "$status" -ne 0 ]
  [[ "$output" == *"ruleset differs from the file"* ]]
  [[ "$output" == *"extra live:"*"windows-latest"* ]]
}

@test "verify-live fails while a classic protection layer exists" {
  live_stub '[]' classic
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" verify-live
  [ "$status" -ne 0 ]
  [[ "$output" == *"ruleset: matches the file"* ]]
  [[ "$output" == *"classic protection is set"* ]]
}

@test "verify-live fails when only the ruleset's strict setting differs" {
  live_stub '[]'
  jq '(.rules[] | select(.type == "required_status_checks") | .parameters.strict_required_status_checks_policy) = true' \
    "$TEST_ROOT/ruleset.json" >"$TEST_ROOT/ruleset.new"
  mv "$TEST_ROOT/ruleset.new" "$TEST_ROOT/ruleset.json"
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" verify-live
  [ "$status" -ne 0 ]
  [[ "$output" == *"ruleset strict is true, the file says false"* ]]
}

@test "apply writes the file's checks into the ruleset and keeps its other rules" {
  live_stub '[{"context": "Unit + integration (L1+L2) — windows-latest", "integration_id": 15368}]'
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" apply
  [ "$status" -eq 0 ]
  [[ "$output" == *"ruleset: matches the file (3 checks)"* ]]
  run jq -e '(.rules | map(.type)) == ["deletion", "required_status_checks"]
    and (.rules[1].parameters.required_status_checks | length) == 3
    and .rules[1].parameters.strict_required_status_checks_policy == false
    and (.rules[1].parameters.required_status_checks | map(select(.context == "license/cla"))[0].integration_id) == 128106
    and .bypass_actors == [] and has("conditions")' "$TEST_ROOT/put.json"
  [ "$status" -eq 0 ]
}

# The checked-in file has no any-app check, so this adds one. It names a real
# job, because apply refuses a context that no workflow publishes.
@test "apply writes an any-app check without integration_id and verify-live reads it back" {
  live_stub '[]'
  jq '.required_status_checks.checks += [{"context": "Real-UI smoke (L3) — ubuntu-latest", "app_id": -1}]' "$CONFIG" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" apply
  [ "$status" -eq 0 ]
  [[ "$output" == *"ruleset: matches the file (4 checks)"* ]]
  run jq -e '.rules[] | select(.type == "required_status_checks") | .parameters.required_status_checks
    | map(select(.context == "Real-UI smoke (L3) — ubuntu-latest")) | length == 1 and (.[0] | has("integration_id") | not)' "$TEST_ROOT/put.json"
  [ "$status" -eq 0 ]
}

@test "apply adds the required checks rule when the ruleset has none" {
  live_stub '[]'
  jq '.rules |= map(select(.type != "required_status_checks"))' "$TEST_ROOT/ruleset.json" >"$TEST_ROOT/ruleset.new"
  mv "$TEST_ROOT/ruleset.new" "$TEST_ROOT/ruleset.json"
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" verify-live
  [ "$status" -ne 0 ]
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" apply
  [ "$status" -eq 0 ]
  [[ "$output" == *"ruleset: matches the file (3 checks)"* ]]
  run jq -e '(.rules | map(.type)) == ["deletion", "required_status_checks"]' "$TEST_ROOT/put.json"
  [ "$status" -eq 0 ]
}

@test "verify-live fails when the ruleset lists the checks but is disabled" {
  live_stub '[]'
  jq '.enforcement = "disabled"' "$TEST_ROOT/ruleset.json" >"$TEST_ROOT/ruleset.new"
  mv "$TEST_ROOT/ruleset.new" "$TEST_ROOT/ruleset.json"
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" verify-live
  [ "$status" -eq 1 ]
  [[ "$output" == *"requires no status check"* ]]
}

@test "apply keeps do_not_enforce_on_create from the live rule" {
  live_stub '[]'
  jq '(.rules[] | select(.type == "required_status_checks") | .parameters.do_not_enforce_on_create) = true' \
    "$TEST_ROOT/ruleset.json" >"$TEST_ROOT/ruleset.new"
  mv "$TEST_ROOT/ruleset.new" "$TEST_ROOT/ruleset.json"
  PATH="$TEST_ROOT/bin:$PATH" run bash "$SCRIPT" apply
  [ "$status" -eq 0 ]
  run jq -e '.rules[] | select(.type == "required_status_checks") | .parameters.do_not_enforce_on_create == true' "$TEST_ROOT/put.json"
  [ "$status" -eq 0 ]
}
