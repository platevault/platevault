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
// Usage:
//   node scripts/release/upload-release-assets.mjs --tag TAG --repo OWNER/NAME <dir>...
// Each <dir> is searched recursively; every file in it is one asset, named by
// its file name. Two files with one name fail the run.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { basename, join } from 'node:path';
import { pathToFileURL } from 'node:url';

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

function listAssets(repo, tag) {
  const id = String(gh(['api', `repos/${repo}/releases/tags/${tag}`, '--jq', '.id'], { encoding: 'utf8' })).trim();
  const lines = String(gh(['api', '--paginate', `repos/${repo}/releases/${id}/assets?per_page=100`, '--jq', '.[] | @json'], { encoding: 'utf8' }));
  return lines.split('\n').filter((line) => line.trim() !== '').map((line) => JSON.parse(line));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  let tag;
  let repo;
  const dirs = [];
  try {
    for (let i = 0; i < args.length; i += 1) {
      if (args[i] === '--tag') tag = args[++i];
      else if (args[i] === '--repo') repo = args[++i];
      else dirs.push(args[i]);
    }
    if (!tag || !repo || dirs.length === 0) throw new Error('usage: upload-release-assets.mjs --tag TAG --repo OWNER/NAME <dir>...');
    const local = collectLocal(dirs);
    const fetchBytes = (id) => gh(['api', '-H', 'Accept: application/octet-stream', `repos/${repo}/releases/assets/${id}`]);
    const { upload, skip, conflicts } = plan(local, listAssets(repo, tag), fetchBytes);
    for (const name of skip) console.log(`already on ${tag} with the same bytes: ${name}`);
    if (conflicts.length > 0) {
      for (const message of conflicts) console.error(`::error::${message}`);
      console.error(`::error::uploaded nothing to ${tag}: ${conflicts.length} conflicting asset(s)`);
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
