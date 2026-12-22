<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="apps/desktop/public/brand/lockup.svg">
    <img src="apps/desktop/public/brand/lockup-light.svg" alt="PlateVault" width="381">
  </picture>
</p>

# PlateVault

[![License: AGPL v3](https://img.shields.io/badge/License-AGPL_v3-blue.svg)](https://www.gnu.org/licenses/agpl-3.0)

A local-first desktop app for organizing large astrophotography libraries:
map targets, sessions, and projects across a messy existing folder tree,
prepare PixInsight/WBPP-friendly inputs, and plan cleanup and archiving
safely. PlateVault never touches your files without a plan you review first,
and it never calibrates, stacks, or otherwise processes your images —
PixInsight/WBPP stays responsible for that.

<!-- Docs site: link goes here once it ships separately. -->

## Why

Astrophotography libraries grow large and messy: raw subs, calibration
frames, WBPP outputs, and years of capture-software exports scattered across
drives. PlateVault sits alongside your existing folders — it does not force a
migration — and gives you a reviewable, auditable record of what you have,
how it maps to targets and projects, and what's safe to clean up.

## Key features

- **Inbox review and confirm** — classify newly-arrived frames (or catalogue
  an already-organized folder in place) with a reviewable move/no-move plan
  before anything touches disk.
- **Sessions and calibration** — acquisition sessions and calibration masters
  are derived, always-current inventory, with masters matched to sessions by
  confidence level.
- **Target and project mapping** — link targets to projects, track project
  lifecycle from creation through tool launch to output tracking.
- **PixInsight/WBPP preparation** — generate tool-friendly source views and
  manifests without copying or duplicating your source files.
- **Safe cleanup and archive planning** — every move, copy, archive, or
  delete is a reviewable plan with an audit record; destructive operations
  prefer archive/trash over permanent deletion.
- **Full audit trail** — reconstruct what happened to your library at any
  point, including refused or failed actions and why.
- **Keyboard-first, localized, themeable** — drive the whole app without a
  pointer; appearance and language are configurable per install.

See `docs/journeys/` for the full set of supported user workflows.

For developer-focused backend behaviour, see the [F4 library recovery note](docs/development/f4-library-recovery.md).

## Screenshots

| Library overview | Inbox review and confirm | Cleanup plan |
|---|---|---|
| ![Library overview](assets/readme/screenshot-library-overview.svg) | ![Inbox review and confirm](assets/readme/screenshot-inbox-confirm.svg) | ![Cleanup plan](assets/readme/screenshot-cleanup-plan.svg) |

(Placeholders — real screenshots are pending.)

## Download

Builds are published on [GitHub Releases](https://github.com/platevault/platevault/releases/latest).

| Platform | Package |
|---|---|
| Windows x64 | NSIS installer or MSI |
| Linux | AppImage, `.deb`, or `.rpm` |
| macOS (Apple Silicon only) | `.dmg`, or via Homebrew |

macOS users can also install and update through the
[platevault/homebrew-tap](https://github.com/platevault/homebrew-tap):

```bash
brew tap platevault/tap
brew install --cask platevault
```

Bundles are signed for the built-in auto-updater (minisign), but **not**
signed with an OS-level code-signing certificate yet, so:

- **Windows**: SmartScreen will show an "unrecognized publisher" warning
  ("Windows protected your PC") — choose "More info" → "Run anyway".
- **macOS**: Gatekeeper will refuse to open the app as "from an unidentified
  developer". Since macOS 15 Sequoia, right-click › "Open" no longer gets past
  this: try to open the app once, then go to System Settings › Privacy &
  Security and click "Open Anyway" next to the PlateVault message. Or clear the
  quarantine attribute (`xattr -d com.apple.quarantine /Applications/PlateVault.app`),
  which also fixes an "app is damaged" message.

### Verifying a download

Every published bundle carries a GitHub build provenance attestation — a signed
statement of which workflow run, at which commit, produced those exact bytes. Check
one with the [GitHub CLI](https://cli.github.com/):

```bash
gh attestation verify PlateVault_x64-setup.exe -R platevault/platevault
gh attestation verify PlateVault_amd64.AppImage -R platevault/platevault
```

Verification contacts GitHub, since the attestation is stored with the repository
rather than alongside the download. Add `--format json` for the full predicate.

This is independent of the minisign signatures above: those are what the built-in
auto-updater checks against the app's embedded public key, and they work offline. The
attestation records where a build came from; the `.sig` establishes that an update is
genuine. Neither replaces the other.

### Code signing policy

Windows releases are not code-signed yet. The [code signing policy](docs/release/code-signing-policy.md)
describes the planned signing through SignPath Foundation, who holds which
role, and what will be signed.

macOS releases are signed with a self-signed PlateVault certificate, not an
Apple Developer ID. [macOS signing](docs/release/macos-signing.md) explains the
first launch, the one-time re-grant of folder and drive access for existing
installs, and how to check the certificate.

### Privacy

PlateVault sends nothing to the maintainer. It contacts GitHub to check for
updates, CDS SIMBAD to look up target names, and OpenStreetMap for the
observing-site map. [Privacy and network access](docs/manual/22-privacy.md)
lists what each request sends and how to turn it off or avoid it.

### Uninstalling

[Uninstalling PlateVault](docs/manual/24-uninstalling.md) covers every package
type and where PlateVault keeps your data.

## Build from source

Requires [pnpm](https://pnpm.io) and a [Rust](https://www.rust-lang.org)
toolchain (Tauri v2 prerequisites for your OS).

```bash
pnpm install
pnpm --dir apps/desktop tauri dev
```

The repository's other commands (lint, test, checks) are tasks in
`Taskfile.yml`; run `task --list` to see them.

## License

PlateVault is licensed under the [GNU AGPL v3.0](LICENSE). If you modify this
software and make it available over a network, you must make your modified
source code available under the same license.

Contributions require signing a CLA (enforced by the CLA Assistant GitHub
Action on pull requests). See [CONTRIBUTING.md](CONTRIBUTING.md) for how to
contribute.
