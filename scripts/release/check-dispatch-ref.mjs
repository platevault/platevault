#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Refuses a signed-build-check.yml dispatch unless it builds a commit of
// main, before any step that loads a signing secret runs. The build runs the
// checked-out scripts with both signing keys, so it may only build reviewed
// code. Two refs qualify, the ones release-candidate.yml signs with the same
// keys:
//   - refs/heads/main;
//   - a candidate tag refs/tags/rc/vX.Y.Z-rc.N.
// A ref name proves nothing on its own (anyone with push access can create
// a tag or branch), so the commit must also be an ancestor of main. The
// workflow runs this script from a checkout of main, never from the commit
// under test, so the commit cannot weaken its own check.
//
// Usage: node scripts/release/check-dispatch-ref.mjs <github.ref> <github.sha> [--main REV]
// REV defaults to HEAD, the checkout of main. Exit 0 when the dispatch may
// sign, 1 with an ::error:: line otherwise.
import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

const CANDIDATE_TAG = /^refs\/tags\/rc\/v\d+\.\d+\.\d+-rc\.\d+$/;

/** Whether `ref` (a full git ref) names a ref a signed dispatch may build. */
export function isReleaseRef(ref) {
  if (typeof ref !== 'string') return false;
  return ref === 'refs/heads/main' || CANDIDATE_TAG.test(ref);
}

/**
 * Checks a dispatch. Returns an error message, or '' when it may sign.
 * `cwd` is a git checkout holding main's history; `main` the rev of main in it.
 */
export function checkDispatch({ ref, sha, main = 'HEAD', cwd }) {
  if (!isReleaseRef(ref)) {
    return `refusing a signed build of '${ref || '(empty)'}': dispatch this workflow from main or an rc/vX.Y.Z-rc.N tag`;
  }
  if (typeof sha !== 'string' || !/^[0-9a-f]{40}$/.test(sha)) {
    return `refusing a signed build of '${ref}': '${sha || '(empty)'}' is not a full commit SHA`;
  }
  const result = spawnSync('git', ['merge-base', '--is-ancestor', sha, main], { cwd, encoding: 'utf8' });
  if (result.error) return `refusing a signed build of '${ref}': git failed: ${result.error.message}`;
  if (result.status !== 0) {
    return `refusing a signed build of '${ref}': ${sha} is not a commit of main`;
  }
  return '';
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  let main = 'HEAD';
  const positional = [];
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === '--main') main = args[++i];
    else positional.push(args[i]);
  }
  const [ref = '', sha = ''] = positional;
  const problem = checkDispatch({ ref, sha, main });
  if (problem) {
    console.error(`::error::${problem}`);
    process.exit(1);
  }
  console.log(`ok: ${ref} at ${sha} is a commit of main`);
}
