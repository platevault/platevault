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
inputs=(ALL FORCE_FULL_SHARED FORCE_FULL_RUST FORCE_FULL_FRONTEND FRONTEND_FULL RUST FRONTEND SCRIPTS DOCS UNCLASSIFIED DRIFT_INPUTS SPEC_CONTRACTS DESKTOP_OTHER DESKTOP_UI_OTHER DESKTOP_UI_SETUP OS_MACOS OS_WINDOWS)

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
# A crate or package manifest forces its own lane only, still scoped to the
# changed crates.
check crate-manifest 'ALL FORCE_FULL_RUST' 'rust=true frontend=false frontend_full=false full_suite=false docs_only=false drift_cargo=true'
# A shared driver (Cargo.lock, pnpm-lock.yaml, the root manifests, Taskfile.yml,
# scripts, ci.yml) runs both whole suites, also beside a crate edit.
check shared-script 'ALL FORCE_FULL_SHARED SCRIPTS' "$both"
check lockfile 'ALL FORCE_FULL_SHARED' "$both"
check lockfile-plus-crate 'ALL FORCE_FULL_SHARED RUST' "$both"
check i18n-only 'ALL FRONTEND_FULL' 'rust=false frontend=true frontend_full=true full_suite=false docs_only=false drift_cargo=false'
check frontend 'ALL FRONTEND' 'rust=false frontend=true frontend_full=false full_suite=false docs_only=false drift_cargo=false'
# main's own catch-all, kept: changes but no filter answered at all.
check all-but-nothing 'ALL' "$both"

# How a pull request scopes the two vitest jobs (vitest_scope), from the
# frontend_full, rust and frontend values that decide printed and the filters.
scope_check() { # name "frontend_full rust frontend" "TRUE_INPUT..." expected
  local name=$1 set_true=$3 want=$4 got v ff rust frontend
  read -r ff rust frontend <<<"$2"
  for v in "${inputs[@]}"; do unset "$v"; done
  for v in $set_true; do export "$v=true"; done
  got=$(vitest_scope "$ff" "$rust" "$frontend" | tr '\n' ' ')
  got=${got% }
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name: got [$got] want [$want]"; fail=1; fi
}
if [ "$mode" != --against-main ]; then
  scope_check scope-docs-only "false false false" '' 'desktop_vitest=none ui_vitest=none'
  scope_check scope-desktop-module "false false true" '' 'desktop_vitest=related ui_vitest=related'
  # A Rust-only change: related, so the specs that read files from disk run.
  scope_check scope-rust-only "false true false" '' 'desktop_vitest=related ui_vitest=related'
  scope_check scope-desktop-other "false false true" 'DESKTOP_OTHER' 'desktop_vitest=full ui_vitest=related'
  scope_check scope-desktop-ui-other "false false true" 'DESKTOP_UI_OTHER' 'desktop_vitest=related ui_vitest=full'
  scope_check scope-desktop-ui-setup "false false true" 'DESKTOP_UI_SETUP' 'desktop_vitest=related ui_vitest=full'
  # The contracts package tests read the spec contracts from disk.
  scope_check scope-spec-contracts "false false false" 'SPEC_CONTRACTS' 'desktop_vitest=related ui_vitest=full'
  scope_check scope-full-suite "true true true" '' 'desktop_vitest=full ui_vitest=full'
  # The script prints all three blocks, in this order.
  got=$(env -i PATH="$PATH" ALL=true FRONTEND=true FORCE_FULL_SHARED=false FORCE_FULL_RUST=false \
    FORCE_FULL_FRONTEND=false FRONTEND_FULL=false RUST=false SCRIPTS=false DOCS=false UNCLASSIFIED=false \
    DRIFT_INPUTS=false SPEC_CONTRACTS=false DESKTOP_OTHER=false DESKTOP_UI_OTHER=false DESKTOP_UI_SETUP=false \
    OS_MACOS=false OS_WINDOWS=false \
    bash "$here/decide-lanes.sh" | tr '\n' ' ')
  want='rust=false frontend=true frontend_full=false full_suite=false docs_only=false drift_cargo=false desktop_vitest=related ui_vitest=related os_macos=false os_windows=false '
  if [ "$got" = "$want" ]; then echo "ok   script-prints-lanes-then-vitest-scope-then-os"; else echo "FAIL script-prints-lanes-then-vitest-scope-then-os: got [$got] want [$want]"; fail=1; fi
