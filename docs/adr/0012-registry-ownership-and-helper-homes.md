---
title: Registry ownership per layer, Rust-to-TypeScript export, and helper homes
status: proposed
date: 2026-12-23
---

# Registry ownership per layer, Rust-to-TypeScript export, and helper homes

## Status

Proposed. Owner decisions listed under "Decisions taken" are final. Items marked "pending" are not.

## Context

The same facts are typed by hand in several places. Moon avoidance defaults exist in 8 copies. Band lists exist in 6 TypeScript copies plus 2 fixture copies, with two different orders. Two lead-time modules point at each other in a comment. About 15 hand-written stores, 4 `isConflict` copies, 13 inline `error.code === "conflict"` checks and 6 calibration-kind ternaries repeat across `apps/desktop-ui`. A changed default shows the old number in the other copies.

The registry plan counted the copies and the beads below act on it. This ADR records the rule, so each bead does not re-decide it.

Scope: the new stack. `apps/desktop/src` (the legacy frontend), the legacy crates and `tests/e2e` are out of scope. They are not registered, unified or touched, and are removed at cutover (ADR 0002). A separate ADR (0013, reserved) covers the legacy-app drop.

## Decision

### 1. Registries are typed code

A registry is a Rust constant or type, or a typed TypeScript module. It is not a data file.

A data file is allowed only for a consumer that is not code, and then it is generated from, or tested against, the typed source. The files that exist today stay: `capture_profiles.toml` (edited by non-programmers), `assets/seed/seed.manifest.json`, `tokens/*.json` (feeds the CSS generator), the `release-please` files, and the journeys map. A new data file needs a named non-code consumer.

### 2. Ownership per layer

| Layer | Owns | Rule |
| --- | --- | --- |
| Spec and ADR | The value and its name | A spec states a value once. The Rust constant cites the spec id in its doc comment. No test parses spec markdown. A wrong number in a spec is fixed by hand. |
| `crates/platevault-model` | Every value that changes behaviour: defaults, limits, bounds, ids, kinds, states, thresholds | One typed const, enum or type per fact. A `registry` module in this crate lists what TypeScript receives. No new crate. |
| `metadata_core` (in-repo leaf crate) | Vocabulary that must stay dependency-free: frame types and parsing | `platevault-model` imports it. |
| `skymath` (external crates.io crate) | Sky and Moon math | Not an in-repo leaf. Moon formula changes are released in `skymath` separately. `platevault-model` gains the dependency only when the Moon entry lands. |
| `subframe-metrics` (ADR 0011) | The measurement algorithm and its tunables | Stays standalone, with no PlateVault dependency. Display, level and review limits stay in `platevault-model`. Nothing is exported from it. |
| `contracts_core` | Wire types that cross IPC | Types come from specta. Values come from `Builder::constant`. |
| SQL | Stores values, defines none | Fix drift by deleting dead spellings, not by adding parity tests. |
| TypeScript, Rust-owned facts | Nothing | Read through `api/ipc.ts`, the only module that imports the generated file. Never retype. |
| TypeScript, TS-only facts (layout, icons, tokens, copy keys, hotkeys, storage keys) | A typed module | At the lowest layer the import boundary allows. Features cannot import each other, so a fact shared by two features lives in `lib/`, `components/app/` or `components/domain/`, never in `features/`. |
| i18n | Every word, keyed by id | A number inside a sentence becomes a `{placeholder}` only when Rust exports it and it is about to change. |
| CI and scripts | The existing files: `rust-toolchain.toml`, `package.json` `engines` and `packageManager`, `.github/renovate.json5` | No pins file. |
| Network hosts | A Rust const for hosts Rust calls; one TS module for webview hosts | The privacy page and installer notice are edited by hand. |
| Mocks and fixtures | Nothing | The mock is design input. Repo fixtures import the exported value. |

