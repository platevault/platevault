#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Print the arguments for `vitest related --run` in one package, one path per
# line, relative to that package: every changed file that still exists, plus
# every spec in the package that reads files from disk.
#
# Every changed file, not only the TS modules of the package: `vitest related`
# follows the Vite module graph, which also reaches a JSON fixture or a
# stylesheet anywhere in the repository (SessionsPage.worked-example-sort.test.tsx
# imports a fixture under crates/), and a path no spec imports adds nothing.
# The fs specs: the graph does not see a spec that reads a source file with fs
# (apply-sheet.no-tool-notes.test.ts reads apply-sheet.tsx) or a file outside
# the package (first-frame.test.ts reads src-tauri's first_frame.js), so they
# always run; a spec is related to itself. The fs match is textual (fs imports,
# readFileSync, readFile(, readdirSync, ?raw, import.meta.glob) and errs
# towards selecting more.
#
# Usage: CHANGED_FILES=<csv> vitest-related-args.sh apps/desktop|apps/desktop-ui
#   CHANGED_FILES  needs.changes.outputs.all_files, decoded by csv-paths.py.
#   ROOT           repository root (default: the current directory).
# A deleted file is dropped: `vitest related` errors on a missing path, and a
# spec that imported it fails frontend-typecheck. Exit 1, so the caller runs the
# whole suite, when CHANGED_FILES is empty or cannot be decoded, or nothing is
# selected.
set -euo pipefail

pkg="${1:?package directory required (apps/desktop or apps/desktop-ui)}"
root="${ROOT:-.}"
case "$pkg" in
  apps/desktop | apps/desktop-ui) ;;
  *) echo "vitest-related-args: unknown package '$pkg'" >&2; exit 2 ;;
esac

if [ -z "${CHANGED_FILES:-}" ]; then
  echo "vitest-related-args: CHANGED_FILES is empty" >&2
  exit 1
fi
if ! files=$(printf '%s' "$CHANGED_FILES" | python3 "$(dirname "${BASH_SOURCE[0]}")/csv-paths.py"); then
  exit 1
fi
if [ -z "$files" ]; then
  echo "vitest-related-args: CHANGED_FILES holds no path" >&2
  exit 1
fi

# Both packages sit two levels below the repository root.
selected=$(
  {
    while IFS= read -r f; do
      [ -f "$root/$f" ] || continue
      case "$f" in
        # A leading `-` would reach vitest as an option, so such a name gets `./`.
        "$pkg"/-*) printf './%s\n' "${f#"$pkg"/}" ;;
        "$pkg"/*) printf '%s\n' "${f#"$pkg"/}" ;;
        *) printf '../../%s\n' "$f" ;;
      esac
    done <<<"$files"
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