fi

# Whether a pull request runs the macOS and Windows jobs (os_lanes), from the
# full_suite value that decide printed and the filters.
os_check() { # name full_suite "TRUE_INPUT..." expected
  local name=$1 full_suite=$2 set_true=$3 want=$4 got v
  for v in "${inputs[@]}"; do unset "$v"; done
  for v in $set_true; do export "$v=true"; done
  got=$(os_lanes "$full_suite" | tr '\n' ' ')
  got=${got% }
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name: got [$got] want [$want]"; fail=1; fi
}
if [ "$mode" != --against-main ]; then
  os_check os-docs-only false 'ALL DOCS' 'os_macos=false os_windows=false'
  os_check os-rust-outside-both false 'ALL RUST' 'os_macos=false os_windows=false'
  os_check os-macos-crate false 'ALL RUST OS_MACOS' 'os_macos=true os_windows=false'
  os_check os-windows-crate false 'ALL RUST OS_WINDOWS' 'os_macos=false os_windows=true'
  os_check os-shared-crate false 'ALL RUST OS_MACOS OS_WINDOWS' 'os_macos=true os_windows=true'
  os_check os-crate-manifest false 'ALL FORCE_FULL_RUST' 'os_macos=true os_windows=true'
  # A shared driver or an unknown path (a workflow file, rust-toolchain.toml).
  os_check os-full-suite true 'ALL UNCLASSIFIED' 'os_macos=true os_windows=true'
fi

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