Recommended default for exported band order: the Rust `Band` order (`L R G B Ha SII OIII`). The owner has not ruled (see Pending). A display list that needs another order (`GOAL_CHANNELS`) keeps it locally.

### 3. Rust constants reach TypeScript through `Builder::constant`

What works today (verified in `tauri-specta-2.0.0-rc.25`):

- `Builder::constant<T: Serialize + Type>(name, value)` stores a `serde_json::Value` (`builder.rs:254`).
- The emitter writes `export const NAME = <json> as const;` for strings, numbers, arrays and objects, sorted by name (`lang/js_ts.rs:606-630`).
- 16 constants are exported this way now: 14 event names in `library-index.ts` (`apps/desktop/src-tauri/src/library_shell.rs`) and 2 deadlines in `index.ts` (`bootstrap/specta.rs`).
- `task check-generated` regenerates the file and fails on a diff. No new check is needed.

The change:

- `platevault-model::registry::exports()` returns `Vec<(&'static str, serde_json::Value)>`. `library_shell.rs` folds it with one loop of `.constant(k, v)`. The shell file holds no values.
- `api/ipc.ts` re-exports the generated constants by name. It stays the only importer of the generated file.
- Each enum list is a hand `const` array beside its enum (`Band::ALL`), with a private exhaustive `match` so a new variant fails to compile until the array is updated. `platevault-model` has no `strum` and gets none.
- TypeScript derives members from the exported value with `(typeof BANDS)[number]`, or keeps the generated union and writes `satisfies readonly Band[]` at the one use. It never retypes the list.

Needs a spike (first registry PR): a struct constant must serialise to the same shape as its generated type (camelCase, the `SII` rename). The spike exports one struct and compares it to the generated type. Scalars and arrays of scalars need no spike.

Not needed: a generator, a build step, a new crate, a `limits.ts`, or a change to `packages/contracts` (nothing imports its TS surface).

Two crates that cannot depend on each other may keep one limit each, joined by a compile-time assert in a crate that sees both, such as `const _: () = assert!(pixels::MAX_TILE_SIDE == model::MAX_TILE_SIDE)` in `platevault-core`.

At cutover the generated file moves out of `apps/desktop/src/bindings/`. Only the output path changes (`examples/library_bindings.rs`, `Taskfile.yml`).

### 4. Helper homes

Check for an existing helper first. Add a new one only in a shared home, and keep a helper local only when it is truly local to one file.

| Concern | Home | Rule |
| --- | --- | --- |
| Pure functions: formatting, paths, dates, numbers, stores | `apps/desktop-ui/src/lib/<concern>.ts`, one module per concern | No React imports except hooks in `store.ts`. |
| UI-aware shared logic: failures, tones, severities, column helpers | `components/app/` | Holds `run-result.ts` (failure semantics, `isConflict`) and `issue-copy.ts`. |
| Domain UI rules shared by features: calibration kind words, lead time, archive offer, sky math | `components/domain/` | The only place two features share a rule. |
| Test helpers (`inRouter`, `librarySession`, `savedRig`) | `apps/desktop-ui/src/test/` | |
| e2e helpers (Tauri stub, `selectProject`) | `apps/desktop-ui/e2e/support/` | The legacy `tests/e2e/support/` is left alone. |
| Tooling | `scripts/lib/` | Only where the legacy copies are not deleted first. |
| Index | `apps/desktop-ui/src/lib/README.md`, one table of concern, module and names | Documentation, not a check. |

No new workspace package: `desktop-ui` is the only consumer. No barrel `index.ts`: it hides which module owns a name, and `lib/format.ts` already has 142 importers by its real name.

Duplicates migrate to these homes as the beads in the registry epic land. A file that is not otherwise touched is not bulk-rewritten (for example the roughly 215 `"–"` literals move when their file changes).

### 5. Checks worth adding

Each guards a failure that already happened or is one edit away.

