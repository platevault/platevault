#!/usr/bin/env bash
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
#
# Lint the en-GB UI catalogue copy with slopvac (spec 063 FR-030).
# slopvac does not read JSON, so the string values are written to a temporary
# Markdown file first. Only the categories that catch machine-written or
# malformed prose run: the full prose rule set targets documents, and flags
# normal UI labels ("Planned", "is running").
# Any finding fails the check unless scripts/catalog-copy-exceptions.tsv records
# its rule, message key and reason.
# Usage: scripts/check-catalog-copy.sh [catalog.json]   (needs slopvac on PATH)
set -euo pipefail
catalog="${1:-apps/desktop-ui/messages/en-GB.json}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
exceptions="${CATALOG_COPY_EXCEPTIONS:-$(dirname "$0")/catalog-copy-exceptions.tsv}"
python3 - "$catalog" "$work/copy.md" "$work/keys.json" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
items = [(k, v) for k, v in data.items() if not k.startswith("$") and isinstance(v, str)]
open(sys.argv[2], "w", encoding="utf-8").write("\n\n".join(v for _, v in items) + "\n")
# Each value starts on its own line; a value may span several lines.
starts, line = [], 1
for k, v in items:
    starts.append([line, k])
    line += v.count("\n") + 2
json.dump(starts, open(sys.argv[3], "w"))
PY
args=()
for c in ai-residue ai-tells-agentic ai-tells-content-shape ai-tells-figurative \
  ai-tells-formatting ai-tells-register ai-tells-structure prose-format \
  prose-promotion prose-inflation; do
  args+=(--category "$c")
done
slopvac lint "$work/copy.md" "${args[@]}" --offline --format json --out "$work/report.json" || true
python3 - "$work/report.json" "$work/keys.json" "$exceptions" <<'PY'
import bisect, json, sys
report, keys, exc = sys.argv[1:4]
starts = json.load(open(keys))
lines = [s[0] for s in starts]
allowed = set()
try:
    for row in open(exc, encoding="utf-8"):
        if row.strip() and not row.startswith("#"):
            rule, key, reason = row.rstrip("\n").split("\t", 2)
            if not reason.strip():
                sys.exit(f"exception without a reason: {rule} {key}")
            allowed.add((rule, key))
except FileNotFoundError:
    pass
bad = []
for doc in json.load(open(report))["documents"]:
    for f in doc["findings"]:
        key = starts[bisect.bisect_right(lines, f["line"]) - 1][1]
        if (f["rule_id"], key) not in allowed:
            bad.append(f"{key}: {f['rule_id']}: {f['message']}")
if bad:
    sys.exit("catalogue copy findings (fix them or record an exception):\n" + "\n".join(bad))
PY
