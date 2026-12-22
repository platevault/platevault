#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Scripted cases for scripts/ci/rust-junit-count.py and
# scripts/ci/check-rust-selection.sh (the `rust-tests` count step and the
# `integration` gate in ci.yml). Offline. Needs bash and python3.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
tmp=$(mktemp -d)
trap 'find "$tmp" -delete' EXIT
fail=0

# expect NAME WANT_EXIT WANT_STDOUT(or "-") -- cmd...
expect() {
  local name="$1" want_rc="$2" want_out="$3" rc=0 out
  shift 4
  out=$("$@" 2>/dev/null) || rc=$?
  if [ "$rc" -ne "$want_rc" ] || { [ "$want_out" != "-" ] && [ "$out" != "$want_out" ]; }; then
    echo "FAIL: $name (exit $rc, stdout '$out'; wanted exit $want_rc, stdout '$want_out')"
    fail=1
  else
    echo "ok   $name"
  fi
}

junit() { printf '%s' "$2" >"$tmp/$1.xml"; echo "$tmp/$1.xml"; }
COUNT=scripts/ci/rust-junit-count.py

# --- the count of one report ---
f=$(junit one '<?xml version="1.0"?><testsuites name="nextest-run" tests="5" failures="0"></testsuites>')
expect "count: single-line root" 0 5 -- python3 "$COUNT" "$f"
f=$(junit multi $'<?xml version="1.0"?>\n<testsuites name="nextest-run"\n  tests="5"\n  failures="0">\n</testsuites>')
expect "count: tests= on its own line" 0 5 -- python3 "$COUNT" "$f"
f=$(junit zero '<testsuites name="nextest-run" tests="0"></testsuites>')
expect "count: a read zero is a zero" 0 0 -- python3 "$COUNT" "$f"
f=$(junit sq "<testsuites tests='7'/>")
expect "count: single-quoted attribute" 0 7 -- python3 "$COUNT" "$f"
f=$(junit noattr '<testsuites name="nextest-run"></testsuites>')
expect "count: no tests attribute is absent evidence" 1 "" -- python3 "$COUNT" "$f"
f=$(junit nonnum '<testsuites tests="five"></testsuites>')
expect "count: non-numeric count" 1 "" -- python3 "$COUNT" "$f"
f=$(junit neg '<testsuites tests="-3"></testsuites>')
expect "count: negative count" 1 "" -- python3 "$COUNT" "$f"
f=$(junit empty '<testsuites tests=""></testsuites>')
expect "count: empty count" 1 "" -- python3 "$COUNT" "$f"
f=$(junit broken '<testsuites tests="5"')
expect "count: malformed XML" 1 "" -- python3 "$COUNT" "$f"
f=$(junit wrongroot '<testsuite tests="5"></testsuite>')
expect "count: wrong root element" 1 "" -- python3 "$COUNT" "$f"
f=$(junit blank '')
expect "count: empty file" 1 "" -- python3 "$COUNT" "$f"
expect "count: missing file" 1 "" -- python3 "$COUNT" "$tmp/none.xml"

# --- the decision over the shards ---
# shards NAME SCOPE COUNT... : one rust-count file per COUNT argument ("-" writes a file with no count)
SCOPE_CRATES="-p e2e_tests"
shards() {
  local name="$1" scope="$2" i=0 n
  shift 2
  mkdir -p "$tmp/$name"
  for n in "$@"; do
    i=$((i + 1))
    mkdir -p "$tmp/$name/rust-count-$i"
    if [ "$n" = "-" ]; then
      : >"$tmp/$name/rust-count-$i/rust-count.txt"
    else
      printf '%s\n%s\n' "$n" "$scope" >"$tmp/$name/rust-count-$i/rust-count.txt"
    fi
  done
  echo "$tmp/$name"
}
sel() { COUNTS_DIR="$1" SHARDS=6 bash scripts/ci/check-rust-selection.sh; }
sel3() { COUNTS_DIR="$1" SHARDS=3 bash scripts/ci/check-rust-selection.sh; }

