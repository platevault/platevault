#!/usr/bin/env bash
# Tests for select-journeys.py on a fixture tree. Run: bash scripts/ci/test-select-journeys.sh
set -u
here=$(cd "$(dirname "$0")" && pwd)
sel="$here/select-journeys.py"
tmp=$(mktemp -d)
trap 'find "$tmp" -delete' EXIT
fail=0

mkdir -p "$tmp/docs/journeys/J21-aaa" "$tmp/docs/journeys/J25-bbb" "$tmp/tests"
cat >"$tmp/docs/journeys/J21-aaa/journey.md" <<'EOF'
---
id: J21
trace: [specs/066/spec.md#FR-1, apps/desktop-ui/src/features/projects/, D-W94]
---
### S1 — x {#S1}
- **Trace:** `crates/platevault-core/src/project_progress.rs`
EOF
cat >"$tmp/docs/journeys/J25-bbb/journey.md" <<'EOF'
---
id: J25
trace: [D02]
---
EOF
cat >"$tmp/tests/rebuilt.rs" <<'EOF'
//! Journeys J21 for the rebuilt shell. PV_E2E_WINDOW_LABEL=library
mod common;
#[tokio::test]
async fn one() {}
EOF
cat >"$tmp/tests/legacy.rs" <<'EOF'
//! Legacy binary.
/// J25: legacy only.
#[tokio::test]
#[ignore = "x"]
async fn legacy_case() {}
EOF
cat >"$tmp/tests/mixed.rs" <<'EOF'
//! Rebuilt. PV_E2E_WINDOW_LABEL
/// J25: just this test.
#[tokio::test]
async fn only_this() {}

async fn helper() {}
EOF

run() { python3 "$sel" select --journeys-dir "$tmp/docs/journeys" --tests-dir "$tmp/tests" "$@" 2>&1; }
check() { # name expected-substring output
  if printf '%s\n' "$3" | grep -qF -- "$2"; then echo "ok   $1"; else echo "FAIL $1: wanted '$2' in:"; printf '%s\n' "$3"; fail=1; fi
}
absent() {
  if printf '%s\n' "$3" | grep -qF -- "$2"; then echo "FAIL $1: unexpected '$2'"; fail=1; else echo "ok   $1"; fi
}

out=$(run --journeys J21); check "J21 maps its binary" "filter=binary(rebuilt)" "$out"
out=$(run --journeys J25); check "J25 maps one test, not the legacy binary" "filter=(binary(mixed) & test(=only_this))" "$out"
absent "J25 skips legacy_case" "legacy_case" "$out"
out=$(run --journeys j21,J25); check "ids are case-insensitive and joined" "filter=binary(rebuilt) | (binary(mixed) & test(=only_this))" "$out"
out=$(run --journeys J99); check "unknown id is refused" "unknown journey id(s): J99" "$out"
out=$(run --journeys J21,J25 >/dev/null 2>&1; echo "rc=$?"); check "runnable picks exit 0" "rc=0" "$out"

printf 'crates/platevault-core/src/project_progress.rs\n' >"$tmp/c1"
out=$(run --journeys auto --changed "$tmp/c1"); check "auto: backticked path" "selected=J21" "$out"
printf 'apps/desktop-ui/src/features/projects/sessions-tab.tsx\n' >"$tmp/c2"
out=$(run --journeys auto --changed "$tmp/c2"); check "auto: file under a trace directory" "auto: J21 selected by apps/desktop-ui/src/features/projects/sessions-tab.tsx" "$out"
printf 'apps/desktop-ui/src/features/projects-other/x.ts\n' >"$tmp/c3"
out=$(run --journeys auto --changed "$tmp/c3"); check "auto: sibling prefix does not match" "selected=" "$out"
absent "auto: sibling prefix selects nothing" "selected=J21" "$out"
check "auto: nothing selected runs nothing" "run=false" "$out"
out=$(run --journeys auto --changed "$tmp/c3" >/dev/null 2>&1; echo "rc=$?"); check "auto: nothing selected is not an error" "rc=0" "$out"
printf '%s/tests/rebuilt.rs\n' "$tmp" >"$tmp/c5"
out=$(run --journeys auto --changed "$tmp/c5"); check "auto: a changed test file selects its journeys" "auto: J21 selected by $tmp/tests/rebuilt.rs" "$out"
# A journey's own folder selects it (real tree: the fixture dir is outside the repo).
real=$(cd "$here/../.." && ls -d docs/journeys/J25-*)
printf '%s/journey.md\n' "$real" >"$tmp/c4"
out=$(python3 "$sel" select --journeys auto --changed "$tmp/c4" 2>&1); check "auto: own journey folder" "auto: J25 selected by $real/journey.md" "$out"

cat >"$tmp/j.xml" <<'EOF'
<testsuites><testsuite name="e2e_tests">
<testcase name="a" classname="e2e_tests::rebuilt"/>
<testcase name="b" classname="e2e_tests::rebuilt"><failure message="boom"/></testcase>
</testsuite></testsuites>
EOF
out=$(python3 "$sel" report "$tmp/j.xml"); check "report marks PASS" "| PASS | e2e_tests::rebuilt | a |" "$out"
check "report marks FAIL" "| FAIL | e2e_tests::rebuilt | b |" "$out"
python3 "$sel" report "$tmp/j.xml" >/dev/null; rc=$?
if [ "$rc" -eq 1 ]; then echo "ok   report exits 1 on a failure"; else echo "FAIL report exit $rc"; fail=1; fi

exit "$fail"
