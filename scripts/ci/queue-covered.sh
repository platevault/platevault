#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Decide whether a push to main is covered by a merge-queue run of ci.yml, so the
# job that seeds no cache (the frontend workspace tests) can be skipped on it. Writes `covered=true|false` to $GITHUB_OUTPUT.
#
# A green queue run at the same SHA is not proof by itself: a queue run compares
# the head with merge_group.base_sha and a push compares it with push.before, so
# the two runs can pick different lanes, and the queue run may have skipped these
# jobs. The run counts only when its jobs show them, checked by exact job name:
# every workspace shard 1 to 4 must have a record, and every record must be
# `success`. A skipped matrix shows as one skipped job, so a skipped matrix never
# counts, and one green shard never stands for the others. (Mock-mode Playwright
# was checked here too until it moved to the heavy tier, heavy.yml.) Missing,
# failed, unreadable or partial evidence reads as false and the push runs everything.
#
# Input (environment): REPO, SHA, GH_TOKEN, GITHUB_OUTPUT (default: stdout).
# Needs gh and jq.
set -uo pipefail

: "${REPO:?REPO is required}"
: "${SHA:?SHA is required}"
out="${GITHUB_OUTPUT:-/dev/stdout}"

# The jobs a queue run must show green, by exact name. Keep in step with the matrix
# size and job name in ci.yml; scripts/ci/test-queue-covered.sh pins the list to ci.yml.
expected_jobs() {
  local i
  for i in 1 2 3 4; do echo "Frontend workspace tests (${i}/4)"; done
}

# 0 when the jobs JSON (an array of {name, conclusion}) holds a successful record for
# every expected job. One shard is not proof of the others, so each name
# must be present and every record under it must be `success`.
families_green() {
  local expected
  expected=$(expected_jobs | jq -R . | jq -s .)
  jq -e --argjson expected "$expected" '
    . as $jobs
    | $expected
    | all(. as $n | [$jobs[] | select(.name == $n)] as $m
          | ($m | length) > 0 and ($m | all(.conclusion == "success")))
  ' >/dev/null
}

echo "covered=false" >> "$out"
run_ids=$(gh api "repos/${REPO}/actions/workflows/ci.yml/runs?event=merge_group&head_sha=${SHA}&status=success&per_page=10" \
  --jq '.workflow_runs[] | select(.head_sha == env.SHA and .conclusion == "success") | .id') || {
  echo "Could not list the merge_group runs at ${SHA}: running everything."
  exit 0
}
for run_id in $run_ids; do
  if jobs=$(gh api --paginate "repos/${REPO}/actions/runs/${run_id}/jobs?per_page=100" \
      --jq '.jobs[] | {name, conclusion}' | jq -s .) && families_green <<<"$jobs"; then
    echo "merge_group run ${run_id} passed at ${SHA} with every workspace shard green."
    echo "covered=true" >> "$out"
    exit 0
  fi
  echo "merge_group run ${run_id} passed at ${SHA} but did not run every workspace shard green."
done
echo "No merge_group run at ${SHA} covers these jobs: running everything."
