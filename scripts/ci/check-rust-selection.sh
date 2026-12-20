#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# One decision for the whole Rust test selection, from the per-shard counts that
# the `rust-tests` shards upload (ci.yml `integration`, selection step).
#
# An empty partition is legal, so a shard with 0 tests is fine. What is not fine
# is a shard whose count was not READ: a missing file, a count that is not a
# non-negative integer, or a scope that differs between shards. That fails, and so
# does a total of 0 for the full workspace. Only a total of 0 made of read
# counts, for a documented scoped crate set (for example an e2e_tests-only change,
# whose tests are all #[ignore]d for the Layer-2 e2e.yml job), gets the notice and
# passes.
#
# Each shard's file (rust-count.txt) has two lines: the count, then the scope.
#
# Input: COUNTS_DIR (the downloaded artifacts), SHARDS. Exit: 0 pass, 1 fail.
set -euo pipefail

: "${COUNTS_DIR:?COUNTS_DIR is required}"
: "${SHARDS:?SHARDS is required}"

mapfile -t files < <(find "$COUNTS_DIR" -name rust-count.txt | sort)
if [ "${#files[@]}" -ne "$SHARDS" ]; then
  echo "::error::Only ${#files[@]} of $SHARDS shards reported a count."
  exit 1
fi

total=0
scope=""
bad=0
for file in "${files[@]}"; do
  count=$(sed -n 1p "$file")
  shard_scope=$(sed -n 2p "$file")
  if ! [[ "$count" =~ ^[0-9]+$ ]]; then
    echo "::error::$file holds no readable test count (got '$count'), so the selection cannot be judged."
    bad=1
    continue
  fi
  total=$((total + count))
  if [ -z "$scope" ]; then
    scope="$shard_scope"
  elif [ "$shard_scope" != "$scope" ]; then
    echo "::error::The shards disagree on the scope: '$scope' and '$shard_scope'."
    bad=1
  fi
done
[ "$bad" -eq 0 ] || exit 1

echo "Selection: $total test(s) from ${#files[@]} of $SHARDS shards (scope: $scope)."
if [ "$total" -gt 0 ]; then
  exit 0
fi
if [ "$(printf '%s' "$scope" | tr -d '[:space:]')" = "--workspace" ] || [ -z "${scope//[[:space:]]/}" ]; then
  echo "::error::The full workspace selected no tests; the scope or the run is broken."
  exit 1
fi
echo "::notice::Exemption: the scoped crate set ($scope) contains zero runnable tests; nextest ran nothing."
