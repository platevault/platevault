# Release candidates

A stable release ships only from a release candidate that passed. The order is always main, then a candidate, then the release:

```mermaid
flowchart LR
  main[commit on main] -->|Cut release candidate| rc["rc/vX.Y.Z-rc.N tag"]
  rc --> suites["Release candidate workflow:\nrelease suites + installers"]
  suites -->|release/rc = success| gate["Release Gate on the release PR\n(required; rc-provenance, hard)"]
  gate -->|merge the release PR| approve["Release job: approve the\nrelease environment"]
  approve -->|provenance re-checked| release["vX.Y.Z drafted, then build +\nlatest.json, then published"]
```

Release-please still owns versions and the changelog. It keeps an open release PR whose manifest names the next version, X.Y.Z. A candidate is a tag on a commit of main, `rc/vX.Y.Z-rc.N`. Release-please never counts it as a release: with `include-component-in-tag: false` it ignores any tag that has a component, and `rc/` is one.

## Cut a candidate

1. Run **Cut release candidate** (`cut-release-candidate.yml`) from the Actions tab. Leave `commit` empty to take main's tip, or give a commit of main.
2. The workflow reads X.Y.Z from the release PR's branch (`release-please--branches--main`), picks the next N and creates the tag with the release app's token.
3. The tag push starts **Release candidate** (`release-candidate.yml`) at the tagged commit. It:
   - posts a pending `release/rc` commit status on the commit;
   - runs the release suites: the journey matrix on Ubuntu (4 shards) and Windows (3 shards), without five lower-risk variants that run nightly instead (see [What runs where](#what-runs-where)), the window runtime checks on Windows at 1920x1080 and on Linux X11, Rust coverage, the Windows and macOS Layer-1 suites with the release-script tests (`platform-tests.yml`; `ci.yml` runs Linux only, so a candidate is the first run on those platforms), and the heavy tier (`heavy.yml`: mock-mode Playwright, the perf baseline, the MCP bridge tests and the release `desktop_shell` check), which the merge queue does not run;
   - creates a draft GitHub prerelease for the tag and builds the installers on it with `build-installers.yml`, the same workflow a release uses, stamped with the candidate's version X.Y.Z-rc.N (see [Candidate versions](#candidate-versions));
   - after every required release suite and the installer build succeed, runs `publish-prerelease`. That job writes the candidate's own `latest.json` onto the draft, then publishes the prerelease. `scripts/assemble-updater-manifest.mjs --candidate-version X.Y.Z-rc.N` writes the file in the stable manifest format. It needs every platform, and verifies every signature over the uploaded bytes. Each trusted comment must name X.Y.Z-rc.N. Releases are immutable, so every asset goes onto the draft first. A candidate whose required suites fail stays a draft. A published release is read-only. A job re-run against one checks it with `scripts/release/release-state.mjs`, before it needs any staged artifact, and writes nothing: a complete release passes, and a missing `latest.json`, installer or signature fails the job, so the `release/rc` verdict does not go green. Every write goes through `scripts/release/release-write.mjs` or `upload-release-assets.mjs`, which read the release again immediately before each upload, delete or edit and stop with an error when it is published. Nothing is replaced with `--clobber`: a retry deletes the draft's own stale asset explicitly, after a fresh draft check.
   - posts `release/rc` as success only when every suite and the installer build passed, and as failure otherwise.

A candidate and a release run no macOS journeys (owner decision 2027-01-01). They run on the scheduled nightly when main moved since the preceding scheduled run, whatever that run concluded: one shard of the smoke and `library_shell_harness` binaries, with no retries. A `nightly.yml` dispatch runs none. A failure turns the nightly run red and blocks nothing. A `suite: macos` dispatch of `e2e.yml` runs them alone.

### Accepted gap: publishing a draft while a job writes to it

A maintainer can publish a draft from the GitHub UI while a job is writing to it, and Actions concurrency does not serialize that. The scripts re-read the release immediately before each write, so such a publish stops the job without a write. The read and the write are still two API calls. A publish in the sub-second window between them is not caught, and the write lands on the published release. This gap is accepted. Once immutable releases are on, GitHub itself refuses writes to a published release, which closes the window. Don't publish a draft by hand while its workflow runs.

### How the app finds an update

Stable releases and candidates reach the app the same way. Every published `vX.Y.Z` release and every published `rc/vX.Y.Z-rc.N` prerelease carries its own `latest.json`, written and verified while the release was a draft. Publishing a release or a candidate changes no other release's assets.

Every check (`crates/desktop/services/src/update/releases.rs`, called from `update/mod.rs`):

1. asks the GitHub REST API for one page of the release list, `GET /repos/platevault/platevault/releases?per_page=100` (`plugins.updater.releases` in `tauri.conf.json`). The request is unauthenticated, with `Accept: application/vnd.github+json` and `X-GitHub-Api-Version: 2022-11-28`. The app reads that one page and never follows a `Link` header.
2. takes the highest-versioned release that is published and not a draft, and has a `latest.json` asset:
   - by default, a release that is not a prerelease, tagged `vX.Y.Z` with no pre-release or build part;
   - with **Include release candidates** on (testers only, off by default), also a prerelease tagged `rc/vX.Y.Z-rc.N`. A stable release newer than every candidate wins. Once X.Y.Z ships, a candidate tester moves to it.

   The app ignores other tags. It logs and skips a newer eligible release without `latest.json`.
3. stops with no offer when that release's version is not newer than the installed one. Otherwise it downloads the asset from its `browser_download_url`. That URL must be HTTPS on a GitHub release host: `github.com`, `objects.githubusercontent.com` or `release-assets.githubusercontent.com`. The same rule holds for every redirect, checked before the client connects, and for the payload URL in the manifest and its redirects.
4. offers the release only when the manifest announces the tag's version.

The app does not trust the API answer for integrity: it only says where a manifest is. The app installs a payload only when two checks pass. Its minisign signature must verify against the key the app embeds. Its trusted comment must name the version the manifest announces.

The app uses one path and no fallback. After a failed lookup the check fails with a logged reason and offers nothing. The app never reads another release or the static `releases/latest/download/latest.json` URL instead. A lookup fails on any of these:

- a network error;
- a malformed answer, such as a release record that lacks one of `draft`, `prerelease`, `published_at` and `assets`;
- a page of more than 100 releases;
- a refused asset URL;
- a manifest for another version;
- a `403` or `429` rate limit.

The unauthenticated API allows 60 requests an hour per IP address. After a rate limit the app does not ask the API again until the time in the answer's `x-ratelimit-reset` header. A reset time the clock cannot represent counts as absent, so the app doesn't pause.

One page is enough. The API lists releases newest first, and far fewer than 100 releases come between two stable releases. On 2026-12-22 the repository has 11 releases in total. The newest stable release drops off the page only after 100 newer candidates. A stable-channel check then finds no release and shows no update. The release-candidate channel still finds the newest candidate.

The app reads at most 16 MiB of the page. On 2026-12-22 the page is 303 KB, about 27 KB per release. 100 releases with notes near GitHub's 125,000-character limit do not fit. A page over 16 MiB fails the check with no update offered, even when its JSON is valid.

Stable releases keep publishing `latest.json`, so `releases/latest/download/latest.json` still serves the newest stable manifest. Clients released before this change poll that URL. They are unsupported but keep working. Clients from before the per-candidate manifests read candidates from a `candidates` key in the stable `latest.json`. That key is no longer written, so those clients see stable releases only. Testers on such a version install the next candidate from its prerelease page.

A failed candidate stays failed. Fix main, then cut the next candidate; N goes up by one.

### Candidate versions

A candidate is built as X.Y.Z-rc.N, so the app reports itself as a candidate, and the updater, which offers only a newer version, offers it X.Y.Z. `scripts/release/stamp-candidate-version.mjs` stamps the version and gives each installer the form its package manager needs, so that X.Y.Z replaces the candidate:

|Installer|Candidate version|Why|
|---|---|---|
|App, NSIS, AppImage|`X.Y.Z-rc.N`|Semver orders it below X.Y.Z, as the NSIS installer compares it.|
|MSI|`X.Y.Z.N` (`bundle.windows.wix.version`)|WiX takes numbers only. Windows Installer ignores the fourth field, so it sees X.Y.Z, and X.Y.Z's MSI replaces the candidate as a same-version upgrade.|
|macOS `.app`|`CFBundleShortVersionString` `X.Y.Z-rc.N`, `CFBundleVersion` `X.Y.Z`|Apple defines `CFBundleVersion` as numbers; X.Y.Z never ranks the candidate above the release.|
|deb|`X.Y.Z~rc.N`|dpkg reads `X.Y.Z-rc.N` as X.Y.Z with Debian revision `rc.N`, newer than X.Y.Z. The tilde sorts first.|
|rpm|Version `X.Y.Z`, Release `0.rc.N`|rpm forbids `-` in Version. Release `0.rc.N` sorts below the release's Release `1`.|

The bundler versions a deb and an rpm with the semver only, so on Linux the candidate's own build step bundles them: it repacks the deb with its Version, bundles the rpm with its Version and Release, and signs both for X.Y.Z-rc.N. A release builds every installer with tauri-action, unchanged.

## Release

1. When the candidate has passed, re-run **Release Gate** on the release PR. It usually ran, and failed, before the candidate finished, and a new commit status does not start it again. Its `rc-provenance` check is hard. It passes only when the newest candidate for X.Y.Z has a successful `release/rc` status, and the release PR differs from the candidate's commit only in release metadata:
   - `CHANGELOG.md`, any change;
   - `.release-please-manifest.json`, `apps/desktop/package.json` and `apps/desktop/src-tauri/tauri.conf.json`, the version only;
   - `apps/desktop/src-tauri/Cargo.toml`, the package version only, and `Cargo.lock`, the `desktop_shell` entry's version only.

   Any other change since the candidate, such as a new commit on main, fails the check: cut a new candidate from main's new tip.
2. Merge the release PR. Release Gate is a required check, so the merge button waits for it.
3. The merge's push to main starts **Release Please**. Its `release-please` job only maintains the release PR and never publishes. It sees that the manifest version moved and hands the commit to the `release` job, which waits for you to approve the `release` environment. Then it re-runs the provenance check on the merged commit, and only if that passes does release-please create `vX.Y.Z` as a draft, with its tag. The installers build, `latest.json` uploads, and the `publish-release` job then publishes the draft. Releases are immutable, so nothing is published until every asset is on the draft. If a build leg fails, the draft stays and installed copies keep the previous release: re-run the failed jobs. A draft older than the newest published stable release, such as a late retry, is published without becoming latest, so `releases/latest/download/latest.json` never moves backwards.

Release Gate is an early signal, but the `release` job is the check that decides. Release Gate can test an older merge result: branch protection does not require PRs to be up to date, release-please leaves its PR alone when the commits on main are ones the changelog hides (`ci`, `docs`, `chore` and others), and a re-run checks the run's original merge commit.

`scripts/release/check-rc-provenance.mjs` is the one implementation of the check, used by both gates. `node scripts/release/check-rc-provenance.test.mjs` tests the metadata rules.

### If the release job refuses

A refusal publishes nothing, so installed copies keep the previous release and nothing needs undoing. The merged release PR keeps its `autorelease: pending` label, and release-please opens no new release PR until that one is released. To finish the release:

1. Run **Cut release candidate** with `version` set to X.Y.Z, since the merged release PR no longer offers one, and `commit` set to the merged commit. Wait for the candidate to pass.
2. Re-run the failed **Release** job of that Release Please run. Approve the environment again; the check now passes, and the release publishes.

### If Release Please says a release PR is not published yet

Each run looks for a merged release PR still labelled `autorelease: pending`, and only the run for that PR's merge commit may publish it. When that run never got to its `release` job, for example because a newer push cancelled it while it waited in the concurrency queue, every later run fails with "Release PR #N merged as <commit> is not published yet". Re-run the **Release Please** run for that commit; it then goes through the `release` job as usual.

## Dev builds and release builds

Every build is a dev build unless `PV_RELEASE_BUILD=1` is set when it compiles. A dev build shows its git sha and "Development build (not a release)" in Settings, About, and the updater treats it as ahead of its own release line, so it is never offered a release such as 0.6.1. Plain `cargo build`, `tauri build`, `just` recipes and CI builds of main are dev builds.

Only `build-installers.yml` sets the flag, for releases and candidates alike. A candidate keeps its stamped `X.Y.Z-rc.N` version, so it still orders below `X.Y.Z` and updates to it. The workflow runs `scripts/release/assert-release-build.mjs` before the build (the flag must be `1`) and on the built executables (each must carry the release marker and no dev marker), so a release that forgets the flag fails instead of shipping installers that never update.

## What runs where

|Suite|PRs and merge queue|Push to main|Release candidate|Manual dispatch|
|---|---|---|---|---|
|L1+L2 tests (ci.yml)|yes (Rust and vitest tests in the queue only)|yes|no (already ran on main)|no|
|Heavy tier (`heavy.yml`): mock-mode Playwright, perf baseline, MCP bridge tests, release `desktop_shell` check|only on a PR with the `ci:heavy` label|no|yes, required by the verdict|`nightly.yml`, nightly when main moved, and on any dispatch|
|Supply-chain audit (ci.yml `supply-chain-audit`: cargo-deny, dependency review, osv-scanner and zizmor)|yes, required through `ci-gate / verdict`|no|no|`nightly.yml` runs the full audit nightly|
|CodeQL|no|no|no|`nightly.yml`, nightly|
|Real-UI smoke subset (3 journeys, Ubuntu)|only on a PR with the `ci:heavy` label; the PR's E2E run reports it separately, and it does not block merging (dropped from the required checks on 2027-01-01)|builds only, to keep caches warm|no (the full matrix covers it)|`nightly.yml`, or `e2e.yml` with `suite: smoke`|
|Full journey matrix, Ubuntu + Windows (nextest profile `e2e-rc`: every journey except the five nightly variants)|no|no|yes|`e2e.yml`, `suite: release`|
|Five journey variants the matrix leaves out (confirmed-master detail, unsplit-folder badge, no-site astronomy columns, ingestion autosave, pinned table columns), Ubuntu|no|no|no|`nightly.yml` (smoke-ubuntu job, `suite: smoke`), `e2e.yml` with `suite: smoke`|
|Window runtime checks, Windows + Linux X11|no|no|yes|`suite: release` or `window-runtime`|
|macOS journeys (smoke and `library_shell_harness` binaries)|no|no|no|`e2e.yml`, `suite: macos`. The scheduled nightly also runs them when main moved (report-only), but a `nightly.yml` dispatch does not|
|Rust coverage|no|no|yes|`coverage.yml`|

## Owner setup

These settings live in the repository, not in the workflows:

1. **Settings, Environments: create `release` and add yourself as a required reviewer.** Without a reviewer the environment approves itself, and the `release` job publishes as soon as the check passes.
2. **Settings, Branches: add `Release Gate` to main's required status checks**, by running `scripts/branch-protection-main.sh apply` once this lands; `scripts/branch-protection-main.json` already lists it. As of 2026-10-27 it is reported but not required. The `Release Gate` job always runs and passes at once on PRs that aren't release PRs and on merge-queue entries, so only the release PR waits on it.
3. Optional: add a tag ruleset that limits who may create `rc/*` and `v*` tags. Anyone with write access can post a `release/rc` status or push a tag, so the gate protects against mistakes, not against someone with write access acting on purpose.
