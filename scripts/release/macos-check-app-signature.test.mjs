// Tests for scripts/macos-check-app-signature.sh, the macOS leg's gate on how
// the .app and .dmg it built are signed. `codesign` is replaced by a stub on
// PATH, so the cases run on any host with bash and openssl.
//
// Run: node scripts/release/macos-check-app-signature.test.mjs
import { spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), '..', 'macos-check-app-signature.sh');
const IDENTITY = 'PlateVault Self-Signed';
const failures = [];

// A stub hdiutil: `attach -mountpoint DIR` lays out DIR as the image's
// contents, with STUB_DMG_APPS .app bundles (default 1); `detach` is logged.
const HDIUTIL = `#!/usr/bin/env bash
printf 'hdiutil %s\\n' "$*" >> "$STUB_LOG"
if [ "$1" = attach ]; then
  while [ "$#" -gt 0 ]; do
    if [ "$1" = -mountpoint ]; then mp="$2"; fi
    shift
  done
  for i in $(seq 1 "\${STUB_DMG_APPS:-1}"); do mkdir -p "$mp/PlateVault$i.app"; done
fi
exit 0
`;

// The stub answers the four codesign forms the script uses, from STUB_* vars.
// A --verify with -R=<requirement> passes only when the requirement is
// Apple-anchored with the Developer ID markers and STUB_TEAM's OU, and the
// stubbed signature has an Apple anchor (STUB_APPLE_ANCHOR, default on), as
// the real codesign would decide from the certificate chain.
const STUB = `#!/usr/bin/env bash
printf '%s\\n' "$*" >> "$STUB_LOG"
target="\${@: -1}"
is_dmg=false; case "$target" in *.dmg) is_dmg=true ;; esac
unsigned=false
if [ "$is_dmg" = true ] && [ -n "\${STUB_DMG_UNSIGNED:-}" ]; then unsigned=true; fi
for arg in "$@"; do
  case "$arg" in
    --verify)
      if [ "$unsigned" = true ]; then echo "$target: code object is not signed at all" >&2; exit 1; fi
      case "$target" in *"\${STUB_VERIFY_FAIL:-//none//}"*) echo "$target: invalid signature" >&2; exit 1 ;; esac
      for r in "$@"; do
        case "$r" in -R=*)
          req="\${r#-R=}"
          case "$req" in
            *'anchor apple generic'*'certificate 1[field.1.2.840.113635.100.6.2.6] exists'*'certificate leaf[field.1.2.840.113635.100.6.1.13] exists'*"certificate leaf[subject.OU] = \\"\${STUB_TEAM:-}\\""*) ;;
            *) echo "$target: test-requirement: code failed to satisfy specified code requirement(s)" >&2; exit 3 ;;
          esac
          if [ -z "\${STUB_APPLE_ANCHOR-1}" ]; then echo "$target: test-requirement: code failed to satisfy specified code requirement(s)" >&2; exit 3; fi
        esac
      done
      exit 0 ;;
    --extract-certificates=*)
      [ "$unsigned" = true ] && exit 1
      cp "$STUB_CERT" "\${arg#--extract-certificates=}0"; exit 0 ;;
    -r-)
      echo 'designated => identifier "com.platevault.app"'; exit 0 ;;
  esac
done
if [ "$unsigned" = true ]; then echo "$target: code object is not signed at all" >&2; exit 1; fi
{
  echo "Executable=$target"
  echo "Identifier=com.platevault.app"
  if [ -n "\${STUB_ADHOC:-}" ]; then echo "Signature=adhoc"; else
    echo "Signature size=1234"
    echo "Authority=\${STUB_AUTHORITY}"
    if [ -n "\${STUB_CHAIN:-}" ]; then
      IFS='|' read -r -a chain <<< "$STUB_CHAIN"
      for ca in "\${chain[@]}"; do echo "Authority=$ca"; done
    fi
  fi
} >&2
`;

