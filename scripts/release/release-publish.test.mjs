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
    // A stub gh on PATH logs every call and answers the two reads.
    const bin = join(root, 'bin');
    mkdirSync(bin);
    const ghLog = join(root, 'gh.log');
    writeFileSync(join(bin, 'gh'), `#!/usr/bin/env bash
printf '%s\n' "$*" >> "$GH_LOG"
case "$*" in
  *releases\?per_page*) printf '%s\n' "$STUB_RELEASE" ;;
  *assets\?per_page*) printf '%s\n' "$STUB_ASSETS" ;;
esac
exit 0
`);
    chmodSync(join(bin, 'gh'), 0o755);
    const cli = (legs, { release = { id: 7, name: 'v0.8.0', body: 'notes a maintainer corrected', draft: true }, assets = '' } = {}) => {
      rmSync(ghLog, { force: true });
      const legArgs = Object.entries(legs).flatMap(([os, dir]) => ['--leg', `${os}=${dir}`]);
      const r = spawnSync(process.execPath, [join(HERE, 'upload-release-assets.mjs'), '--tag', 'v0.8.0', '--repo', 'o/r', ...legArgs], {
        encoding: 'utf8',
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, GH_LOG: ghLog, STUB_RELEASE: JSON.stringify({ tag_name: 'v0.8.0', ...release }), STUB_ASSETS: assets },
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
    const notesArg = spawnSync(process.execPath, [join(HERE, 'upload-release-assets.mjs'), '--tag', 'v0.8.0', '--repo', 'o/r', '--notes-file', join(root, 'notes.md')],
      { encoding: 'utf8', env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, GH_LOG: ghLog } });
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

/** Job ids whose steps write a release with gh, each write step guarded or not. */
function releaseWrites(file) {
  const { jobs: j } = jobs(file);
  const out = [];
  for (const [id, block] of Object.entries(j)) {
    for (const step of steps(block)) {
      const code = step.split('\n').filter((line) => !line.trim().startsWith('#')).join('\n');
      if (!/gh release (upload|edit)/.test(code)) continue;
      const guarded = /\n {8}if: steps\.state\.outputs\.draft == 'true'\n/.test(step)
        || /--json isDraft --jq \.isDraft\)" != true \]; then[\s\S]*?exit 0/.test(code);
      out.push({ id, guarded, draftChecked: /--json isDraft/.test(block) });
    }
  }
  return out;
}

for (const file of ['release-candidate.yml', 'release-please.yml']) {
  const writes = releaseWrites(file);
  check(writes.length > 0, `${file} has release writes to check`);
  for (const { id, guarded, draftChecked } of writes) {
    check(guarded && draftChecked, `${file} ${id}: every gh release upload or edit runs only while the release is a draft`);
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

{
  // A late stable retry never moves `latest` back to an older release.
  const { jobs: j } = jobs('release-please.yml');
  const publish = j['publish-release'] ?? '';
  check(/"--latest=\$\{latest\}"/.test(publish) && /sort -V/.test(publish) && !/--latest\s*$/m.test(publish),
    'publish-release makes the release latest only when no newer stable release is published');
}

if (failures.length > 0) {
  console.error(failures.join('\n'));
  process.exit(1);
}
console.log('release-publish: all cases passed');
