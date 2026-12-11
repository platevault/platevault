#!/usr/bin/env bash
# Tests for decide-lanes.sh. Run: bash scripts/ci/test-decide-lanes.sh
set -u
here=$(cd "$(dirname "$0")" && pwd)
fail=0
check() { # name csv expected-lines (space separated k=v)
  local name=$1 csv=$2 want=$3 got
  got=$(bash "$here/decide-lanes.sh" "$csv" 2>/dev/null | tr '\n' ' ' | sed 's/ $//')
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name: got [$got] want [$want]"; fail=1; fi
}
check unknown-alone 'Dockerfile' 'rust=true frontend=true frontend_full=false docs_only=false unknown=true'
check unknown-plus-doc 'README.md,Dockerfile' 'rust=true frontend=true frontend_full=false docs_only=false unknown=true'
check doc-alone 'README.md' 'rust=false frontend=false frontend_full=false docs_only=true unknown=false'
check nextest-alone '.config/nextest.toml' 'rust=true frontend=false frontend_full=false docs_only=false unknown=false'
check rust-plus-doc 'crates/a/src/lib.rs,README.md' 'rust=true frontend=false frontend_full=false docs_only=false unknown=false'
check shared-script 'scripts/ci/x.sh' 'rust=true frontend=true frontend_full=true docs_only=false unknown=false'
exit $fail
