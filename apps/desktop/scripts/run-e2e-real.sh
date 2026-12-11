#!/usr/bin/env bash
# Layer-2 real-UI E2E — local runner, mirrors .github/workflows/e2e.yml.
#
# Backs the `test:e2e:real` package.json script (invoked by `just test-e2e`,
# spec 037 T030/T032). Builds the frontend with VITE_E2E=1, serves it on
# :5173, builds desktop_shell with the `e2e` feature, then runs the
# thirtyfour+nextest suite (crates/e2e-tests). See that crate's README.md for
# prerequisites (`tauri-webdriver` on $PATH, Linux webview/GTK system deps).
#
# Linux/macOS only (bash) — matches spec 037 T038's "just test-e2e (Linux)"
# local gate; Windows verification runs in CI (e2e.yml).
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
desktop_dir="$(dirname "$script_dir")"
repo_root="$(cd "$desktop_dir/../.." && pwd)"

# Port 5173 is NOT negotiable here, unlike the mock-mode Playwright suite which
# moved to a dedicated port (playwright.config.ts, #1117). The app binary loads
# its frontend from `devUrl` in src-tauri/tauri.conf.json, which is baked in at
# BUILD time — and `common/mod.rs::APP_URL` must stay byte-identical to it,
# because `localhost` and `127.0.0.1` are different web origins with separate
# localStorage (a mismatch ping-pongs the setup gate forever). So this runner
# must serve on exactly :5173, and the only safe response to that port being
# taken is to stop.
#
# Fail LOUDLY when it is occupied. Previously this ran `vite preview --port
# 5173` with no --strictPort: vite silently fell back to another port, the app
# still loaded localhost:5173, and the suite tested WHOEVER held that port —
# typically a concurrent worktree's interactive dev server (vite.config.ts
# hardcodes 5173 for `pnpm dev`). That produces phantom failures in unrelated
# journeys, which is worse than not running at all. Observed 2026-07-20: a
# local run silently exercised another worktree's build and reported errors
# that had nothing to do with the branch under test.
e2e_port=5173
# True when $1 is the preview child or one of its descendants (pnpm -> node).
is_preview_pid() {
  local pid="$1"
  while [ -n "$pid" ] && [ "$pid" -gt 1 ] 2>/dev/null; do
    [ "$pid" = "$preview_pid" ] && return 0
    pid="$(ps -o ppid= -p "$pid" 2>/dev/null | tr -d ' ')"
  done
  return 1
}

# Normalize a socket-table address so ss, netstat and lsof agree: strip the
# port (":5173", or macOS netstat's ".5173") and any "%iface" zone, map every
# wildcard (0.0.0.0, ::, *) to "*", bracket IPv6, then append ":5173".
normalize_addresses() {
  awk -v port="${e2e_port}" '{
    a = $1; sub("[:.]" port "$", "", a); gsub(/[][]/, "", a); sub(/%.*$/, "", a)
    if (a == "0.0.0.0" || a == "::" || a == "*" || a == "") a = "*"
    else if (index(a, ":")) a = "[" a "]"
    $1 = a ":" port; print
  }'
}

# Every :5173 listening address, one per line, read from the kernel socket
# tables: `ss -ltn` (Linux) AND `netstat -an` (macOS, and Linux where
# installed). Both are read whenever they answer, because one can succeed with
# an empty or partial table (ss prints only a header when its proc table is
# unavailable). Neither depends on seeing the owning process, so a listener
# whose owner lsof cannot see still shows up. Fails when no table can be read.
listening_addresses() {
  # ss puts the state first; netstat puts it last.
  local out rows="" readable=0
  if command -v ss >/dev/null 2>&1 && out="$(ss -ltn 2>/dev/null)"; then
    readable=1
    rows+="$(awk -v port="${e2e_port}" '$1 == "LISTEN" && $4 ~ ("[:.]" port "$") { print $4 }' <<<"$out")"$'\n'
  fi
  if command -v netstat >/dev/null 2>&1 && out="$(netstat -an 2>/dev/null)"; then
    readable=1
    rows+="$(awk -v port="${e2e_port}" '$NF == "LISTEN" && $4 ~ ("[:.]" port "$") { print $4 }' <<<"$out")"$'\n'
  fi
  [ "$readable" = 1 ] || return 1
  printf '%s' "$rows" | sed '/^$/d' | normalize_addresses | sort -u
}

