#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Scripted cases for scripts/install-tauri-linux-deps.sh: a first attempt that
# runs out of its budget (timeout exit 124) is retried once on
# archive.ubuntu.com, and a failure on both attempts fails the script. apt-get,
# dpkg and sudo are stubs on PATH and the apt directory is a fixture, so the
# test touches no real apt state. Offline. Needs bash and GNU timeout and sed.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
SCRIPT=scripts/install-tauri-linux-deps.sh
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
fail=0

mkdir "$tmp/bin"
# sudo runs the command unprivileged: apt-get and dpkg resolve to the stubs
# below, sed edits the fixture. It refuses any other command, so a command the
# test does not know about can never reach the host.
cat >"$tmp/bin/sudo" <<'STUB'
#!/usr/bin/env bash
case "$1" in
  apt-get | dpkg | sed) exec "$@" ;;
  *) echo "stub sudo: refusing $*" >&2; exit 99 ;;
esac
STUB
# The stub apt-get records each subcommand. APT_SCENARIO decides what happens:
# `stall` makes the first `update` sleep past any budget the test sets, as a
# throttled mirror does; `stall-then-fail` then fails every later `update`;
# `install-fails-once` and `install-fails-always` make `install` exit 100 once
# or every time after a successful `update`. Anything else succeeds.
cat >"$tmp/bin/apt-get" <<'STUB'
#!/usr/bin/env bash
for arg in "$@"; do
  case "$arg" in update | install) sub=$arg ;; esac
done
echo "$sub" >>"$STUB_CALLS"
if [ "$sub" = update ] && [ "$(grep -c '^update$' "$STUB_CALLS")" = 1 ]; then
  case "$APT_SCENARIO" in stall*) exec sleep 30 ;; esac
fi
if [ "$sub" = update ] && [ "$APT_SCENARIO" = stall-then-fail ]; then
  echo "E: Failed to fetch" >&2
  exit 100
fi
if [ "$sub" = install ]; then
  case "$APT_SCENARIO" in
    install-fails-always) echo "E: Unable to fetch some archives" >&2; exit 100 ;;
    install-fails-once)
      if [ "$(grep -c '^install$' "$STUB_CALLS")" = 1 ]; then
        echo "E: Unable to fetch some archives" >&2
        exit 100
      fi ;;
  esac
fi
echo "Get:1 http://azure.archive.ubuntu.com/ubuntu noble InRelease"
STUB
cat >"$tmp/bin/dpkg" <<'STUB'
#!/usr/bin/env bash
echo "dpkg $*" >>"$STUB_CALLS"
STUB
chmod +x "$tmp/bin/"*
# BSD sed has no `sed -i EXPR FILE`; use GNU sed from Homebrew on a Mac.
if ! sed --version >/dev/null 2>&1 && command -v gsed >/dev/null; then
  ln -s "$(command -v gsed)" "$tmp/bin/sed"
fi

# Prove, through the same timeout and bash -c wrapper the script uses, that the
# stubs and not the host's sudo, apt-get or dpkg resolve. Nothing below runs
# until this holds.
resolved=$(PATH="$tmp/bin:$PATH" timeout 10 bash -c 'command -v sudo apt-get dpkg')
if [ "$(grep -vc "^$tmp/bin/" <<<"$resolved")" != 0 ] || [ "$(wc -l <<<"$resolved")" -ne 3 ]; then
  echo "FAIL: sudo, apt-get and dpkg do not all resolve to the stubs: $resolved" >&2
  exit 1
fi

