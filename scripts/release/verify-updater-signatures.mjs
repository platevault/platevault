#!/usr/bin/env node
// Fails a build leg unless every updater payload that leg ships carries a
// sibling `.sig` that verifies against the public key the app embeds, with the
// same checks the in-app updaters and the release's updater-manifest gate run
// (scripts/assemble-updater-manifest.mjs `verifySignature`).
//
// Usage:
//   node scripts/release/verify-updater-signatures.mjs --leg darwin|linux|windows \
//     [--tauri-conf apps/desktop/src-tauri/tauri.conf.json] \
//     [--paths-json '<JSON array of paths>']... [<file-or-dir>...]
//
// The leg's expected payloads come from UPDATER_BUNDLES, one per bundle row of
// that OS: the macOS .app.tar.gz, the Linux AppImage, deb and rpm, the Windows
// NSIS setup.exe and MSI. The files named (or found under the directories
// named; an .app bundle directory is skipped) must hold exactly one payload of
// each, and each needs `<payload>.sig` beside it that verifies for the version
// in tauri.conf.json. So a missing payload, a missing `.sig` or a bad one fails
// the leg, even when another payload's signature is good. It prints file names
// and the result only; the signatures are public, and no secret is read.
import { appendFileSync, existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { basename, join } from 'node:path';

import { parsePublicKey, UPDATER_BUNDLES, verifySignature } from '../assemble-updater-manifest.mjs';

/** How each UPDATER_BUNDLES row's payload is named on disk, before upload. */
const LOCAL_SUFFIX = {
  app: '.app.tar.gz',
  appimage: '.AppImage',
  deb: '.deb',
  rpm: '.rpm',
  nsis: '-setup.exe',
  msi: '.msi',
};

function collect(path, out) {
  if (statSync(path).isDirectory()) {
    if (path.endsWith('.app')) return;
    for (const entry of readdirSync(path)) collect(join(path, entry), out);
  } else {
    out.push(path);
  }
}

const args = process.argv.slice(2);
let confPath = 'apps/desktop/src-tauri/tauri.conf.json';
let leg;
const roots = [];
for (let i = 0; i < args.length; i += 1) {
  if (args[i] === '--tauri-conf') {
    confPath = args[i + 1];
    i += 1;
  } else if (args[i] === '--leg') {
    leg = args[i + 1];
    i += 1;
  } else if (args[i] === '--paths-json') {
    // A JSON array of paths, as tauri-action's artifactPaths output gives it.
    // Parsed here, so no shell splits the list: a Windows path keeps its
    // spaces and gains no carriage return.
    const list = JSON.parse(args[i + 1] || '[]');
    if (!Array.isArray(list) || list.some((p) => typeof p !== 'string' || p === '')) {
      console.error(`--paths-json wants a JSON array of paths, got ${args[i + 1]}`);
      process.exit(2);
    }
    roots.push(...list);
    i += 1;
  } else {
    roots.push(args[i]);
  }
}
const expected = UPDATER_BUNDLES.filter((row) => row.os === leg);
if (!confPath || roots.length === 0 || expected.length === 0) {
  console.error('usage: verify-updater-signatures.mjs --leg darwin|linux|windows [--tauri-conf PATH] <file-or-dir>...');
  process.exit(2);
}

const conf = JSON.parse(readFileSync(confPath, 'utf8'));
const version = conf.version;
const publicKey = parsePublicKey(conf.plugins?.updater?.pubkey ?? '');

const files = [];
for (const root of new Set(roots)) collect(root, files);

const results = [];
for (const { bundle } of expected) {
  const suffix = LOCAL_SUFFIX[bundle];
  const payloads = [...new Set(files.filter((file) => basename(file).endsWith(suffix)))].sort();
  if (payloads.length !== 1) {
    results.push({ bundle, payload: payloads.join(', ') || '(none)', problem: `expected one ${suffix} payload, found ${payloads.length}` });
    continue;
  }
  const [payload] = payloads;
  const sigPath = `${payload}.sig`;
  let problem;
  if (!existsSync(sigPath)) {
    problem = `has no signature ${basename(sigPath)}`;
  } else {
    try {
      problem = verifySignature(readFileSync(payload), readFileSync(sigPath, 'utf8').trim(), publicKey, version);
    } catch (error) {
      problem = `cannot be checked: ${error.message}`;
    }
  }
  results.push({ bundle, payload, problem });
}

const failed = results.filter((r) => r.problem);
for (const r of results) {
  if (r.problem) console.error(`::error::${r.bundle}: ${r.payload} ${r.problem}`);
  else console.log(`ok ${r.bundle}: ${r.payload}.sig (version ${version})`);
}
if (process.env.GITHUB_STEP_SUMMARY) {
  const rows = results.map((r) => `| ${r.bundle} | \`${basename(r.payload)}\` | ${r.problem ? `fail: ${r.problem}` : 'verified'} |`);
  appendFileSync(process.env.GITHUB_STEP_SUMMARY,
    `### Updater signatures (${leg}, version ${version})\n\n| Bundle | Payload | .sig |\n| --- | --- | --- |\n${rows.join('\n')}\n\n`);
}
if (failed.length > 0) process.exit(1);
console.log(`verified ${results.length} updater signature(s) for ${leg} against the tauri.conf.json public key`);
