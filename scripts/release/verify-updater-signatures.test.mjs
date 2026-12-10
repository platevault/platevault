// Tests for scripts/release/verify-updater-signatures.mjs, the gate that fails
// a build leg when an updater `.sig` it just produced does not verify against
// the public key the app embeds (apps/desktop/src-tauri/tauri.conf.json).
//
// Run: node scripts/release/verify-updater-signatures.test.mjs
//
// Signatures are made here in the minisign format `tauri signer sign` writes
// (`ED`: Ed25519 over BLAKE2b-512, with a version in the trusted comment), as
// scripts/assemble-updater-manifest.test.mjs does, so no private key is needed.
import { spawnSync } from 'node:child_process';
import { createHash, generateKeyPairSync, randomBytes, sign } from 'node:crypto';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), 'verify-updater-signatures.mjs');
const failures = [];

function makeKey() {
  const { publicKey, privateKey } = generateKeyPairSync('ed25519');
  const keyId = randomBytes(8);
  const raw = Buffer.from(publicKey.export({ format: 'jwk' }).x, 'base64url');
  const keyLine = Buffer.concat([Buffer.from('Ed', 'latin1'), keyId, raw]).toString('base64');
  const hexId = Buffer.from(keyId).reverse().toString('hex').toUpperCase();
  const pubkey = Buffer.from(`untrusted comment: minisign public key: ${hexId}\n${keyLine}\n`).toString('base64');
  return { privateKey, keyId, pubkey };
}

function signFile(data, fileName, key, version) {
  const digest = createHash('blake2b512').update(data).digest();
  const sig = sign(null, digest, key.privateKey);
  const trusted = `timestamp:1791820000\tfile:${fileName}\tversion:${version}`;
  const globalSig = sign(null, Buffer.concat([sig, Buffer.from(trusted)]), key.privateKey);
  const sigLine = Buffer.concat([Buffer.from('ED', 'latin1'), key.keyId, sig]).toString('base64');
  const box = `untrusted comment: signature from tauri secret key\n${sigLine}\ntrusted comment: ${trusted}\n${globalSig.toString('base64')}\n`;
  return Buffer.from(box).toString('base64');
}

/** A bundle dir with one signed updater payload, and a tauri.conf.json naming `key`. */
function fixture({ appKey, signKey, version = '0.7.0', signedVersion = version, tamper = false, sig = true }) {
  const root = mkdtempSync(join(tmpdir(), 'verify-updater-sigs-'));
  const conf = join(root, 'tauri.conf.json');
  writeFileSync(conf, JSON.stringify({ version, plugins: { updater: { pubkey: appKey.pubkey } } }));
  const dir = join(root, 'bundle', 'macos');
  mkdirSync(dir, { recursive: true });
  const name = `PlateVault_${version}_aarch64.app.tar.gz`;
  const data = Buffer.from('payload bytes');
  writeFileSync(join(dir, name), tamper ? Buffer.from('other bytes') : data);
  if (sig) writeFileSync(join(dir, `${name}.sig`), signFile(data, name, signKey, signedVersion));
  return { root, conf, dir: join(root, 'bundle') };
}

function run(f) {
  const result = spawnSync(process.execPath, [SCRIPT, '--tauri-conf', f.conf, f.dir], { encoding: 'utf8' });
  rmSync(f.root, { recursive: true, force: true });
  return result;
}

function expect(name, f, status, pattern) {
  const result = run(f);
  const out = `${result.stdout}${result.stderr}`;
  if (result.status !== status) failures.push(`${name}: exit ${result.status}, expected ${status}\n${out}`);
  if (pattern && !pattern.test(out)) failures.push(`${name}: output does not match ${pattern}\n${out}`);
}

const appKey = makeKey();
const otherKey = makeKey();

expect('a good signature passes', fixture({ appKey, signKey: appKey }), 0, /verified 1 updater signature/);
expect('a signature by another key fails', fixture({ appKey, signKey: otherKey }), 1, /PlateVault_0\.7\.0_aarch64\.app\.tar\.gz\.sig/);
expect('a changed payload fails', fixture({ appKey, signKey: appKey, tamper: true }), 1, /does not verify/);
expect('a signature for another version fails', fixture({ appKey, signKey: appKey, signedVersion: '0.6.1' }), 1, /0\.6\.1/);
expect('no signature at all fails', fixture({ appKey, signKey: appKey, sig: false }), 1, /no updater signatures/);

if (failures.length > 0) {
  console.error(failures.join('\n\n'));
  process.exit(1);
}
console.log('verify-updater-signatures: all cases passed');