# run NAME SCENARIO -- script args...: runs the script against a fresh apt
# fixture; leaves rc, $out (stdout and stderr) and $calls for the checks.
run() {
  local name=$1 scenario=$2
  shift 3
  apt="$tmp/apt-$name"
  rm -rf "$apt"
  mkdir -p "$apt/sources.list.d"
  echo 'URIs: http://azure.archive.ubuntu.com/ubuntu/' >"$apt/sources.list.d/ubuntu.sources"
  echo 'http://azure.archive.ubuntu.com/ubuntu/' >"$apt/apt-mirrors.txt"
  calls="$tmp/calls-$name"
  : >"$calls"
  rc=0
  out=$(PATH="$tmp/bin:$PATH" STUB_CALLS="$calls" APT_SCENARIO="$scenario" \
    bash "$SCRIPT" --apt-dir "$apt" "$@" 2>&1) || rc=$?
}

check() {
  local name=$1 ok=$2
  if [ "$ok" = true ]; then echo "ok   $name"; else echo "FAIL: $name"; fail=1; fi
}
has() { grep -qF -- "$1" <<<"$out"; }

# --- attempt 1 runs out of its budget, the retry on archive.ubuntu.com works ---
run stall-retry stall-then-ok -- --first-attempt-budget 1s libfoo
check "budget exit 124 then retry: exits 0" "$([ "$rc" = 0 ] && echo true || echo false)"
check "budget exit 124 then retry: names exit 124 and the retry" \
  "$(has 'failed on azure.archive.ubuntu.com (exit 124); retrying once on archive.ubuntu.com' && echo true || echo false)"
check "budget exit 124 then retry: apt update ran twice, install once" \
  "$([ "$(grep -c '^update$' "$calls")" = 2 ] && [ "$(grep -c '^install$' "$calls")" = 1 ] && echo true || echo false)"
check "budget exit 124 then retry: dpkg was reconfigured once before the retry" \
  "$([ "$(grep -c '^dpkg --configure -a$' "$calls")" = 1 ] && echo true || echo false)"
check "budget exit 124 then retry: sources moved off azure" \
  "$(! grep -rq azure.archive.ubuntu.com "$apt" && grep -q ' *archive.ubuntu.com\|//archive.ubuntu.com' "$apt/apt-mirrors.txt" && echo true || echo false)"

# --- fail closed: both attempts fail ---
run both-fail stall-then-fail -- --first-attempt-budget 1s libfoo
check "both attempts fail: exits non-zero" "$([ "$rc" != 0 ] && echo true || echo false)"
check "both attempts fail: says so" "$(has 'failed after both mirrors' && echo true || echo false)"

# --- a failed install: dpkg is reconfigured between the attempts, in order ---
run install-retry install-fails-once -- libfoo
check "failed install then retry: exits 0" "$([ "$rc" = 0 ] && echo true || echo false)"
check "failed install then retry: update, install, dpkg --configure -a, update, install" \
  "$([ "$(paste -sd, "$calls")" = 'update,install,dpkg --configure -a,update,install' ] && echo true || echo false)"
run install-both-fail install-fails-always -- libfoo
check "failed install on both attempts: exits non-zero" "$([ "$rc" != 0 ] && echo true || echo false)"
check "failed install on both attempts: says so, after exactly two installs" \
  "$(has 'failed after both mirrors' && [ "$(grep -c '^install$' "$calls")" = 2 ] && echo true || echo false)"

# --- a healthy first attempt makes one attempt, with the production budget ---
run healthy ok -- libfoo
check "healthy: exits 0" "$([ "$rc" = 0 ] && echo true || echo false)"
check "healthy: single attempt, no retry" \
  "$([ "$(grep -c '^update$' "$calls")" = 1 ] && ! has retrying && echo true || echo false)"
check "default attempt-1 budget is 90 s" "$(has 'attempt 1/2, initial mirror azure.archive.ubuntu.com, budget 90s' && echo true || echo false)"

# --- usage ---
# Through the fixture, so a regressed guard reaches the stubs, never real apt.
run usage ok --
check "no packages: usage error (exit 2)" "$([ "$rc" = 2 ] && echo true || echo false)"
check "no packages: no apt-get or dpkg call was made" "$([ ! -s "$calls" ] && echo true || echo false)"

exit "$fail"
