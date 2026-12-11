#!/usr/bin/env bash
# Tests for decide-lanes.sh. Run: bash scripts/ci/test-decide-lanes.sh
# With --against-main, run the same cases through main's former inline
# decision (aggregate paths-filter booleans) instead; it fails, which is the
# bug this script fixes.
set -u
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=decide-lanes.sh
source "$here/decide-lanes.sh"
set +e
mode=${1:-}

any() { # any FILTER-ARRAY-NAME: true when some file in `files` matches
  local -n pats=$1
  local f
  for f in "${files[@]}"; do matches "$f" "${pats[@]}" && return 0; done
  return 1
}

# main's decision before this change, verbatim except that each
# steps.filter.outputs.X is computed from the same patterns.
old_decide() {
  read_files "$1"
  local all=false shared=false frust=false rust_f=false ffront=false front_f=false ff=false docs=false
  [ ${#files[@]} -gt 0 ] && all=true
  any SHARED && shared=true
  local -a force_rust=('**/Cargo.toml' 'Cargo.lock') force_front=('**/package.json' 'pnpm-lock.yaml')
  local -a rust_only=("${RUST[@]:2}") ff_only=("${FRONTEND_FULL[@]:2}")
  any force_rust && frust=true
  any rust_only && rust_f=true
  any force_front && ffront=true
  any FRONTEND && front_f=true
  any ff_only && ff=true
  any DOCS && docs=true
  local rust=false frontend=false frontend_full=false docs_only=false unknown=false
  if [ "$shared" = true ] || [ "$frust" = true ] || [ "$rust_f" = true ]; then rust=true; fi
  if [ "$shared" = true ] || [ "$ffront" = true ] || [ "$front_f" = true ] || [ "$ff" = true ]; then frontend=true; fi
  if [ "$all" = true ] && [ "$rust_f" != true ] && [ "$front_f" != true ] && [ "$ff" != true ] \
    && [ "$shared" != true ] && [ "$frust" != true ] && [ "$ffront" != true ] && [ "$docs" != true ]; then
    rust=true frontend=true unknown=true
  fi
  if [ "$shared" = true ] || [ "$ffront" = true ] || [ "$ff" = true ]; then frontend_full=true; fi
  if [ "$rust" = false ] && [ "$frontend" = false ] && [ "$docs" = true ]; then docs_only=true; fi
  printf 'rust=%s\nfrontend=%s\nfrontend_full=%s\ndocs_only=%s\nunknown=%s\n' \
    "$rust" "$frontend" "$frontend_full" "$docs_only" "$unknown"
}

fail=0
check() { # name json expected (space-separated k=v)
  local name=$1 json=$2 want=$3 got
  if [ "$mode" = --against-main ]; then
    got=$(old_decide "$json" | tr '\n' ' ')
  else
    got=$(decide "$json" 2>/dev/null | tr '\n' ' ')
  fi
  got=${got% }
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name: got [$got] want [$want]"; fail=1; fi
}
both_unknown='rust=true frontend=true frontend_full=false docs_only=false unknown=true'
check empty '[]' 'rust=false frontend=false frontend_full=false docs_only=false unknown=false'
check unknown-alone '["Dockerfile"]' "$both_unknown"
check unknown-plus-doc '["README.md","Dockerfile"]' "$both_unknown"
check doc-alone '["README.md"]' 'rust=false frontend=false frontend_full=false docs_only=true unknown=false'
check nested-doc '[".github/ISSUE_TEMPLATE/bug.md","docs/a/b.md"]' 'rust=false frontend=false frontend_full=false docs_only=true unknown=false'
check nextest-alone '[".config/nextest.toml"]' "$both_unknown"
check rust-plus-doc '["crates/a/src/lib.rs","README.md"]' 'rust=true frontend=false frontend_full=false docs_only=false unknown=false'
check nested-rust '["apps/desktop/src-tauri/src/a/b/c.rs","build.rs","crates/x/Cargo.toml"]' 'rust=true frontend=false frontend_full=false docs_only=false unknown=false'
check shared-script '["scripts/ci/x.sh"]' 'rust=true frontend=true frontend_full=true docs_only=false unknown=false'
# A path with a space and a comma, in JSON spread over several lines, beside
# a desktop TS edit: still one shared file, so the full frontend suite runs.
check shared-space-comma '[
  "apps/desktop/src/a.ts",
  "scripts/ci/check labels, v2.sh"
]' 'rust=true frontend=true frontend_full=true docs_only=false unknown=false'
check newline-in-path '["docs/a\nb.md"]' 'rust=false frontend=false frontend_full=false docs_only=true unknown=false'
check tsconfig-direct '["apps/desktop/tsconfig.app.json"]' 'rust=false frontend=true frontend_full=true docs_only=false unknown=false'
# `*` stays in one segment, as in the workflow glob: this is not a tsconfig.
check tsconfig-nested '["apps/desktop/tsconfig-tools/schema.json"]' "$both_unknown"
check other-workflow '[".github/workflows/e2e.yml"]' "$both_unknown"
exit $fail
