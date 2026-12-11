#!/usr/bin/env bash
# Decide the CI lanes from the changed-file list (comma-separated, as
# dorny/paths-filter `list-files: csv` emits). Every file is classified on its
# own; a file no rule recognises forces rust+frontend (fail closed), whatever
# else changed. Keep the patterns in step with the filters in ci.yml.
# Prints rust=, frontend=, frontend_full=, docs_only=, unknown= lines.
set -euo pipefail

rust=false frontend=false full=false docs=false unknown=false

IFS=',' read -r -a files <<<"${1:-}"
for f in "${files[@]}"; do
  [ -n "$f" ] || continue
  known=false
  case "$f" in
  # shared drivers: both lanes, full frontend
  justfile | scripts/* | .github/workflows/ci.yml)
    rust=true frontend=true full=true known=true ;;
  esac
  case "$f" in
  # `.config/nextest.toml` sets the Rust test profile (retries, JUnit).
  Cargo.toml | */Cargo.toml | Cargo.lock | .config/nextest.toml)
    rust=true known=true ;;
  crates/* | apps/desktop/src-tauri/* | tests/* | *.rs | assets/seed/*)
    rust=true known=true ;;
  esac
  case "$f" in
  package.json | */package.json | pnpm-lock.yaml)
    frontend=true full=true known=true ;;
  apps/desktop/vitest.config.ts | apps/desktop/vite.config.ts | apps/desktop/vitest.setup.ts | \
    apps/desktop/tsconfig*.json | apps/desktop/src/styles/* | apps/desktop/messages/* | packages/*)
    frontend=true full=true known=true ;;
  apps/desktop/src/* | apps/desktop-ui/* | apps/desktop/public/* | apps/desktop/index.html | \
    *.ts | *.tsx | *.css)
    frontend=true known=true ;;
  esac
  case "$f" in
  docs/* | e2e-agentic-test/* | specs/* | *.md | .apm/* | PRODUCT.md | CLAUDE.md | AGENTS.md)
    docs=true known=true ;;
  esac
  if [ "$known" = false ]; then
    echo "::notice::No path filter recognises '$f'; running both lanes rather than assuming it is inert." >&2
    unknown=true rust=true frontend=true
  fi
done

docs_only=false
if [ "$rust" = false ] && [ "$frontend" = false ] && [ "$docs" = true ]; then
  docs_only=true
fi
printf 'rust=%s\nfrontend=%s\nfrontend_full=%s\ndocs_only=%s\nunknown=%s\n' \
  "$rust" "$frontend" "$full" "$docs_only" "$unknown"
