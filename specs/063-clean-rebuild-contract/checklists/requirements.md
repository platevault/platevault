# Specification Quality Checklist: Clean rebuild product contract

Created: 2026-10-03
Feature: [Specification](../spec.md)

## Content quality

- [x] User outcomes and architectural boundaries are distinguished; detailed implementation belongs in feature plans.
- [x] Required scenarios, requirements, entities, outcomes, and assumptions are present.
- [x] Proposed behavior is distinguished from shipped behavior.

## Requirement coverage

- [x] All 44 interaction steps have one primary feature owner across the 12 journeys, and the redesign surfaces (Home, Project page, Wrap up, Import, Targets list) have one owner each.
- [x] Negative scenarios cover input custody, uncertainty, exact handoff, quality scope, completion, and cleanup.
- [x] Open choices have named consuming feature owners.
- [x] Existing uncommitted work and the archived reference remain outside destructive actions.
- [x] Independent cross-feature requirements review of the pre-redesign text passed after M1 through M13, R1 through R9 and C1 corrections; implementation readiness is not certified.
- [x] Conservative product defaults are encoded in D01 through D19 under the user-authorized autonomous run.
- [x] The 2026-10-06 workflow decisions D-W1 through D-W71 and the 2026-10-07 answers D-W72 through D-W74 are copied verbatim into the repository, and every D01 to D19 entry they contradict names its superseding decision.
- [x] The workflow decisions log records D-W75 (2026-10-08), D-W76 to D-W92 (2026-10-12 to 2026-10-14), D-W93 to D-W106 (2026-10-14), D-W107 to D-W116 (2026-10-15/16), D-W117 to D-W121 (2026-10-16), D-W122 (Round 9 C15, recorded 2026-10-17), and the owner's answers of 2026-10-19 (astro-plan-rzbzu.1).
  The log settles D-W123's fixed-format alias replacement, HIERARCH aliases, XISF patching, printable-ASCII refusal and Apply wording. The generic-tool wording claims only that corrected values were written to patched copies, not that an application reads them. The D-W99 keyword-value character set is confirmed against PJSR commit 76e4f38c, `BPP-Global.js:79-80` and `BPP-Helper.js:1025-1028`.
- [x] Five journey answers from 2026-10-19 are recorded in the workflow log (astro-plan-rzbzu.1): a pointing-associated Target counts as confirmed, My targets includes every Target with a session, the unknown-filter prompt is available in the session, removed-subject goals are restored when the subject is re-added, and import without a pointing or matching Target preselects Unclassified.
- [x] The log records D-W124 to D-W141 (the owner's answers of 2026-10-19 and 2026-10-20), D-W142 to D-W149 (Round 11, 2026-10-23), D-W150 to D-W154 and D-W157 to D-W162 (Rounds 5 to 9, recorded 2026-10-26), and D-W155 and D-W156 (the owner's answers of 2026-10-26).
- [x] Changed and added requirements end with their D-W tag; the cross-spec flow states the Project, its groups, its View and Apply, and the Wrap up model.

Independent review at `45ef61943` (astro-plan-mol-0pa). Each unchecked row names a case that fails its batch. Code that drifts from a correct requirement does not fail the batch. Its bead tracks it.

- [x] **2026-10-06 workflow amendment:** [RES-FR-06](../../070-results-reuse/spec.md#L74) still directs users to Close or Archive in a dropdown. [D-W180](../workflow-decisions.md#L294) replaces that part of D-W26 through D-W80, D-W97 and D-W174: both choices belong in the dialog’s Finish step (astro_plan-6xr2y). Fixed on main: 8055520c8 (#2120); [RES-FR-06](../../070-results-reuse/spec.md#L74) now says Finish step.
- [x] **D-W75 to D-W92:** [PREP-FR-14’s replacement note](../../069-application-handoff/spec.md#L93) puts Clean up in D-W174’s menu. Under [D-W80 as amended by D-W180](../workflow-decisions.md#L294), Clean up is the first step of the guided dialog, as [its step list](../../../apps/desktop-ui/src/features/projects/wrap-up.tsx#L92-L98) shows (astro_plan-6xr2y). Fixed on main: 8055520c8 (#2120); [PREP-FR-14](../../069-application-handoff/spec.md#L93) is withdrawn and points to the Clean up step.
- [x] **D-W93 to D-W121:** [LIB-AC-35](../../064-library-inventory/spec.md#L69) still starts D-W117’s walk through **Set up later**, and [LIB-FR-01](../../064-library-inventory/spec.md#L90) still says “'Set up later' is available”. [D-W173](../workflow-decisions.md#L259) removed that exit. [Open library sends `finish`](../../../apps/desktop-ui/src/features/settings/setup-pages.tsx#L184) (astro_plan-fe029). Fixed on main: 683a4a3a8 (#2344); no "Set up later" in specs/064-*/spec.md.
- [x] **D-W122 to D-W123:** Spec defect: [PREP-FR-20](../../069-application-handoff/spec.md#L99) cites a retired patch module, `header_patch.rs`. The patch code now lives in `crates/platevault-core/src/patched_copy.rs` and `crates/metadata/fits/src/patch.rs` (astro_plan-6gbia). Delivery for formats other than FITS and XISF without profile configuration remains open. UI drift, tracked separately: [PREP-FR-03](../../069-application-handoff/spec.md#L82) is correct: two corrected fields on one copy report *two corrected values*. The [View report](../../../apps/desktop-ui/src/features/projects/view-tab.tsx#L191) labels that count [“patched copies”](../../../apps/desktop-ui/messages/en-GB.json#L6842) (astro_plan-n3m57). Fixed on main: PREP-FR-20 cites `patched_copy.rs` and `patch.rs`; en-GB.json says "written to patched copies" (#2120, #2147).
- [x] **D-W142 to D-W162:** D-W155 settles D-W147’s reducer question ([250 mm × 0.8 in PLAN-EQ-AC-15](../../072-observing-plans/spec.md#L110)). The Start scan finding is not in this batch. [D-W175](../workflow-decisions.md#L276) supersedes D-W170 and amends D-W172 and D-W173. [D-W143](../workflow-decisions.md#L190) covers only Appearance. The spec already says what D-W175 asks: [LIB-FR-31](../../064-library-inventory/spec.md#L120) and [LIB-AC-47](../../064-library-inventory/spec.md#L80) need no criteria for Start scan. The only failure is code drift: [Start scan still validates and saves criteria first](../../../apps/desktop-ui/src/features/settings/setup-pages.tsx#L163) (astro_plan-fe029).

## Feature readiness

- [x] The user's all-human-gate waiver is quoted in the autonomous objective and decision register; native gates cite the resolution decision.
- [ ] Planning and analysis artifacts are verified before product implementation.

The root is a shared contract. PV-LIB owns the usable navigation and catalog trust rules; PV-PRJ owns Home. Product implementation still requires each feature's research, plan, contracts, tasks and analysis; the human approval waiver does not certify those artifacts.
