#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Cases for scripts/ci/vitest-related-args.sh over a fixture tree. Offline; needs
# bash and python3.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="$here/vitest-related-args.sh"
fixture=$(mktemp -d)
trap 'rm -rf "$fixture"' EXIT
mkdir -p "$fixture/apps/desktop/src/lib" "$fixture/apps/desktop-ui/src/a" "$fixture/apps/desktop-ui/src/b" "$fixture/apps/desktop-ui/scripts"
: >"$fixture/apps/desktop/src/lib/one.ts"
: >"$fixture/apps/desktop/src/lib/two.tsx"
: >"$fixture/apps/desktop/src/lib/a,b.ts"
printf "import { it } from 'vitest'\n" >"$fixture/apps/desktop/src/lib/plain.test.ts"
: >"$fixture/apps/desktop-ui/src/a/mod.ts"
printf "import { readFileSync } from 'node:fs'\n" >"$fixture/apps/desktop-ui/src/b/reads.test.ts"
printf "const s = await import('./x.tsx?raw')\n" >"$fixture/apps/desktop-ui/scripts/raw.test.ts"

fail=0
check() { # name want-exit want-output package csv
  local name=$1 want_rc=$2 want=$3 rc=0 got
  got=$(ROOT="$fixture" CHANGED_FILES="$5" bash "$script" "$4" 2>/dev/null | tr '\n' ' ') || rc=$?
  got=${got% }
  if [ "$rc" = "$want_rc" ] && [ "$got" = "$want" ]; then
    echo "ok   $name"
  else
    echo "FAIL $name: exit $rc, got [$got], want exit $want_rc [$want]"
    fail=1
  fi
}

# The last CSV record carries no line break and must still count.
check "one changed module" 0 "src/lib/one.ts" apps/desktop "apps/desktop/src/lib/one.ts"
check "two changed modules" 0 "src/lib/one.ts src/lib/two.tsx" apps/desktop "apps/desktop/src/lib/two.tsx,apps/desktop/src/lib/one.ts"
check "a quoted comma in a name" 0 "src/lib/a,b.ts src/lib/one.ts" apps/desktop '"apps/desktop/src/lib/a,b.ts",apps/desktop/src/lib/one.ts'
check "a deleted module is dropped" 0 "src/lib/one.ts" apps/desktop "apps/desktop/src/lib/gone.ts,apps/desktop/src/lib/one.ts"
check "non-TS and other-package files are ignored" 0 "src/lib/one.ts" apps/desktop "README.md,crates/x/src/lib.rs,apps/desktop-ui/src/a/mod.ts,apps/desktop/src/lib/one.ts"
check "nothing selected fails" 1 "" apps/desktop "docs/a.md"
check "nothing changed fails" 1 "" apps/desktop ""
# desktop-ui: its own modules, the desktop modules it imports, and the specs that
# read files from disk, whatever changed.
check "desktop-ui: a desktop module and the fs specs" 0 "../../apps/desktop/src/lib/one.ts scripts/raw.test.ts src/b/reads.test.ts" apps/desktop-ui "apps/desktop/src/lib/one.ts"
check "desktop-ui: its own module and the fs specs" 0 "scripts/raw.test.ts src/a/mod.ts src/b/reads.test.ts" apps/desktop-ui "apps/desktop-ui/src/a/mod.ts"
check "desktop-ui: a Rust-only change still runs the fs specs" 0 "scripts/raw.test.ts src/b/reads.test.ts" apps/desktop-ui "apps/desktop/src-tauri/src/commands/first_frame.js"
check "an unknown package is refused" 2 "" apps/other "apps/other/src/x.ts"
exit "$fail"
