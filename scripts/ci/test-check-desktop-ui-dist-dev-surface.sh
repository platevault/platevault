#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Mutation cases for scripts/check-desktop-ui-dist-dev-surface.sh on a fake dist.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
SCRIPT="$PWD/scripts/check-desktop-ui-dist-dev-surface.sh"
work=$(mktemp -d "${TMPDIR:-/tmp}/dev-surface-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
fail=0

fresh() {
  rm -rf "$work/dist"
  mkdir -p "$work/dist/assets"
  # The contract key a clean build keeps must not trip the gate.
  echo 'var c={"/":{},"/design-system":{review:1}};' > "$work/dist/assets/main-abc.js"
}

expect() { # <name> <want: 0|1>
  local rc=0
  "$SCRIPT" "$work/dist" >/dev/null 2>&1 || rc=$?
  if [ "$rc" -ne "$2" ]; then echo "FAIL: $1 (exit $rc, want $2)"; fail=1; else echo "ok: $1"; fi
}

fresh; expect "clean build passes" 0
fresh; echo 'x={path:"/design-system",component:y}' >> "$work/dist/assets/main-abc.js"; expect "registered /design-system route fails" 1
fresh; echo 'x="/dev/contracts"' >> "$work/dist/assets/main-abc.js"; expect "/dev/contracts string fails" 1
fresh; echo 'x="/dev/settings"' >> "$work/dist/assets/main-abc.js"; expect "/dev/settings string fails" 1
fresh; echo 'x="Light sessions (design-system sample)"' >> "$work/dist/assets/main-abc.js"; expect "specimen copy fails" 1
fresh; echo 'x=1' > "$work/dist/assets/design-system-page-1.js"; expect "design-system chunk fails" 1
rm -rf "$work/dist"; expect "missing dist fails" 1

exit "$fail"
