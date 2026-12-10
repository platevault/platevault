#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Tests for the release publishing path: check-dispatch-ref.mjs (who may run
// the signed build check), stage-release-assets.mjs (one leg's assets, paths
// kept as JSON), upload-release-assets.mjs (non-destructive, idempotent
// upload), and the shape of build-installers.yml and signed-build-check.yml
// that makes them hold: every release write sits in one job behind the whole
// matrix, and no shell step splits a path list the macOS Bash 3.2 or a
// Windows jq.exe would break.
//
// Pure Node. Run: node scripts/release/release-publish.test.mjs
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';

import { isReleaseRef } from './check-dispatch-ref.mjs';
import { assetName, parsePathList, stage } from './stage-release-assets.mjs';
import { collectLocal, plan } from './upload-release-assets.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, '..', '..');
const failures = [];
const check = (condition, msg) => {
  if (!condition) failures.push(msg);
};
const throws = (fn, pattern, msg) => {
  try {
    fn();
    failures.push(`${msg}: did not throw`);
  } catch (error) {
    if (!pattern.test(error.message)) failures.push(`${msg}: threw ${error.message}`);
  }
};
const sha = (s) => createHash('sha256').update(s).digest('hex');

// --- check-dispatch-ref ------------------------------------------------------

for (const ref of ['refs/heads/main', 'refs/heads/rc/v0.8.0', 'refs/tags/rc/v0.8.0-rc.2']) {
  check(isReleaseRef(ref), `${ref} is a release ref`);
}
for (const ref of ['refs/heads/feat/release-signing-verify', 'refs/heads/main-copy', 'refs/heads/mainx', 'refs/tags/v0.8.0',
  'refs/pull/2065/merge', 'main', '', undefined, 'refs/heads/rc/', 'refs/heads/xrc/v1']) {
  check(!isReleaseRef(ref), `${String(ref)} is refused`);
}
{
  const cli = join(HERE, 'check-dispatch-ref.mjs');
  const refused = spawnSync(process.execPath, [cli, 'refs/heads/feat/release-signing-verify'], { encoding: 'utf8' });
  check(refused.status === 1 && /::error::refusing a signed build/.test(refused.stderr), `the CLI refuses a feature branch: ${refused.status} ${refused.stderr}`);
  const allowed = spawnSync(process.execPath, [cli, 'refs/heads/main'], { encoding: 'utf8' });
  check(allowed.status === 0, `the CLI allows main: ${allowed.status} ${allowed.stderr}`);
}

// --- stage-release-assets ----------------------------------------------------

