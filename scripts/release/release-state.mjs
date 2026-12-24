#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Reads a GitHub release, draft or published, and checks a published one is
// complete. Writes nothing: release-write.mjs and upload-release-assets.mjs
// write, and each re-reads the release with readRelease immediately before.
//
// A published release is read-only (docs/release/release-candidates.md). A
// job re-run against one checks it instead of writing to it: complete is a
// success, and anything missing is a failure, so a release/rc verdict never
// goes green over a candidate clients cannot install.
//
// Usage, in a workflow step with an id:
//   node scripts/release/release-state.mjs check --repo OWNER/NAME --tag TAG
// writes draft=true|false to $GITHUB_OUTPUT. A draft exits 0; a published
// release exits 0 only when every required asset is on it and its latest.json
// announces the tag's version and names only assets on the release.
import { spawnSync } from 'node:child_process';
import { appendFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

import { platformKeys, UPDATER_BUNDLES } from '../assemble-updater-manifest.mjs';

export const MANIFEST_ASSET = 'latest.json';

/** Installers a release carries that are not updater payloads. */
const OTHER_INSTALLERS = ['_aarch64.dmg'];

export function gh(args, options = {}) {
  const result = spawnSync('gh', args, { maxBuffer: 4 * 1024 ** 3, ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`gh ${args.slice(0, 2).join(' ')} failed: ${String(result.stderr).trim()}`);
  return result.stdout;
}

/**
 * The release for `tag`, read now: { id, tag_name, draft, assets: [{ id,
 * name, state, digest }] }. `releases/tags/TAG` finds published releases
 * only, so the tag is looked up in the list, which has drafts.
 */
export function readRelease(repo, tag) {
  const jq = '.[] | {id, tag_name, draft, assets: [.assets[] | {id, name, state, digest}]} | @json';
  const lines = String(gh(['api', '--paginate', `repos/${repo}/releases?per_page=100`, '--jq', jq], { encoding: 'utf8' }));
  const matches = lines.split('\n').filter((line) => line.trim() !== '').map((line) => JSON.parse(line)).filter((release) => release.tag_name === tag);
  if (matches.length !== 1) throw new Error(`expected one release for ${tag}, found ${matches.length}`);
  return matches[0];
}

/** The version a release tag names: `vX.Y.Z` or `rc/vX.Y.Z-rc.N`. */
export function tagVersion(tag) {
  const match = /^(?:rc\/)?v(\d+\.\d+\.\d+(?:-rc\.\d+)?)$/.exec(tag);
  if (!match) throw new Error(`${tag} is not a vX.Y.Z or rc/vX.Y.Z-rc.N tag`);
  return match[1];
}

/**
 * What a published release lacks, from its asset names: latest.json, each
 * UPDATER_BUNDLES payload with its .sig, and the other installers. [] when
 * none is missing.
 */
export function missingAssets(names) {
  const problems = [];
  if (!names.includes(MANIFEST_ASSET)) problems.push(`no ${MANIFEST_ASSET}`);
  for (const suffix of [...UPDATER_BUNDLES.map((row) => row.suffix), ...OTHER_INSTALLERS]) {
    const matches = names.filter((name) => name.endsWith(suffix));
    if (matches.length !== 1) {
      problems.push(`expected one *${suffix}, found ${matches.length}`);
      continue;
    }
    if (!OTHER_INSTALLERS.includes(suffix) && !names.includes(`${matches[0]}.sig`)) problems.push(`${matches[0]} has no .sig`);
  }
  return problems;
}

/**
 * What is wrong with a published release's latest.json. [] when it is sound:
 * it announces `version`, and every platform key UPDATER_BUNDLES requires
 * (the keys assemble-updater-manifest.mjs writes) has a nonempty signature
 * and a URL that is an asset of this release, `repo` at `tag`, with its own
 * .sig asset beside it.
 */
export function manifestProblems(text, version, names, repo, tag) {
  let manifest;
  try {
    manifest = JSON.parse(text);
  } catch {
    return [`${MANIFEST_ASSET} is not JSON`];
  }
  const problems = [];
  if (manifest?.version !== version) problems.push(`${MANIFEST_ASSET} announces ${manifest?.version}, not ${version}`);
  const base = `https://github.com/${repo}/releases/download/${tag}/`;
  for (const key of UPDATER_BUNDLES.flatMap(platformKeys)) {
    const entry = manifest?.platforms?.[key];
    if (!entry) {
      problems.push(`${MANIFEST_ASSET} has no ${key} entry`);
      continue;
    }
    if (typeof entry.signature !== 'string' || entry.signature.trim() === '') problems.push(`${MANIFEST_ASSET} ${key} has no signature`);
    const url = String(entry.url ?? '');
    let name;
    try {
      name = url.startsWith(base) ? decodeURIComponent(url.slice(base.length)) : undefined;
    } catch {
      name = undefined;
    }
    if (name === undefined || !names.includes(name)) {
      problems.push(`${MANIFEST_ASSET} ${key} points at ${url}, which is not an asset of this release`);
    } else if (!names.includes(`${name}.sig`)) {
      problems.push(`${MANIFEST_ASSET} ${key} points at ${name}, which has no .sig asset`);
    }
  }
  return problems;
}

/** The problems with a published release; [] when it is complete. */
export function publishedProblems(repo, release) {
  const names = release.assets.filter((asset) => asset.state === undefined || asset.state === 'uploaded').map((asset) => asset.name);
  const problems = missingAssets(names);
  const manifest = release.assets.find((asset) => asset.name === MANIFEST_ASSET);
  if (manifest) {
    const text = String(gh(['api', '-H', 'Accept: application/octet-stream', `repos/${repo}/releases/assets/${manifest.id}`], { encoding: 'utf8' }));
    problems.push(...manifestProblems(text, tagVersion(release.tag_name), names, repo, release.tag_name));
  }
  return problems;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [command, ...args] = process.argv.slice(2);
  let repo;
  let tag;
  try {
    for (let i = 0; i < args.length; i += 1) {
      if (args[i] === '--repo') repo = args[++i];
      else if (args[i] === '--tag') tag = args[++i];
      else throw new Error(`unknown argument ${args[i]}`);
    }
    if (command !== 'check' || !repo || !tag) throw new Error('usage: release-state.mjs check --repo OWNER/NAME --tag TAG');
    const release = readRelease(repo, tag);
    if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `draft=${release.draft === true}\n`);
    if (release.draft === true) {
      console.log(`${tag} is a draft`);
      process.exit(0);
    }
    const problems = publishedProblems(repo, release);
    if (problems.length > 0) {
      for (const problem of problems) console.error(`::error::${tag} is published but incomplete: ${problem}`);
      process.exit(1);
    }
    console.log(`${tag} is published and complete; it is read-only, so nothing is written`);
  } catch (error) {
    console.error(`::error::${error.message}`);
    process.exit(1);
  }
}
