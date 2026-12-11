#!/usr/bin/env bats
# Socket inspection (ss, netstat, lsof), pnpm and cargo are all stubs on PATH, so these
# tests never depend on the host's tools or on who holds port 5173.

bats_require_minimum_version 1.5.0

setup() {
  SCRIPT="$BATS_TEST_DIRNAME/../../apps/desktop/scripts/run-e2e-real.sh"
  TEST_ROOT=$(mktemp -d)
  export TEST_ROOT
  CALLS="$TEST_ROOT/calls"
  : >"$CALLS"
  mkdir -p "$TEST_ROOT/bin"

  # ss prints its fixture; SS_MODE=fail, or no fixture, makes it fail as a
  # sandbox that refuses netlink would. No stub succeeds without its fixture.
  cat >"$TEST_ROOT/bin/ss" <<'EOF'
#!/usr/bin/env bash
[ "${SS_MODE:-}" = fail ] && exit 1
[ -f "$TEST_ROOT/ss.out" ] || exit 1
cat "$TEST_ROOT/ss.out"
EOF
  # netstat -an prints a macOS-style socket table fixture; NETSTAT_MODE=fail,
  # or no fixture, makes it fail.
  cat >"$TEST_ROOT/bin/netstat" <<'EOF'
#!/usr/bin/env bash
[ "${NETSTAT_MODE:-}" = fail ] && exit 1
[ -f "$TEST_ROOT/netstat.out" ] || exit 1
cat "$TEST_ROOT/netstat.out"
EOF
  # lsof -F prints the fixture (p<pid> and n<address> lines). Like real lsof
  # it exits 1 when nothing matches: no fixture, or an empty one.
  cat >"$TEST_ROOT/bin/lsof" <<'EOF'
#!/usr/bin/env bash
[ -s "$TEST_ROOT/lsof.out" ] || exit 1
cat "$TEST_ROOT/lsof.out"
EOF
  # Default tables: real, non-empty, a listener on another port only. Tests
  # and preview modes replace them.
  ss_header="State Recv-Q Send-Q Local Address:Port Peer Address:Port Process"
  export ss_header
  printf '%s\nLISTEN 0 128 0.0.0.0:22 0.0.0.0:*\n' "$ss_header" >"$TEST_ROOT/ss.out"
  printf 'tcp4 0 0 *.22 *.* LISTEN\n' >"$TEST_ROOT/netstat.out"
  # pnpm build succeeds; `pnpm exec vite` behaves per PREVIEW_MODE.
  cat >"$TEST_ROOT/bin/pnpm" <<'EOF'
#!/usr/bin/env bash
echo "pnpm $*" >>"$TEST_ROOT/calls"
[ "$1 $2" = "exec vite" ] || exit 0
echo $$ >"$TEST_ROOT/preview.pid"
line="LISTEN 0 511 127.0.0.1:5173 0.0.0.0:*"
own="$line users:((\"node\",pid=$$,fd=20))"
v6="LISTEN 0 511 [::1]:5173 [::]:*"
any="LISTEN 0 511 *:5173 *:*"
case "${PREVIEW_MODE:-'exit'}" in
  'exit') exit 1 ;;
  own) echo "$own" >"$TEST_ROOT/ss.out" ;;
  foreign) echo "$line users:((\"node\",pid=1,fd=20))" >"$TEST_ROOT/ss.out" ;;
  nopid) echo "$line" >"$TEST_ROOT/ss.out" ;;
  nopid-lsof) echo "$line" >"$TEST_ROOT/ss.out"
    printf 'p%s\nf20\nn127.0.0.1:5173\n' $$ >"$TEST_ROOT/lsof.out" ;;
  # Ours on 127.0.0.1 plus another server on [::1] that ss names.
  mixed-foreign) printf '%s\n%s users:(("node",pid=1,fd=21))\n' "$own" "$v6" >"$TEST_ROOT/ss.out" ;;
  # ss names ours but not the [::1] socket; only lsof names its owner.
  mixed-lsof) printf '%s\n%s\n' "$own" "$v6" >"$TEST_ROOT/ss.out"
    printf 'p%s\nf20\nn127.0.0.1:5173\np1\nf21\nn[::1]:5173\n' $$ >"$TEST_ROOT/lsof.out" ;;
  # ss names ours; nobody can name the [::1] socket's owner.
  mixed-unnamed) printf '%s\n%s\n' "$own" "$v6" >"$TEST_ROOT/ss.out" ;;
  # Ours plus an unnamed wildcard bind, which also answers localhost.
  wildcard) printf '%s\n%s\n' "$own" "$any" >"$TEST_ROOT/ss.out" ;;
  # Ours on both families: still ready.
  both-own) printf '%s\n%s users:(("node",pid=%s,fd=21))\n' "$own" "$v6" $$ >"$TEST_ROOT/ss.out" ;;
  # Ours only on [::1]: the intended 127.0.0.1 listener is missing.
  v6-only) printf '%s users:(("node",pid=%s,fd=21))\n' "$v6" $$ >"$TEST_ROOT/ss.out" ;;
  # No ss: the macOS socket table lists ours, lsof names us as owner.
  netstat-own) echo "$ss_header" >"$TEST_ROOT/ss.out"
    printf 'tcp4 0 0 127.0.0.1.5173 *.* LISTEN\n' >"$TEST_ROOT/netstat.out"
    printf 'p%s\nf20\nn127.0.0.1:5173\n' $$ >"$TEST_ROOT/lsof.out" ;;
  # ss and netstat succeed with empty tables; only lsof names the preview.
  lsof-only) echo "$ss_header" >"$TEST_ROOT/ss.out"; : >"$TEST_ROOT/netstat.out"
    printf 'p%s\nf20\nn127.0.0.1:5173\n' $$ >"$TEST_ROOT/lsof.out" ;;
  # The fallback table lists ours plus an IPv4 wildcard that lsof misses.
  netstat-v4-foreign) echo "$ss_header" >"$TEST_ROOT/ss.out"
    printf 'tcp4 0 0 127.0.0.1.5173 *.* LISTEN\ntcp4 0 0 *.5173 *.* LISTEN\n' >"$TEST_ROOT/netstat.out"
    printf 'p%s\nf20\nn127.0.0.1:5173\n' $$ >"$TEST_ROOT/lsof.out" ;;
  hang) ;;
