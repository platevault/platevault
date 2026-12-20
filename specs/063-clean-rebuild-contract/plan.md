# Implementation Plan: Clean rebuild product contract

**Spec**: [063-clean-rebuild-contract](spec.md)
**Beads**: `astro-plan-mol-db2` (plan step of molecule `astro-plan-mol-92n`)

## Summary

063 is the shared contract, not a feature with code of its own. It defines behavior shared by the slices and who owns each part ([Feature ownership](spec.md#feature-ownership)). Its plan is therefore the set of slice plans, plus the delivery rules in [delivery.md](delivery.md). This file maps each feature key to the slice that implements it and to that slice's plan.

No new code, schema or migration is planned here. Product work lands through the slice specs.

## Slice map

| Feature key | Slice spec | Slice plan |
| --- | --- | --- |
| PV-LIB | [064-library-inventory](../064-library-inventory/spec.md) | [plan.md](../064-library-inventory/plan.md) |
| PV-PRJ | [065-project-goals](../065-project-goals/spec.md) | [plan.md](../065-project-goals/plan.md) |
| PV-VSEL | [066-view-selection](../066-view-selection/spec.md) | [plan.md](../066-view-selection/plan.md) |
| PV-PIX | [067-frame-review](../067-frame-review/spec.md) | [plan.md](../067-frame-review/plan.md) |
| PV-CAL | [068-calibration-inputs](../068-calibration-inputs/spec.md) | [plan.md](../068-calibration-inputs/plan.md) |
| PV-PREP | [069-application-handoff](../069-application-handoff/spec.md) | [plan.md](../069-application-handoff/plan.md) |
| PV-RES | [070-results-reuse](../070-results-reuse/spec.md) | [plan.md](../070-results-reuse/plan.md) |
| PV-STO | [071-storage-custody](../071-storage-custody/spec.md) | [plan.md](../071-storage-custody/plan.md) |
| PV-PLAN | [072-observing-plans](../072-observing-plans/spec.md) | none yet |

Gap: 072 has no `plan.md`. It is tracked with the other coverage-review gaps (`astro_plan-uo2al`, `docs/reviews/2026-12-10-spec-coverage-064-072.md`) and is not part of this slice.

## Delivery

- One active slice at a time, with the sequencing, two-assessment and evidence rules in [delivery.md](delivery.md).
- Cross-slice behavior changes amend 063 in the same PR as the slice change.
- The Wrap up, Home and Targets list surfaces have no product-flow step ID; their journeys carry the trace.

## Verification

Each slice records its own verification (for 064, [verification.md](../064-library-inventory/verification.md)). 063 is verified through [checklists/requirements.md](checklists/requirements.md) and the slice results; its `verify` and `implement` steps (`astro-plan-mol-b3l`, `astro-plan-mol-owf`) stay open until the clean-slate frontend (epic `astro-plan-ocyuc`) lands.
