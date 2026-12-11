#!/usr/bin/env bash
# Prints how the macOS .app and .dmg that the Tauri bundler just built are
# signed, and checks them. Called by the macOS build leg in
# .github/workflows/build-installers.yml after tauri-action, and by
# .github/workflows/signed-build-check.yml, from the repository root.
#
# Usage: scripts/macos-check-app-signature.sh [PATH/TO/App.app]
# Without an argument it looks for the one .app under
# target/**/release/bundle/macos and the .dmg files under
# target/**/release/bundle/dmg.
#
# MACOS_SIGNING_MODE picks which identity a signed bundle must carry:
#   - self-signed (the default): APPLE_SIGNING_IDENTITY, which the self-signed
#     import step exports through GITHUB_ENV, from the leaf certificate whose
#     SHA-256 fingerprint is pinned in scripts/release/macos-signing-cert.sha256
#     (MACOS_SIGNING_CERT_SHA256_FILE overrides the path), so another
#     certificate with the same name fails;
#   - developer-id (vars.ENABLE_MACOS_SIGNING): MACOS_DEVELOPER_ID_IDENTITY,
#     and codesign must verify the signature against a code requirement
#     anchored to Apple: an Apple-issued chain (anchor apple generic), the
#     Developer ID intermediate and Developer ID Application leaf markers, and
#     the leaf's team (subject.OU) equal to MACOS_DEVELOPER_ID_TEAM, a
#     non-secret 10-character team id. Certificate names alone prove nothing
#     here. The self-signed pin is not used in this mode.
# When that identity is set, the .app and each .dmg must:
#   - not be ad-hoc signed, and carry that identity as their first Authority;
#   - match the mode's certificate check above;
#   - pass `codesign --verify --deep --strict`.
# Each .dmg is also attached read-only (hdiutil attach -readonly -nobrowse) and
# the one .app inside it gets the same checks, since the outer image's
# signature says nothing about the copy users install. At least one .dmg must
# exist then. Without APPLE_SIGNING_IDENTITY, an ad-hoc bundle is only
# reported: that is a local build's expected result. A release or candidate
# leg, and the signed build check, set MACOS_REQUIRE_SIGNED=1: then a missing
# APPLE_SIGNING_IDENTITY fails before any bundle is looked at, so an ad-hoc
# .app or .dmg can never pass a signed leg. Without either, any non-ad-hoc
# signature is still verified strictly.
set -euo pipefail

if [ "$#" -gt 1 ]; then
  echo "usage: $0 [PATH/TO/App.app]" >&2
  exit 2
fi
shopt -s nullglob
if [ "$#" -eq 1 ]; then
  app="$1"