# Merge queue whose base could not be read: the filter is skipped, every input is
# empty, and QUEUE_FULL=true must turn every lane on. Without it the run fails on
# the empty inputs (never reads as docs-only). Runs the script as the workflow does.
if [ "$mode" != --against-main ]; then
  qcheck() { # name "QUEUE_FULL value" want-rc grep-pattern
    local out rc=0
    out=$(env -i PATH="$PATH" ${2:+"QUEUE_FULL=$2"} bash "$here/decide-lanes.sh" 2>/dev/null) || rc=$?
    if [ "$rc" = "$3" ] && { [ -z "$4" ] || grep -q "$4" <<<"$out"; }; then echo "ok   $1"; else echo "FAIL $1: rc=$rc out=[$out]"; fail=1; fi
  }
  qcheck queue-full-runs-everything true 0 'rust=true'
  qcheck queue-full-frontend-full true 0 'frontend_full=true'
  qcheck queue-full-full-suite true 0 'full_suite=true'
  qcheck queue-full-drift-cargo true 0 'drift_cargo=true'
  qcheck queue-full-vitest-full true 0 'desktop_vitest=full'
  qcheck queue-full-not-docs-only true 0 'docs_only=false'
  qcheck no-queue-full-empty-inputs-fail '' 1 ''
  qcheck queue-full-false-empty-inputs-fail false 1 ''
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
  # `drift_inputs` and the os_* filters only narrow the `rust` patterns, and the
  # desktop_* filters only narrow `frontend`, so they add nothing to the known set.
  known=$(awk -F'\t' '$1 != "all" && $1 != "unclassified" && $1 != "drift_inputs" && $1 !~ /^desktop_/ && $1 !~ /^os_/ { print $2 }' <<<"$listed" | sort -u)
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

  # The planner's answer against the test lanes' job guards in ci.yml. In the
  # merge queue and on main the Rust and vitest suites run whatever the planner
  # said, a docs-only change included, and also when it failed. On a pull
  # request they follow the planner, and a failed planner runs nothing.
  guards() { # event changes_result planner-output -> "job=true|false ..." for the test lanes
    local event=$1 result=$2 lanes=$3 kv args=() heavy=true
    [ "$event" = pull_request ] && heavy=false
    for kv in $lanes; do args+=("$kv"); done
    python3 "$here/gate-if-eval.py" "$ci" "event=$event" "heavy=$heavy" "changes_result=$result" "${args[@]}" \
      | awk -F'\t' '$1 ~ /^(rust-tests|frontend-tests)$/ { printf "%s=%s ", $1, $2 }'
  }
  guard_check() { # name want event changes_result planner-output
    local got
    got=$(guards "$3" "$4" "$5"); got=${got% }
    if [ "$got" = "$2" ]; then echo "ok   $1"; else echo "FAIL $1: got [$got] want [$2]"; fail=1; fi
  }
  for v in "${inputs[@]}"; do unset "$v"; done
  export ALL=true DOCS=true
  docs_lanes=$(plan 2>/dev/null | tr '\n' ' ')
  # A planner that fails prints no lane, so every output reads as empty.
  failed_rc=0
  failed_lanes=$(env -u DOCS bash "$here/decide-lanes.sh" 2>/dev/null) || failed_rc=$?
  unset ALL DOCS
  if [ "$failed_rc" -ne 0 ] && [ -z "$failed_lanes" ]; then
    echo "ok   planner-fails-on-a-missing-filter-output"
  else
    echo "FAIL planner-fails-on-a-missing-filter-output: exit $failed_rc, printed [$failed_lanes]"; fail=1
  fi
  for event in merge_group push; do
    guard_check "guards-$event-docs-only-run-both-suites" 'rust-tests=true frontend-tests=true' "$event" success "$docs_lanes"
    guard_check "guards-$event-failed-planner-runs-both-suites" 'rust-tests=true frontend-tests=true' "$event" failure ""
  done
  guard_check guards-pull_request-docs-only-runs-neither 'rust-tests=false frontend-tests=false' pull_request success "$docs_lanes"
  guard_check guards-pull_request-failed-planner-runs-neither 'rust-tests=false frontend-tests=false' pull_request failure ""
  # A Rust-only change runs the desktop specs that read files from disk too.
  guard_check guards-pull_request-rust-change-runs-rust 'rust-tests=true frontend-tests=true' pull_request success 'rust=true frontend=false desktop_vitest=related'
  guard_check guards-pull_request-docs-only-skips-desktop-vitest 'rust-tests=false frontend-tests=false' pull_request success 'rust=false frontend=false desktop_vitest=none'
  # The macOS and Windows jobs: the queue and main run both whatever the planner
  # said, a pull request runs each on its own lane only.
  os_guards() { # event changes_result planner-output
    local kv args=() heavy=true
    [ "$1" = pull_request ] && heavy=false
    for kv in $3; do args+=("$kv"); done
    python3 "$here/gate-if-eval.py" "$ci" "event=$1" "heavy=$heavy" "changes_result=$2" "${args[@]}" \
      | awk -F'\t' '$1 ~ /^os-(macos|windows)$/ { printf "%s=%s ", $1, $2 }'
  }
  os_guard_check() { # name want event changes_result planner-output
    local got
    got=$(os_guards "$3" "$4" "$5"); got=${got% }
    if [ "$got" = "$2" ]; then echo "ok   $1"; else echo "FAIL $1: got [$got] want [$2]"; fail=1; fi
  }
  for event in merge_group push; do
    os_guard_check "os-guards-$event-docs-only-run-both" 'os-macos=true os-windows=true' "$event" success "$docs_lanes"
    os_guard_check "os-guards-$event-failed-planner-runs-both" 'os-macos=true os-windows=true' "$event" failure ""
  done
  os_guard_check os-guards-pull_request-docs-only-runs-neither 'os-macos=false os-windows=false' pull_request success "$docs_lanes"
  os_guard_check os-guards-pull_request-failed-planner-runs-neither 'os-macos=false os-windows=false' pull_request failure 'os_macos=true os_windows=true'
  os_guard_check os-guards-pull_request-macos-lane 'os-macos=true os-windows=false' pull_request success 'os_macos=true os_windows=false'
  os_guard_check os-guards-pull_request-windows-lane 'os-macos=false os-windows=true' pull_request success 'os_macos=false os_windows=true'
