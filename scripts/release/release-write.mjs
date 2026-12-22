#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Every release write the release workflows make, each one only while the
// release is a draft. The release is read again immediately before each
// mutation (upload, asset delete, notes edit, publish); a saved job output
// never authorizes a write. A release found published stops the run with a
// non-zero exit and no write, so a maintainer publishing the draft from the
// UI while a job runs ends that job instead of changing the public release.
//
// Accepted gap: the read and the write are two API calls, so a publish in
// the sub-second window between them is not caught here. Once immutable
// releases are on, GitHub refuses that write itself
// (docs/release/release-candidates.md).
//
// Nothing is replaced: an upload never clobbers. A draft's own asset with
// other bytes, from an interrupted earlier run, is deleted explicitly after a
// fresh draft check, then uploaded again after another.
//
// Usage:
//   node scripts/release/release-write.mjs upload --repo R --tag T FILE...
//   node scripts/release/release-write.mjs notes --repo R --tag T --notes-file F
//   node scripts/release/release-write.mjs publish --repo R --tag T --prerelease
//   node scripts/release/release-write.mjs publish --repo R --tag T --stable
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { basename } from 'node:path';
import { pathToFileURL } from 'node:url';

import { gh, readRelease, tagVersion } from './release-state.mjs';

/** The release, read now; throws unless it is still a draft. */
function draftNow(repo, tag) {
  const release = readRelease(repo, tag);
  if (release.draft !== true) throw new Error(`${tag} is published, so it is read-only: nothing was written`);
  return release;
}

/** -1, 0 or 1 for two X.Y.Z versions. */
export function compareStable(left, right) {
  const parse = (version) => version.split('.').map((part) => BigInt(part));
  const [a, b] = [parse(left), parse(right)];
  for (let i = 0; i < 3; i += 1) if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1;
  return 0;
}

/**
 * Whether publishing stable `tag` should make it GitHub's latest release:
 * not when the release `releases/latest` serves now is newer, so a late retry
 * of an older release never moves releases/latest/download/latest.json back.
 */
function becomesLatest(repo, tag) {
  const result = latestTag(repo);
  if (result === null) return true;
  return compareStable(tagVersion(tag), tagVersion(result)) >= 0;
}

/** The tag `releases/latest` serves, or null when there is no release yet. */
function latestTag(repo) {
  try {
    return String(gh(['api', `repos/${repo}/releases/latest`, '--jq', '.tag_name'], { encoding: 'utf8' })).trim() || null;
  } catch (error) {
    if (/HTTP 404|Not Found/.test(error.message)) return null;
    throw error;
  }
}

function upload(repo, tag, files) {
  for (const file of files) {
    const name = basename(file);
    const want = createHash('sha256').update(readFileSync(file)).digest('hex');
    const existing = draftNow(repo, tag).assets.find((asset) => asset.name === name);
    if (existing && existing.state === 'uploaded' && existing.digest === `sha256:${want}`) {
      console.log(`${name} is already on ${tag} with the same bytes`);
      continue;
    }
    if (existing) {
      draftNow(repo, tag);
      console.log(`deleting the draft's own earlier ${name} (other bytes or an interrupted upload)`);
      gh(['api', '-X', 'DELETE', `repos/${repo}/releases/assets/${existing.id}`]);
    }
    draftNow(repo, tag);
    // No --clobber: an asset that appeared since the read fails the upload.
    gh(['release', 'upload', tag, file, '--repo', repo], { stdio: ['ignore', 'inherit', 'inherit'] });
    console.log(`uploaded ${name} to ${tag}`);
  }
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [command, ...args] = process.argv.slice(2);
  let repo;
  let tag;
  let notesFile;
  let kind;
  const files = [];
  try {
    for (let i = 0; i < args.length; i += 1) {
      if (args[i] === '--repo') repo = args[++i];
      else if (args[i] === '--tag') tag = args[++i];
      else if (args[i] === '--notes-file') notesFile = args[++i];
      else if (args[i] === '--prerelease' || args[i] === '--stable') kind = args[i].slice(2);
      else if (args[i].startsWith('--')) throw new Error(`unknown argument ${args[i]}`);
      else files.push(args[i]);
    }
    if (!repo || !tag) throw new Error('usage: release-write.mjs upload|notes|publish --repo OWNER/NAME --tag TAG ...');
    if (command === 'upload' && files.length > 0) {
      upload(repo, tag, files);
    } else if (command === 'notes' && notesFile) {
      draftNow(repo, tag);
      gh(['release', 'edit', tag, '--repo', repo, '--notes-file', notesFile]);
    } else if (command === 'publish' && kind === 'prerelease') {
      draftNow(repo, tag);
      gh(['release', 'edit', tag, '--repo', repo, '--draft=false', '--prerelease']);
    } else if (command === 'publish' && kind === 'stable') {
      const latest = becomesLatest(repo, tag);
      if (!latest) console.log(`::warning::${tag} is older than the release releases/latest serves; it is published without becoming latest`);
      draftNow(repo, tag);
      gh(['release', 'edit', tag, '--repo', repo, '--draft=false', `--latest=${latest}`]);
    } else {
      throw new Error(`usage: release-write.mjs upload FILE... | notes --notes-file F | publish --prerelease|--stable, with --repo and --tag (got ${command})`);
    }
  } catch (error) {
    console.error(`::error::${error.message}`);
    process.exit(1);
  }
}
