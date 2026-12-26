#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Asserts the developer-mode and automation surfaces are absent from a
# default-feature build of the desktop app (Constitution Principle V).
#
# Checks, all of which exit non-zero on violation:
#   1. no `default = [...]` feature list enables `dev-tools` or `e2e`
#   2. the resolved default feature graph of `desktop_shell` pulls neither
#      feature and neither gated plugin crate
#   3. no shipped capability file grants a permission from a gated plugin
#   4. no config the build reads by filename sets `withGlobalTauri`, including
#      the isolated library shell's shipped `library/tauri.conf.json`
#   5. the library shell embeds `library-dev/tauri.conf.json` only behind
#      `dev-tools` and the shipped `library/tauri.conf.json` otherwise
#
# Exit 0 requires a positive determination from every check. Each one first
# asserts that its input exists and that its query returned a record it can
# recognise, and fails when it did not: a missing manifest, an unavailable
# `cargo`, an empty or unrecognisable `cargo tree` result, and an empty
# capability directory are violations, not absence.

set -euo pipefail

cd "$(dirname "$0")/.."

FAILED=0
fail() {
  echo "FAIL: $*" >&2
  FAILED=1
}

MANIFESTS=(apps/desktop/src-tauri/Cargo.toml crates/app/core/Cargo.toml)
# Message-only label for the glob expanded in check 3.
CAPABILITY_GLOB='apps/desktop/src-tauri/capabilities/*.json'
GATED_FEATURES='dev-tools|e2e'
# Plugin crates whose presence in the graph means the surface is linked in.
GATED_CRATES='tauri-plugin-mcp-bridge|tauri-plugin-webdriver'
# Permission prefixes owned by those plugins.
GATED_PERMISSIONS='mcp-bridge:'

# --- 1. static: no default feature enables a gated feature ---
DEFAULT_LINES=""
for manifest in "${MANIFESTS[@]}"; do
  if [ ! -f "$manifest" ]; then
    fail "manifest $manifest is missing, so its default features were never read"
    continue
  fi
  DEFAULT_LINES+=$(grep -InE '^[[:space:]]*default[[:space:]]*=[[:space:]]*\[' "$manifest" || true)
done
if grep -qE "$GATED_FEATURES" <<<"$DEFAULT_LINES"; then
  fail "a default feature enables one of: $GATED_FEATURES"
fi

# --- 2. resolved: the default feature graph of the app crate ---
TREE=$(cargo tree -p desktop_shell -e features -f '{p} {f}' 2>&1) || {
  fail "cargo tree could not resolve the desktop_shell feature graph"
  TREE=""
}
# The root package line is the record that proves the query ran and was
# understood. Its absence means the graph was never observed.
ROOT_LINES=$(grep -E 'desktop_shell v' <<<"$TREE" || true)
if [ -z "$ROOT_LINES" ]; then
  fail "cargo tree returned no desktop_shell entry, so the feature graph was not observed"
else
  if grep -qE "$GATED_FEATURES" <<<"$ROOT_LINES"; then
    fail "the default feature graph resolves one of: $GATED_FEATURES"
  fi
  if grep -qE "($GATED_CRATES) v" <<<"$TREE"; then
    fail "the default feature graph links one of: $GATED_CRATES"
  fi
fi

# --- 2b. resolved: no test-only volume probe on a release edge ---
# `test-volumes` swaps the OS volume probe for a fake that qualifies any path
# (`platevault_core::testing::volumes`), so it may sit only on a
# `[dev-dependencies]` edge. `e2e-volumes` lets a test host name its volumes
# (`inventory::e2e_volumes`) and is reached only through `desktop_shell/e2e`. `-e normal,build,features` leaves dev edges out;
# the default `-e features` above lists them and would flag the dev-only use.
TEST_FEATURES='test-volumes|e2e-volumes'
RELEASE_TREE=$(cargo tree -p desktop_shell -e normal,build,features -f '{p} {f}' 2>&1) || {
  fail "cargo tree could not resolve the desktop_shell release feature graph"
  RELEASE_TREE=""
}
if ! grep -qE 'platevault_core v' <<<"$RELEASE_TREE"; then
  fail "the release feature graph has no platevault_core entry, so its features were not observed"
elif grep -E 'platevault_core v' <<<"$RELEASE_TREE" | grep -qE "$TEST_FEATURES"; then
  fail "a release edge enables one of: $TEST_FEATURES"
fi