else
  apps=(target/release/bundle/macos/*.app target/*/release/bundle/macos/*.app)
  if [ "${#apps[@]}" -ne 1 ]; then
    echo "::error::expected one .app under target/**/release/bundle/macos, found ${#apps[@]}: ${apps[*]:-none}"
    exit 1
  fi
  app="${apps[0]}"
fi
if [ ! -d "${app}" ]; then
  echo "::error::${app} is not an app bundle"
  exit 1
fi
bundle_root="$(dirname "$(dirname "${app}")")"
dmgs=("${bundle_root}"/dmg/*.dmg)

mode="${MACOS_SIGNING_MODE:-self-signed}"
case "${mode}" in
  self-signed) expected="${APPLE_SIGNING_IDENTITY:-}" ;;
  developer-id)
    expected="${MACOS_DEVELOPER_ID_IDENTITY:-}"
    team="${MACOS_DEVELOPER_ID_TEAM:-}"
    if ! [[ "${team}" =~ ^[A-Z0-9]{10}$ ]]; then
      echo "::error::MACOS_SIGNING_MODE is developer-id but MACOS_DEVELOPER_ID_TEAM is '${team}'; expected a 10-character Apple team id"
      exit 1
    fi
    # Apple's Developer ID requirement (TN2206): an Apple anchor, the
    # Developer ID CA marker on the intermediate, the Developer ID
    # Application marker on the leaf, and the expected team.
    requirement="anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"${team}\""
    ;;
  *)
    echo "::error::MACOS_SIGNING_MODE is '${mode}'; expected self-signed or developer-id"
    exit 2
    ;;
esac
pin_file="${MACOS_SIGNING_CERT_SHA256_FILE:-$(dirname "$0")/release/macos-signing-cert.sha256}"

if [ -z "${expected}" ] && [ "${mode}" = developer-id ]; then
  echo "::error::MACOS_SIGNING_MODE is developer-id but MACOS_DEVELOPER_ID_IDENTITY is empty; a Developer ID leg refuses an unchecked ${app}"
  exit 1
fi
if [ -z "${expected}" ] && [ "${MACOS_REQUIRE_SIGNED:-}" = 1 ]; then
  echo "::error::MACOS_REQUIRE_SIGNED is set but no signing identity was imported (APPLE_SIGNING_IDENTITY is empty); a signed leg refuses an ad-hoc ${app}"
  exit 1
fi

# Prints the signature details of $1 and sets `details`; fails when unsigned.
describe() {
  if ! details="$(codesign -dv --verbose=2 "$1" 2>&1)"; then
    echo "::error::$1 is not signed: ${details}"
    return 1
  fi
  echo "codesign -dv $1:"
  printf '%s\n' "${details}" | grep -E '^(Identifier|Format|Signature|Authority|TeamIdentifier|Runtime Version|CodeDirectory)' || true
}

# SHA-256 fingerprint (colon hex) of the leaf certificate that signed $1.
leaf_fingerprint() {
  local dir
  dir="$(mktemp -d)"
  if ! codesign -d --extract-certificates="${dir}/cert" "$1" >/dev/null 2>&1 || [ ! -f "${dir}/cert0" ]; then
    rm -rf -- "${dir}"
    return 1
  fi
  openssl x509 -inform DER -in "${dir}/cert0" -noout -fingerprint -sha256 | sed 's/^[^=]*=//'
  rm -rf -- "${dir}"
}

# Checks $1 against the expected identity and the mode's certificate check.
check_signed() {
  local target="$1" authority fingerprint
  shift
  describe "${target}" || return 1
  if grep -q '^Signature=adhoc' <<<"${details}"; then
    echo "::error::the ${mode} identity '${expected}' is expected, but ${target} is ad-hoc signed"
    return 1
  fi
  authority="$(printf '%s\n' "${details}" | sed -n 's/^Authority=//p' | head -n 1)"
  if [ "${authority}" != "${expected}" ]; then
    echo "::error::${target} is signed by '${authority:-nobody}', expected '${expected}'"
    return 1
  fi
  if [ "${mode}" = developer-id ]; then
    if ! codesign --verify "$@" --strict --verbose=2 -R="${requirement}" "${target}"; then
      echo "::error::${target} is signed by '${authority}', but does not satisfy the Developer ID requirement for team ${team}: ${requirement}"
      return 1
    fi
    echo "${target} is signed by '${authority}' (Developer ID)."
    return 0
  fi
  if ! fingerprint="$(leaf_fingerprint "${target}")"; then
    echo "::error::could not extract the signing certificate of ${target}"
    return 1
  fi
  if [ "${fingerprint}" != "${pinned}" ]; then
    echo "::error::${target} is signed by a certificate with SHA-256 ${fingerprint}; expected the pinned certificate ${pinned} (${pin_file})"
    return 1
  fi
  codesign --verify "$@" --strict --verbose=2 "${target}"
  echo "${target} is signed by '${authority}' (SHA-256 ${fingerprint})."
}

if [ -z "${expected}" ]; then
  describe "${app}"
  if grep -q '^Signature=adhoc' <<<"${details}"; then
    echo "::notice::${app} is ad-hoc signed; no signing identity was imported."
    exit 0
  fi
  codesign --verify --deep --strict --verbose=2 "${app}"
  exit 0
fi

if [ "${mode}" = self-signed ]; then
  pinned="$(grep -v '^[[:space:]]*#' "${pin_file}" | tr -d '[:space:]')"
  if [ -z "${pinned}" ]; then
    echo "::error::no pinned certificate fingerprint in ${pin_file}"
    exit 1
  fi
fi

echo "Designated requirement:"
codesign -d -r- "${app}" 2>&1 | sed -n 's/^designated => /  /p'
check_signed "${app}" --deep
if [ "${#dmgs[@]}" -eq 0 ]; then
  echo "::error::no .dmg under ${bundle_root}/dmg to check"
  exit 1
fi
mount_point=''
detach() {
  if [ -n "${mount_point}" ]; then
    hdiutil detach "${mount_point}" -quiet || echo "::warning::could not detach ${mount_point}"
    rmdir -- "${mount_point}" 2>/dev/null || true
    mount_point=''
  fi
}
trap detach EXIT
for dmg in "${dmgs[@]}"; do
  check_signed "${dmg}" --deep
  mount_point="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/dmg-mount.XXXXXX")"
  hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "${mount_point}" "${dmg}" >/dev/null
  inner=("${mount_point}"/*.app)
  if [ "${#inner[@]}" -ne 1 ]; then
    echo "::error::expected one .app inside ${dmg}, found ${#inner[@]}"
    exit 1
  fi
  echo "Checking the .app inside ${dmg}:"
  check_signed "${inner[0]}" --deep
  detach
done
