#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Refuses a signed-build-check.yml dispatch from any ref but a release ref,
// before any step that loads a signing secret runs. The build runs the
// checked-out scripts with both signing keys, so it may only build reviewed
// code: main, an rc/* branch, or an rc/v* candidate tag (the refs
// release-candidate.yml already builds with the same keys).
//
// Usage: node scripts/release/check-dispatch-ref.mjs <github.ref>
// Exit 0 for a release ref, 1 with an ::error:: line for any other.
import { pathToFileURL } from 'node:url';

/** The refs a signed dispatch may build, as full git refs. */
export function isReleaseRef(ref) {
  if (typeof ref !== 'string') return false;
  if (ref === 'refs/heads/main') return true;
  if (/^refs\/heads\/rc\/[^\s]+$/.test(ref)) return true;
  return /^refs\/tags\/rc\/v[^\s]+$/.test(ref);
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const ref = process.argv[2] ?? '';
  if (!isReleaseRef(ref)) {
    console.error(`::error::refusing a signed build of '${ref || '(empty)'}': dispatch this workflow from main, an rc/* branch or an rc/v* tag`);
    process.exit(1);
  }
  console.log(`ok: ${ref} is a release ref`);
}