expect "selection: tests found, scoped" 0 - -- sel "$(shards a "$SCOPE_CRATES" 3 0 0 2 0 1)"
expect "selection: tests found, full workspace, empty partitions" 0 - -- sel "$(shards b --workspace 1000 0 0 0 0 0)"
expect "selection: six read zeros, scoped crate set: the documented exemption" 0 - -- sel "$(shards c "$SCOPE_CRATES" 0 0 0 0 0 0)"
expect "selection: six read zeros, full workspace" 1 - -- sel "$(shards d --workspace 0 0 0 0 0 0)"
expect "selection: five zeros and one unreadable count, scoped" 1 - -- sel "$(shards e "$SCOPE_CRATES" 0 0 - 0 0 0)"
expect "selection: tests found but one count unreadable" 1 - -- sel "$(shards f "$SCOPE_CRATES" 3 0 - 0 0 0)"
expect "selection: a garbage count" 1 - -- sel "$(shards g "$SCOPE_CRATES" 0 0 x 0 0 0)"
expect "selection: a negative count" 1 - -- sel "$(shards h "$SCOPE_CRATES" 0 0 -1 0 0 0)"
expect "selection: only five shards reported" 1 - -- sel "$(shards i "$SCOPE_CRATES" 0 0 0 0 0)"
expect "selection: no shard reported" 1 - -- sel "$(mkdir -p "$tmp/j" && echo "$tmp/j")"
mkdir -p "$tmp/k"
shards k "$SCOPE_CRATES" 0 0 0 0 0 0 >/dev/null
printf '0\n-p other\n' >"$tmp/k/rust-count-3/rust-count.txt"
expect "selection: the shards disagree on the scope" 1 - -- sel "$tmp/k"

# ci.yml runs several shards: the `rust-tests` matrix, its SHARDS value and shard
# denominators, and the SHARDS value of the `integration` gate that checks the
# counts must all name the same number. The cases below run the selection check
# with that many reports.
job_block() { awk -v job="  $1:" '$0 == job { on = 1; next } on && /^  [a-z0-9-]+:$/ { exit } on' .github/workflows/ci.yml; }
rust_tests_block=$(job_block rust-tests)
integration_block=$(job_block integration)
matrix_line=$(printf '%s\n' "$rust_tests_block" | grep -m1 -E '^\s+shard: \[[0-9, ]+\]$' | sed -E 's/.*\[(.*)\]/\1/')
matrix_count=$(printf '%s' "$matrix_line" | tr ',' '\n' | grep -c '[0-9]')
shards_values=$(printf '%s\n' "$rust_tests_block" | grep -E "^\s+SHARDS: '[0-9]+'$" | sed -E "s/.*'([0-9]+)'/\1/" | sort -u)
denominators=$(printf '%s\n' "$rust_tests_block" | grep -oE 'matrix\.shard \}\}/[0-9]+' | sed 's#.*/##' | sort -u)
gate_shards=$(printf '%s\n' "$integration_block" | grep -E "^\s+SHARDS: '[0-9]+'$" | sed -E "s/.*'([0-9]+)'/\1/" | sort -u)
for what in shards_values denominators gate_shards; do
  if [ "${!what}" = "$matrix_count" ]; then
    echo "ok   ci.yml: the rust-tests matrix has $matrix_count shards and its $what agree"
  else
    echo "FAIL: ci.yml: the rust-tests matrix has $matrix_count shards but its $what are '${!what}'"
    fail=1
  fi
done
SCOPE3="-p persistence"
expect "three shards: tests found, scoped" 0 - -- sel3 "$(shards m "$SCOPE3" 3 0 2)"
expect "three shards: full workspace, empty partitions" 0 - -- sel3 "$(shards n --workspace 1000 0 0)"
expect "three shards: three read zeros, scoped crate set: the documented exemption" 0 - -- sel3 "$(shards o "$SCOPE3" 0 0 0)"
expect "three shards: three read zeros, full workspace" 1 - -- sel3 "$(shards p --workspace 0 0 0)"
expect "three shards: two reported" 1 - -- sel3 "$(shards q "$SCOPE3" 0 0)"
expect "three shards: one count unreadable" 1 - -- sel3 "$(shards r "$SCOPE3" 3 - 0)"

exit "$fail"