esac
sleep 30 >/dev/null 2>&1 &
echo $! >"$TEST_ROOT/server.pid"
wait
EOF
  # cargo records its call; build and nextest behave per BUILD_MODE and
  # NEXTEST_MODE. A "foreign" mode adds a [::1]:5173 listener owned by pid 1
  # beside the preview's own.
  cat >"$TEST_ROOT/bin/cargo" <<'EOF'
#!/usr/bin/env bash
echo "cargo $*" >>"$TEST_ROOT/calls"
foreign='LISTEN 0 511 [::1]:5173 [::]:* users:(("node",pid=1,fd=21))'
if [ "$1" = build ]; then
  [ "${BUILD_MODE:-}" = foreign ] && echo "$foreign" >>"$TEST_ROOT/ss.out"
  # A [::1] listener only the socket table shows: lsof does not list it.
  [ "${BUILD_MODE:-}" = netstat-foreign ] &&
    echo 'tcp6 0 0 ::1.5173 *.* LISTEN' >>"$TEST_ROOT/netstat.out"
  exit 0
fi
[ "$1" = nextest ] || exit 0
case "${NEXTEST_MODE:-pass}" in
  fail) exit 3 ;;
  kill-preview) kill "$(cat "$TEST_ROOT/preview.pid")"; sleep 0.3 ;;
  foreign) echo "$foreign" >>"$TEST_ROOT/ss.out" ;;
  foreign-fail) echo "$foreign" >>"$TEST_ROOT/ss.out"; exit 3 ;;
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
  PREVIEW_MODE='exit' run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"exited before serving"* ]]
  run ! grep -q '^cargo' "$CALLS"
}

@test "preview that never listens times out before cargo" {
  PREVIEW_MODE=hang run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  run ! grep -q '^cargo' "$CALLS"
}

@test "listener owned by another process times out before cargo" {
  PREVIEW_MODE=foreign run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  run ! grep -q '^cargo' "$CALLS"
}

@test "listener whose owner neither ss nor lsof can name times out before cargo" {
  PREVIEW_MODE=nopid run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  run ! grep -q '^cargo' "$CALLS"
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
  server="$(cat "$TEST_ROOT/server.pid")"
  # Bounded wait: gone, or a zombie not yet reaped, both mean it got the TERM.
  for _ in $(seq 50); do
    state="$(ps -o stat= -p "$server" 2>/dev/null || true)"
    if [ -z "$state" ] || [[ "$state" == Z* ]]; then break; fi
    sleep 0.1
  done
  [ -z "$state" ] || [[ "$state" == Z* ]]
}

@test "nextest failure exit code is kept" {
  PREVIEW_MODE=own NEXTEST_MODE=fail run bash "$SCRIPT"
  [ "$status" -eq 3 ]
}

@test "preview dying during the suite fails the run" {
  PREVIEW_MODE=own NEXTEST_MODE=kill-preview run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"during the suite"* ]]
}

@test "a foreign [::1] listener appearing during cargo build stops the run before nextest" {
  PREVIEW_MODE=own BUILD_MODE=foreign run bash "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"after the build"* ]]
  grep -q '^cargo build' "$CALLS"
  run ! grep -q '^cargo nextest' "$CALLS"
}

@test "a passing suite with a competing listener still present is not a success" {
  PREVIEW_MODE=own NEXTEST_MODE=foreign run bash "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"during the suite"* ]]
  grep -q '^cargo nextest' "$CALLS"
}

@test "a failing suite with a competing listener keeps its own exit code" {
  PREVIEW_MODE=own NEXTEST_MODE=foreign-fail run bash "$SCRIPT"
  [ "$status" -eq 3 ]
}

@test "a competing listener on [::1] that ss names keeps cargo from starting" {
  PREVIEW_MODE=mixed-foreign run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  run ! grep -q '^cargo' "$CALLS"
}

