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
# below, sed edits the fixture.
printf '#!/usr/bin/env bash\nexec "$@"\n' >"$tmp/bin/sudo"
# The stub apt-get records each subcommand. APT_SCENARIO decides what the first
# `update` does: `stall` sleeps past any budget the test sets, as a throttled
# mirror does. Every later call succeeds, or exits 100 under `stall-then-fail`.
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

# --- a healthy first attempt makes one attempt, with the production budget ---
run healthy ok -- libfoo
check "healthy: exits 0" "$([ "$rc" = 0 ] && echo true || echo false)"
check "healthy: single attempt, no retry" \
  "$([ "$(grep -c '^update$' "$calls")" = 1 ] && ! has retrying && echo true || echo false)"
check "default attempt-1 budget is 90 s" "$(has 'attempt 1/2, initial mirror azure.archive.ubuntu.com, budget 90s' && echo true || echo false)"

# --- usage ---
rc=0
bash "$SCRIPT" >/dev/null 2>&1 || rc=$?
check "no packages: usage error (exit 2)" "$([ "$rc" = 2 ] && echo true || echo false)"

exit "$fail"
