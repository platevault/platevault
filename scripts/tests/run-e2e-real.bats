#!/usr/bin/env bats

setup() {
  SCRIPT="$BATS_TEST_DIRNAME/../../apps/desktop/scripts/run-e2e-real.sh"
  TEST_ROOT=$(mktemp -d)
  CALLS="$TEST_ROOT/calls"
  : >"$CALLS"
  mkdir -p "$TEST_ROOT/bin"
  for tool in pnpm cargo; do
    printf '#!/usr/bin/env bash\necho "%s $*" >>"%s"\n[ "$1 $2" = "exec vite" ] && exit 1\nexit 0\n' "$tool" "$CALLS" >"$TEST_ROOT/bin/$tool"
    chmod +x "$TEST_ROOT/bin/$tool"
  done
  export PATH="$TEST_ROOT/bin:$PATH"
  if ss -ltn 2>/dev/null | grep -q ':5173 '; then skip "port 5173 busy"; fi
}

teardown() { rm -rf "$TEST_ROOT"; }

@test "preview exiting before readiness stops the script before cargo" {
  run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"exited before serving"* ]]
  ! grep -q '^cargo' "$CALLS"
}

@test "preview that never owns the port times out before cargo" {
  E2E_PREVIEW_CMD="sleep 30" E2E_PREVIEW_WAIT_TENTHS=5 run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  ! grep -q '^cargo' "$CALLS"
}
