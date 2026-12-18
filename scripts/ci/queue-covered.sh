#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Decide whether a push to main is covered by a merge-queue run of ci.yml, so the
# jobs that seed no cache (the workspace tests and the Playwright jobs) can be
# skipped on it. Writes `covered=true|false` to $GITHUB_OUTPUT.
#
# A green queue run at the same SHA is not proof by itself: a queue run compares
# the head with merge_group.base_sha and a push compares it with push.before, so
# the two runs can pick different lanes, and the queue run may have skipped these
# jobs. The run counts only when its jobs show them: each of the three families
# below has at least one job and every job of it concluded `success`. A skipped
# matrix shows as one skipped job, so a skipped family never counts. Missing,
# failed, unreadable or partial evidence reads as false and the push runs everything.
#
# Input (environment): REPO, SHA, GH_TOKEN, GITHUB_OUTPUT (default: stdout).
# Needs gh and jq.
set -uo pipefail

: "${REPO:?REPO is required}"
: "${SHA:?SHA is required}"
out="${GITHUB_OUTPUT:-/dev/stdout}"

# 0 when the jobs JSON (an array of {name, conclusion}) shows every family green.
families_green() {
  jq -e '
    def green(prefix):
      [.[] | select(.name | startswith(prefix))] as $jobs
      | ($jobs | length) > 0 and ($jobs | all(.conclusion == "success"));
    green("Frontend workspace tests (")
    and green("UI mock-mode (Playwright) — shard ")
    and green("UI mock-mode (Playwright) — desktop-ui drivers")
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
    echo "merge_group run ${run_id} passed at ${SHA} with every workspace and Playwright job green."
    echo "covered=true" >> "$out"
    exit 0
  fi
  echo "merge_group run ${run_id} passed at ${SHA} but did not run every workspace and Playwright job green."
done
echo "No merge_group run at ${SHA} covers these jobs: running everything."