function makeCert(dir, name) {
  const der = join(dir, `${name}.der`);
  const made = spawnSync('openssl', ['req', '-x509', '-newkey', 'ed25519', '-nodes', '-keyout', join(dir, `${name}.key`),
    '-subj', `/CN=${name}`, '-days', '1', '-outform', 'DER', '-out', der], { encoding: 'utf8' });
  if (made.status !== 0) throw new Error(made.stderr);
  const fp = spawnSync('openssl', ['x509', '-inform', 'DER', '-in', der, '-noout', '-fingerprint', '-sha256'], { encoding: 'utf8' });
  return { der, fingerprint: fp.stdout.trim().split('=')[1] };
}

const work = mkdtempSync(join(tmpdir(), 'macos-check-sig-'));
const pinned = makeCert(work, 'pinned');
const other = makeCert(work, 'other');

function run(name, { env = {}, dmg = true, expectStatus, pattern, logPattern }) {
  const root = mkdtempSync(join(work, 'case-'));
  mkdirSync(join(root, 'bin'));
  writeFileSync(join(root, 'bin', 'codesign'), STUB);
  chmodSync(join(root, 'bin', 'codesign'), 0o755);
  writeFileSync(join(root, 'bin', 'hdiutil'), HDIUTIL);
  chmodSync(join(root, 'bin', 'hdiutil'), 0o755);
  mkdirSync(join(root, 'target/release/bundle/macos/PlateVault.app'), { recursive: true });
  if (dmg) {
    mkdirSync(join(root, 'target/release/bundle/dmg'), { recursive: true });
    writeFileSync(join(root, 'target/release/bundle/dmg/PlateVault_0.7.0_aarch64.dmg'), 'dmg');
  }
  const pinFile = join(root, 'pin.sha256');
  writeFileSync(pinFile, `# comment line\n${pinned.fingerprint}\n`);
  const log = join(root, 'codesign.log');
  const result = spawnSync('bash', [SCRIPT], {
    cwd: root,
    encoding: 'utf8',
    env: {
      ...process.env,
      PATH: `${join(root, 'bin')}${delimiter}${process.env.PATH}`,
      RUNNER_TEMP: root,
      STUB_LOG: log,
      STUB_CERT: pinned.der,
      STUB_AUTHORITY: IDENTITY,
      MACOS_SIGNING_CERT_SHA256_FILE: pinFile,
      APPLE_SIGNING_IDENTITY: IDENTITY,
      ...env,
    },
  });
  const out = `${result.stdout}${result.stderr}`;
  const calls = existsSync(log) ? readFileSync(log, 'utf8') : '';
  if (result.status !== expectStatus) failures.push(`${name}: exit ${result.status}, expected ${expectStatus}\n${out}`);
  if (pattern && !pattern.test(out)) failures.push(`${name}: output does not match ${pattern}\n${out}`);
  if (logPattern && !logPattern.test(calls)) failures.push(`${name}: codesign calls do not match ${logPattern}\n${calls}`);
}

