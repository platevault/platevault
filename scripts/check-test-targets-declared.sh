#!/usr/bin/env bash
# Test-target declaration guard — ensures no test file is silently never built.
#
# Invariant: every `*.rs` file at the ROOT of a test package (a package whose
# integration tests live beside its Cargo.toml rather than under `tests/`) has a
# matching `[[test]] path = "..."` entry in that Cargo.toml.
#
# Why this cannot be left to Cargo: auto-discovery only finds `<pkg>/tests/*.rs`.
# For `tests/contract/`, the test files ARE the package root, so an undeclared
# file compiles never, runs never, and reports nothing. Three files sat that way
# for two months, one of them hiding a wrong constant in a shipped validator.
#
# A second invariant covers crates that build ONE integration-test binary
# (`autotests = false`, `[[test]] name = "it"`): every other `tests/*.rs` file is
# a `mod` of `tests/it.rs`, so a file missing from that list is never built.
#
# Usage:
#   bash scripts/check-test-targets-declared.sh   # exits 0 on pass, 1 on fail
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

# Test packages keeping their test targets at the package root.
PACKAGES=(tests/contract)

# Paths declared under `[[test]]` tables of a manifest, one per line. The first
# quoted string after `path =` is the value, in single or double quotes, so a
# trailing comment cannot stand in for it.
declared_test_paths() {
  awk '
    /^\[\[test\]\]/ { in_test = 1; next }
    /^\[/           { in_test = 0 }
    in_test && /^[[:space:]]*path[[:space:]]*=/ {
      # Whichever quoted string starts first; the closing quote matches the opener.
      match($0, /"[^"]+"/); ds = RSTART; dl = RLENGTH
      match($0, /\047[^\047]+\047/); ss = RSTART; sl = RLENGTH
      if (ds > 0 && (ss == 0 || ds < ss)) print substr($0, ds + 1, dl - 2)
      else print substr($0, ss + 1, sl - 2)
    }
  ' "$1"
}

# Crates whose integration tests are modules of tests/it.rs.
AGGREGATED=(crates/platevault-core crates/persistence/library)

fail=0

for crate in "${AGGREGATED[@]}"; do
  root="$crate/tests/it.rs"
  if [ ! -f "$root" ]; then
    echo "ERROR: $root does not exist; update AGGREGATED in $0."
    fail=1
    continue
  fi
  # The aggregate root itself has to be a declared target: with `autotests =
  # false`, dropping the entry would disable every integration test of the crate.
  if ! declared_test_paths "$crate/Cargo.toml" | grep -Fxq "tests/it.rs"; then
    echo "ERROR: $crate/Cargo.toml has no [[test]] entry with path = \"tests/it.rs\"."
    echo "       With autotests = false, no integration test of the crate would build."
    fail=1
  fi
  # `#[path = "x.rs"]` lines name the files this binary builds. Files that keep
  # their own `[[test]]` entry (a crate-root requirement, say) are accounted for too.
  listed=$({
    sed -n 's|^#\[path = "\([^"]*\)\.rs"\]$|\1|p' "$root"
    declared_test_paths "$crate/Cargo.toml" | sed -n 's|^tests/\([^/]*\)\.rs$|\1|p'
  } | grep -vx it | sort -u)
  found=$(find "$crate/tests" -maxdepth 1 -name '*.rs' -type f ! -name it.rs -exec basename {} .rs \; | sort)
  # A `tests/<dir>/main.rs` is a target Cargo would have found by itself; with
  # autotests off it is never built, so these crates may not use that layout.
  nested=$(find "$crate/tests" -mindepth 2 -maxdepth 2 -name main.rs -type f | sort)
  if [ -n "$nested" ]; then
    echo "ERROR: $crate uses tests/<dir>/main.rs, which autotests = false never builds:"
    echo "$nested" | sed 's/^/         /'
    fail=1
  fi
  unlisted=$(comm -23 <(echo "$found") <(echo "$listed") || true)
  gone=$(comm -13 <(echo "$found") <(echo "$listed") || true)
  if [ -n "$unlisted" ]; then
    echo "ERROR: $crate/tests has file(s) that $root does not list."
    echo "       Cargo never builds these, so their assertions never run:"
    echo "$unlisted" | sed 's/^/         /'
    fail=1
  fi
  if [ -n "$gone" ]; then
    echo "ERROR: $root lists file(s) that do not exist:"
    echo "$gone" | sed 's/^/         /'
    fail=1
  fi
done

for pkg in "${PACKAGES[@]}"; do
  manifest="$pkg/Cargo.toml"
  if [ ! -f "$manifest" ]; then
    echo "ERROR: $manifest does not exist; update PACKAGES in $0."
    fail=1
    continue
  fi

  # Declared paths: the value of every `path = "..."` under a [[test]] table.
  declared=$(awk '
    /^\[\[test\]\]/ { in_test = 1; next }
    /^\[/           { in_test = 0 }
    in_test && /^[[:space:]]*path[[:space:]]*=/ {
      match($0, /"[^"]+"/)
      print substr($0, RSTART + 1, RLENGTH - 2)
    }
  ' "$manifest" | sort)

  # Candidates: *.rs directly in the package root. `support/` and any other
  # subdirectory is shared helper code pulled in with `#[path]`, not a target.
  found=$(find "$pkg" -maxdepth 1 -name '*.rs' -type f -exec basename {} \; | sort)

  undeclared=$(comm -23 <(echo "$found") <(echo "$declared") || true)
  missing=$(comm -13 <(echo "$found") <(echo "$declared") || true)

  if [ -n "$undeclared" ]; then
    echo "ERROR: $pkg has test file(s) with no [[test]] entry in Cargo.toml."
    echo "       Cargo never builds these, so their assertions never run:"
    echo "$undeclared" | sed 's/^/         /'
    fail=1
  fi

  if [ -n "$missing" ]; then
    echo "ERROR: $manifest declares [[test]] path(s) that do not exist:"
    echo "$missing" | sed 's/^/         /'
    fail=1
  fi
done

if [ "$fail" -ne 0 ]; then
  exit 1
fi

echo "OK: every root-level test file in ${PACKAGES[*]} is declared, and every file of ${AGGREGATED[*]} is listed in its tests/it.rs."
