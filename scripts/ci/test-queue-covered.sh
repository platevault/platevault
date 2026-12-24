#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Scripted cases for scripts/ci/queue-covered.sh. Offline: a fake `gh` answers the
# two API calls from fixtures. Needs bash and jq.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
SCRIPT="$PWD/scripts/ci/queue-covered.sh"
work=$(mktemp -d "${TMPDIR:-/tmp}/queue-covered-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
fail=0

# The fake gh: `gh api .../runs?...` prints $RUN_IDS (one per line) or fails when
# RUNS_FAIL is set; `gh api --paginate .../runs/<id>/jobs...` prints the compact
# {name, conclusion} objects of $work/jobs-<id>.json.
cat > "$work/bin/gh" <<'GH'
#!/usr/bin/env bash
args="$*"
case "$args" in
  *"/jobs?"*)
    id=${args#*/runs/}; id=${id%%/*}
    [ -f "$WORK/jobs-$id.json" ] || exit 1
    jq -c '.[]' "$WORK/jobs-$id.json" ;;
  *"/workflows/ci.yml/runs?"*)
    [ -z "${RUNS_FAIL:-}" ] || exit 1
    printf '%s' "${RUN_IDS:-}" ;;
  *) exit 1 ;;
esac
GH
chmod +x "$work/bin/gh"

W="Frontend workspace tests ("

# jobs_json workspace -> {name, conclusion} array: the four workspace shards at one
# conclusion ("" leaves them out), beside an unrelated job.
jobs_json() {
  jq -n --arg w "$1" --arg wn "$W" '
    [ (if $w != "" then range(1; 5) | {name: ($wn + (. | tostring) + "/4)"), conclusion: $w} else empty end),
      {name: "Detect changes (CI)", conclusion: "success"} ]'
}

# case_ NAME WANT(true|false) RUN_IDS [RUNS_FAIL]  (fixtures already written)
case_() {
  local name="$1" want="$2" ids="$3" runs_fail="${4:-}" got
  : > "$work/out"
  PATH="$work/bin:$PATH" WORK="$work" RUN_IDS="$ids" RUNS_FAIL="$runs_fail" REPO=o/r SHA=abc GITHUB_OUTPUT="$work/out" \
    bash "$SCRIPT" > "$work/log" 2>&1 || true
  got=$(grep '^covered=' "$work/out" | tail -1 | cut -d= -f2)
  if [ "$got" = "$want" ]; then
    echo "ok   $name"
  else
    echo "FAIL: $name (want covered=$want, got '$got')"
    sed 's/^/    /' "$work/log"
    fail=1
  fi
}

jobs_json success > "$work/jobs-1.json"
case_ "queue run with every workspace shard green" true $'1\n'

jobs_json skipped > "$work/jobs-2.json"
case_ "green queue run that skipped the workspace tests" false $'2\n'

jobs_json "" > "$work/jobs-3.json"
case_ "workspace shards absent" false $'3\n'

jobs_json cancelled > "$work/jobs-6.json"
case_ "workspace shards cancelled" false $'6\n'

# Partial evidence: remove one expected job from an otherwise green response.
jobs_json success | jq 'map(select(.name != "Frontend workspace tests (3/4)"))' > "$work/jobs-7.json"
case_ "one workspace shard missing" false $'7\n'

jobs_json success | jq 'map(select(.name == "Frontend workspace tests (2/4)" or .name == "Detect changes (CI)"))' > "$work/jobs-9.json"
case_ "one shard only" false $'9\n'

jobs_json success | jq '(.[] | select(.name == "Frontend workspace tests (4/4)") | .conclusion) = "failure"' > "$work/jobs-10.json"
case_ "one workspace shard failed, the rest green" false $'10\n'

# A shard that reran: a failed record beside a success still blocks.
jobs_json success | jq '. + [{name: "Frontend workspace tests (1/4)", conclusion: "failure"}]' > "$work/jobs-11.json"
case_ "duplicate record with a failure" false $'11\n'

# The expected names match the matrix in ci.yml: the name carries the matrix
# size, and outside a pull request the matrix is the four shards.
CI=.github/workflows/ci.yml
grep -q 'name: Frontend workspace tests (${{ matrix.shard }}/${{ strategy.job-total }})' "$CI" \
  && grep -qF "needs.changes.outputs.ui_vitest == 'related' && '[1]' || '[1, 2, 3, 4]'" "$CI" \
  && echo "ok   expected job names match ci.yml" || { echo "FAIL: expected job names drifted from ci.yml"; fail=1; }

case_ "no passed queue run" false ""
case_ "run listing fails" false $'1\n' 1
case_ "jobs of the run unreadable" false $'99\n'
case_ "first run skipped the jobs, a second run covers" true $'2\n1\n'
case_ "both runs lack the jobs" false $'2\n3\n'

exit "$fail"
