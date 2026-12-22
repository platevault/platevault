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
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';

import { candidateRev, resolveCandidate } from './check-dispatch-ref.mjs';
import { assetName, parsePathList, stage } from './stage-release-assets.mjs';
import { checkLegs, collectLocal, plan } from './upload-release-assets.mjs';
import { platformKeys, UPDATER_BUNDLES } from '../assemble-updater-manifest.mjs';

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

for (const [candidate, rev] of [['main', 'refs/heads/main'], ['refs/heads/main', 'refs/heads/main'],
  ['rc/v0.8.0-rc.2', 'refs/tags/rc/v0.8.0-rc.2'], ['refs/tags/rc/v10.20.30-rc.11', 'refs/tags/rc/v10.20.30-rc.11'],
  ['a'.repeat(40), 'a'.repeat(40)]]) {
  check(candidateRev(candidate) === rev, `${candidate} names ${rev}`);
}
for (const candidate of ['refs/heads/feat/release-signing-verify', 'feat/release-signing-verify', 'refs/heads/main-copy', 'mainx',
  'refs/tags/v0.8.0', 'v0.8.0', 'refs/pull/2065/merge', '', undefined, 'rc/v0.8.0', 'refs/heads/rc/v0.8.0-rc.2',
  'refs/tags/rc/vanything', 'rc/v0.8.0-rc.2x', 'rc/v0.8-rc.1', 'A'.repeat(40), 'a'.repeat(39), 'HEAD', 'main~1', '--help',
  'rc/v0.8.0-rc.2\nmain']) {
  check(candidateRev(candidate) === '', `${JSON.stringify(candidate)} is refused`);
}
{
  // A repo with main, a side commit off main, and candidate tags on both, as
  // the guard's checkout of main sees them.
  const repo = mkdtempSync(join(tmpdir(), 'dispatch-ref-'));
  const git = (...args) => {
    const r = spawnSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', '-c', 'commit.gpgsign=false', '-c', 'tag.gpgsign=false', ...args], { cwd: repo, encoding: 'utf8' });
    if (r.status !== 0) throw new Error(`git ${args.join(' ')}: ${r.stderr}`);
    return r.stdout.trim();
  };
  git('init', '-q', '-b', 'main');
  git('commit', '-q', '--allow-empty', '-m', 'one');
  const onMain = git('rev-parse', 'HEAD');
  git('tag', '-a', '-m', 'rc', 'rc/v0.8.0-rc.2');
  git('commit', '-q', '--allow-empty', '-m', 'two');
  const tip = git('rev-parse', 'HEAD');
  git('checkout', '-q', '-b', 'side', onMain);
  git('commit', '-q', '--allow-empty', '-m', 'unreviewed');
  const offMain = git('rev-parse', 'HEAD');
  git('tag', 'rc/v0.8.0-rc.3');
  git('checkout', '-q', 'main');

  const ok = (candidate, want, msg) => {
    const r = resolveCandidate({ candidate, cwd: repo });
    check(!r.error && r.sha === want, `${msg}: ${JSON.stringify(r)}`);
  };
  const refused = (candidate, pattern, msg) => {
    const r = resolveCandidate({ candidate, cwd: repo });
    check(!r.sha && pattern.test(r.error ?? ''), `${msg}: ${JSON.stringify(r)}`);
  };
  ok('main', tip, 'main resolves to the tip of main');
  ok('rc/v0.8.0-rc.2', onMain, 'an annotated candidate tag on main resolves to its commit');
  ok('refs/tags/rc/v0.8.0-rc.2', onMain, 'the full tag ref too');
  ok(onMain, onMain, 'a SHA of main resolves to itself');
  refused('rc/v0.8.0-rc.3', /not a commit of main/, 'a valid candidate tag whose commit is not on main is refused');
  refused(offMain, /not a commit of main/, 'a SHA off main is refused');
  refused('f'.repeat(40), /names no commit/, 'an unknown SHA is refused');
  refused('rc/v0.9.0-rc.1', /names no commit/, 'a missing tag is refused');
  refused('side', /give main, an rc\/vX\.Y\.Z-rc\.N tag or a full commit SHA/, 'a branch is refused even when it exists');

  const cli = join(HERE, 'check-dispatch-ref.mjs');
  const off = spawnSync(process.execPath, [cli, 'rc/v0.8.0-rc.3', '--main', 'HEAD'], { cwd: repo, encoding: 'utf8' });
  check(off.status === 1 && off.stdout === '' && /::error::refusing a signed build.*not a commit of main/.test(off.stderr),
    `the CLI refuses a candidate tag off main: ${off.status} ${off.stderr}`);
  const branch = spawnSync(process.execPath, [cli, 'feat/release-signing-verify'], { cwd: repo, encoding: 'utf8' });
  check(branch.status === 1 && branch.stdout === '' && /::error::refusing a signed build/.test(branch.stderr), `the CLI refuses a branch: ${branch.status} ${branch.stderr}`);
  const allowed = spawnSync(process.execPath, [cli, 'rc/v0.8.0-rc.2'], { cwd: repo, encoding: 'utf8' });
  check(allowed.status === 0 && allowed.stdout === `${onMain}\n`, `the CLI prints only the resolved SHA: ${allowed.status} ${JSON.stringify(allowed.stdout)} ${allowed.stderr}`);
  const none = spawnSync(process.execPath, [cli], { cwd: repo, encoding: 'utf8' });
  check(none.status === 1 && none.stdout === '', 'the CLI wants one candidate');
  rmSync(repo, { recursive: true, force: true });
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
  // A non-empty destination is refused and left as it was.
  throws(() => stage(files, out, '0.8.0', 'x64'), /not empty/, 'stage refuses a non-empty destination');
  check(readdirSync(out).length === 3, 'a refused stage leaves the destination alone');
  // Rejected input never touches an existing destination.
  const keep = join(root, 'keep');
  mkdirSync(keep);
  writeFileSync(join(keep, 'marker'), 'mine');
  throws(() => stage([join(bundle, 'PlateVault.app')], keep, '0.8.0', 'x64'), /no bundles/, 'an empty stage fails');
  throws(() => stage([join(bundle, 'missing.dmg')], keep, '0.8.0', 'x64'), /ENOENT/, 'a missing bundle fails');
  writeFileSync(join(root, 'PlateVault.app.tar.gz'), 'other');
  throws(() => stage([files[0], join(root, 'PlateVault.app.tar.gz')], keep, '0.8.0', 'x64'), /two files/, 'a name clash fails');
  const fresh = join(root, 'fresh');
  throws(() => stage([], fresh, '0.8.0', 'x64'), /no bundles/, 'an empty list fails');
  check(!existsSync(fresh), 'rejected input creates no destination');
  const emptyCli = spawnSync(process.execPath, [join(HERE, 'stage-release-assets.mjs'), '--out', keep, '--version', '0.8.0', '--paths-json', '[]'],
    { encoding: 'utf8' });
  check(emptyCli.status === 1 && /no bundles/.test(emptyCli.stderr), `the stage CLI refuses an empty list: ${emptyCli.status} ${emptyCli.stderr}`);
  check(JSON.stringify(readdirSync(keep)) === '["marker"]' && readFileSync(join(keep, 'marker'), 'utf8') === 'mine',
    'an existing file survives rejected input');
  // The CLI reads the paths as JSON, as the workflow passes them.
  const cliOut = join(root, 'cli out');
  const cli = spawnSync(process.execPath, [join(HERE, 'stage-release-assets.mjs'), '--out', cliOut, '--version', '0.8.0', '--arch', 'x64',
    '--paths-json', JSON.stringify(files.slice(0, 2)), '--paths-json', JSON.stringify(files.slice(2))], { encoding: 'utf8' });
  check(cli.status === 0 && readdirSync(cliOut).length === 3, `the stage CLI takes JSON lists: ${cli.status} ${cli.stderr}`);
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

// The complete platform set, and the CLI's order: no release read or write
// before the set is complete and conflict-free, and no release edit ever.
{
  const root = mkdtempSync(join(tmpdir(), 'upload-legs-'));
  const LEG_FILES = {
    linux: ['PlateVault_0.8.0_amd64.AppImage', 'PlateVault_0.8.0_amd64.deb', 'PlateVault-0.8.0-1.x86_64.rpm'],
    darwin: ['PlateVault_0.8.0_aarch64.app.tar.gz'],
    windows: ['PlateVault_0.8.0_x64-setup.exe', 'PlateVault_0.8.0_x64_en-US.msi'],
  };
  const makeLegs = (name, { drop = [], empty = [], omitLeg } = {}) => {
    const base = join(root, name);
    const legs = {};
    for (const [os, payloads] of Object.entries(LEG_FILES)) {
      if (os === omitLeg) continue;
      const dir = join(base, os);
      mkdirSync(dir, { recursive: true });
      const files = [...payloads.flatMap((p) => [p, `${p}.sig`]), ...(os === 'darwin' ? ['PlateVault_0.8.0_aarch64.dmg'] : [])];
      for (const f of files) if (!drop.includes(f)) writeFileSync(join(dir, f), empty.includes(f) ? '' : `bytes of ${f}`);
      legs[os] = dir;
    }
    return legs;
  };
  const full = makeLegs('full');
  check(checkLegs(full).length === 0, `a complete set passes: ${checkLegs(full)}`);
  const onlyWindows = checkLegs({ windows: full.windows });
  check(onlyWindows.some((p) => /no staged assets for the linux leg/.test(p)) && onlyWindows.some((p) => /no staged assets for the darwin leg/.test(p)),
    `a set with only the Windows leg is refused: ${onlyWindows}`);
  check(checkLegs(makeLegs('nodmg', { drop: ['PlateVault_0.8.0_aarch64.dmg'] })).some((p) => /darwin leg: expected one \*\.dmg, found 0/.test(p)),
    'a macOS leg without its .dmg is refused');
  check(checkLegs(makeLegs('nomsi', { drop: ['PlateVault_0.8.0_x64_en-US.msi'] })).some((p) => /windows leg: expected one \*_x64_en-US\.msi/.test(p)),
    'a Windows leg without its MSI is refused');
  check(checkLegs(makeLegs('nosig', { drop: ['PlateVault_0.8.0_amd64.deb.sig'] })).some((p) => /\.deb has no nonempty/.test(p)),
    'a payload without its .sig is refused');
  check(checkLegs(makeLegs('emptydmg', { empty: ['PlateVault_0.8.0_aarch64.dmg'] })).some((p) => /\.dmg is empty/.test(p)),
    'an empty file is refused');

  if (process.platform !== 'win32') {
    // A stub gh on PATH: it logs every call, keeps the release in a state
    // file, and answers each `--jq` read by running that expression through
    // jq, so a projection that drops a field the scripts read fails here.
    // `flipAt: n` publishes the draft on the n-th release read, as a
    // maintainer publishing it from the UI mid-run would.
    const bin = join(root, 'bin');
    mkdirSync(bin);
    const ghLog = join(root, 'gh.log');
    const statePath = join(root, 'gh-state.json');
    writeFileSync(join(bin, 'gh'), `#!${process.execPath}
const { appendFileSync, readFileSync, writeFileSync } = require('node:fs');
const { spawnSync } = require('node:child_process');
const args = process.argv.slice(2);
appendFileSync(process.env.GH_LOG, args.join(' ') + '\\n');
const state = JSON.parse(readFileSync(process.env.GH_STATE, 'utf8'));
const save = () => writeFileSync(process.env.GH_STATE, JSON.stringify(state));
const jqAt = args.indexOf('--jq');
const answer = (value) => {
  if (jqAt < 0) return process.stdout.write(typeof value === 'string' ? value : JSON.stringify(value));
  const jq = spawnSync('jq', ['-r', args[jqAt + 1]], { input: JSON.stringify(value), encoding: 'utf8' });
  if (jq.status !== 0) { process.stderr.write(jq.stderr); process.exit(1); }
  process.stdout.write(jq.stdout);
};
const path = args.find((arg) => arg.startsWith('repos/')) ?? '';
if (args[0] === 'api' && args.includes('DELETE')) {
  const id = Number(path.split('/').pop());
  for (const release of state.releases) release.assets = release.assets.filter((asset) => asset.id !== id);
  save();
} else if (args[0] === 'api' && /\\/releases\\?per_page/.test(path)) {
  state.reads = (state.reads ?? 0) + 1;
  if (state.flipAt && state.reads >= state.flipAt) for (const release of state.releases) release.draft = false;
  save();
  answer(state.releases);
} else if (args[0] === 'api' && /\\/releases\\/\\d+\\/assets\\?per_page/.test(path)) {
  answer(state.releases[0].assets);
} else if (args[0] === 'api' && /\\/releases\\/latest$/.test(path)) {
  if (!state.latest) { process.stderr.write('gh: Not Found (HTTP 404)'); process.exit(1); }
  answer({ tag_name: state.latest });
} else if (args[0] === 'api' && /\\/releases\\/assets\\/\\d+$/.test(path)) {
  process.stdout.write((state.bodies ?? {})[path.split('/').pop()] ?? '');
} else if (args[0] === 'release' && args[1] === 'upload') {
  state.uploads = (state.uploads ?? 0) + 1;
  if (state.flipAfterUploads && state.uploads >= state.flipAfterUploads) for (const release of state.releases) release.draft = false;
  save();
} else if (args[0] === 'release' && args[1] === 'edit' && args.includes('--draft=false')) {
  for (const release of state.releases) release.draft = false;
  save();
}
`);
    chmodSync(join(bin, 'gh'), 0o755);
    const ghEnv = () => ({ ...process.env, PATH: `${bin}:${process.env.PATH}`, GH_LOG: ghLog, GH_STATE: statePath });
    /** Run `script` against a stub release; returns the run and the logged gh calls. */
    const stubRun = (script, scriptArgs, { releases, flipAt, flipAfterUploads, latest, bodies } = {}) => {
      rmSync(ghLog, { force: true });
      writeFileSync(statePath, JSON.stringify({ releases, flipAt, flipAfterUploads, latest, bodies }));
      const r = spawnSync(process.execPath, [join(HERE, script), ...scriptArgs], { encoding: 'utf8', env: ghEnv() });
      let calls = '';
      try { calls = readFileSync(ghLog, 'utf8'); } catch { /* no call */ }
      return { ...r, calls, state: JSON.parse(readFileSync(statePath, 'utf8')) };
    };
    const cli = (legs, { release = { id: 7, name: 'v0.8.0', body: 'notes a maintainer corrected', draft: true }, assets = '', flipAt, flipAfterUploads } = {}) => {
      const legArgs = Object.entries(legs).flatMap(([os, dir]) => ['--leg', `${os}=${dir}`]);
      const parsed = assets.split('\n').filter((line) => line.trim() !== '').map((line) => JSON.parse(line));
      return stubRun('upload-release-assets.mjs', ['--tag', 'v0.8.0', '--repo', 'o/r', ...legArgs],
        { releases: [{ tag_name: 'v0.8.0', ...release, assets: parsed }], flipAt, flipAfterUploads });
    };

    const partial = cli({ windows: full.windows });
    check(partial.status === 1 && /not the complete platform set/.test(partial.stderr) && partial.calls === '',
      `a retry with only the Windows leg makes no gh call at all: ${partial.status} ${partial.calls}`);

    const msi = LEG_FILES.windows[1];
    const conflictAsset = JSON.stringify({ id: 9, name: msi, state: 'uploaded', digest: `sha256:${sha('other')}` });
    const conflicted = cli(full, { assets: conflictAsset });
    check(conflicted.status === 1 && /conflicting asset/.test(conflicted.stderr), `a conflicting retry fails: ${conflicted.stderr}`);
    check(!/release (edit|upload)/.test(conflicted.calls), `a conflicting retry edits no notes and uploads nothing: ${conflicted.calls}`);

    // A draft is found in the release list (releases/tags/TAG would 404 for it);
    // a list without the tag stops before any write.
    const missing = cli(full, { release: { id: 7, tag_name: 'v0.7.0' } });
    check(missing.status === 1 && /expected one release for v0\.8\.0, found 0/.test(missing.stderr) && !/release upload/.test(missing.calls),
      `a tag with no release uploads nothing: ${missing.status} ${missing.stderr} ${missing.calls}`);

    const fresh = cli(full);
    check(!/releases\/tags\//.test(fresh.calls) && /releases\?per_page=100/.test(fresh.calls), `the release is read from the list, which has drafts: ${fresh.calls}`);
    check(fresh.status === 0 && /release upload v0\.8\.0 /.test(fresh.calls) && !/release edit/.test(fresh.calls),
      `a release with notes gets its assets and keeps its notes: ${fresh.status} ${fresh.stderr} ${fresh.calls}`);
    check(!/--clobber/.test(fresh.calls), 'the upload never clobbers');

    // A release with no notes or title yet (a maintainer may be filling them
    // in while the upload runs) gets its assets and nothing else: the caller
    // that created it owns the notes and title.
    const bare = cli(full, { release: { id: 7, name: '', body: '', draft: true } });
    check(bare.status === 0 && /release upload v0\.8\.0 /.test(bare.calls) && !/release edit/.test(bare.calls),
      `a release without notes or title gets assets only, no edit: ${bare.status} ${bare.stderr} ${bare.calls}`);
    const retry = cli(full, { release: { id: 7, name: '', body: '', draft: true }, assets: JSON.stringify({ id: 1, name: LEG_FILES.linux[0], state: 'uploaded', digest: `sha256:${sha(`bytes of ${LEG_FILES.linux[0]}`)}` }) });
    check(retry.status === 0 && !/release edit/.test(retry.calls) && !new RegExp(`upload v0\\.8\\.0 [^\\n]*/${LEG_FILES.linux[0]} `).test(retry.calls) && /AppImage\.sig /.test(retry.calls),
      `a retry uploads only the missing assets and edits nothing: ${retry.status} ${retry.stderr} ${retry.calls}`);
    // A published release takes no write: missing assets fail, a complete one is a no-op.
    const published = cli(full, { release: { id: 7, name: 'v0.8.0', body: 'notes', draft: false } });
    check(published.status === 1 && /it is published/.test(published.stderr) && !/release (upload|edit)/.test(published.calls),
      `a published release gets no upload and no edit: ${published.status} ${published.stderr} ${published.calls}`);
    const allOn = Object.values(full).flatMap((dir) => readdirSync(dir)).map((name, id) => JSON.stringify({ id, name, state: 'uploaded', digest: `sha256:${sha(`bytes of ${name}`)}` })).join('\n');
    const complete = cli(full, { release: { id: 7, name: 'v0.8.0', body: 'notes', draft: false }, assets: allOn });
    check(complete.status === 0 && /nothing to upload/.test(complete.stdout) && !/release (upload|edit)/.test(complete.calls),
      `a complete published release is read-only and the re-run succeeds: ${complete.status} ${complete.stderr} ${complete.calls}`);
    // Published by a maintainer between the comparison and the upload: no upload, non-zero exit.
    const raced = cli(full, { flipAt: 2 });
    check(raced.status === 1 && /published while this run compared/.test(raced.stderr) && !/release upload/.test(raced.calls),
      `a draft published between the read and the upload gets no upload: ${raced.status} ${raced.stderr} ${raced.calls}`);
    // Published after the first of the uploads: each file is its own upload after
    // a fresh draft read, so the second never happens.
    const halfway = cli(full, { flipAfterUploads: 1 });
    const uploads = halfway.calls.split('\n').filter((line) => line.startsWith('release upload '));
    check(halfway.status === 1 && uploads.length === 1 && uploads[0].split(' ').length === 6,
      `a draft published after the first upload gets no second upload: ${halfway.status} ${uploads.length} ${halfway.stderr}`);

    // --- release-state.mjs: a published release is checked, never written ---
    const names = Object.values(full).flatMap((dir) => readdirSync(dir));
    const asAssets = (list) => list.map((name, id) => ({ id: id + 100, name, state: 'uploaded', digest: `sha256:${sha(name)}` }));
    const appImage = names.find((name) => name.endsWith('.AppImage'));
    const assetUrl = (name, tag = 'v0.8.0') => `https://github.com/o/r/releases/download/${tag}/${encodeURIComponent(name)}`;
    /** A latest.json with every required platform; `edit(platforms)` may change it. */
    const manifestFor = (version, edit = () => {}) => {
      const platforms = {};
      for (const row of UPDATER_BUNDLES) {
        const file = names.find((name) => name.endsWith(row.suffix));
        for (const key of platformKeys(row)) platforms[key] = { url: assetUrl(file), signature: `sig of ${file}` };
      }
      edit(platforms);
      return JSON.stringify({ version, platforms });
    };
    const releaseWith = (list, draft) => [{ id: 7, tag_name: 'v0.8.0', draft, assets: asAssets(list) }];
    const withManifest = [...names, 'latest.json'];
    const manifestId = String(100 + withManifest.indexOf('latest.json'));
    const stateCheck = (releases, bodies) => {
      const out = join(root, 'gh-output');
      rmSync(out, { force: true });
      writeFileSync(out, '');
      process.env.GITHUB_OUTPUT = out;
      const r = stubRun('release-state.mjs', ['check', '--repo', 'o/r', '--tag', 'v0.8.0'], { releases, bodies });
      delete process.env.GITHUB_OUTPUT;
      return { ...r, output: readFileSync(out, 'utf8') };
    };
    const writes = (calls) => /release (upload|edit)|DELETE/.test(calls);
    const draftState = stateCheck(releaseWith(names, true));
    check(draftState.status === 0 && draftState.output === 'draft=true\n' && !writes(draftState.calls), `a draft is reported as a draft: ${draftState.status} ${draftState.output}`);
    const done = stateCheck(releaseWith(withManifest, false), { [manifestId]: manifestFor('0.8.0') });
    check(done.status === 0 && done.output === 'draft=false\n' && !writes(done.calls), `a complete published release passes with no write: ${done.status} ${done.stderr}`);
    const noManifest = stateCheck(releaseWith(names, false));
    check(noManifest.status === 1 && /incomplete: no latest\.json/.test(noManifest.stderr) && !writes(noManifest.calls),
      `a published release without latest.json fails: ${noManifest.status} ${noManifest.stderr}`);
    const noSig = stateCheck(releaseWith(withManifest.filter((name) => !name.endsWith('.msi.sig')), false), { [manifestId]: manifestFor('0.8.0') });
    check(noSig.status === 1 && /\.msi has no \.sig/.test(noSig.stderr), `a published release missing a signature fails: ${noSig.stderr}`);
    const wrongVersion = stateCheck(releaseWith(withManifest, false), { [manifestId]: manifestFor('0.7.0') });
    check(wrongVersion.status === 1 && /announces 0\.7\.0, not 0\.8\.0/.test(wrongVersion.stderr), `a latest.json for another version fails: ${wrongVersion.stderr}`);
    const onePlatform = stateCheck(releaseWith(withManifest, false),
      { [manifestId]: JSON.stringify({ version: '0.8.0', platforms: { 'linux-x86_64': { url: assetUrl(appImage) } } }) });
    check(onePlatform.status === 1 && /no darwin-aarch64-app entry/.test(onePlatform.stderr) && /linux-x86_64 has no signature/.test(onePlatform.stderr),
      `a one-platform latest.json without a signature fails: ${onePlatform.stderr}`);
    const emptySig = stateCheck(releaseWith(withManifest, false), { [manifestId]: manifestFor('0.8.0', (p) => { p['windows-x86_64-msi'].signature = ' '; }) });
    check(emptySig.status === 1 && /windows-x86_64-msi has no signature/.test(emptySig.stderr), `an empty signature fails: ${emptySig.stderr}`);
    const otherRelease = stateCheck(releaseWith(withManifest, false), { [manifestId]: manifestFor('0.8.0', (p) => { p['linux-x86_64-deb'].url = assetUrl(names.find((n) => n.endsWith('.deb')), 'v0.7.0'); }) });
    check(otherRelease.status === 1 && /linux-x86_64-deb points at .*not an asset of this release/.test(otherRelease.stderr), `a URL on another release fails: ${otherRelease.stderr}`);
    const unsignedAsset = names.find((n) => n.endsWith('.dmg'));
    const noSigAsset = stateCheck(releaseWith(withManifest, false), { [manifestId]: manifestFor('0.8.0', (p) => { p['darwin-aarch64-app'].url = assetUrl(unsignedAsset); }) });
    check(noSigAsset.status === 1 && /darwin-aarch64-app points at .*\.dmg, which has no \.sig asset/.test(noSigAsset.stderr), `a payload without a .sig asset fails: ${noSigAsset.stderr}`);
    const foreignUrl = stateCheck(releaseWith(withManifest, false), { [manifestId]: manifestFor('0.8.0', (p) => { p['linux-x86_64'].url = assetUrl('Other.AppImage'); }) });
    check(foreignUrl.status === 1 && /not an asset of this release/.test(foreignUrl.stderr), `a latest.json naming a missing asset fails: ${foreignUrl.stderr}`);

    // --- release-write.mjs: every write re-reads the draft immediately before ---
    const manifestFile = join(root, 'latest.json');
    writeFileSync(manifestFile, manifestFor('0.8.0'));
    const write = (args, opts) => stubRun('release-write.mjs', [...args, '--repo', 'o/r', '--tag', 'v0.8.0'], opts);
    const up = write(['upload', manifestFile], { releases: releaseWith(names, true) });
    check(up.status === 0 && /release upload v0\.8\.0 \S*latest\.json --repo o\/r\n/.test(up.calls) && !/--clobber/.test(up.calls),
      `latest.json uploads to the draft, without clobber: ${up.status} ${up.stderr} ${up.calls}`);
    const upRaced = write(['upload', manifestFile], { releases: releaseWith(names, true), flipAt: 2 });
    check(upRaced.status === 1 && /is published/.test(upRaced.stderr) && !writes(upRaced.calls),
      `published between the read and the upload: no write, non-zero exit: ${upRaced.status} ${upRaced.calls}`);
    const stale = releaseWith([...names, 'latest.json'], true);
    const replaced = write(['upload', manifestFile], { releases: stale });
    check(replaced.status === 0 && /DELETE repos\/o\/r\/releases\/assets\/\d+\n/.test(replaced.calls) && /release upload/.test(replaced.calls),
      `the draft's own stale latest.json is deleted explicitly, then uploaded: ${replaced.stderr} ${replaced.calls}`);
    const deleteRaced = write(['upload', manifestFile], { releases: releaseWith([...names, 'latest.json'], true), flipAt: 2 });
    check(deleteRaced.status === 1 && !writes(deleteRaced.calls), `published before the delete: nothing is deleted or uploaded: ${deleteRaced.calls}`);
    const pre = write(['publish', '--prerelease'], { releases: releaseWith(withManifest, true) });
    check(pre.status === 0 && /release edit v0\.8\.0 --repo o\/r --draft=false --prerelease\n/.test(pre.calls), `a draft prerelease is published: ${pre.stderr} ${pre.calls}`);
    const preRaced = write(['publish', '--prerelease'], { releases: releaseWith(withManifest, true), flipAt: 1 });
    check(preRaced.status === 1 && !writes(preRaced.calls), `an already-published prerelease is not edited: ${preRaced.calls}`);
    const notesFile = join(root, 'notes.md');
    writeFileSync(notesFile, 'notes');
    const notesRaced = write(['notes', '--notes-file', notesFile], { releases: releaseWith(withManifest, true), flipAt: 1 });
    check(notesRaced.status === 1 && !writes(notesRaced.calls), `published notes are not edited: ${notesRaced.calls}`);
    for (const [latest, expected] of [['v0.9.0', 'false'], ['v0.7.0', 'true'], ['v0.8.0', 'true'], [undefined, 'true'], ['v0.10.0', 'false']]) {
      const stable = write(['publish', '--stable'], { releases: releaseWith(withManifest, true), latest });
      check(stable.status === 0 && new RegExp(`--draft=false --latest=${expected}\\n`).test(stable.calls),
        `publishing v0.8.0 while releases/latest is ${latest ?? 'absent'} sets --latest=${expected}: ${stable.stderr} ${stable.calls}`);
    }
    const stableRaced = write(['publish', '--stable'], { releases: releaseWith(withManifest, true), latest: 'v0.7.0', flipAt: 1 });
    check(stableRaced.status === 1 && !writes(stableRaced.calls), `an already-published stable release is not edited: ${stableRaced.calls}`);

    const notesArg = spawnSync(process.execPath, [join(HERE, 'upload-release-assets.mjs'), '--tag', 'v0.8.0', '--repo', 'o/r', '--notes-file', join(root, 'notes.md')],
      { encoding: 'utf8', env: ghEnv() });
    check(notesArg.status === 1 && /unknown argument --notes-file/.test(notesArg.stderr), `the uploader takes no notes: ${notesArg.stderr}`);
  }
  rmSync(root, { recursive: true, force: true });
}

// The uploader script never deletes or clobbers.
{
  const source = readFileSync(join(HERE, 'upload-release-assets.mjs'), 'utf8').replace(/\r\n/g, '\n');
  const code = source.split('\n').filter((line) => !line.trim().startsWith('//')).join('\n');
  check(!/--clobber|delete-asset|'DELETE'|"DELETE"|--method/.test(code), 'upload-release-assets.mjs has no delete, clobber or other write method');
  check(!/'edit'|--notes|--title/.test(code), 'upload-release-assets.mjs never edits the release title or notes');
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
  // Each leg's artifact is downloaded by name, so a missing one fails.
  for (const os of ['ubuntu-latest', 'macos-latest', 'windows-latest']) {
    check(new RegExp(`\\n {10}name: release-assets-${os}\\n`).test(j.publish ?? ''), `publish downloads release-assets-${os} by name`);
  }
  check(!/pattern: release-assets-\*/.test(j.publish ?? ''), 'publish downloads no wildcard set');
  check(/--leg "linux=[^"]*" --leg "darwin=[^"]*" --leg "windows=[^"]*"/.test(j.publish ?? ''), 'publish names each leg to the uploader');
  check(!/gh release edit|--notes/.test(j.publish ?? ''), 'publish passes no notes and edits no release fields');
  check(!/\n {6}release_body:/.test(text), 'build-installers.yml takes no release notes input');
  // A release or candidate macOS leg needs the imported identity before it builds or stages.
  const build = j.build ?? '';
  const at = (name) => build.indexOf(`- name: ${name}\n`);
  check(at('Require the imported identity') > at('Import the self-signed macOS signing identity') && at('Import the self-signed macOS signing identity') > 0,
    'the macOS leg requires the identity right after importing it');
  check(at('Require the imported identity') < at('Build and sign Tauri bundles') && at('Require the imported identity') < at('Stage the bundles for the release'),
    'a missing identity stops the macOS leg before it builds or stages');
  const sigStep = /- name: Check the macOS app signature\n[\s\S]*?run: bash scripts\/macos-check-app-signature\.sh\n/.exec(build)?.[0] ?? '';
  check(/\n {10}MACOS_REQUIRE_SIGNED: '1'\n/.test(sigStep), 'the macOS signature check refuses an ad-hoc bundle in both signing modes');
  check(sigStep.includes("MACOS_SIGNING_MODE: ${{ vars.ENABLE_MACOS_SIGNING == 'true' && 'developer-id' || 'self-signed' }}"),
    'the macOS signature check uses the Developer ID mode when Developer ID signing is on');
  check(sigStep.includes("MACOS_DEVELOPER_ID_IDENTITY: ${{ vars.ENABLE_MACOS_SIGNING == 'true' && vars.APPLE_SIGNING_IDENTITY || '' }}"),
    'the macOS signature check gets the Developer ID identity');
  check(sigStep.includes("MACOS_DEVELOPER_ID_TEAM: ${{ vars.ENABLE_MACOS_SIGNING == 'true' && vars.APPLE_TEAM_ID || '' }}"),
    'the macOS signature check gets the Developer ID team for its Apple-anchored requirement');
  check(!/\n {10}APPLE_SIGNING_IDENTITY:/.test(sigStep), 'the check never overrides the imported self-signed identity');
  // A path list read in bash comes from jq -b, so jq.exe adds no CR.
  for (const line of code.split('\n').filter((l) => /jq -r/.test(l) && /artifact|PATHS|tauri \+/.test(l))) {
    check(/jq -r[a-z]*b|jq -[a-z]*b[a-z]*r/.test(line), `a path list read from jq uses -b: ${line.trim()}`);
  }
}
{
  const { text, jobs: j } = jobs('signed-build-check.yml');
  const on = text.slice(text.indexOf('\non:\n'), text.indexOf('\npermissions:'));
  check(/\n {2}repository_dispatch:\n {4}types: \[signed-build-check\]\n/.test(on) && !/workflow_dispatch|pull_request|\n {2}push:/.test(on),
    `the check runs only on its repository_dispatch, so the default branch's definition always runs: ${on}`);
  const mainOnly = "github.event_name == 'repository_dispatch' && github.ref == 'refs/heads/main'";
  check(Boolean(j.guard) && (j.guard.match(/\n {4}if: (.*)\n/)?.[1] ?? '') === mainOnly, 'the guard runs only for the dispatch from main');
  check(/check-dispatch-ref\.mjs "\$\{CANDIDATE\}" --main HEAD/.test(j.guard ?? '') && !/secrets\./.test(j.guard ?? ''), 'a keyless guard resolves the candidate');
  check(/CANDIDATE: \$\{\{ github\.event\.client_payload\.candidate \}\}/.test(j.guard ?? '') && !/run:[\s\S]*\$\{\{ github\.event/.test(j.guard ?? ''),
    'the candidate reaches the guard through env, not shell interpolation');
  check(/\n {10}ref: main\n/.test(j.guard ?? '') && /fetch-depth: 0/.test(j.guard ?? ''), 'the guard runs trusted code: a full checkout of main, not the candidate');
  check(/\n {4}needs: \[?guard\]?\n/.test(j.macos ?? ''), 'the signed job needs the guard');
  check((j.macos ?? '').includes(`if: ${mainOnly} && needs.guard.outputs.sha != ''`), 'the signed job runs only from main, on a resolved SHA');
  check(/MACOS_REQUIRE_SIGNED: '1'/.test(j.macos ?? ''), 'the signed check refuses an ad-hoc bundle');
  check(/ref: \$\{\{ needs\.guard\.outputs\.sha \}\}/.test(j.macos ?? '') && !/github\.sha|github\.ref \}\}|inputs\./.test(j.macos ?? ''),
    'the signed job checks out exactly the resolved SHA');
}

// --- releases are written only while they are drafts ---------------------------

/** The steps of a job block, each with its text. */
function steps(block) {
  return block.split(/\n(?= {6}- )/).slice(1);
}

const uncommented = (text) => text.split('\n').filter((line) => !line.trim().startsWith('#')).join('\n');

// Every release write goes through release-write.mjs or upload-release-assets.mjs,
// which read the release immediately before each mutation; no workflow writes a
// release with gh directly, and nothing clobbers. Each job that writes first runs
// the read-only release-state.mjs check, so a published release is checked, not
// skipped. (The behaviour of both scripts is tested above with the stub gh.)
for (const file of ['release-candidate.yml', 'release-please.yml', 'build-installers.yml']) {
  const { text, jobs: j } = jobs(file);
  const code = uncommented(text);
  check(!/--clobber/.test(code), `${file} never clobbers a release asset`);
  check(!/gh release (upload|edit|delete)/.test(code), `${file} writes releases only through release-write.mjs or upload-release-assets.mjs`);
  for (const [id, block] of Object.entries(j)) {
    const all = steps(block);
    const writeAt = all.findIndex((step) => /release-write\.mjs (upload|publish)|upload-release-assets\.mjs/.test(uncommented(step)));
    if (writeAt < 0) continue;
    const stateAt = all.findIndex((step) => /release-state\.mjs check/.test(step) && /\n {8}id: state\n/.test(step));
    check(stateAt >= 0 && stateAt < writeAt, `${file} ${id}: the release-state check runs before the first write`);
    for (const step of all.slice(stateAt + 1)) {
      if (/actions\/download-artifact|release-write\.mjs|upload-release-assets\.mjs|gh release download/.test(step)) {
        check(/\n {8}if: steps\.state\.outputs\.draft == 'true'\n/.test(step), `${file} ${id}: a published release skips the staged work: ${step.split('\n')[0]}`);
      }
    }
  }
}

{
  // The prerelease is published only when every job the verdict counts passed:
  // no job-level `if:` (the default needs every `needs` job to succeed), and
  // every counted job is in `needs`. So a failure of any of them leaves the
  // candidate a draft.
  const { jobs: j } = jobs('release-candidate.yml');
  const needsOf = (block) => (/\n {4}needs: \[([^\]]*)\]\n/.exec(block ?? '')?.[1] ?? '').split(',').map((x) => x.trim()).filter(Boolean);
  const publish = j['publish-prerelease'] ?? '';
  check(publish !== '' && !/\n {4}if:/.test(publish), 'publish-prerelease keeps the default all-needs-succeeded condition');
  const counted = needsOf(j.verdict).filter((id) => id !== 'publish-prerelease');
  const publishNeeds = new Set(needsOf(publish));
  check(counted.length >= 7, `the verdict counts the release suites: ${counted}`);
  for (const id of counted) {
    check(publishNeeds.has(id), `a failed ${id} leaves the candidate a draft: publish-prerelease needs it`);
  }
}


if (failures.length > 0) {
  console.error(failures.join('\n'));
  process.exit(1);
}
console.log('release-publish: all cases passed');
