#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Copies one build leg's verified bundles into a staging directory under the
// names its release assets carry, for the leg's workflow artifact. The
// publish job of build-installers.yml uploads them once every leg passed.
//
// The paths stay JSON until this script reads them, so no shell splits them:
// a Windows path with spaces or a CRLF from jq.exe never reaches a file name.
// Each name is the file's own, except the macOS updater archive, which gains
// the version and arch (PlateVault.app.tar.gz ->
// PlateVault_<version>_<arch>.app.tar.gz), the name
// scripts/assemble-updater-manifest.mjs matches. A directory (the .app
// bundle) is no release asset and is skipped.
//
// Usage:
//   node scripts/release/stage-release-assets.mjs --out DIR [--version V] [--arch A] \
//     --paths-json '<JSON array>' [--paths-json '<JSON array>']...
// --version defaults to apps/desktop/src-tauri/tauri.conf.json's; --arch to
// aarch64 on arm64 and x64 otherwise.
import { constants, copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { basename, join } from 'node:path';
import { pathToFileURL } from 'node:url';

/** Parses one --paths-json value: a JSON array of strings. */
export function parsePathList(text) {
  const list = JSON.parse(text === undefined || text === '' ? '[]' : text);
  if (!Array.isArray(list) || list.some((p) => typeof p !== 'string' || p === '')) {
    throw new Error(`expected a JSON array of paths, got ${text}`);
  }
  return list;
}

/** The release asset name for a file this leg built. */
export function assetName(file, version, arch) {
  const name = basename(file);
  const at = name.indexOf('.app.tar.gz');
  if (at < 0) return name;
  return `${name.slice(0, at)}_${version}_${arch}${name.slice(at)}`;
}

/**
 * Copies the files among `paths` into `out`; returns the staged paths.
 * Every input is checked before `out` is touched, and `out` must be absent or
 * empty: an existing file there is never deleted or overwritten.
 */
export function stage(paths, out, version, arch) {
  const staged = new Map();
  for (const path of [...new Set(paths)]) {
    if (statSync(path).isDirectory()) continue;
    const name = assetName(path, version, arch);
    if (staged.has(name)) throw new Error(`two files would be uploaded as ${name}: ${staged.get(name)} and ${path}`);
    staged.set(name, path);
  }
  if (staged.size === 0) throw new Error('no bundles to stage');
  if (existsSync(out) && readdirSync(out).length > 0) throw new Error(`${out} is not empty; stage into a fresh directory`);
  mkdirSync(out, { recursive: true });
  for (const [name, path] of staged) copyFileSync(path, join(out, name), constants.COPYFILE_EXCL);
  return [...staged.keys()].map((name) => join(out, name));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  let out;
  let version;
  let arch = process.arch === 'arm64' ? 'aarch64' : 'x64';
  const paths = [];
  try {
    for (let i = 0; i < args.length; i += 2) {
      const value = args[i + 1];
      if (args[i] === '--out') out = value;
      else if (args[i] === '--version') version = value;
      else if (args[i] === '--arch') arch = value;
      else if (args[i] === '--paths-json') paths.push(...parsePathList(value));
      else throw new Error(`unknown argument ${args[i]}`);
    }
    if (!out) throw new Error('--out is required');
    version ??= JSON.parse(readFileSync('apps/desktop/src-tauri/tauri.conf.json', 'utf8')).version;
    for (const file of stage(paths, out, version, arch)) console.log(`staged ${basename(file)}`);
  } catch (error) {
    console.error(`::error::${error.message}`);
    process.exit(1);
  }
}
