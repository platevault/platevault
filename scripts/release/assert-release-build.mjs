#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Fails a release or release-candidate build that would ship as a dev build.
//
// Every build is a dev build (it shows its git sha and is never offered a
// release) unless PV_RELEASE_BUILD=1 was set when it compiled. A release that
// forgets the flag would ship installers that never update, so the release
// workflows run this twice:
//   - before building, with no files: PV_RELEASE_BUILD must be exactly "1";
//   - after building, with the built executables: each must carry the
//     `pv-build-kind:release:marker` string that build_identity.rs embeds, and
//     none may carry the dev one.
//
// Usage: node scripts/release/assert-release-build.mjs [<executable>...]
// Exit 0 when the build is a release build; exit 1 with an ::error:: line.
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export const RELEASE_MARKER = 'pv-build-kind:release:marker';
export const DEV_MARKER = 'pv-build-kind:dev:marker';

/** Problems with the build environment, as messages; empty when it is a release. */
export function envProblems(env) {
  return env.PV_RELEASE_BUILD === '1'
    ? []
    : [`PV_RELEASE_BUILD is ${JSON.stringify(env.PV_RELEASE_BUILD ?? null)}, not "1": this build would ship as a dev build and never update`];
}

/** Problems with one executable's bytes, as messages; empty when it is a release build. */
export function binaryProblems(name, bytes) {
  const problems = [];
  if (bytes.includes(DEV_MARKER)) problems.push(`${name} is marked as a dev build`);
  if (!bytes.includes(RELEASE_MARKER)) problems.push(`${name} does not carry the release build marker`);
  return problems;
}

function main(argv, env) {
  const problems = envProblems(env);
  for (const file of argv) problems.push(...binaryProblems(file, readFileSync(file)));
  for (const p of problems) console.log(`::error::${p}`);
  return problems.length === 0 ? 0 : 1;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  process.exit(main(process.argv.slice(2), process.env));
}
