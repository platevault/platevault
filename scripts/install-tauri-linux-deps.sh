#!/usr/bin/env bash
# Install Tauri's Linux build/runtime packages with one bounded mirror retry.
#
# Attempt 1 gets a short budget: a throttled azure.archive.ubuntu.com otherwise
# burns the whole budget (4 min, about one run in three on 2026-12-22), while a
# healthy install takes about 26 s and the archive.ubuntu.com retry 8-22 s.
# Attempt 2 keeps its own, longer budget, and a failure there fails the job.
#
# The two leading options exist for scripts/ci/test-install-tauri-linux-deps.sh
# only. They are arguments rather than environment variables so that a caller's
# inherited environment can never change the budget or the apt directory.
set -euo pipefail

usage() {
  echo "usage: $0 [--first-attempt-budget DURATION] [--apt-dir DIR] PACKAGE [PACKAGE ...]" >&2
  exit 2
}

first_attempt_budget=90s
apt_dir=/etc/apt
while (( $# > 0 )); do
  case "$1" in
    --first-attempt-budget) (( $# >= 2 )) || usage; first_attempt_budget=$2; shift 2 ;;
    --apt-dir) (( $# >= 2 )) || usage; apt_dir=$2; shift 2 ;;
    *) break ;;
  esac
done
if (( $# == 0 )); then
  usage
fi

# Hosted Ubuntu 24.04 uses a deb822 source with
# `URIs: mirror+file:/etc/apt/apt-mirrors.txt`. Change only the archive mirror
# for attempt two; keep security.ubuntu.com and all other source entries intact.
switch_archive_mirror() {
  local sources=("$apt_dir/sources.list" "$apt_dir"/sources.list.d/*.sources "$apt_dir"/sources.list.d/*.list)
  local path
  local found=false
  for path in "${sources[@]}"; do
    [[ -f "$path" ]] || continue
    if grep -q 'azure.archive.ubuntu.com' "$path"; then
      sudo sed -i 's|azure.archive.ubuntu.com|archive.ubuntu.com|g' "$path"
      found=true
    fi
  done
  local mirrors="$apt_dir/apt-mirrors.txt"
  if [[ -f "$mirrors" ]] && grep -q 'azure.archive.ubuntu.com' "$mirrors"; then
    sudo sed -i 's|azure.archive.ubuntu.com|archive.ubuntu.com|g' "$mirrors"
    found=true
  fi
  local remaining
  remaining=$(grep -rl 'azure.archive.ubuntu.com' "$apt_dir/sources.list" "$apt_dir/sources.list.d" "$apt_dir/apt-mirrors.txt" 2>/dev/null || true)
  if [[ -n "$remaining" ]]; then
    echo "Azure archive mirror remains configured after fallback rewrite: $remaining" >&2
    return 1
  fi
  if [[ "$found" != true ]]; then
    echo "No Azure archive URI found to rewrite; verify runner apt source layout." >&2
    return 1
  fi
}

log_apt_mirror_activity() {
  local output=$1
  printf '%s\n' "$output" | grep -E '^(Get|Hit):' | sed -E 's#^(Get|Hit):[0-9]+ ([^ ]+).*#APT_SOURCE=\2#' | sort -u || true
}

for attempt in 1 2; do
  mirror=azure.archive.ubuntu.com
  if (( attempt == 1 )); then budget=$first_attempt_budget; else budget=5m; fi
  if (( attempt == 2 )); then
    switch_archive_mirror
    mirror=archive.ubuntu.com
    # A timeout during unpacking leaves dpkg interrupted, and apt refuses to
    # install until it is configured again.
    if ! sudo dpkg --configure -a; then
      echo "dpkg --configure -a failed after attempt 1; the package state is broken, so attempt 2 can't install." >&2
      exit 1
    fi
  fi
  echo "Installing Tauri Linux dependencies (attempt ${attempt}/2, initial mirror ${mirror}, budget ${budget}): $*"
  set +e
  output=$(set -o pipefail; timeout --signal=TERM --kill-after=30s "$budget" \
    bash -c 'sudo apt-get -o Acquire::http::Timeout=30 -o Acquire::Retries=2 update && sudo apt-get -o Acquire::http::Timeout=30 -o Acquire::Retries=2 install -y "$@"' _ "$@" 2>&1 | tee /dev/stderr)
  status=$?
  set -e
  log_apt_mirror_activity "$output"
  if (( status == 0 )); then
    exit 0
  fi
  if (( attempt == 2 )); then
    echo "Tauri Linux dependency installation failed after both mirrors (exit ${status})." >&2
    exit "$status"
  fi
  echo "Tauri Linux dependency installation failed on ${mirror} (exit ${status}); retrying once on archive.ubuntu.com." >&2
done
