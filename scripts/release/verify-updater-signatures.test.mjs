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

/**
 * A bundle dir with updater payloads, and a tauri.conf.json naming `appKey`.
 * `payloads` lists the files, each `{ name, sig, signKey, signedVersion, tamper }`;
 * by default one signed macOS .app.tar.gz.
 */
function fixture({ appKey, signKey, version = '0.7.0', signedVersion = version, tamper = false, sig = true, leg = 'darwin', payloads, dirName = 'bundle' }) {
  const root = mkdtempSync(join(tmpdir(), 'verify-updater-sigs-'));
  const conf = join(root, 'tauri.conf.json');
  writeFileSync(conf, JSON.stringify({ version, plugins: { updater: { pubkey: appKey.pubkey } } }));
  const dir = join(root, dirName);
  const list = payloads ?? [{ name: 'macos/PlateVault.app.tar.gz', sig, signKey, signedVersion, tamper }];
  for (const p of list) {
    const path = join(dir, p.name);
    mkdirSync(dirname(path), { recursive: true });
    const data = Buffer.from(`payload bytes of ${p.name}`);
    writeFileSync(path, p.tamper ? Buffer.from('other bytes') : data);
    if (p.sig !== false) {
      writeFileSync(`${path}.sig`, signFile(data, p.name, p.signKey ?? appKey, p.signedVersion ?? version));
    }
  }
  // The .app bundle directory and the dmg are no updater payloads.
  mkdirSync(join(dir, 'macos', 'PlateVault.app', 'Contents'), { recursive: true });
  writeFileSync(join(dir, 'macos', 'PlateVault.app', 'Contents', 'x.app.tar.gz'), 'inside the app');
  return { root, conf, dir, leg, files: list.map((p) => join(dir, p.name)) };
}

function run(f) {
  const targets = f.raw ?? (f.json ? f.json.flatMap((list) => ['--paths-json', JSON.stringify(list)]) : [f.dir]);
  const result = spawnSync(process.execPath, [SCRIPT, '--leg', f.leg, '--tauri-conf', f.conf, ...targets], {
    encoding: 'utf8',
    env: { ...process.env, GITHUB_STEP_SUMMARY: '' },
  });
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
const windows = (msi) => [
  { name: 'nsis/PlateVault_0.7.0_x64-setup.exe' },
  { name: 'msi/PlateVault_0.7.0_x64_en-US.msi', ...msi },
];
const linux = [
  { name: 'appimage/PlateVault_0.7.0_amd64.AppImage' },
  { name: 'deb/PlateVault_0.7.0_amd64.deb' },
  { name: 'rpm/PlateVault-0.7.0-1.x86_64.rpm' },
];

expect('a good signature passes', fixture({ appKey, signKey: appKey }), 0, /verified 1 updater signature/);
expect('a signature by another key fails', fixture({ appKey, signKey: otherKey }), 1, /PlateVault\.app\.tar\.gz/);
expect('a changed payload fails', fixture({ appKey, signKey: appKey, tamper: true }), 1, /does not verify/);
expect('a signature for another version fails', fixture({ appKey, signKey: appKey, signedVersion: '0.6.1' }), 1, /0\.6\.1/);
expect('no signature at all fails', fixture({ appKey, signKey: appKey, sig: false }), 1, /has no signature/);
expect('both Windows installers signed pass', fixture({ appKey, leg: 'windows', payloads: windows({}) }), 0, /verified 2 updater signature/);
expect('two payloads with one good .sig fail', fixture({ appKey, leg: 'windows', payloads: windows({ sig: false }) }), 1,
  /msi: \S*PlateVault_0\.7\.0_x64_en-US\.msi has no signature/);
expect('all three Linux packages signed pass', fixture({ appKey, leg: 'linux', payloads: linux }), 0, /verified 3 updater signature/);
expect('a missing expected payload fails', fixture({ appKey, leg: 'linux', payloads: linux.slice(0, 2) }), 1, /rpm: \(none\) expected one \.rpm payload, found 0/);
expect('two payloads of one kind fail', fixture({ appKey, leg: 'linux', payloads: [...linux, { name: 'old/PlateVault_0.6.0_amd64.deb' }] }), 1,
  /expected one \.deb payload, found 2/);
expect('an unknown leg is a usage error', fixture({ appKey, leg: 'beos' }), 2, /usage/);

// tauri-action's artifactPaths, a JSON array, passed through as JSON: the
// payloads and their .sig files under a path with spaces, as on Windows.
const asJson = (f, split = false) => {
  const paths = f.files.flatMap((file) => [file, `${file}.sig`]);
  return { ...f, json: split ? [paths.slice(0, 2), paths.slice(2)] : [paths] };
};
expect('paths given as JSON under a path with spaces pass',
  asJson(fixture({ appKey, leg: 'windows', payloads: windows({}), dirName: 'Program Files/release bundle' }), true), 0, /verified 2 updater signature/);
expect('a JSON path list still needs every payload',
  asJson(fixture({ appKey, leg: 'windows', payloads: windows({}).slice(0, 1), dirName: 'Program Files/release bundle' })), 1, /expected one \.msi payload, found 0/);
{
  const f = fixture({ appKey, leg: 'windows', payloads: windows({}) });
  expect('a path with a trailing carriage return is not silently fixed',
    { ...f, json: [[`${f.files[0]}\r`, `${f.files[1]}`]] }, 1, /./);
}
expect('a --paths-json that is no array is a usage error', { ...fixture({ appKey }), raw: ['--paths-json', '{"a":1}'] }, 2, /JSON array/);

if (failures.length > 0) {
  console.error(failures.join('\n\n'));
  process.exit(1);
}
console.log('verify-updater-signatures: all cases passed');
