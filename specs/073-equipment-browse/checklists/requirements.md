# Specification Quality Checklist: Equipment browse

Created: 2026-12-10
Feature: [Specification](../spec.md)

- [x] User outcomes and negative acceptance scenarios are stated (EQB-AC-05, EQB-AC-06, EQB-AC-25).
- [x] The owner decisions of 2026-07-20 and 2026-10-14 on `astro-plan-v25w` are encoded: rig filter on Sessions, no path token (EQB-FR-01, EQB-FR-12).
- [x] Every equipment dimension is read-only and leaves session identity alone (EQB-FR-06).
- [x] Narrowing, sort and group run before paging, with row-501 cases for US1 and US2 (EQB-FR-03; EQB-AC-03, -15, -17 to -19).
- [x] Rows and every facet count come from one browse read with one scope (EQB-FR-16, EQB-AC-16).
- [x] Q1 to Q7 are recorded as decided defaults (owner 2026-12-10, still open to revision); no requirement branches on an answer. A suggested rig never shows (EQB-FR-05, EQB-FR-20).
- [x] Overlap with 030, 043, 062, 063, 064 and 072 is checked ([research.md](../research.md) R8).
- [ ] 064 LIB-FR-17 is not yet amended to point here (blocked on open PR #2073 editing 064).
- [ ] Plan and analysis are not written.
