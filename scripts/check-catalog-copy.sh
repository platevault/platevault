#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Lint the en-GB UI catalogue copy with slopvac (spec 063 FR-030).
# slopvac does not read JSON, so the string values are written to a temporary
# Markdown file first. Only the categories that catch machine-written or
# malformed prose run: the full prose rule set targets documents, and flags
# normal UI labels ("Planned", "is running").
# Usage: scripts/check-catalog-copy.sh [catalog.json]   (needs slopvac on PATH)
set -euo pipefail
catalog="${1:-apps/desktop-ui/messages/en-GB.json}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
python3 - "$catalog" "$work/copy.md" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
values = [v for k, v in data.items() if not k.startswith("$") and isinstance(v, str)]
open(sys.argv[2], "w", encoding="utf-8").write("\n\n".join(values) + "\n")
PY
args=()
for c in ai-residue ai-tells-agentic ai-tells-content-shape ai-tells-figurative \
  ai-tells-formatting ai-tells-register ai-tells-structure prose-format \
  prose-promotion prose-inflation; do
  args+=(--category "$c")
done
slopvac lint "$work/copy.md" "${args[@]}" --offline