# One "address pid" line per owner of each :5173 listener that ss or lsof can
# name. These only say who owns an address; which addresses exist comes from
# listening_addresses. lsof is always asked, not only when ss names nobody: ss
# may name the owner of one socket and not of another.
listener_owners() {
  {
    if command -v ss >/dev/null 2>&1; then
      { ss -ltnp 2>/dev/null || true; } | awk -v port=":${e2e_port}" '
        substr($4, length($4) - length(port) + 1) == port {
          s = $0
          while (match(s, /pid=[0-9]+/)) {
            print $4, substr(s, RSTART + 4, RLENGTH - 4)
            s = substr(s, RSTART + RLENGTH)
          }
        }'
    fi
    # lsof exits 1 when nothing matches: that is "no owners", not a failure,
    # so it must never abort the caller under set -e and pipefail.
    if command -v lsof >/dev/null 2>&1; then
      { lsof -nP -iTCP:"${e2e_port}" -sTCP:LISTEN -Fpn 2>/dev/null || true; } |
        awk '/^p/ { pid = substr($0, 2) } /^n/ { print substr($0, 2), pid }'
    fi
  } | normalize_addresses
}

# Ready = our child is alive, it owns the intended listener 127.0.0.1:5173, and
# every other :5173 listener is ours too. A foreign or unnamed listener on
# [::1] or a wildcard can answer the app's `localhost:5173` instead of ours, so
# it blocks readiness as surely as a foreign owner of 127.0.0.1 does. Returns 2
# when no socket table can be read: then nothing can prove ownership.
preview_ready() {
  kill -0 "$preview_pid" 2>/dev/null || return 1
  local addrs owners addr pids pid
  addrs="$(listening_addresses)" || return 2
  # The intended listener must be in a socket table itself. Owner evidence
  # (ss -p, lsof) can only veto readiness, never establish it: an empty table
  # proves nothing, and lsof can miss a competing listener.
  grep -qx "127\.0\.0\.1:${e2e_port}" <<<"$addrs" || return 1
  owners="$(listener_owners)"
  # An address lsof or ss reports is a listener too, even if the table missed it.
  addrs="$(printf '%s\n%s\n' "$addrs" "$(awk '{ print $1 }' <<<"$owners")" | sed '/^$/d' | sort -u)"
  while read -r addr; do
    pids="$(awk -v a="$addr" '$1 == a && $2 != "" { print $2 }' <<<"$owners")"
    [ -n "$pids" ] || return 1
    for pid in $pids; do
      is_preview_pid "$pid" || return 1
    done
  done <<<"$addrs"
}

no_socket_table() {
  echo "ERROR: cannot read the socket table (need a working 'ss' or 'netstat' that lists listeners), so ownership of :${e2e_port} cannot be proven; not running the suite." >&2
  exit 1
}

# The preflight's one view of the port. Prints exactly one word:
#   BUSY    - a table that answered lists a :5173 listener (IPv4 or IPv6), or
#             ss -p / lsof names an owner of one;
#   FREE    - at least one table gave usable LISTEN rows (any port) and none
#             is on :5173;
#   UNKNOWN - no table gave a usable LISTEN row: both failed, or answered with
#             only a header or nothing (ss does that without its proc table).
# A table with no rows proves nothing, so it never counts as FREE.
port_state() {
  local out usable=0 busy=0
  if command -v ss >/dev/null 2>&1 && out="$(ss -ltn 2>/dev/null)"; then
    awk '$1 == "LISTEN" { found = 1 } END { exit !found }' <<<"$out" && usable=1
    awk -v port="${e2e_port}" '$1 == "LISTEN" && $4 ~ ("[:.]" port "$") { found = 1 } END { exit !found }' <<<"$out" && busy=1
  fi
  if command -v netstat >/dev/null 2>&1 && out="$(netstat -an 2>/dev/null)"; then
    awk '$NF == "LISTEN" { found = 1 } END { exit !found }' <<<"$out" && usable=1
    awk -v port="${e2e_port}" '$NF == "LISTEN" && $4 ~ ("[:.]" port "$") { found = 1 } END { exit !found }' <<<"$out" && busy=1
  fi
  [ -n "$(listener_owners)" ] && busy=1
  if [ "$busy" = 1 ]; then echo BUSY
  elif [ "$usable" = 1 ]; then echo FREE
  else echo UNKNOWN
  fi
}