# --- 3. capabilities: no shipped grant names a gated plugin ---
# build.rs narrows the capability glob to `capabilities/*.json` without
# `dev-tools`, so only top-level files reach a default-feature build.
shopt -s nullglob
CAPABILITIES=(apps/desktop/src-tauri/capabilities/*.json)
shopt -u nullglob
if [ "${#CAPABILITIES[@]}" -eq 0 ]; then
  fail "no capability file matches $CAPABILITY_GLOB, so no grant was read"
elif grep -lE "\"($GATED_PERMISSIONS)" "${CAPABILITIES[@]}" | grep -q .; then
  fail "a shipped capability file grants a gated plugin permission"
fi

# --- 4. config: no filename-addressed config sets withGlobalTauri ---
# `withGlobalTauri` exposes every command handler to page JavaScript. It is
# compiled in by `generate_context!` from `tauri.conf.json` plus the
# per-platform overlays plus the `TAURI_CONFIG` env var, so a build that passes
# neither `--config` nor `TAURI_CONFIG` can only pick it up from these files.
# `tauri.dev.conf.json` is deliberately not among them: no build reads it by
# name (see docs/development/mcp-bridge.md).
SHIPPED_CONFIG_BASE=apps/desktop/src-tauri/tauri.conf.json
# Brace expansion ignores `nullglob`, so filter to what exists.
SHIPPED_CONFIGS=()
for candidate in \
  "$SHIPPED_CONFIG_BASE" \
  apps/desktop/src-tauri/tauri.{macos,linux,windows,android,ios}.conf.json{,5} \
  apps/desktop/src-tauri/Tauri{,.macos,.linux,.windows,.android,.ios}.toml; do
  [ -f "$candidate" ] && SHIPPED_CONFIGS+=("$candidate")
done
if [ ! -f "$SHIPPED_CONFIG_BASE" ]; then
  fail "$SHIPPED_CONFIG_BASE is missing, so no shipped config was read"
elif grep -lEi '"?with_?global_?tauri"?' "${SHIPPED_CONFIGS[@]}" | grep -q .; then
  fail "a config the build reads by filename sets withGlobalTauri"
fi

# --- 4b. library shell config: the default-feature library context ---
# `library_shell.rs` embeds `library/tauri.conf.json` without `dev-tools`.
# Tauri reads platform overlays from the directory of the named config, so
# that directory gets the same filename-addressed treatment as check 4.
LIBRARY_CONFIG_DIR=apps/desktop/src-tauri/library
LIBRARY_CONFIG="$LIBRARY_CONFIG_DIR/tauri.conf.json"
LIBRARY_CONFIGS=()
for candidate in \
  "$LIBRARY_CONFIG" \
  "$LIBRARY_CONFIG_DIR"/tauri.{macos,linux,windows,android,ios}.conf.json{,5} \
  "$LIBRARY_CONFIG_DIR"/Tauri{,.macos,.linux,.windows,.android,.ios}.toml; do
  [ -f "$candidate" ] && LIBRARY_CONFIGS+=("$candidate")
done
if [ ! -f "$LIBRARY_CONFIG" ]; then
  fail "$LIBRARY_CONFIG is missing, so the shipped library shell config was never read"
elif grep -lEi '"?with_?global_?tauri"?' "${LIBRARY_CONFIGS[@]}" | grep -q .; then
  fail "a library shell config the default build reads by filename sets withGlobalTauri"
fi

# --- 5. library shell contexts: the dev bridge config is dev-tools only ---
# `library-dev/tauri.conf.json` sets `withGlobalTauri` for the loopback dev
# bridge, so every `generate_context!` naming it must sit behind
# `#[cfg(feature = "dev-tools")]`, and the default build must embed the
# shipped `library/tauri.conf.json` behind `#[cfg(not(feature = "dev-tools"))]`.
# Each context is paired with the nearest `#[cfg(...)]` attribute above it in
# the same item; a context without one is reported as ungated.
LIBRARY_DEV_CONFIG=apps/desktop/src-tauri/library-dev/tauri.conf.json
SHELL_SOURCES=apps/desktop/src-tauri/src
DEV_GATE='#[cfg(feature = "dev-tools")]'
DEFAULT_GATE='#[cfg(not(feature = "dev-tools"))]'
if [ ! -f "$LIBRARY_DEV_CONFIG" ]; then
  fail "$LIBRARY_DEV_CONFIG is missing, so the dev library context was never observed"
fi
if [ ! -d "$SHELL_SOURCES" ]; then
  fail "$SHELL_SOURCES is missing, so no library shell context was read"
  CONTEXTS=""
else
  # shellcheck disable=SC2016 # the single-quoted text is an awk program
  CONTEXTS=$(find "$SHELL_SOURCES" -name '*.rs' -print0 | xargs -0 awk '
    FNR == 1 { gate = "" }
    /^[[:space:]]*#\[cfg\(/ { line = $0; sub(/^[[:space:]]+/, "", line); sub(/[[:space:]]+$/, "", line); gate = line }
    /^}/ { gate = "" }
    /generate_context!\("library(-dev)?\/tauri\.conf\.json"/ {
      match($0, /"library(-dev)?\/tauri\.conf\.json"/)
      config = substr($0, RSTART + 1, RLENGTH - 2)
      print FILENAME "\t" config "\t" (gate == "" ? "ungated" : gate)
    }')
fi
DEV_CONTEXTS=$(awk -F'\t' '$2 == "library-dev/tauri.conf.json"' <<<"$CONTEXTS")
SHIPPED_CONTEXTS=$(awk -F'\t' '$2 == "library/tauri.conf.json"' <<<"$CONTEXTS")
if [ -z "$DEV_CONTEXTS" ]; then
  fail "no generate_context! names library-dev/tauri.conf.json, so its gate was not observed"
elif awk -F'\t' -v gate="$DEV_GATE" '$3 != gate' <<<"$DEV_CONTEXTS" | grep -q .; then
  fail "library-dev/tauri.conf.json is embedded outside $DEV_GATE"
fi
if [ -z "$SHIPPED_CONTEXTS" ]; then
  fail "no generate_context! names library/tauri.conf.json, so the shipped library context was not observed"
elif awk -F'\t' -v gate="$DEFAULT_GATE" '$3 != gate' <<<"$SHIPPED_CONTEXTS" | grep -q .; then
  fail "library/tauri.conf.json is embedded outside $DEFAULT_GATE"
fi

if [ "$FAILED" -ne 0 ]; then
  echo "dev surface gate: BLOCKED" >&2
  exit 1
fi
echo "dev surface gate: pass (${#CAPABILITIES[@]} capability files, $(grep -c . <<<"$TREE") feature-graph lines observed, $(grep -c . <<<"$CONTEXTS") library shell contexts gated)"
