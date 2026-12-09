#!/usr/bin/env bash
# Re-run the whole J40 S3 probe. Needs `pnpm install` in the repo and a desktop-ui dev server:
#   (cd apps/desktop-ui && pnpm exec vite --host 127.0.0.1 --port 5191 --strictPort)
# Output goes to CONTRAST_OUT (default: the evidence folder above this script).
set -euo pipefail
cd "$(dirname "$0")"
for s in audit p7 p8 p9 p11 p12 other; do echo "== $s"; node "$s.mjs" > /dev/null; done
python3 report.py
