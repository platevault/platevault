#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Uploads the staged release assets of every build leg to one GitHub release,
// without ever deleting or replacing an asset already on it. Re-running it is
// safe: an asset already on the release with the same bytes (its sha256
// digest, or its downloaded bytes when GitHub has no digest for it) is
// skipped, a missing one is uploaded, and one with other bytes stops the run
// before anything is uploaded, leaving the release as it was. A conflicting
// or half-uploaded asset is for a person to inspect; this script never
// removes it.
//
// Before it reads or writes the release, it checks that every platform's
// assets are there: one directory per leg, each holding exactly one of each
// updater payload UPDATER_BUNDLES lists for that OS (the Windows MSI and NSIS
// installer, unsigned while Windows signing is off; the macOS .app.tar.gz;
// the Linux AppImage, deb and rpm), each nonempty with a nonempty .sig, and
// the macOS .dmg. A retry whose other legs' files expired fails here, with no
// release write.
//
// The release's title and notes belong to the caller that created it
// (release-please.yml, release-candidate.yml). This script uploads assets
// only: it never edits the title, the notes or any other release field, so a
// retry cannot overwrite a maintainer's edit.
//
// Usage:
//   node scripts/release/upload-release-assets.mjs --tag TAG --repo OWNER/NAME \
//     --leg linux=DIR --leg darwin=DIR --leg windows=DIR
// Each DIR is searched recursively; every file in it is one asset, named by
// its file name. Two files with one name fail the run.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { basename, join } from 'node:path';
import { pathToFileURL } from 'node:url';

import { UPDATER_BUNDLES } from '../assemble-updater-manifest.mjs';

/** The legs a complete release has, by UPDATER_BUNDLES os. */
export const LEGS = ['linux', 'darwin', 'windows'];
/** Assets a leg ships besides its updater payloads and their .sig files. */
const EXTRA = { darwin: ['.dmg'], linux: [], windows: [] };

const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex');

/** Every file under `dirs`, by asset name: Map name -> { path, sha256 }. */
export function collectLocal(dirs) {
  const files = new Map();
  const walk = (path) => {
    if (statSync(path).isDirectory()) {
      for (const entry of readdirSync(path).sort()) walk(join(path, entry));
      return;
    }
    const name = basename(path);
    if (files.has(name)) throw new Error(`two staged files are named ${name}: ${files.get(name).path} and ${path}`);
    files.set(name, { path, sha256: sha256(readFileSync(path)) });
  };
  for (const dir of dirs) walk(dir);
  if (files.size === 0) throw new Error('no staged assets to upload');
  return files;
}

/**
 * The problems with a set of legs, each { os: dir }: a missing leg, or a
 * leg without exactly one nonempty file per expected asset. [] when the set
 * is complete.
 */
export function checkLegs(legs) {
  const problems = [];
  for (const os of LEGS) {
    const dir = legs[os];
    if (!dir) {
      problems.push(`no staged assets for the ${os} leg`);
      continue;
    }
    let files;
    try {
      files = [...collectLocal([dir]).entries()];
    } catch (error) {
      problems.push(`${os} leg (${dir}): ${error.message}`);
      continue;
    }
    const nonempty = (name) => {
      const entry = files.find(([n]) => n === name);
      return entry && statSync(entry[1].path).size > 0;
    };
    const want = [...UPDATER_BUNDLES.filter((row) => row.os === os).map((row) => row.suffix), ...EXTRA[os]];
    for (const suffix of want) {
      const matches = files.map(([name]) => name).filter((name) => name.endsWith(suffix));
      if (matches.length !== 1) {
        problems.push(`${os} leg: expected one *${suffix}, found ${matches.length}${matches.length ? ` (${matches.join(', ')})` : ''}`);
        continue;
      }
      const [name] = matches;
      if (!nonempty(name)) problems.push(`${os} leg: ${name} is empty`);
      if (!EXTRA[os].includes(suffix) && !nonempty(`${name}.sig`)) problems.push(`${os} leg: ${name} has no nonempty ${name}.sig`);
    }
  }
  return problems;
}

/**
 * What to do with each local asset, given the release's assets
 * ({ id, name, state, digest }). `fetchBytes(id)` reads an asset that has no
 * digest. Returns { upload: [path], skip: [name], conflicts: [message] }.
 */
