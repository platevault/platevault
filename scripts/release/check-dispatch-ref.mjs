#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Resolves the candidate a signed-build-check.yml run builds, and refuses it
// unless it is a commit of main, before any step that loads a signing secret
// runs. The build runs the checked-out scripts with both signing keys, so it
// may only build reviewed code.
//
// The workflow runs on repository_dispatch only, so GitHub always loads its
// definition (and this script) from the default branch: a stale branch's
// older copy of the workflow can never run. The candidate is data from the
// dispatch's client_payload, never a ref the workflow runs from. Three forms
// qualify:
//   - `main` (or refs/heads/main): the tip of main;
//   - a candidate tag `rc/vX.Y.Z-rc.N` (or refs/tags/rc/vX.Y.Z-rc.N), the tags
//     release-candidate.yml signs with the same keys;
//   - a full 40-hex commit SHA.
// A name proves nothing on its own (anyone with push access can create a tag),
// so whichever form, the resolved commit must be an ancestor of main. The
// workflow builds exactly that resolved SHA.
//
// Usage: node scripts/release/check-dispatch-ref.mjs <candidate> [--main REV]
// REV defaults to HEAD, the guard's checkout of main. Exit 0 and print the
// resolved SHA alone on stdout when the candidate may be signed; exit 1 with
// an ::error:: line otherwise.
import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

const CANDIDATE_TAG = /^(?:refs\/tags\/)?(rc\/v\d+\.\d+\.\d+-rc\.\d+)$/;
const FULL_SHA = /^[0-9a-f]{40}$/;

/**
 * The git rev a candidate names, or '' when it is not one of the accepted
 * forms: 'refs/heads/main' for main, 'refs/tags/rc/...' for a candidate tag,
 * or the SHA itself.
 */
export function candidateRev(candidate) {
  if (typeof candidate !== 'string') return '';
  if (candidate === 'main' || candidate === 'refs/heads/main') return 'refs/heads/main';
  const tag = CANDIDATE_TAG.exec(candidate);
  if (tag) return `refs/tags/${tag[1]}`;
  if (FULL_SHA.test(candidate)) return candidate;
  return '';
}

/**
 * Resolves and checks a candidate. Returns { sha } when it may be signed, or
 * { error }. `cwd` is a git checkout holding main's history and tags; `main`
 * the rev of main in it, which `refs/heads/main` also resolves to.
 */
export function resolveCandidate({ candidate, main = 'HEAD', cwd }) {
  const shown = candidate || '(empty)';
  const rev = candidateRev(candidate);
  if (!rev) {
    return { error: `refusing a signed build of '${shown}': give main, an rc/vX.Y.Z-rc.N tag or a full commit SHA` };
  }
  const git = (...args) => spawnSync('git', args, { cwd, encoding: 'utf8' });
  const target = rev === 'refs/heads/main' ? main : rev;
  const parsed = git('rev-parse', '--verify', '--quiet', `${target}^{commit}`);
  if (parsed.error) return { error: `refusing a signed build of '${shown}': git failed: ${parsed.error.message}` };
  const sha = parsed.stdout.trim();
  if (parsed.status !== 0 || !FULL_SHA.test(sha)) {
    return { error: `refusing a signed build of '${shown}': it names no commit here` };
  }
  const ancestor = git('merge-base', '--is-ancestor', sha, main);
  if (ancestor.error) return { error: `refusing a signed build of '${shown}': git failed: ${ancestor.error.message}` };
  if (ancestor.status !== 0) return { error: `refusing a signed build of '${shown}': ${sha} is not a commit of main` };
  return { sha };
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  let main = 'HEAD';
  const positional = [];
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === '--main') main = args[++i];
    else positional.push(args[i]);
  }
  if (positional.length !== 1) {
    console.error('::error::usage: check-dispatch-ref.mjs <candidate> [--main REV]');
    process.exit(1);
  }
  const { sha, error } = resolveCandidate({ candidate: positional[0], main });
  if (error) {
    console.error(`::error::${error}`);
    process.exit(1);
  }
  console.error(`ok: ${positional[0]} is ${sha}, a commit of main`);
  console.log(sha);
}