# Preflight: build only on FREE. UNKNOWN is retried a few times (a table can
# answer empty for a moment), then fails closed. Readiness below keeps its own
# rule: the preview must appear in a table and own every listener.
state=UNKNOWN
for _ in $(seq 1 "${E2E_PORT_STATE_TRIES:-5}"); do
  state="$(port_state)"
  [ "$state" = UNKNOWN ] || break
  sleep 0.2
done
[ "$state" = UNKNOWN ] && no_socket_table
if [ "$state" = BUSY ]; then
  owners="$(listener_owners)" || owners=""
  taken="$(listening_addresses)" || taken=""
  taken="$(printf '%s\n%s\n' "$taken" "$(awk '{ print $1 }' <<<"$owners")" | sed '/^$/d' | sort -u)"
  holder=""
  holder_pid="$(awk 'NF > 1 { print $2; exit }' <<<"$owners")"
  [ -n "${holder_pid:-}" ] && holder="$(readlink "/proc/${holder_pid}/cwd" 2>/dev/null || true)"
  echo "ERROR: port ${e2e_port} is already in use (${taken//$'\n'/, })${holder:+ by a process in ${holder}}." >&2
  echo "" >&2
  echo "The real-UI suite cannot use a different port: the app binary's devUrl" >&2
  echo "is compiled in as http://localhost:${e2e_port}. Running anyway would test" >&2
  echo "whatever build currently holds that port, not this worktree's." >&2
  echo "" >&2
  echo "Stop that server (often a 'pnpm dev' in another worktree) and retry." >&2
  exit 1
fi

(cd "$desktop_dir" && VITE_E2E=1 pnpm build)

# --strictPort: never silently drift to another port. Belt-and-braces with the
# preflight above, which cannot close the race between check and bind.
# `set -m` puts the preview in its own process group, so cleanup can stop
# pnpm and the node server it starts, not only the pnpm wrapper.
set -m
(cd "$desktop_dir" && exec pnpm exec vite preview --port "$e2e_port" --strictPort --host 127.0.0.1) &
preview_pid=$!
set +m
# shellcheck disable=SC2329 # invoked by the EXIT trap
cleanup() { kill -TERM -- "-$preview_pid" 2>/dev/null || kill -TERM "$preview_pid" 2>/dev/null || true; }
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

ready=0
for _ in $(seq 1 "${E2E_PREVIEW_WAIT_TENTHS:-300}"); do
  if ! kill -0 "$preview_pid" 2>/dev/null; then
    wait "$preview_pid" 2>/dev/null || true
    echo "ERROR: vite preview exited before serving on :${e2e_port}; not running the suite." >&2
    exit 1
  fi
  rc=0; preview_ready || rc=$?
  [ "$rc" = 2 ] && no_socket_table
  if [ "$rc" = 0 ]; then ready=1; break; fi
  sleep 0.1
done
if [ "$ready" != 1 ]; then
  echo "ERROR: vite preview did not own :${e2e_port} within the wait; not running the suite." >&2
  exit 1
fi

cd "$repo_root"
cargo build -p desktop_shell --features e2e
# Re-run the full ownership check, not only a liveness check: a foreign server
# can bind [::1]:5173 or a wildcard during the build without disturbing ours,
# and the app's `localhost:5173` may then reach it instead.
rc=0; preview_ready || rc=$?
[ "$rc" = 2 ] && no_socket_table
[ "$rc" = 0 ] || {
  echo "ERROR: vite preview no longer owns every :${e2e_port} listener after the build; not running the suite." >&2
  exit 1
}
nextest_status=0
PV_DB_URL="${PV_DB_URL:-sqlite://./e2e-test.db?mode=rwc}" \
  cargo nextest run -p e2e_tests --profile e2e --run-ignored all --no-tests=warn ||
  nextest_status=$?
# A suite that passed against a dead or displaced preview tested nothing real.
# A failing suite keeps its own status; an unreadable socket table counts as
# not proven.
preview_ready || {
  echo "ERROR: vite preview died or lost sole ownership of :${e2e_port} during the suite; its results are not trustworthy." >&2
  [ "$nextest_status" -ne 0 ] && exit "$nextest_status"
  exit 1
}
exit "$nextest_status"