export function plan(local, remote, fetchBytes) {
  const byName = new Map(remote.map((asset) => [asset.name, asset]));
  const result = { upload: [], skip: [], conflicts: [] };
  for (const [name, { path, sha256: want }] of [...local].sort(([a], [b]) => a.localeCompare(b))) {
    const asset = byName.get(name);
    if (!asset) {
      result.upload.push(path);
      continue;
    }
    if (asset.state && asset.state !== 'uploaded') {
      result.conflicts.push(`${name} is on the release in state '${asset.state}' (an interrupted upload); inspect and remove it by hand, then re-run`);
      continue;
    }
    const have = typeof asset.digest === 'string' && asset.digest.startsWith('sha256:')
      ? asset.digest.slice('sha256:'.length)
      : sha256(fetchBytes(asset.id));
    if (have === want) result.skip.push(name);
    else result.conflicts.push(`${name} is already on the release with other bytes (sha256 ${have}, staged ${want}); it is left as it is`);
  }
  return result;
}

function gh(args, options = {}) {
  const result = spawnSync('gh', args, { maxBuffer: 4 * 1024 ** 3, ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`gh ${args.slice(0, 2).join(' ')} failed: ${String(result.stderr).trim()}`);
  return result.stdout;
}

// The release is a draft until every asset is on it, and `releases/tags/TAG`
// finds published releases only, so look the tag up in the list, which has drafts.
function getRelease(repo, tag) {
  const lines = String(gh(['api', '--paginate', `repos/${repo}/releases?per_page=100`, '--jq', '.[] | {id, tag_name, draft} | @json'], { encoding: 'utf8' }));
  const matches = lines.split('\n').filter((line) => line.trim() !== '').map((line) => JSON.parse(line)).filter((release) => release.tag_name === tag);
  if (matches.length !== 1) throw new Error(`expected one release for ${tag}, found ${matches.length}`);
  return matches[0];
}

function listAssets(repo, id) {
  const lines = String(gh(['api', '--paginate', `repos/${repo}/releases/${id}/assets?per_page=100`, '--jq', '.[] | @json'], { encoding: 'utf8' }));
  return lines.split('\n').filter((line) => line.trim() !== '').map((line) => JSON.parse(line));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  let tag;
  let repo;
  const legs = {};
  try {
    for (let i = 0; i < args.length; i += 1) {
      if (args[i] === '--tag') tag = args[++i];
      else if (args[i] === '--repo') repo = args[++i];
      else if (args[i] === '--leg') {
        const m = /^(linux|darwin|windows)=(.+)$/.exec(args[++i] ?? '');
        if (!m || legs[m[1]]) throw new Error(`--leg wants one of linux=DIR, darwin=DIR, windows=DIR once each, got ${args[i]}`);
        legs[m[1]] = m[2];
      } else throw new Error(`unknown argument ${args[i]}`);
    }
    if (!tag || !repo) throw new Error('usage: upload-release-assets.mjs --tag TAG --repo OWNER/NAME --leg linux=DIR --leg darwin=DIR --leg windows=DIR');
    // Every check that needs no network runs before the release is read.
    const problems = checkLegs(legs);
    if (problems.length > 0) {
      for (const message of problems) console.error(`::error::${message}`);
      throw new Error(`touched nothing on ${tag}: the staged assets are not the complete platform set`);
    }
    const local = collectLocal(LEGS.map((os) => legs[os]));
    const release = getRelease(repo, tag);
    const fetchBytes = (id) => gh(['api', '-H', 'Accept: application/octet-stream', `repos/${repo}/releases/assets/${id}`]);
    const { upload, skip, conflicts } = plan(local, listAssets(repo, release.id), fetchBytes);
    for (const name of skip) console.log(`already on ${tag} with the same bytes: ${name}`);
    if (conflicts.length > 0) {
      for (const message of conflicts) console.error(`::error::${message}`);
      console.error(`::error::touched nothing on ${tag}: ${conflicts.length} conflicting asset(s)`);
      process.exit(1);
    }
    // A published release is read-only: with immutable releases GitHub refuses
    // the write, and before that it would change what clients already read. A
    // re-run against a complete published release is a no-op.
    if (release.draft !== true) {
      if (upload.length === 0) {
        console.log(`${tag} is published and has every asset; nothing to upload`);
        process.exit(0);
      }
      console.error(`::error::touched nothing on ${tag}: it is published, so ${upload.length} missing asset(s) cannot be added`);
      process.exit(1);
    }
    if (upload.length > 0) {
      for (const path of upload) console.log(`uploading ${basename(path)}`);
      // No --clobber: an asset that appeared since the listing fails the
      // upload rather than being replaced.
      gh(['release', 'upload', tag, ...upload, '--repo', repo], { stdio: ['ignore', 'inherit', 'inherit'] });
    }
    console.log(`${tag}: ${upload.length} uploaded, ${skip.length} already present`);
  } catch (error) {
    console.error(`::error::${error.message}`);
    process.exit(1);
  }
}