| Check | Failure it catches |
| --- | --- |
| `task check-generated` (exists) | A Rust export changes and TypeScript reads a stale file |
| Compile-time assert across crates (section 3) | Two crates disagree on a tile limit |
| Exhaustive `match` beside each `ALL` array | A new variant is missing from the exported list |
| One unit test for the hotkey registry: no duplicate chord in one scope chain, every `label` key exists in `en-GB` and `pt-BR` | The `G` collision and a missing label |
| Golden values for the Moon curve in place of tests that compare the code with itself | A swapped constant passes today |

### 6. Checks not added

No check is added only to check. These are rejected: a hotkey lint script with a baseline file, `pv/no-key-literal`, and a doc-drift check with a generated manual page; any lint on numeric `refetchInterval`, `"–"`, `localStorage`, `to: "/` literals, band literals, tone `Record`s or concept icons; `check-ci-pins.sh`, `pnpm dedupe --check`, `gates.toml` and an env-var grep; grep tests for banned literals; TypeScript parity diffs of generated limits (`check-generated` covers them); markdown spec-table parsers; SQL CHECK-versus-enum tests for new enums (the 2 that exist stay); a privacy-host test; jscpd or knip duplicate detection; a journeys glob lint; an `ErrorCode` literal lint. Revisit one only when the drift it guards has happened again.

### Decisions taken

| Decision | Choice |
| --- | --- |
| Go-to leader key | `Ctrl+G`, `Cmd+G` on Mac, so `G` stays free as "good" on rows and in Review. Ruled by the owner on 2026-12-23 in the conductor chat ("cmd-g is good", answering the go-to leader proposal) |
| Registry home | A `registry` module in `platevault-model`. No new crate: a crate adds about 8 dependency edges and `metadata_core` has no specta |
| Helper home | Modules per concern in the existing homes plus the one-table `lib/README.md`. No package, no barrel |
| Moon defaults | One typed registry entry, never a spec-only table. Owner ruling 2026-12-23: ship what the physics and we support, with researched defaults per band (distance at full Moon and width in days). The ADR states no values: they are "values per spec 047/063 Moon table", fixed in the Moon spec PR. A filter's passbands (centre and FWHM) are the only filter input of the Moon model; no class selects a profile (spec 047 FR-010a, D-W183). Standard passbands, standard filters and the Moon penalty thresholds are registry constants too (spec 047 data-model) |

Pending, not decided here: exported band order (recommended default: Rust `Band` order); `routeLink` (no caller; recommended delete); the fate of `packages/contracts` and the bindings path at cutover.

## Consequences

- A fact has one owner. A changed default changes in one place and `check-generated` shows it in the TypeScript diff.
- Registry work is small PRs on a fixed order: the export path first, then value lists, then each consumer. Each PR deletes the copies it replaces.
- `platevault-model` gains a `registry` module and hand `ALL` arrays with their `match` guards (about 6 lines per enum).
- The Moon entry needs a released `skymath` with the Moon helpers (`moon_age_from_full_days`, `moon_avoidance_lorentzian_at_age`, added in skymath #75; 0.8.0 is being released). It lands after that release.
- Struct constants carry spike risk until the first one is compared with its generated type.
- Helper modules grow inside `desktop-ui`. A second consumer would reopen the package question.
- No scanner enforces "never retype a Rust fact". Review catches it. This is accepted under the rule on checks above.

## Alternatives

- **Data files** (`defaults.toml`, `pins.toml`, `artifacts.json`, `gates.toml`, `network-endpoints.toml`): rejected. None has a non-code consumer, and each adds a parser and a drift test.
- **A new registry crate**: rejected. About 8 new dependency edges for no gain over a module.
- **A `packages/helpers` package or a barrel `index.ts`**: rejected. One consumer, and a barrel hides ownership.
- **Generating into `packages/contracts`**: rejected. That package holds legacy JSON-schema output that nothing imports.
- **A TOML or YAML generator for TypeScript constants**: rejected. `Builder::constant` already carries arrays and objects.
