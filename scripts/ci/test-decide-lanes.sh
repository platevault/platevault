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
inputs=(ALL FORCE_FULL_SHARED FORCE_FULL_RUST FORCE_FULL_FRONTEND FRONTEND_FULL RUST FRONTEND SCRIPTS DOCS UNCLASSIFIED DRIFT_INPUTS)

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
  printf 'rust=%s\nfrontend=%s\nfrontend_full=%s\nfull_suite=false\ndocs_only=%s\ndrift_cargo=%s\n' \
    "$rust" "$frontend" "$frontend_full" "$docs_only" "$rust"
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
both='rust=true frontend=true frontend_full=true full_suite=true docs_only=false drift_cargo=true'
none='rust=false frontend=false frontend_full=false full_suite=false docs_only=false drift_cargo=false'
docs_only='rust=false frontend=false frontend_full=false full_suite=false docs_only=true drift_cargo=false'
check empty '' "$none"
check unknown-alone 'ALL UNCLASSIFIED' "$both"
# The bug: README.md beside Dockerfile sets docs, which hid the unknown file.
check unknown-plus-doc 'ALL DOCS UNCLASSIFIED' "$both"
check doc-alone 'ALL DOCS' "$docs_only"
# .config/nextest.toml matches no filter, so it is unclassified: both lanes,
# also beside a Rust edit.
check nextest-plus-rust 'ALL RUST UNCLASSIFIED' "$both"
# An unknown path sets full_suite, so both consumers run everything: the Rust
# shards with --workspace (not the changed crates) and vitest without `related`
# (not the changed desktop modules), beside any other change.
check unknown-plus-desktop-module 'ALL FRONTEND UNCLASSIFIED' "$both"
check unknown-plus-crate-and-module 'ALL RUST FRONTEND UNCLASSIFIED' "$both"
check unknown-plus-i18n 'ALL FRONTEND_FULL UNCLASSIFIED' "$both"
# A Rust change confined to test files: the Rust lane runs, the cargo half of the
# drift check does not. Any generator input (DRIFT_INPUTS) turns it on.
check rust-tests-only 'ALL RUST' 'rust=true frontend=false frontend_full=false full_suite=false docs_only=false drift_cargo=false'
check rust-plus-doc 'ALL RUST DOCS' 'rust=true frontend=false frontend_full=false full_suite=false docs_only=false drift_cargo=false'
check rust-generator-input 'ALL RUST DRIFT_INPUTS' 'rust=true frontend=false frontend_full=false full_suite=false docs_only=false drift_cargo=true'
check cargo-lock 'ALL FORCE_FULL_RUST' 'rust=true frontend=false frontend_full=false full_suite=false docs_only=false drift_cargo=true'
check shared-script 'ALL FORCE_FULL_SHARED SCRIPTS' 'rust=true frontend=true frontend_full=true full_suite=false docs_only=false drift_cargo=true'
check i18n-only 'ALL FRONTEND_FULL' 'rust=false frontend=true frontend_full=true full_suite=false docs_only=false drift_cargo=false'
check frontend 'ALL FRONTEND' 'rust=false frontend=true frontend_full=false full_suite=false docs_only=false drift_cargo=false'
# main's own catch-all, kept: changes but no filter answered at all.
check all-but-nothing 'ALL' "$both"

# Input validation: every raw filter boolean must be exactly true or false.
# Explicit false stays valid (a docs-only change sets most of them false).
vcheck() { # name want(pass|fail) "VAR=value ..." (VAR=unset removes it)
  local name=$1 want=$2 pair v rc=0
  (
    for v in "${inputs[@]}"; do export "$v=false"; done
    for pair in $3; do
      if [ "${pair#*=}" = unset ]; then unset "${pair%%=*}"; else export "${pair%%=*}=${pair#*=}"; fi
    done
    validate_inputs 2>/dev/null
  ) || rc=1
  if { [ "$want" = pass ] && [ $rc = 0 ]; } || { [ "$want" = fail ] && [ $rc = 1 ]; }; then
    echo "ok   $name"
  else
    echo "FAIL $name: want $want"; fail=1
  fi
}
if [ "$mode" != --against-main ]; then
  vcheck validate-all-false-passes pass ""
  vcheck validate-docs-only-passes pass "ALL=true DOCS=true"
  for v in "${inputs[@]}"; do
    vcheck "validate-$v-empty-fails" fail "$v="
    vcheck "validate-$v-missing-fails" fail "$v=unset"
    vcheck "validate-$v-garbage-fails" fail "$v=yes"
  done
fi