@test "lsof names a competing [::1] owner that ss leaves unnamed; cargo never starts" {
  PREVIEW_MODE=mixed-lsof run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  run ! grep -q '^cargo' "$CALLS"
}

@test "an unidentified [::1] listener beside ours keeps cargo from starting" {
  PREVIEW_MODE=mixed-unnamed run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  run ! grep -q '^cargo' "$CALLS"
}

@test "an unidentified wildcard listener beside ours keeps cargo from starting" {
  PREVIEW_MODE=wildcard run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  run ! grep -q '^cargo' "$CALLS"
}

@test "preview owning both 127.0.0.1 and [::1] is ready" {
  PREVIEW_MODE=both-own run bash "$SCRIPT"
  [ "$status" -eq 0 ]
  grep -q '^cargo nextest' "$CALLS"
}

@test "preview listening only on [::1] lacks the intended listener" {
  PREVIEW_MODE=v6-only run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  run ! grep -q '^cargo' "$CALLS"
}

@test "without ss, a netstat listener owned by the preview is ready" {
  SS_MODE=fail PREVIEW_MODE=netstat-own run bash "$SCRIPT"
  [ "$status" -eq 0 ]
  grep -q '^cargo nextest' "$CALLS"
}

@test "a [::1] listener in the socket table but absent from lsof stops the run before nextest" {
  SS_MODE=fail PREVIEW_MODE=netstat-own BUILD_MODE=netstat-foreign run bash "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"after the build"* ]]
  grep -q '^cargo build' "$CALLS"
  run ! grep -q '^cargo nextest' "$CALLS"
}

@test "no readable socket table fails closed before cargo" {
  SS_MODE=fail NETSTAT_MODE=fail PREVIEW_MODE=netstat-own run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"cannot read the socket table"* ]]
  run ! grep -q '^cargo' "$CALLS"
}

@test "empty successful socket tables never prove readiness, even when lsof names the preview" {
  PREVIEW_MODE=lsof-only run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"did not own"* ]]
  run ! grep -q '^cargo' "$CALLS"
}

@test "control: ss empty, the fallback table lists only the preview, so the run passes" {
  PREVIEW_MODE=netstat-own run bash "$SCRIPT"
  [ "$status" -eq 0 ]
  grep -q '^cargo nextest' "$CALLS"
}

@test "an IPv6 competitor in the fallback table stops the run even when ss succeeds empty" {
  PREVIEW_MODE=netstat-own BUILD_MODE=netstat-foreign run bash "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"after the build"* ]]
  grep -q '^cargo build' "$CALLS"
  run ! grep -q '^cargo nextest' "$CALLS"
}

@test "an IPv4 wildcard competitor in the fallback table keeps cargo from starting" {
  PREVIEW_MODE=netstat-v4-foreign run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  run ! grep -q '^cargo' "$CALLS"
}

@test "preflight: a listener only the fallback table shows stops the run before the build" {
  echo 'tcp6 0 0 ::1.5173 *.* LISTEN' >"$TEST_ROOT/netstat.out"
  PREVIEW_MODE=own run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"already in use"* ]]
  run ! grep -q '^pnpm' "$CALLS"
  run ! grep -q '^cargo' "$CALLS"
}

@test "preflight: a valid table with other ports and lsof exiting 1 starts the build" {
  [ ! -e "$TEST_ROOT/lsof.out" ]
  run lsof -nP -iTCP:5173 -sTCP:LISTEN -Fpn
  [ "$status" -eq 1 ]
  PREVIEW_MODE=own run bash "$SCRIPT"
  [ "$status" -eq 0 ]
  grep -q '^pnpm build' "$CALLS"
  grep -q '^cargo nextest' "$CALLS"
}

@test "preflight: a header-only ss and an empty netstat are UNKNOWN; no build" {
  echo "$ss_header" >"$TEST_ROOT/ss.out"
  : >"$TEST_ROOT/netstat.out"
  E2E_PORT_STATE_TRIES=2 PREVIEW_MODE=own run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"cannot read the socket table"* ]]
  run ! grep -q '^pnpm' "$CALLS"
  run ! grep -q '^cargo' "$CALLS"
}

@test "preflight: a 5173 listener in ss is BUSY; no build" {
  printf '%s\nLISTEN 0 128 0.0.0.0:22 0.0.0.0:*\nLISTEN 0 511 127.0.0.1:5173 0.0.0.0:*\n' "$ss_header" >"$TEST_ROOT/ss.out"
  PREVIEW_MODE=own run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"already in use"* ]]
  run ! grep -q '^pnpm' "$CALLS"
}

@test "preflight: an IPv6 5173 listener in ss is BUSY; no build" {
  printf '%s\nLISTEN 0 511 [::1]:5173 [::]:*\n' "$ss_header" >"$TEST_ROOT/ss.out"
  PREVIEW_MODE=own run bash "$SCRIPT"
  [ "$status" -eq 1 ]
  [[ "$output" == *"already in use"* ]]
  run ! grep -q '^pnpm' "$CALLS"
}
