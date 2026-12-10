#!/usr/bin/env bats
# Socket inspection (ss, lsof), pnpm and cargo are all stubs on PATH, so these
# tests never depend on the host's tools or on who holds port 5173.

setup() {
  SCRIPT="$BATS_TEST_DIRNAME/../../apps/desktop/scripts/run-e2e-real.sh"
  TEST_ROOT=$(mktemp -d)
  export TEST_ROOT
  CALLS="$TEST_ROOT/calls"
  : >"$CALLS"
  mkdir -p "$TEST_ROOT/bin"

  # ss prints the fixture the preview stub wrote, or nothing.
  cat >"$TEST_ROOT/bin/ss" <<'EOF'
#!/usr/bin/env bash
cat "$TEST_ROOT/ss.out" 2>/dev/null || true
EOF
  # lsof -t prints the fixture pids; the preflight form succeeds only when
  # the fixture names a listener.
  cat >"$TEST_ROOT/bin/lsof" <<'EOF'
#!/usr/bin/env bash
case "$1" in -t*) cat "$TEST_ROOT/lsof.out" 2>/dev/null; exit 0 ;; esac
[ -s "$TEST_ROOT/lsof.out" ]
EOF
  # pnpm build succeeds; `pnpm exec vite` behaves per PREVIEW_MODE.
  cat >"$TEST_ROOT/bin/pnpm" <<'EOF'
#!/usr/bin/env bash
echo "pnpm $*" >>"$TEST_ROOT/calls"
[ "$1 $2" = "exec vite" ] || exit 0
echo $$ >"$TEST_ROOT/preview.pid"
line="LISTEN 0 511 127.0.0.1:5173 0.0.0.0:*"
case "${PREVIEW_MODE:-exit}" in
  exit) exit 1 ;;
  own) echo "$line users:((\"node\",pid=$$,fd=20))" >"$TEST_ROOT/ss.out" ;;
  foreign) echo "$line users:((\"node\",pid=1,fd=20))" >"$TEST_ROOT/ss.out" ;;
  nopid) echo "$line" >"$TEST_ROOT/ss.out" ;;
  nopid-lsof) echo "$line" >"$TEST_ROOT/ss.out"; echo $$ >"$TEST_ROOT/lsof.out" ;;
  hang) ;;
esac
sleep 30 >/dev/null 2>&1 &
echo $! >"$TEST_ROOT/server.pid"
wait
EOF
  # cargo records its call; nextest behaves per NEXTEST_MODE.
  cat >"$TEST_ROOT/bin/cargo" <<'EOF'
#!/usr/bin/env bash
echo "cargo $*" >>"$TEST_ROOT/calls"
[ "$1" = nextest ] || exit 0
case "${NEXTEST_MODE:-pass}" in
  fail) exit 3 ;;
  kill-preview) kill "$(cat "$TEST_ROOT/preview.pid")"; sleep 0.3 ;;
esac
exit 0
EOF
  chmod +x "$TEST_ROOT/bin/"*
  export PATH="$TEST_ROOT/bin:$PATH"
  export E2E_PREVIEW_WAIT_TENTHS=5
}

teardown() {
  for f in preview.pid server.pid; do
    [ -f "$TEST_ROOT/$f" ] && kill "$(cat "$TEST_ROOT/$f")" 2>/dev/null || true
  done
  rm -rf "$TEST_ROOT"
}

@test "preview exiting before readiness stops the script before cargo" {
  PREVIEW_MODE=exit run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"exited before serving"* ]]
  ! grep -q '^cargo' "$CALLS"
}

@test "preview that never listens times out before cargo" {
  PREVIEW_MODE=hang run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  ! grep -q '^cargo' "$CALLS"
}

@test "listener owned by another process times out before cargo" {
  PREVIEW_MODE=foreign run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  ! grep -q '^cargo' "$CALLS"
}

@test "listener whose owner neither ss nor lsof can name times out before cargo" {
  PREVIEW_MODE=nopid run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  ! grep -q '^cargo' "$CALLS"
}

@test "lsof names the owner when ss cannot" {
  PREVIEW_MODE=nopid-lsof run bash "$SCRIPT"
  [ "$status" -eq 0 ]
  grep -q '^cargo nextest' "$CALLS"
}

@test "owned preview runs build and suite, then stops the whole preview group" {
  PREVIEW_MODE=own run bash "$SCRIPT"
  [ "$status" -eq 0 ]
  grep -q '^cargo build' "$CALLS"
  grep -q '^cargo nextest' "$CALLS"
  sleep 0.2
  ! kill -0 "$(cat "$TEST_ROOT/server.pid")" 2>/dev/null
}

@test "nextest failure exit code is kept" {
  PREVIEW_MODE=own NEXTEST_MODE=fail run bash "$SCRIPT"
  [ "$status" -eq 3 ]
}

@test "preview dying during the suite fails the run" {
  PREVIEW_MODE=own NEXTEST_MODE=kill-preview run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"died during the suite"* ]]
}