run('pinned identity on .app and .dmg passes', {
  expectStatus: 0,
  pattern: new RegExp(`signed by '${IDENTITY}' \\(SHA-256 ${pinned.fingerprint}\\)`),
  logPattern: new RegExp([
    '--verify --deep --strict[^\\n]*bundle/macos/PlateVault\\.app\\n',
    '[\\s\\S]*--verify --deep --strict[^\\n]*\\.dmg\\n',
    '[\\s\\S]*hdiutil attach -readonly -nobrowse [^\\n]*-mountpoint [^\\n]*dmg-mount[^\\n]*\\.dmg\\n',
    '[\\s\\S]*--verify --deep --strict[^\\n]*dmg-mount[^\\n]*/PlateVault1\\.app\\n',
    '[\\s\\S]*hdiutil detach [^\\n]*dmg-mount',
  ].join('')),
});
run('the .app inside the .dmg that fails verification fails', {
  env: { STUB_VERIFY_FAIL: 'PlateVault1.app' },
  expectStatus: 1,
  pattern: /invalid signature/,
  logPattern: /hdiutil detach/,
});
run('a .dmg with no .app inside fails', { env: { STUB_DMG_APPS: '0' }, expectStatus: 1, pattern: /expected one \.app inside/ });
run('another certificate with the same name fails', {
  env: { STUB_CERT: other.der },
  expectStatus: 1,
  pattern: /expected the pinned certificate/,
});
run('another authority fails', { env: { STUB_AUTHORITY: 'Someone Else' }, expectStatus: 1, pattern: /Someone Else/ });
run('ad-hoc with an imported identity fails', { env: { STUB_ADHOC: '1' }, expectStatus: 1, pattern: /ad-hoc/ });
run('an unsigned .dmg fails', { env: { STUB_DMG_UNSIGNED: '1' }, expectStatus: 1, pattern: /\.dmg/ });
run('a .dmg that fails verification fails', { env: { STUB_VERIFY_FAIL: '.dmg' }, expectStatus: 1, pattern: /invalid signature/ });
run('an .app that fails deep verification fails', { env: { STUB_VERIFY_FAIL: 'PlateVault.app' }, expectStatus: 1 });
run('a missing .dmg fails when signing', { dmg: false, expectStatus: 1, pattern: /\.dmg/ });
run('without an identity an ad-hoc build is only reported', {
  env: { APPLE_SIGNING_IDENTITY: '', STUB_ADHOC: '1' },
  expectStatus: 0,
  pattern: /ad-hoc signed/,
});
run('a signed leg without an identity fails, even on an ad-hoc build', {
  env: { APPLE_SIGNING_IDENTITY: '', STUB_ADHOC: '1', MACOS_REQUIRE_SIGNED: '1' },
  expectStatus: 1,
  pattern: /MACOS_REQUIRE_SIGNED is set but no signing identity was imported/,
});
run('a signed leg with an ad-hoc .app fails', {
  env: { STUB_ADHOC: '1', MACOS_REQUIRE_SIGNED: '1' },
  expectStatus: 1,
  pattern: /ad-hoc/,
});
run('a signed leg with the pinned identity checks the .dmg too', {
  env: { MACOS_REQUIRE_SIGNED: '1' },
  expectStatus: 0,
  logPattern: /--verify --deep --strict[^\n]*\.dmg\n[\s\S]*hdiutil attach/,
});
run('a signed leg with an unsigned .dmg fails', { env: { MACOS_REQUIRE_SIGNED: '1', STUB_DMG_UNSIGNED: '1' }, expectStatus: 1, pattern: /\.dmg/ });

// Developer ID mode (vars.ENABLE_MACOS_SIGNING): the identity comes from
// MACOS_DEVELOPER_ID_IDENTITY and the chain must be Apple's, not the pin.
const DEV_ID = 'Developer ID Application: PlateVault (TEAM123456)';
const DEV_CHAIN = 'Developer ID Certification Authority|Apple Root CA';
const devEnv = (extra = {}) => ({
  MACOS_SIGNING_MODE: 'developer-id', MACOS_DEVELOPER_ID_IDENTITY: DEV_ID, MACOS_DEVELOPER_ID_TEAM: 'TEAM123456',
  MACOS_REQUIRE_SIGNED: '1', APPLE_SIGNING_IDENTITY: '', STUB_AUTHORITY: DEV_ID, STUB_CHAIN: DEV_CHAIN,
  STUB_TEAM: 'TEAM123456', STUB_CERT: other.der, ...extra,
});
const DEV_REQ = '-R=anchor apple generic and certificate 1\\[field\\.1\\.2\\.840\\.113635\\.100\\.6\\.2\\.6\\] exists and '
  + 'certificate leaf\\[field\\.1\\.2\\.840\\.113635\\.100\\.6\\.1\\.13\\] exists and certificate leaf\\[subject\\.OU\\] = "TEAM123456"';
