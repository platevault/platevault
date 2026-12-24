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
printf "import fs from 'node:fs'\n" >"$fixture/apps/desktop/src/lib/scan.test.ts"
: >"$fixture/apps/desktop-ui/src/a/mod.ts"
printf "import { readFileSync } from 'node:fs'\n" >"$fixture/apps/desktop-ui/src/b/reads.test.ts"
printf "const s = await import('./x.tsx?raw')\n" >"$fixture/apps/desktop-ui/scripts/raw.test.ts"
mkdir -p "$fixture/crates/core/tests/fixtures"
: >"$fixture/crates/core/tests/fixtures/sessions.json"
: >"$fixture/apps/desktop-ui/--notes.md"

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

# apps/desktop's fs spec, src/lib/scan.test.ts, is selected on every run.
D=src/lib/scan.test.ts
# The last CSV record carries no line break and must still count.
check "one changed module" 0 "src/lib/one.ts $D" apps/desktop "apps/desktop/src/lib/one.ts"
check "two changed modules" 0 "src/lib/one.ts $D src/lib/two.tsx" apps/desktop "apps/desktop/src/lib/two.tsx,apps/desktop/src/lib/one.ts"
check "a quoted comma in a name" 0 "src/lib/a,b.ts src/lib/one.ts $D" apps/desktop '"apps/desktop/src/lib/a,b.ts",apps/desktop/src/lib/one.ts'
check "a deleted file is dropped" 0 "src/lib/one.ts $D" apps/desktop "apps/desktop/src/lib/gone.ts,apps/desktop/src/lib/one.ts"
# Every existing changed file is passed, other paths through the root: a spec can
# import a fixture anywhere (a JSON file under crates/).
check "every existing changed file, other paths via the root" 0 \
  "../../apps/desktop-ui/src/a/mod.ts ../../crates/core/tests/fixtures/sessions.json src/lib/one.ts $D" apps/desktop \
  "README.md,crates/core/tests/fixtures/sessions.json,apps/desktop-ui/src/a/mod.ts,apps/desktop/src/lib/one.ts"
check "only deleted files: the fs specs alone" 0 "$D" apps/desktop "apps/desktop/src/lib/gone.ts"
# No usable input fails, so the caller runs the whole suite, even though a
# package's fs specs alone would make a selection.
check "empty input fails" 1 "" apps/desktop ""
check "empty input fails in desktop-ui" 1 "" apps/desktop-ui ""
check "only separators fails" 1 "" apps/desktop ","
check "an unterminated quote fails" 1 "" apps/desktop '"apps/desktop/src/lib/one.ts'
check "desktop-ui: a desktop module and the fs specs" 0 "../../apps/desktop/src/lib/one.ts scripts/raw.test.ts src/b/reads.test.ts" apps/desktop-ui "apps/desktop/src/lib/one.ts"
check "desktop-ui: its own module and the fs specs" 0 "scripts/raw.test.ts src/a/mod.ts src/b/reads.test.ts" apps/desktop-ui "apps/desktop-ui/src/a/mod.ts"
check "desktop-ui: a Rust-only change still runs the fs specs" 0 "scripts/raw.test.ts src/b/reads.test.ts" apps/desktop-ui "apps/desktop/src-tauri/src/commands/first_frame.js"
# A name with a leading dash must not reach vitest as an option.
check "desktop-ui: a leading dash gets ./" 0 "./--notes.md scripts/raw.test.ts src/b/reads.test.ts" apps/desktop-ui "apps/desktop-ui/--notes.md"
check "an unknown package is refused" 2 "" apps/other "apps/other/src/x.ts"
exit "$fail"
