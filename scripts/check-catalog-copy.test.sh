#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Self-test for check-catalog-copy.sh: a new warning must fail, an en dash must
# fail, and a recorded exception must pass.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
echo '{"a":"PlateVault never moves it.","b":"Fine."}' > "$t/warn.json"
echo '{"a":"Coverage 25%–90%."}' > "$t/dash.json"
: > "$t/none.tsv"
printf 'core:ai-tells-structure.negative-guarantee-core\ta\tbecause\n' > "$t/ok.tsv"
CATALOG_COPY_EXCEPTIONS="$t/none.tsv" "$here/check-catalog-copy.sh" "$t/warn.json" 2>/dev/null && { echo "unexcused warning passed"; exit 1; }
CATALOG_COPY_EXCEPTIONS="$t/none.tsv" "$here/check-catalog-copy.sh" "$t/dash.json" 2>/dev/null && { echo "en dash passed"; exit 1; }
CATALOG_COPY_EXCEPTIONS="$t/ok.tsv" "$here/check-catalog-copy.sh" "$t/warn.json" >/dev/null
echo ok
