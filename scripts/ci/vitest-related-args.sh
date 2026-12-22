#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Print the arguments for `vitest related --run` in one package, one path per
# line, relative to that package: the changed source modules the package's specs
# can import, plus every spec in the package that reads files from disk. `vitest
# related` follows the import graph only, so a spec that reads a source file
# with fs (apply-sheet.no-tool-notes.test.ts reads apply-sheet.tsx) or a file
# outside the package (first-frame.test.ts reads src-tauri's first_frame.js) is
# never selected through it. Passing such specs as arguments selects them: a
# spec is related to itself. The fs match is textual (fs imports, readFileSync,
# readFile(, readdirSync, ?raw, import.meta.glob) and errs towards selecting more.
#
# Usage: CHANGED_FILES=<csv> vitest-related-args.sh apps/desktop|apps/desktop-ui
#   CHANGED_FILES  needs.changes.outputs.all_files: paths-filter CSV, quoted where
#                  a name holds a comma or a quote. Decoded as CSV, so the last
#                  record and a quoted comma are kept.
#   ROOT           repository root (default: the current directory).
# A deleted file is dropped (it has no dependents, and `vitest related` errors on
# a missing path). Exit 1 when nothing is selected: the caller then runs the
# whole suite rather than nothing.
set -euo pipefail

pkg="${1:?package directory required (apps/desktop or apps/desktop-ui)}"
root="${ROOT:-.}"
case "$pkg" in
  apps/desktop) sources='apps/desktop/src/' ;;
  # desktop-ui imports the desktop bindings and modules.
  apps/desktop-ui) sources='apps/desktop-ui/src/ apps/desktop/src/' ;;
  *) echo "vitest-related-args: unknown package '$pkg'" >&2; exit 2 ;;
esac

# The path from $pkg to the repository root: both packages sit two levels down.
up='../..'

changed() {
  printf '%s' "${CHANGED_FILES:-}" | python3 -c '
import csv, sys
for row in csv.reader([sys.stdin.read()]):
    for name in row:
        if name:
            print(name)
'
}

selected=$(
  {
    while IFS= read -r f; do
      case "$f" in *.ts | *.tsx) ;; *) continue ;; esac
      for prefix in $sources; do
        case "$f" in
          "$prefix"*)
            if [ -f "$root/$f" ]; then
              if [ "${f#"$pkg"/}" != "$f" ]; then printf '%s\n' "${f#"$pkg"/}"; else printf '%s\n' "$up/$f"; fi
            fi
            ;;
        esac
      done
    done < <(changed)
    for dir in src scripts; do
      [ -d "$root/$pkg/$dir" ] || continue
      (cd "$root/$pkg" && grep -rlE "node:fs|from ['\"]fs['\"]|require\\(['\"]fs['\"]\\)|readFileSync|readFile\\(|readdirSync|\\?raw['\"]|import\\.meta\\.glob" "$dir" \
        --include='*.test.ts' --include='*.test.tsx' --include='*.spec.ts' --include='*.spec.tsx' || true)
    done
  } | sort -u
)

if [ -z "$selected" ]; then
  echo "vitest-related-args: nothing selected in $pkg" >&2
  exit 1
fi
printf '%s\n' "$selected"
