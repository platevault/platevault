#!/usr/bin/env bash
# Tests for decide-lanes.sh. Run: bash scripts/ci/test-decide-lanes.sh
# With --against-main, run the lane cases through main's former inline
# decision, which has no `unclassified` filter; the masking cases fail there,
# which is the bug this change fixes.
set -u
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=decide-lanes.sh
source "$here/decide-lanes.sh"
set +e
mode=${1:-}
inputs=(ALL FORCE_FULL_SHARED FORCE_FULL_RUST FORCE_FULL_FRONTEND FRONTEND_FULL RUST FRONTEND SCRIPTS DOCS UNCLASSIFIED)

# main's decision before this change, verbatim except for reading env vars.
old_decide() {
  local rust=false frontend=false frontend_full=false docs_only=false
  if is FORCE_FULL_SHARED || is FORCE_FULL_RUST || is RUST; then rust=true; fi
  if is FORCE_FULL_SHARED || is FORCE_FULL_FRONTEND || is FRONTEND || is FRONTEND_FULL; then frontend=true; fi
  if is ALL && ! is RUST && ! is FRONTEND && ! is FRONTEND_FULL && ! is FORCE_FULL_SHARED \
    && ! is FORCE_FULL_RUST && ! is FORCE_FULL_FRONTEND && ! is SCRIPTS && ! is DOCS; then
    rust=true frontend=true
  fi
  if is FORCE_FULL_SHARED || is FORCE_FULL_FRONTEND || is FRONTEND_FULL; then frontend_full=true; fi
  if [ "$rust" = false ] && [ "$frontend" = false ] && is DOCS; then docs_only=true; fi
  printf 'rust=%s\nfrontend=%s\nfrontend_full=%s\ndocs_only=%s\n' \
    "$rust" "$frontend" "$frontend_full" "$docs_only"
}

fail=0
check() { # name "TRUE_INPUT..." expected
  local name=$1 set_true=$2 want=$3 got v
  for v in "${inputs[@]}"; do unset "$v"; done
  for v in $set_true; do export "$v=true"; done
  if [ "$mode" = --against-main ]; then
    got=$(old_decide | tr '\n' ' ')
  else
    got=$(decide 2>/dev/null | tr '\n' ' ')
  fi
  got=${got% }
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name: got [$got] want [$want]"; fail=1; fi
}
both='rust=true frontend=true frontend_full=false docs_only=false'
none='rust=false frontend=false frontend_full=false docs_only=false'
docs_only='rust=false frontend=false frontend_full=false docs_only=true'
check empty '' "$none"
check unknown-alone 'ALL UNCLASSIFIED' "$both"
# The bug: README.md beside Dockerfile sets docs, which hid the unknown file.
check unknown-plus-doc 'ALL DOCS UNCLASSIFIED' "$both"
check doc-alone 'ALL DOCS' "$docs_only"
# .config/nextest.toml matches no filter, so it is unclassified: both lanes,
# also beside a Rust edit.
check nextest-plus-rust 'ALL RUST UNCLASSIFIED' "$both"
check rust-plus-doc 'ALL RUST DOCS' 'rust=true frontend=false frontend_full=false docs_only=false'
check cargo-lock 'ALL FORCE_FULL_RUST' 'rust=true frontend=false frontend_full=false docs_only=false'
check shared-script 'ALL FORCE_FULL_SHARED SCRIPTS' 'rust=true frontend=true frontend_full=true docs_only=false'
check i18n-only 'ALL FRONTEND_FULL' 'rust=false frontend=true frontend_full=true docs_only=false'
check frontend 'ALL FRONTEND' 'rust=false frontend=true frontend_full=false docs_only=false'
# main's own catch-all, kept: changes but no filter answered at all.
check all-but-nothing 'ALL' "$both"

# The `unclassified` '!' list in ci.yml must equal the union of the patterns of
# every other filter in that step (except `all`), or a newly listed path would
# count as unknown, or an unlisted one as known.
filter_patterns() { # print "<filter> <pattern>" for the filter step's filters
  awk '
    /^ *id: filter *$/ { step = 1; next }
    step && /^ *filters: \|/ { match($0, /^ */); ind = RLENGTH; inblock = 1; next }
    inblock {
      if ($0 ~ /^ *$/) next
      match($0, /^ */)
      if (RLENGTH <= ind) exit
      if ($0 ~ /^ *#/) next
      if ($0 ~ /^ *[a-z_]+: *$/) { key = $1; sub(/:$/, "", key); next }
      if ($0 ~ /^ *- '\''.*'\'' *$/) {
        p = $0; sub(/^ *- '\''/, "", p); sub(/'\'' *$/, "", p)
        print key, p
      }
    }' "$1"
}
if [ "$mode" != --against-main ]; then
  ci="$here/../../.github/workflows/ci.yml"
  listed=$(filter_patterns "$ci")
  known=$(awk '$1 != "all" && $1 != "unclassified" { print $2 }' <<<"$listed" | sort -u)
  excluded=$(awk '$1 == "unclassified" && $2 ~ /^!/ { print substr($2, 2) }' <<<"$listed" | sort -u)
  head_pat=$(awk '$1 == "unclassified" && $2 !~ /^!/ { print $2 }' <<<"$listed")
  if [ -n "$known" ] && [ "$known" = "$excluded" ] && [ "$head_pat" = '**' ]; then
    echo "ok   unclassified-list-matches-filters"
  else
    echo "FAIL unclassified-list-matches-filters: diff (known < > excluded):"
    diff <(echo "$known") <(echo "$excluded")
    echo "include patterns: [$head_pat] (want [**])"
    fail=1
  fi
fi
exit $fail