run('Developer ID: a Developer ID app, dmg and enclosed app pass, without the self-signed pin', {
  env: devEnv(),
  expectStatus: 0,
  pattern: /\(Developer ID\)\.[\s\S]*\.dmg is signed by[\s\S]*PlateVault1\.app is signed by/,
  logPattern: new RegExp([
    `--verify --deep --strict --verbose=2 ${DEV_REQ} [^\\n]*bundle/macos/PlateVault\\.app\\n`,
    `[\\s\\S]*--verify --deep --strict --verbose=2 ${DEV_REQ} [^\\n]*\\.dmg\\n`,
    '[\\s\\S]*hdiutil attach',
    `[\\s\\S]*--verify --deep --strict --verbose=2 ${DEV_REQ} [^\\n]*PlateVault1\\.app\\n`,
  ].join('')),
});
run('Developer ID: matching names without an Apple anchor fail the requirement', {
  env: devEnv({ STUB_APPLE_ANCHOR: '' }),
  expectStatus: 1,
  pattern: /does not satisfy the Developer ID requirement for team TEAM123456/,
});
run('Developer ID: matching names with another team fail the requirement', {
  env: devEnv({ STUB_TEAM: 'OTHER98765' }),
  expectStatus: 1,
  pattern: /does not satisfy the Developer ID requirement/,
});
run('Developer ID: an enclosed app that fails the requirement fails', {
  env: devEnv({ STUB_VERIFY_FAIL: 'PlateVault1.app' }),
  expectStatus: 1,
  pattern: /PlateVault1\.app[^\n]*does not satisfy the Developer ID requirement/,
});
run('Developer ID: a missing team id fails', { env: devEnv({ MACOS_DEVELOPER_ID_TEAM: '' }), expectStatus: 1, pattern: /MACOS_DEVELOPER_ID_TEAM is ''/ });
run('Developer ID: a malformed team id fails', {
  env: devEnv({ MACOS_DEVELOPER_ID_TEAM: 'X" or anchor trusted' }),
  expectStatus: 1,
  pattern: /expected a 10-character Apple team id/,
});
run('Developer ID: an ad-hoc app fails', { env: devEnv({ STUB_ADHOC: '1' }), expectStatus: 1, pattern: /ad-hoc/ });
run('Developer ID: an unsigned dmg fails', { env: devEnv({ STUB_DMG_UNSIGNED: '1' }), expectStatus: 1, pattern: /\.dmg is not signed/ });
run('Developer ID: a missing dmg fails', { dmg: false, env: devEnv(), expectStatus: 1, pattern: /no \.dmg/ });
run('Developer ID: another authority fails', { env: devEnv({ STUB_AUTHORITY: 'Developer ID Application: Someone Else (X)' }), expectStatus: 1, pattern: /Someone Else/ });
run('Developer ID: a self-signed certificate named like the identity fails', {
  env: devEnv({ STUB_CHAIN: '', STUB_APPLE_ANCHOR: '' }),
  expectStatus: 1,
  pattern: /does not satisfy the Developer ID requirement/,
});
run('Developer ID: an empty identity fails, even on an ad-hoc build', {
  env: devEnv({ MACOS_DEVELOPER_ID_IDENTITY: '', STUB_ADHOC: '1', MACOS_REQUIRE_SIGNED: '' }),
  expectStatus: 1,
  pattern: /MACOS_DEVELOPER_ID_IDENTITY is empty/,
});
run('Developer ID: the imported self-signed identity is not accepted in its place', {
  env: devEnv({ MACOS_DEVELOPER_ID_IDENTITY: '', APPLE_SIGNING_IDENTITY: IDENTITY, STUB_AUTHORITY: IDENTITY, STUB_CHAIN: '', STUB_CERT: pinned.der }),
  expectStatus: 1,
  pattern: /MACOS_DEVELOPER_ID_IDENTITY is empty/,
});
run('an unknown signing mode fails', { env: { MACOS_SIGNING_MODE: 'ad-hoc' }, expectStatus: 2, pattern: /expected self-signed or developer-id/ });

rmSync(work, { recursive: true, force: true });
if (failures.length > 0) {
  console.error(failures.join('\n\n'));
  process.exit(1);
}
console.log('macos-check-app-signature: all cases passed');
