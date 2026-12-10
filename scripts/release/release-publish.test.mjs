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
import { chmodSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';

import { checkDispatch, isReleaseRef } from './check-dispatch-ref.mjs';
import { assetName, parsePathList, stage } from './stage-release-assets.mjs';
import { checkLegs, collectLocal, plan } from './upload-release-assets.mjs';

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

for (const ref of ['refs/heads/main', 'refs/tags/rc/v0.8.0-rc.2', 'refs/tags/rc/v10.20.30-rc.11']) {
  check(isReleaseRef(ref), `${ref} is a release ref`);
}
for (const ref of ['refs/heads/feat/release-signing-verify', 'refs/heads/main-copy', 'refs/heads/mainx', 'refs/tags/v0.8.0',
  'refs/pull/2065/merge', 'main', '', undefined, 'refs/heads/rc/', 'refs/heads/xrc/v1', 'refs/heads/rc/v0.8.0',
  'refs/tags/rc/v0.8.0', 'refs/tags/rc/vanything', 'refs/tags/rc/v0.8.0-rc.2x', 'refs/tags/rc/v0.8-rc.1']) {
  check(!isReleaseRef(ref), `${String(ref)} is refused`);
}
{
  // A repo with main and a side commit off main, as the guard's checkout of
  // main sees a tag or dispatch that points elsewhere.
  const repo = mkdtempSync(join(tmpdir(), 'dispatch-ref-'));
  const git = (...args) => {
    const r = spawnSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', '-c', 'commit.gpgsign=false', ...args], { cwd: repo, encoding: 'utf8' });
    if (r.status !== 0) throw new Error(`git ${args.join(' ')}: ${r.stderr}`);
    return r.stdout.trim();
  };
  git('init', '-q', '-b', 'main');
  git('commit', '-q', '--allow-empty', '-m', 'one');
  const onMain = git('rev-parse', 'HEAD');
  git('commit', '-q', '--allow-empty', '-m', 'two');
  git('checkout', '-q', '-b', 'side', onMain);
  git('commit', '-q', '--allow-empty', '-m', 'unreviewed');
  const offMain = git('rev-parse', 'HEAD');
  git('checkout', '-q', 'main');

  check(checkDispatch({ ref: 'refs/heads/main', sha: onMain, cwd: repo }) === '', 'main at a commit of main may sign');
  check(checkDispatch({ ref: 'refs/tags/rc/v0.8.0-rc.2', sha: onMain, cwd: repo }) === '', 'a candidate tag at a commit of main may sign');
  check(/not a commit of main/.test(checkDispatch({ ref: 'refs/tags/rc/v0.8.0-rc.2', sha: offMain, cwd: repo })),
    'a valid candidate tag whose commit is not on main is refused');
  check(/not a commit of main/.test(checkDispatch({ ref: 'refs/heads/main', sha: offMain, cwd: repo })),
    'main naming a commit not on main is refused');
  check(/not a commit of main/.test(checkDispatch({ ref: 'refs/heads/main', sha: 'f'.repeat(40), cwd: repo })),
    'an unknown commit is refused');
  check(/not a full commit SHA/.test(checkDispatch({ ref: 'refs/heads/main', sha: 'main', cwd: repo })), 'a SHA that is a ref name is refused');
  check(/dispatch this workflow from main/.test(checkDispatch({ ref: 'refs/heads/rc/v0.8.0', sha: onMain, cwd: repo })),
    'an rc/ branch is refused even at a commit of main');

  const cli = join(HERE, 'check-dispatch-ref.mjs');
  const refused = spawnSync(process.execPath, [cli, 'refs/tags/rc/v0.8.0-rc.2', offMain, '--main', 'HEAD'], { cwd: repo, encoding: 'utf8' });
  check(refused.status === 1 && /::error::refusing a signed build.*not a commit of main/.test(refused.stderr),
    `the CLI refuses a candidate tag off main: ${refused.status} ${refused.stderr}`);
  const branch = spawnSync(process.execPath, [cli, 'refs/heads/feat/release-signing-verify', onMain], { cwd: repo, encoding: 'utf8' });
  check(branch.status === 1 && /::error::refusing a signed build/.test(branch.stderr), `the CLI refuses a feature branch: ${branch.status} ${branch.stderr}`);
  const allowed = spawnSync(process.execPath, [cli, 'refs/heads/main', onMain], { cwd: repo, encoding: 'utf8' });
  check(allowed.status === 0, `the CLI allows main at a commit of main: ${allowed.status} ${allowed.stderr}`);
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

// The complete platform set, and the CLI's order: no release read or write
// before the set is complete and conflict-free, and notes kept.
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
    // A stub gh on PATH logs every call and answers the two reads.
    const bin = join(root, 'bin');
    mkdirSync(bin);
    const ghLog = join(root, 'gh.log');
    writeFileSync(join(bin, 'gh'), `#!/usr/bin/env bash
printf '%s\n' "$*" >> "$GH_LOG"
case "$*" in
  *releases/tags/*) printf '%s' "$STUB_RELEASE" ;;
  *assets\?per_page*) printf '%s\n' "$STUB_ASSETS" ;;
esac
exit 0
`);
    chmodSync(join(bin, 'gh'), 0o755);
    const notes = join(root, 'notes.md');
    writeFileSync(notes, 'notes from the original run');
    const cli = (legs, { release = { id: 7, name: 'v0.8.0', body: 'notes a maintainer corrected' }, assets = '' } = {}) => {
      rmSync(ghLog, { force: true });
      const legArgs = Object.entries(legs).flatMap(([os, dir]) => ['--leg', `${os}=${dir}`]);
      const r = spawnSync(process.execPath, [join(HERE, 'upload-release-assets.mjs'), '--tag', 'v0.8.0', '--repo', 'o/r', ...legArgs, '--notes-file', notes], {
        encoding: 'utf8',
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, GH_LOG: ghLog, STUB_RELEASE: JSON.stringify(release), STUB_ASSETS: assets },
      });
      let calls = '';
      try { calls = readFileSync(ghLog, 'utf8'); } catch { /* no call */ }
      return { ...r, calls };
    };

    const partial = cli({ windows: full.windows });
    check(partial.status === 1 && /not the complete platform set/.test(partial.stderr) && partial.calls === '',
      `a retry with only the Windows leg makes no gh call at all: ${partial.status} ${partial.calls}`);

    const msi = LEG_FILES.windows[1];
    const conflictAsset = JSON.stringify({ id: 9, name: msi, state: 'uploaded', digest: `sha256:${sha('other')}` });
    const conflicted = cli(full, { assets: conflictAsset });
    check(conflicted.status === 1 && /conflicting asset/.test(conflicted.stderr), `a conflicting retry fails: ${conflicted.stderr}`);
    check(!/release (edit|upload)/.test(conflicted.calls), `a conflicting retry edits no notes and uploads nothing: ${conflicted.calls}`);

    const fresh = cli(full);
    check(fresh.status === 0 && /release upload v0\.8\.0 /.test(fresh.calls) && !/release edit/.test(fresh.calls),
      `a release with notes gets its assets and keeps its notes: ${fresh.status} ${fresh.stderr} ${fresh.calls}`);
    check(!/--clobber/.test(fresh.calls), 'the upload never clobbers');

    const bare = cli(full, { release: { id: 7, name: '', body: '' } });
    check(bare.status === 0 && /release edit v0\.8\.0 --repo o\/r --notes-file \S+ --title v0\.8\.0/.test(bare.calls),
      `a release without notes gets the fallback notes, after the checks: ${bare.calls}`);
  }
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
  // Each leg's artifact is downloaded by name, so a missing one fails.
  for (const os of ['ubuntu-latest', 'macos-latest', 'windows-latest']) {
    check(new RegExp(`\\n {10}name: release-assets-${os}\\n`).test(j.publish ?? ''), `publish downloads release-assets-${os} by name`);
  }
  check(!/pattern: release-assets-\*/.test(j.publish ?? ''), 'publish downloads no wildcard set');
  check(/--leg "linux=[^"]*" --leg "darwin=[^"]*" --leg "windows=[^"]*"/.test(j.publish ?? ''), 'publish names each leg to the uploader');
  check(!/gh release edit/.test(j.publish ?? ''), 'publish edits no release notes itself');
  // A release or candidate macOS leg needs the imported identity before it builds or stages.
  const build = j.build ?? '';
  const at = (name) => build.indexOf(`- name: ${name}\n`);
  check(at('Require the imported identity') > at('Import the self-signed macOS signing identity') && at('Import the self-signed macOS signing identity') > 0,
    'the macOS leg requires the identity right after importing it');
  check(at('Require the imported identity') < at('Build and sign Tauri bundles') && at('Require the imported identity') < at('Stage the bundles for the release'),
    'a missing identity stops the macOS leg before it builds or stages');
  check(/- name: Check the macOS app signature\n[\s\S]*?MACOS_REQUIRE_SIGNED: \$\{\{ vars\.ENABLE_MACOS_SIGNING != 'true' && '1' \|\| '' \}\}\n/.test(build),
    'the macOS signature check refuses an ad-hoc bundle on the self-signed path');
  // A path list read in bash comes from jq -b, so jq.exe adds no CR.
  for (const line of code.split('\n').filter((l) => /jq -r/.test(l) && /artifact|PATHS|tauri \+/.test(l))) {
    check(/jq -r[a-z]*b|jq -[a-z]*b[a-z]*r/.test(line), `a path list read from jq uses -b: ${line.trim()}`);
  }
}
{
  const { jobs: j } = jobs('signed-build-check.yml');
  check(Boolean(j.guard) && /check-dispatch-ref\.mjs "\$REF" "\$SHA"/.test(j.guard) && !/secrets\./.test(j.guard), 'a keyless guard job checks the ref and its commit');
  check(/\n {10}ref: main\n/.test(j.guard ?? '') && /fetch-depth: 0/.test(j.guard ?? '') && !/github\.sha \}\}\n {10}persist/.test(j.guard ?? ''),
    'the guard runs trusted code: a full checkout of main, not the commit under test');
  check(/\n {4}needs: \[?guard\]?\n/.test(j.macos ?? ''), 'the signed job needs the guard');
  check(/MACOS_REQUIRE_SIGNED: '1'/.test(j.macos ?? ''), 'the signed check refuses an ad-hoc bundle');
  check(/ref: \$\{\{ github\.sha \}\}/.test(j.macos ?? '') && !/inputs\.ref/.test(j.macos ?? ''), 'the signed job checks out the event SHA, no input ref');
}

if (failures.length > 0) {
  console.error(failures.join('\n'));
  process.exit(1);
}
console.log('release-publish: all cases passed');