# The `unclassified` '!' list in ci.yml must equal the union of the patterns of
# every other filter in that step (except `all`), or a newly listed path would
# count as unknown, or an unlisted one as known. The parser reads only
# single-quoted list entries, so any other line in the block (a double-quoted
# or bare entry, a flow list) fails the check instead of being skipped.
filter_patterns() { # print "<filter>\t<pattern>", or "!BAD\t<line>" for unread syntax
  awk '
    /^ *id: filter *$/ { step = 1; next }
    step && /^ *filters: \|/ { match($0, /^ */); ind = RLENGTH; inblock = 1; next }
    inblock {
      if ($0 ~ /^ *$/) next
      match($0, /^ */)
      if (RLENGTH <= ind) exit
      if ($0 ~ /^ *#/) next
      if ($0 ~ /^ *[a-z_]+: *$/) { key = $1; sub(/:$/, "", key); next }
      if ($0 ~ /^ *- '\''[^'\'']*'\'' *$/) {
        p = $0; sub(/^ *- '\''/, "", p); sub(/'\'' *$/, "", p)
        # A tab or edge space inside the quotes is kept by YAML but would be
        # lost or misread here, so it fails instead of being compared.
        if (p ~ /\t/ || p ~ /^ / || p ~ / $/) { print "!BAD\t" $0; next }
        print key "\t" p; next
      }
      print "!BAD\t" $0
    }' "$1"
}
drift_check() { # ci.yml path; prints the reason and returns 1 on drift
  local listed known excluded head_pat bad
  listed=$(filter_patterns "$1")
  bad=$(awk -F'\t' '$1 == "!BAD" { print $2 }' <<<"$listed")
  if [ -n "$bad" ]; then
    echo "filter lines that are not single-quoted list entries:"; echo "$bad"
    return 1
  fi
  # `drift_inputs` only narrows the `rust` patterns, so it adds nothing to the known set.
  known=$(awk -F'\t' '$1 != "all" && $1 != "unclassified" && $1 != "drift_inputs" { print $2 }' <<<"$listed" | sort -u)
  excluded=$(awk -F'\t' '$1 == "unclassified" && $2 ~ /^!/ { print substr($2, 2) }' <<<"$listed" | sort -u)
  head_pat=$(awk -F'\t' '$1 == "unclassified" && $2 !~ /^!/ { print $2 }' <<<"$listed")
  if [ -n "$known" ] && [ "$known" = "$excluded" ] && [ "$head_pat" = '**' ]; then
    return 0
  fi
  echo "diff (known < > excluded):"
  diff <(echo "$known") <(echo "$excluded")
  echo "include patterns: [$head_pat] (want [**])"
  return 1
}
check_drift() { # name ci.yml-path want(pass|fail)
  local out rc=0
  out=$(drift_check "$2") || rc=1
  if { [ "$3" = pass ] && [ $rc = 0 ]; } || { [ "$3" = fail ] && [ $rc = 1 ]; }; then
    echo "ok   $1"
  else
    echo "FAIL $1: want $3"; echo "$out"; fail=1
  fi
}
if [ "$mode" != --against-main ]; then
  ci="$here/../../.github/workflows/ci.yml"
  check_drift unclassified-list-matches-filters "$ci" pass
  scratch=$(mktemp -d)
  trap 'rm -rf "$scratch"' EXIT
  # A double-quoted entry with no matching exclusion: the action reads it, so
  # the check must not skip it.
  sed "s|^\(            docs:\)$|\1\n              - \"Dockerfile\"|" "$ci" >"$scratch/dq.yml"
  grep -q '"Dockerfile"' "$scratch/dq.yml" || { echo "FAIL drift-double-quoted: fixture not built"; fail=1; }
  check_drift drift-double-quoted-entry-fails "$scratch/dq.yml" fail
  # A known pattern with its exclusion removed.
  sed "/^              - '!Cargo.lock'$/d" "$ci" >"$scratch/missing.yml"
  cmp -s "$ci" "$scratch/missing.yml" && { echo "FAIL drift-missing: fixture not built"; fail=1; }
  check_drift drift-missing-exclusion-fails "$scratch/missing.yml" fail
  # A trailing tab inside the quotes of a known pattern, its exclusion intact.
  awk '$0 == "              - '\''Taskfile.yml'\''" { sub(/Taskfile.yml/, "Taskfile.yml\t") } { print }' "$ci" >"$scratch/tab.yml"
  grep -q "'Taskfile.yml"$'\t'"'" "$scratch/tab.yml" || { echo "FAIL drift-tab: fixture not built"; fail=1; }
  check_drift drift-trailing-tab-fails "$scratch/tab.yml" fail
fi
exit $fail