fi
# Which OS lanes a pull request selects for a change to one file, with the os_*
# filters read from ci.yml: a crate gated to one OS selects only that OS. Bash `*`
# crosses `/`, so a `dir/**` pattern matches every path below dir, as the filter does.
if [ "$mode" != --against-main ]; then
  os_ci="$here/../../.github/workflows/ci.yml"
  path_hits() { # filter path -> true|false
    local key pat
    while IFS=$'\t' read -r key pat; do
      [ "$key" = "$1" ] || continue
      # shellcheck disable=SC2053
      if [[ $2 == $pat ]]; then echo true; return; fi
    done < <(filter_patterns "$os_ci")
    echo false
  }
  path_check() { # name path want
    local got v
    for v in "${inputs[@]}"; do unset "$v"; done
    [ "$(path_hits os_macos "$2")" = true ] && export OS_MACOS=true
    [ "$(path_hits os_windows "$2")" = true ] && export OS_WINDOWS=true
    got=$(os_lanes false | tr '\n' ' ')
    got=${got% }
    if [ "$got" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$got] want [$3]"; fail=1; fi
  }
  path_check path-fs-volume-windows-selects-windows-only crates/fs/volume-windows/src/lib.rs 'os_macos=false os_windows=true'
  path_check path-fs-dir-handle-windows-selects-windows-only crates/fs/dir-handle-windows/src/lib.rs 'os_macos=false os_windows=true'
  path_check path-fs-holders-windows-selects-windows-only crates/fs/holders-windows/src/lib.rs 'os_macos=false os_windows=true'
  path_check path-fs-noreplace-windows-selects-windows-only crates/fs/noreplace-windows/src/lib.rs 'os_macos=false os_windows=true'
  path_check path-fs-volume-macos-selects-macos-only crates/fs/volume-macos/src/lib.rs 'os_macos=true os_windows=false'
  path_check path-fs-file-handle-linux-selects-macos-only crates/fs/file-handle-linux/src/lib.rs 'os_macos=true os_windows=false'
  path_check path-fs-pathsafe-selects-both crates/fs/pathsafe/src/lib.rs 'os_macos=true os_windows=true'
  path_check path-fs-executor-selects-both crates/fs/executor/src/lib.rs 'os_macos=true os_windows=true'
  path_check path-fs-inventory-selects-both crates/fs/inventory/src/lib.rs 'os_macos=true os_windows=true'
  path_check path-notify-macos-selects-macos-only crates/platevault-notify-macos/src/lib.rs 'os_macos=true os_windows=false'
  path_check path-eject-windows-selects-windows-only crates/platevault-eject-windows/src/lib.rs 'os_macos=false os_windows=true'
  path_check path-picker-windows-selects-windows-only crates/platevault-picker-windows/src/lib.rs 'os_macos=false os_windows=true'
  path_check path-docs-select-neither docs/readme.md 'os_macos=false os_windows=false'
  # A crate under crates/fs that neither filter names would never select an OS job.
  unlisted=""
  for d in "$here"/../../crates/fs/*/; do
    name=$(basename "$d")
    if [ "$(path_hits os_macos "crates/fs/$name/src/lib.rs")" = false ] && [ "$(path_hits os_windows "crates/fs/$name/src/lib.rs")" = false ]; then
      unlisted="$unlisted $name"
    fi
  done
  if [ -z "$unlisted" ]; then echo "ok   every crates/fs crate is in an OS filter"; else echo "FAIL every crates/fs crate is in an OS filter: not listed:$unlisted"; fail=1; fi
fi
exit $fail
