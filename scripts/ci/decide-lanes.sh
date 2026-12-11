#!/usr/bin/env bash
# Decide the CI lanes from the changed-file list: a JSON array of paths, as
# dorny/paths-filter `list-files: json` emits it. Every file is classified on
# its own; a file no pattern recognises forces rust+frontend (fail closed),
# whatever else changed. The patterns are the filters in ci.yml, copied
# verbatim and matched with the same glob rules: `**` crosses '/', `*` and `?`
# do not. Keep the two lists in step.
# Prints rust=, frontend=, frontend_full=, docs_only=, unknown= lines.
set -euo pipefail

# force_full_shared: both lanes, full frontend.
SHARED=('justfile' 'scripts/**' '.github/workflows/ci.yml')
# force_full_rust + rust. `.config/nextest.toml` is deliberately absent: like
# any unlisted path it runs both lanes, as before.
RUST=('**/Cargo.toml' 'Cargo.lock'
  'crates/**' 'apps/desktop/src-tauri/**' 'tests/**' '**/*.rs' 'assets/seed/**')
# force_full_frontend + frontend_full: frontend lane, every spec.
FRONTEND_FULL=('**/package.json' 'pnpm-lock.yaml'
  'apps/desktop/vitest.config.ts' 'apps/desktop/vite.config.ts' 'apps/desktop/vitest.setup.ts'
  'apps/desktop/tsconfig*.json' 'apps/desktop/src/styles/**' 'apps/desktop/messages/**' 'packages/**')
FRONTEND=('apps/desktop/src/**' 'apps/desktop-ui/**' 'apps/desktop/public/**' 'apps/desktop/index.html'
  'packages/**' '**/*.ts' '**/*.tsx' '**/*.css')
DOCS=('docs/**' 'e2e-agentic-test/**' 'specs/**' '**/*.md' '.apm/**' 'PRODUCT.md' 'CLAUDE.md' 'AGENTS.md')

# glob_re VAR GLOB: set VAR to an anchored ERE for GLOB (picomatch rules, as
# paths-filter uses: `**/` is zero or more directories, `**` anything, `*` and
# `?` stay inside one path segment, a leading dot needs no special pattern).
glob_re() {
  local _g=$2 _re='' _i _c
  for ((_i = 0; _i < ${#_g}; _i++)); do
    _c=${_g:_i:1}
    if [ "$_c" = '*' ] && [ "${_g:_i+1:1}" = '*' ]; then
      if [ "${_g:_i+2:1}" = / ]; then _re+='(.*/)?' _i=$((_i + 2)); else _re+='.*' _i=$((_i + 1)); fi
    elif [ "$_c" = '*' ]; then _re+='[^/]*'
    elif [ "$_c" = '?' ]; then _re+='[^/]'
    else
      case $_c in
      . | + | ^ | '$' | '(' | ')' | '{' | '}' | '|' | '\' | '[' | ']') _re+="\\$_c" ;;
      *) _re+=$_c ;;
      esac
    fi
  done
  printf -v "$1" '^%s$' "$_re"
}

# matches FILE GLOB...: true when FILE matches any GLOB.
matches() {
  local f=$1 g re
  shift
  for g in "$@"; do
    glob_re re "$g"
    [[ $f =~ $re ]] && return 0
  done
  return 1
}

# read_files JSON: fill the global `files` array, NUL-split so a path may hold
# spaces, commas, quotes or newlines.
read_files() {
  files=()
  [ -n "${1:-}" ] || return 0
  mapfile -d '' -t files < <(jq -j '.[] | . + "\u0000"' <<<"$1")
}

decide() {
  local rust=false frontend=false full=false docs=false unknown=false f known docs_only=false
  read_files "${1:-}"
  for f in "${files[@]}"; do
    known=false
    if matches "$f" "${SHARED[@]}"; then rust=true frontend=true full=true known=true; fi
    if matches "$f" "${RUST[@]}"; then rust=true known=true; fi
    if matches "$f" "${FRONTEND_FULL[@]}"; then frontend=true full=true known=true; fi
    if matches "$f" "${FRONTEND[@]}"; then frontend=true known=true; fi
    if matches "$f" "${DOCS[@]}"; then docs=true known=true; fi
    if [ "$known" = false ]; then
      printf "::notice::No path filter recognises '%s'; running both lanes rather than assuming it is inert.\n" "$f" >&2
      unknown=true rust=true frontend=true
    fi
  done
  if [ "$rust" = false ] && [ "$frontend" = false ] && [ "$docs" = true ]; then
    docs_only=true
  fi
  printf 'rust=%s\nfrontend=%s\nfrontend_full=%s\ndocs_only=%s\nunknown=%s\n' \
    "$rust" "$frontend" "$full" "$docs_only" "$unknown"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  decide "${1:-}"
fi
