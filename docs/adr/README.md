# Architecture Decision Records

MADR-format ADRs for PlateVault. One decision per file, `NNNN-title-with-dashes.md`.
Never edit an accepted ADR to reverse it — write a new one that supersedes it, and mark the
old one `Superseded`.

## Index

| ADR | Title | Status | Date |
| --- | --- | --- | --- |
| [0001](0001-astronomy-compute-boundary.md) | Planner astronomy math runs in the frontend (astronomy-engine), not a Rust core crate | Historical spec 044; superseded for the rebuild by [0003](0003-use-rust-scientific-execution-and-a-clean-local-catalog-for-the-platevault-rebuild.md) | 2026-07-04 |
| [0002](0002-lock-and-infotip-stay-separate.md) | Lock and InfoTip stay separate components | Accepted | 2026-07-20 |
| [0003](0003-use-rust-scientific-execution-and-a-clean-local-catalog-for-the-platevault-rebuild.md) | Rust scientific execution and a clean local catalog for the rebuild | Accepted | 2026-10-04 |
| [0004](0004-decision-distribution-strategy-per-os-nsis-signpath-later-macos-self-signed-linux-unchanged-winget-store-later-update-check-setting.md) | Distribution strategy per OS: NSIS with SignPath later, macOS self-signed, Linux unchanged, winget, Store later, update-check setting | Accepted | 2026-10-13 |
| [0005](0005-components-and-one-step-flow.md) | Standard components and one step flow | Accepted | 2026-10-12 |
| [0006](0006-tauri-react-and-backend-services.md) | Stay on Tauri and React, with backend-owned services | Accepted | 2026-10-12 |
| [0007](0007-home-dashboard.md) | Home dashboard without duplicating other pages | Accepted | 2026-10-13 |
| [0008](0008-goal-conditions.md) | Goal conditions beyond time or frames | Accepted | 2026-10-13 |
| [0009](0009-production-typeface-system-ui.md) | The production frontend uses the system UI font | Accepted | 2026-10-26 |
| [0010](0010-threat-model.md) | Threat model, honest mistakes and not deliberate local races | Accepted | 2026-12-21 |
| [0011](0011-standalone-measurement-crate.md) | Frame measurement moves to a standalone MPL-2.0 crate behind a Samples trait | Proposed | 2026-12-23 |
| [0012](0012-registry-ownership-and-helper-homes.md) | Registry ownership per layer, Rust-to-TypeScript export, and helper homes | Proposed | 2026-12-23 |
| [0013](0013-drop-legacy-app.md) | Drop the legacy app after the rebuilt shell ships in a release candidate | Proposed | 2026-12-24 |

## Status values

- **Proposed** — under discussion
- **Accepted** — decided, implementing
- **Superseded** — replaced by a later ADR (link it)
- **Deprecated** — no longer relevant
- **Rejected** — considered, not adopted (kept for the record)