check(assetName('/b/macos/PlateVault.app.tar.gz', '0.8.0', 'aarch64') === 'PlateVault_0.8.0_aarch64.app.tar.gz', 'the updater archive gains version and arch');
check(assetName('/b/macos/PlateVault.app.tar.gz.sig', '0.8.0', 'x64') === 'PlateVault_0.8.0_x64.app.tar.gz.sig', 'its .sig too');
check(assetName('C:\\a b\\PlateVault_0.8.0_x64_en-US.msi', '0.8.0', 'x64').endsWith('PlateVault_0.8.0_x64_en-US.msi'), 'other names are kept');
check(parsePathList(undefined).length === 0 && parsePathList('').length === 0, 'an empty output is an empty list');
check(parsePathList('["C:\\\\Program Files\\\\x y.msi"]')[0] === 'C:\\Program Files\\x y.msi', 'a Windows path with spaces comes through whole');
throws(() => parsePathList('{"a":1}'), /JSON array/, 'a non-array is refused');
{
  const root = mkdtempSync(join(tmpdir(), 'stage-release-'));
  const bundle = join(root, 'Program Files', 'release bundle');
  mkdirSync(join(bundle, 'PlateVault.app', 'Contents'), { recursive: true });
  const files = ['PlateVault.app.tar.gz', 'PlateVault.app.tar.gz.sig', 'PlateVault_0.8.0_aarch64.dmg'].map((n) => join(bundle, n));
  for (const f of files) writeFileSync(f, `bytes of ${f}`);
  const out = join(root, 'staged assets');
  const staged = stage([...files, join(bundle, 'PlateVault.app'), files[0]], out, '0.8.0', 'aarch64');
  const names = readdirSync(out).sort();
  check(JSON.stringify(names) === JSON.stringify(['PlateVault_0.8.0_aarch64.app.tar.gz', 'PlateVault_0.8.0_aarch64.app.tar.gz.sig', 'PlateVault_0.8.0_aarch64.dmg']),
    `stage copies files under their asset names, skipping the .app directory: ${names}`);
  check(staged.length === 3, 'stage returns the staged paths');
  check(readFileSync(join(out, 'PlateVault_0.8.0_aarch64.dmg'), 'utf8') === `bytes of ${files[2]}`, 'stage copies the bytes');
  throws(() => stage([join(bundle, 'PlateVault.app')], out, '0.8.0', 'x64'), /no bundles/, 'an empty stage fails');
  // The CLI reads the paths as JSON, as the workflow passes them.
  const cli = spawnSync(process.execPath, [join(HERE, 'stage-release-assets.mjs'), '--out', out, '--version', '0.8.0', '--arch', 'x64',
    '--paths-json', JSON.stringify(files.slice(0, 2)), '--paths-json', JSON.stringify(files.slice(2))], { encoding: 'utf8' });
  check(cli.status === 0 && readdirSync(out).length === 3, `the stage CLI takes JSON lists: ${cli.status} ${cli.stderr}`);
  rmSync(root, { recursive: true, force: true });
}

// --- upload-release-assets ---------------------------------------------------

{
  const root = mkdtempSync(join(tmpdir(), 'upload-release-'));
  for (const [leg, name, body] of [['release-assets-ubuntu-latest', 'a.AppImage', 'A'], ['release-assets-macos-latest', 'b.dmg', 'B'],
    ['release-assets-windows-latest', 'c setup.exe', 'C'], ['release-assets-windows-latest', 'd.msi', 'D']]) {
    mkdirSync(join(root, leg), { recursive: true });
    writeFileSync(join(root, leg, name), body);
  }
  const local = collectLocal([root]);
  check(local.size === 4 && local.get('c setup.exe').sha256 === sha('C'), 'collectLocal reads every leg, names with spaces included');

  const none = plan(local, [], () => {
    throw new Error('no fetch');
  });
  check(none.upload.length === 4 && none.conflicts.length === 0, 'a fresh release uploads every asset');

  let fetched = 0;
  const retry = plan(local, [
    { id: 1, name: 'a.AppImage', state: 'uploaded', digest: `sha256:${sha('A')}` },
    { id: 2, name: 'b.dmg', state: 'uploaded', digest: null },
  ], (id) => {
    fetched += 1;
    return Buffer.from(id === 2 ? 'B' : '?');
  });
  check(retry.skip.join() === 'a.AppImage,b.dmg' && retry.upload.length === 2 && retry.conflicts.length === 0,
    `a retry skips equal assets and uploads only the missing ones: ${JSON.stringify(retry)}`);
  check(fetched === 1, 'an asset without a digest is compared by its bytes');

  const conflict = plan(local, [{ id: 3, name: 'd.msi', state: 'uploaded', digest: `sha256:${sha('other')}` }], () => Buffer.from(''));
  check(conflict.conflicts.length === 1 && /d\.msi .*other bytes.*left as it is/.test(conflict.conflicts[0]), 'other bytes under the same name are a conflict');
  const partial = plan(local, [{ id: 4, name: 'b.dmg', state: 'starter', digest: null }], () => Buffer.from('B'));
  check(partial.conflicts.length === 1 && /interrupted upload/.test(partial.conflicts[0]), 'a half-uploaded asset is a conflict, not replaced');

  mkdirSync(join(root, 'release-assets-other'), { recursive: true });
  writeFileSync(join(root, 'release-assets-other', 'a.AppImage'), 'A2');
  throws(() => collectLocal([root]), /two staged files are named a\.AppImage/, 'two legs staging one name fail');
  rmSync(root, { recursive: true, force: true });
}

