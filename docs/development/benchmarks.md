# Benchmarks

CodSpeed runs a small set of benchmarks and reports the change of a pull request against main. The report is advisory: the check "CodSpeed Performance Analysis" and the PR comment come from CodSpeed, and no ruleset, merge queue or `ci-gate` depends on them.

## What the benchmarks cover

| Where | Benchmark | Measures |
| --- | --- | --- |
| `crates/metadata/fits/benches/header_parse.rs` | `light_frame_one_block` | FITS header extraction from an embedded header |
| `crates/metadata/xisf/benches/header_parse.rs` | `light_frame_header` | XISF header extraction from an embedded container |
| `crates/sessions/benches/clustering.rs` | `cluster_unframed_sessions`, `cluster_against_existing_framings` | Grouping sessions into framings, with and without existing framings (each seeded with half of its members, so the rest join by tolerance matching) |
| `crates/platevault-core/benches/import_planning.rs` | `plan_answers_of_an_import` | `import::plan` over 1,000 fixed session kinds, with no catalog. Setup checks that the steps include `Wait` and `Write` |
| `crates/persistence/core/benches/catalog_queries.rs` | `list_sessions_first_page`, `search_targets_by_alias` | Two query-layer reads on an in-memory SQLite database. Also run as walltime, see below |
| `crates/platevault-pixels/benches/preview.rs` | `colour_preview_statistics_debayer_bin_stretch` | Statistics, then the fused super-pixel debayer, bin and stretch of a seeded 2048 x 1365 u16 RGGB frame to its level 1 tile (PIX-FR-29). Instruction counts only, no time asserted |
| `apps/desktop/src/lib/grouping.bench.ts` | `group 5,000 frames by target, filter and night` | The list-page grouping tree |
| `apps/desktop/src/lib/datetime.bench.ts` | `compare 60,000 timestamp pairs newest first` | The newest-first date comparator, over prebuilt pairs |
| `apps/desktop/src/lib/format.bench.ts` | `format the cells of 2,000 frame rows` | The per-row cell formatters |

## Instruments

Every benchmark runs on two free instruments on a hosted `ubuntu-24.04` runner: CPU simulation (instruction counts) and Memory (heap allocations and peak memory). Rust builds use `cargo codspeed build -m simulation -m memory`, and one build serves both.

Walltime runs on a CodSpeed Gen 1 macro runner (arm64) and costs CodSpeed credits. A benchmark goes there only when it carries a `walltime-justified:` comment that names the syscall, I/O or process cost the simulation cannot see. Only `catalog_queries` carries one. Walltime runs on the nightly schedule, on a release candidate, and on `workflow_dispatch` with `macro_test`. It never runs on a pull request. A pull request runs only the benchmark set its change can affect (see In CI). Every other event runs the full suite, so the baseline CodSpeed fills from stays complete.

Each benchmark builds its input before the measured closure and never asserts a time. A benchmark is not a test: `cargo test`, `cargo nextest` and `vitest run` do not build or run it.

The Rust benchmarks use `codspeed-divan-compat` (the workspace dependency `divan`, dev-dependencies only). Under plain `cargo bench` it runs as an ordinary divan harness, and `cargo codspeed` runs the same code under CodSpeed. It needs fewer dependencies than the criterion layer and keeps the input setup (`with_inputs`) apart from the measured closure.

## Run them locally

```sh
cargo bench -p metadata_fits -p metadata_xisf -p sessions -p platevault_core -p persistence_core -p platevault_pixels
pnpm --filter @astro-plan/desktop bench
```

To run them as CodSpeed does, install `cargo-codspeed` first, at the version of `codspeed-divan-compat` in `Cargo.lock`:

```sh
cargo install cargo-codspeed --locked --version 6.2.0
```

Then build and run:

```sh
cargo codspeed build -m simulation -m memory -p metadata_fits -p metadata_xisf -p sessions -p platevault_core -p persistence_core -p platevault_pixels
cargo codspeed run
```

## In CI

`.github/workflows/bench.yml` calls the shared `codspeed.yml` block twice, once for the Rust benchmarks and once for the UI benchmarks. It runs on these events:

- a push to main, which records the baseline,
- a pull request, which produces the report for the set its change can affect,
- the nightly schedule, which also runs the walltime benchmarks,
- `workflow_dispatch`, which starts a CodSpeed backtest (with `macro_test` it also runs walltime),
- `release-candidate.yml`, which calls it on a candidate with walltime.

It has no `merge_group` trigger, because the CodSpeed runner rejects that event.

On a pull request, the shared `affected.yml` block first selects the workspace packages the change modifies and everything that depends on them. The Rust set runs when the selection names `metadata_fits`, `metadata_xisf`, `sessions`, `platevault_core`, `persistence_core` or `platevault_pixels`. The UI set runs when it names `@astro-plan/desktop`. A set the change cannot affect does not start, and CodSpeed fills its benchmarks from the last result on main.

Both sets run when the change touches one of these:

- a shared input: the Cargo and pnpm manifests and lockfiles, `rust-toolchain.toml`, `.cargo/`, `mise.toml`, `scripts/vitest-paraglide-single-module.mjs` or `bench.yml`,
- a path that no package owns and that `bench.yml` does not list as a known non-input (documentation, license text, the other workflows, `scripts/ci/`),
- a failed selection.

Two inputs outside every package belong to one set. `assets/seed/` (embedded by `platevault_core`) selects the Rust set, and `tsconfig.base.json` selects the UI set. Add an input that the package graph cannot see to the matching `owns` list or to `shared-inputs` in `bench.yml`. Add a path to the ignore list only when it cannot reach a benchmark.

The CodSpeed check on a pull request lists the Rust benchmarks. The UI benchmarks upload from the `ui / codspeed simulation,memory (x64)` job; read their results in that job's log and on the CodSpeed dashboard.

Simulation and Memory run on the block's fixed `ubuntu-24.04` runner; simulation counts instructions. It does not use the runner pool: a deterministic machine matters more than routing. The UI benchmarks run through `apps/desktop/vitest.bench.config.ts`, which is separate from `vitest.config.ts` so the CodSpeed plugin and the `*.bench.ts` files stay out of `vitest run`.

## Add a benchmark

- Keep it deterministic, CPU-bound and free of network, file system and clock reads.
- Build the input outside the measured closure (`with_inputs` in Rust, module scope in TypeScript).
- Return or `black_box` the result in Rust, and add it to a module-level `sink` object in TypeScript, so the optimizer keeps the work. Keep any copy or reset of the input out of the measured callback.
- Check once, during setup, that the input takes the intended path, so a broken fixture does not measure an error.
