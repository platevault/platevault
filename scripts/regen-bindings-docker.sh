#!/usr/bin/env bash
# Regenerate the generated bindings (apps/desktop/src/bindings/index.ts, apps/desktop-ui/src/api/generated/library-index.ts) in the pv-desktop-shell:1 container.
# Run from anywhere inside the repo. Build the image first (see CONTRIBUTING.md).
#
# PV_REGEN_CACHE=<dir> keeps the cargo and target caches between runs; without
# it a fresh scratch dir is used and removed afterwards (first build ~5 min).
set -euo pipefail

root=$(git rev-parse --show-toplevel)
if [ -n "${PV_REGEN_CACHE:-}" ]; then
  scratch=$PV_REGEN_CACHE
else
  scratch=$(mktemp -d)
  trap 'rm -rf "$scratch"' EXIT
fi
# Create the mount dirs as this user. If Docker creates them it makes them
# root-owned and the -u container user cannot write to them.
mkdir -p "$scratch/target" "$scratch/cargo"

docker run --rm -u "$(id -u):$(id -g)" -e HOME=/tmp -e CARGO_HOME=/cargo \
  -e CARGO_TARGET_DIR=/target -v "$root":/w -w /w \
  -v "$scratch/target":/target -v "$scratch/cargo":/cargo \
  "${PV_IMAGE:-pv-desktop-shell:1}" sh -c 'cargo test -q -p desktop_shell --features dev-tools --test bindings \
  && cargo run -q -p desktop_shell --features dev-tools --example library_bindings'
