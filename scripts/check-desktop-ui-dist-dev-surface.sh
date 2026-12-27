#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Asserts the developer surfaces are absent from a release build of the
# desktop-ui bundle (default: apps/desktop-ui/dist).
#
# `/design-system` is registered only when `import.meta.env.DEV` is true
# (apps/desktop-ui/src/routes.tsx), so Vite drops the route and its lazy page
# from a production build. The string "/design-system" itself stays in the
# bundle as a key of the route search contract (src/lib/route-contract.ts), so
# a plain grep for it would fail every clean build. This checks the three
# artefacts that only a registered dev page leaves behind instead:
#   1. a route registration `path:"/design-system"`
#   2. the page's specimen copy ("design-system sample")
#   3. a design-system chunk file name
# and the old `/dev/(contracts|settings)` route strings.
#
# Exit 0 needs a positive reading: a missing dist, or one with no JS under
# assets/, is a violation, not absence.
#
# shortcut: the markers are the strings today's page leaves; rename one and
# the mutation test (scripts/ci/test-check-desktop-ui-dist-dev-surface.sh)
# still passes while a real leak slips through. Revisit if the page changes.

set -euo pipefail

DIST="${1:-$(dirname "$0")/../apps/desktop-ui/dist}"
FAILED=0
fail() {
  echo "FAIL: $*" >&2
  FAILED=1
}

if [ ! -d "$DIST/assets" ] || [ -z "$(find "$DIST/assets" -name "*.js" -print -quit)" ]; then
  echo "FAIL: $DIST has no assets/*.js, so no bundle was observed" >&2
  exit 1
fi

if grep -rqE '/dev/(contracts|settings)' "$DIST"; then
  fail "a /dev/ route string survived into the release bundle"
fi
if grep -rqE 'path:[[:space:]]*"/design-system"' "$DIST"; then
  fail "the /design-system route is registered in the release bundle"
fi
if grep -rq 'design-system sample' "$DIST"; then
  fail "the design-system page specimen copy is in the release bundle"
fi
if [ -n "$(find "$DIST" -iname '*design-system*')" ]; then
  fail "a design-system chunk is in the release bundle"
fi

if [ "$FAILED" -ne 0 ]; then
  echo "desktop-ui dev surface gate: BLOCKED" >&2
  exit 1
fi
echo "desktop-ui dev surface gate: pass ($DIST)"