// The uploader script never deletes or clobbers.
{
  const source = readFileSync(join(HERE, 'upload-release-assets.mjs'), 'utf8').replace(/\r\n/g, '\n');
  const code = source.split('\n').filter((line) => !line.trim().startsWith('//')).join('\n');
  check(!/--clobber|delete-asset|'DELETE'|"DELETE"|--method/.test(code), 'upload-release-assets.mjs has no delete, clobber or other write method');
}

// --- workflow shape ----------------------------------------------------------

/** The jobs of a workflow file, by id: the text of each job block. */
function jobs(file) {
  // A Windows checkout may carry CRLF line ends.
  const text = readFileSync(join(REPO, '.github', 'workflows', file), 'utf8').replace(/\r\n/g, '\n');
  const body = text.slice(text.indexOf('\njobs:\n'));
  const out = {};
  let current;
  for (const line of body.split('\n')) {
    const m = /^ {2}([A-Za-z0-9_-]+):\s*$/.exec(line);
    if (m) {
      current = m[1];
      out[current] = '';
    } else if (current) {
      out[current] += `${line}\n`;
    }
  }
  return { text, jobs: out };
}

{
  const { text, jobs: j } = jobs('build-installers.yml');
  const code = text.split('\n').filter((line) => !line.trim().startsWith('#')).join('\n');
  check(!/\bmapfile\b|\breadarray\b/.test(code), 'build-installers.yml uses no mapfile or readarray (macOS ships Bash 3.2)');
  check(!/--clobber/.test(code), 'build-installers.yml never clobbers a release asset');
  check(!/delete-asset|releases\/assets\/[^ ]* -X DELETE|--method DELETE/.test(code), 'build-installers.yml never deletes a release asset');
  const writers = Object.entries(j).filter(([, block]) => /gh release (upload|edit|create|delete)|upload-release-assets\.mjs/.test(
    block.split('\n').filter((line) => !line.trim().startsWith('#')).join('\n'))).map(([id]) => id);
  check(writers.length === 1 && writers[0] === 'publish', `only the publish job writes the release: ${writers}`);
  check(/\n {4}needs: \[?build\]?\n/.test(j.publish ?? ''), 'publish needs the whole build matrix');
  check(!/\n {4}if:/.test(j.publish ?? ''), 'publish has no if: that could run it past a failed leg');
  check(!/contents: write/.test(j.build ?? ''), 'the build legs cannot write the release');
  check(/contents: write/.test(j.publish ?? ''), 'publish may write the release');
  // A path list read in bash comes from jq -b, so jq.exe adds no CR.
  for (const line of code.split('\n').filter((l) => /jq -r/.test(l) && /artifact|PATHS|tauri \+/.test(l))) {
    check(/jq -r[a-z]*b|jq -[a-z]*b[a-z]*r/.test(line), `a path list read from jq uses -b: ${line.trim()}`);
  }
}
{
  const { jobs: j } = jobs('signed-build-check.yml');
  check(Boolean(j.guard) && /check-dispatch-ref\.mjs/.test(j.guard) && !/secrets\./.test(j.guard), 'a keyless guard job checks the ref');
  check(/\n {4}needs: \[?guard\]?\n/.test(j.macos ?? ''), 'the signed job needs the guard');
  check(/ref: \$\{\{ github\.sha \}\}/.test(j.macos ?? '') && !/inputs\.ref/.test(j.macos ?? ''), 'the signed job checks out the event SHA, no input ref');
}

if (failures.length > 0) {
  console.error(failures.join('\n'));
  process.exit(1);
}
console.log('release-publish: all cases passed');
