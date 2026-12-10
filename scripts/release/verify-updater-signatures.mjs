#!/usr/bin/env node
// Fails a build leg when an updater `.sig` it just produced does not verify
// against the public key the app embeds, with the same checks the in-app
// updaters and the release's updater-manifest gate run
// (scripts/assemble-updater-manifest.mjs `verifySignature`).
//
// Usage:
//   node scripts/release/verify-updater-signatures.mjs \
//     [--tauri-conf apps/desktop/src-tauri/tauri.conf.json] <dir-or-.sig>...
//
// Every `<name>.sig` found under the given directories (or named directly) is
// checked over its sibling `<name>`, for the version in tauri.conf.json. It
// exits 1 when any signature fails, or when it finds none at all: a leg that
// signs nothing has not produced updater artifacts. It prints file names and
// key ids only; the signatures are public, and no secret is read.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';

import { parsePublicKey, verifySignature } from '../assemble-updater-manifest.mjs';

function collect(path, out) {
  if (statSync(path).isDirectory()) {
    for (const entry of readdirSync(path)) collect(join(path, entry), out);
  } else if (path.endsWith('.sig')) {
    out.push(path);
  }
}

const args = process.argv.slice(2);
let confPath = 'apps/desktop/src-tauri/tauri.conf.json';
const roots = [];
for (let i = 0; i < args.length; i += 1) {
  if (args[i] === '--tauri-conf') {
    confPath = args[i + 1];
    i += 1;
  } else {
    roots.push(args[i]);
  }
}
if (!confPath || roots.length === 0) {
  console.error('usage: verify-updater-signatures.mjs [--tauri-conf PATH] <dir-or-.sig>...');
  process.exit(2);
}

const conf = JSON.parse(readFileSync(confPath, 'utf8'));
const version = conf.version;
const publicKey = parsePublicKey(conf.plugins?.updater?.pubkey ?? '');

const sigs = [];
for (const root of roots) collect(root, sigs);
if (sigs.length === 0) {
  console.error(`::error::no updater signatures (*.sig) under ${roots.join(', ')}`);
  process.exit(1);
}

let failed = 0;
for (const sigPath of sigs.sort()) {
  const payload = sigPath.slice(0, -'.sig'.length);
  let problem;
  try {
    problem = verifySignature(readFileSync(payload), readFileSync(sigPath, 'utf8').trim(), publicKey, version);
  } catch (error) {
    problem = `cannot be checked: ${error.message}`;
  }
  if (problem) {
    failed += 1;
    console.error(`::error::${sigPath} ${problem}`);
  } else {
    console.log(`ok ${sigPath} (version ${version})`);
  }
}
if (failed > 0) process.exit(1);
console.log(`verified ${sigs.length} updater signature(s) against the tauri.conf.json public key`);
