# Library inventory: backend verification

**Not ready to close.** Backend results: 47 verified, 27 partial and 3 missing. The [specification](spec.md) skips LIB-AC-44. Twelve priority-2 bugs are open from this review.

Reviewed main at `45ef61943a5b9582287effa5426d3a8bb371806c` for `astro-plan-mol-tih`. The Library rebuild began in `f87cbe791`. The current Project model supersedes its early Project assumptions. Setup follows D-W172 and D-W175, not the superseded criteria form. Checkmarks cover backend behavior only. **UI: w1 (astro-plan-4zm11)** owns every rendered control, route, label and interaction. This report makes no UI verdict.

## What ran

Rust 1.99.0, Linux aarch64, locked dependencies. The first three Apply tests stopped at fixture registration on tmpfs (“volume identity is unqualified”). All three passed with TMPDIR on disk-backed XFS. The following runs on XFS passed **433 tests** with no failures or ignored tests. They are targeted runs, not the whole workspace.

| Cargo package | Integration test targets (one `--test` per name) | Passed |
| --- | --- | ---: |
| platevault_core | `inventory`, `library`, `session_framing`, `apply_held_ready`, `session_calibration`, `import`, `targets`, `library_targets`, `session_matching`, `frame_review_intake`, `project_inputs`, `project_apply`, `retire_views`, `library_cleanup` | 240 |
| persistence_library | setup_state, plan_criteria, catalog, session_framing, location_inventory, session_filters, session_reviews, trash, network, rig_versions, f4_schema | 147 |
| platevault_core and persistence_library | preferences, project_progress (both packages), activity_feed | 41 |
| platevault_model | field_paths | 5 |

Reproduce from the workspace with `cargo test --locked --no-fail-fast -j 4 -p <package> --test <target>` and TMPDIR on a disk with a qualified volume identity. Desktop IPC references below are source inspection, not executed tests. The host lacked webkit2gtk-4.1 and xvfb-run. Disk, catalog and resolver fixtures do not establish live SMB behavior, live SIMBAD availability or rendered results.

Evidence paths are relative to the reviewed commit. C = `crates/platevault-core/tests`. CS = `crates/platevault-core/src`. P = `crates/persistence/library/tests`. PS = `crates/persistence/library/src`. M = `crates/platevault-model/src`. MT = `crates/platevault-model/tests`. IPC = `apps/desktop/src-tauri/src`. IT = `apps/desktop/src-tauri/tests`.

## Functional requirements

- [ ] **LIB-FR-01: partial** ([spec:90](spec.md#L90)). Locations retain independent roots and editable names (`P/catalog.rs:1730`, `PS/lib.rs:815`). Finish accepts an empty catalog (`P/setup_state.rs:24`). `astro_plan-kxd8k`.
- [x] **LIB-FR-02: verified** ([spec:91](spec.md#L91)). Registration yields no assets before the scan. Scanning reads real FITS and XISF without changing either digest (`C/library.rs:22`, `C/inventory.rs:451`).
- [x] **LIB-FR-03: verified** ([spec:92](spec.md#L92)). The worker reports per-file issues and progress (`C/inventory.rs:451`). Each batch commits its regroup (`PS/lib.rs:1062`), and summaries include provisional locations (`PS/lib.rs:6663`).
- [x] **LIB-FR-04: verified** ([spec:93](spec.md#L93)). `C/inventory.rs:116` separates capture keys without using OBJECT. `C/session_framing.rs:196-380,563` checks anchors, ties and flips. `C/import.rs:1357` checks review against intake.
- [ ] **LIB-FR-05: partial** ([spec:94](spec.md#L94)). Evidence and explicit confirmation exist (`C/targets.rs:420-514`, `PS/lib.rs:6434`). A different off-field Target can lose the evidence needed for the mismatch. `astro_plan-0doqz`.
- [x] **LIB-FR-06: verified** ([spec:95](spec.md#L95)). `C/inventory.rs:493,679` distinguishes incomplete scopes from readable siblings. `P/catalog.rs:121` checks that partial and interrupted scans never infer absence.
- [x] **LIB-FR-07: verified** ([spec:96](spec.md#L96)). `C/library.rs:194,960` exercises scoped retry and unrelated siblings. `P/catalog.rs:340,507` refuses missing or changed byte proof before remapping.
- [x] **LIB-FR-08: verified** ([spec:97](spec.md#L97)). `C/library.rs:22,398,679,737` checks channel exposure, decision-bounded usable seconds, deduplication, missing copies and conflicting bytes. `P/catalog.rs:2675` binds totals to last verification.
- [ ] **LIB-FR-09: partial** ([spec:98](spec.md#L98)). Rehash invalidates and restores applicability. Apply waits without a pending change (`C/library.rs:295`, `C/apply_held_ready.rs:259`). The review filter collapses ChangedContent into Unreviewed. `astro_plan-e4fx1`.
- [x] **LIB-FR-10: verified** ([spec:99](spec.md#L99)). Offline local indexing and search: `C/library.rs:22`, `C/targets.rs:357`. Activity refusals persist in `P/activity_feed.rs:360`. Navigation and section ownership: UI: w1 (astro-plan-4zm11).
- [x] **LIB-FR-11: verified** ([spec:100](spec.md#L100)). Stale saves return current revision and leave the saved record intact (`P/plan_criteria.rs:619`). Failures and retry identity survive in Activity (`P/activity_feed.rs:360`).
- [ ] **LIB-FR-12: partial** ([spec:101](spec.md#L101)). `P/catalog.rs:226` preserves observed values and commits lineage with the regroup. `C/apply_held_ready.rs:339` blocks Apply until successors are ready. Activity does not read the lineage. `astro_plan-ggdwo`.
- [x] **LIB-FR-13: verified** ([spec:102](spec.md#L102)). `C/targets.rs:86,128,318,357` checks local aliases, cones, provider provenance, cache and outage. `C/library_targets.rs:124` checks saved provider records take precedence.
- [ ] **LIB-FR-14: partial** ([spec:103](spec.md#L103)). `IPC/library_shell.rs:52,965` gates release builds and registers the development bridge. No live index, session query and navigation run on w2. WebKitGTK 4.1 and a display runner were unavailable.
- [x] **LIB-FR-15: verified** ([spec:104](spec.md#L104)). `P/catalog.rs:1730,1957,2092,2208` covers catalog-only retire, changed availability and new identity. `C/library.rs:1135,1378` checks held sessions, totals, reuse and pin blockers.
- [x] **LIB-FR-16: verified** ([spec:105](spec.md#L105)). `CS/import.rs:1042,1330-1384` skips known copies and catalogs verified landings. `C/import.rs:1357` compares preview with indexed sessions. `PS/lib.rs:452` limits Sessions to Captures lights.
- [ ] **LIB-FR-17: partial** ([spec:106](spec.md#L106)). `P/session_filters.rs:312-652` verifies associations, Project membership, prefills and calibration blockers. SessionFilter and its counts omit Needs review. `astro_plan-yrz6j`.
- [ ] **LIB-FR-18: partial** ([spec:107](spec.md#L107)). `P/trash.rs:264`, `P/project_progress.rs:377`, `C/library_cleanup.rs:122` cover retained episodes, restored bytes and exclusion. No end-to-end proof that a Closed/Archived Project lists its held frame with the current Trashed marker.
- [x] **LIB-FR-19: verified** ([spec:108](spec.md#L108)). `P/network.rs:251,283` simulates unmount/remount, checks Offline rather than Missing and verifies only outstanding hashes resume. This was not a physical SMB mount test.
- [ ] **LIB-FR-20: partial** ([spec:109](spec.md#L109)). `C/frame_review_intake.rs:138,206` gates Finish and permits reopen. `C/apply_held_ready.rs:155` tests open Project propagation. The session list cannot request the next Needs review row. `astro_plan-yrz6j`.
- [x] **LIB-FR-21: verified** ([spec:110](spec.md#L110)). `C/preferences.rs:30,68,300` checks per-user persistence, reset and dark/light pairing. `P/location_inventory.rs:29` tests footprints. `IPC/commands/appearance.rs:100` injects stored preferences. Layout, OS theme changes and first paint: UI: w1 (astro-plan-4zm11).
- [ ] **LIB-FR-22: partial** ([spec:111](spec.md#L111)). `C/library_cleanup.rs:95,122,873` covers read-only duplicate review, same-location copies and confirmed trash. Session summaries lack the required listing and byte total. `astro_plan-g7m9f`.
- [x] **LIB-FR-23: verified** ([spec:112](spec.md#L112)). `C/session_calibration.rs:330,381,507,547` exercises post-ingest matching, stable pins, generation checks and drift. `C/session_matching.rs:165-351` checks the per-kind ranking.
- [ ] **LIB-FR-24: partial** ([spec:113](spec.md#L113)). `C/import.rs:1357,1374` checks review framing and merge. Matching runs after filing. ImportSession has no per-kind calibration decision. `astro_plan-1jxbj`.
- [ ] **LIB-FR-25: partial** ([spec:114](spec.md#L114)). `C/session_calibration.rs:381,614` checks waiting-only matching and reassignment. Import cannot preview recipients or opt No sessions into the incoming set. `astro_plan-wcxhw`.
- [ ] **LIB-FR-26: partial** ([spec:115](spec.md#L115)). `P/rig_versions.rs:461,652,687` covers version inheritance and catalog camera links. `C/session_calibration.rs:465,484` covers defaults. Import cannot supply the ambiguous model’s camera. `astro_plan-n9xrh`.
- [x] **LIB-FR-27: verified** ([spec:116](spec.md#L116)). `P/setup_state.rs:18-56` verifies first exit, monotonic state and persistence on reopen. Walk, route and replay: UI: w1 (astro-plan-4zm11).
- [ ] **LIB-FR-28: missing** ([spec:117](spec.md#L117)). The Session record and insert have neither user name nor notes (`M/lib.rs:1346`, `PS/lib.rs:5308`). No edit or first-frame inheritance. `astro_plan-5nanr`.
- [ ] **LIB-FR-29: partial** ([spec:118](spec.md#L118)). `C/session_calibration.rs:698,778` checks strictly better offers against recorded pins. Persisted hints do not provide incoming-set opt-ins in import review. `astro_plan-wcxhw`.
- [ ] **LIB-FR-30: partial** ([spec:119](spec.md#L119)). `MT/field_paths.rs:24-36` checks structured field propagation. The location rename path still drops displayName on a blank name. `astro_plan-c1jxz`.
- [x] **LIB-FR-31: verified** ([spec:120](spec.md#L120)). `P/plan_criteria.rs:60` checks seeded criteria at revision 1. `CS/library.rs:516` starts indexing without planning input. `PS/setup.rs:34` has no criteria gate. Single page and redirects: UI: w1 (astro-plan-4zm11).

## Acceptance criteria

- [x] **LIB-AC-01: verified** ([spec:35](spec.md#L35)). Captures alone is sufficient for indexing (`C/library.rs:22`). Leaving setup does not require Calibration or Results (`PS/setup.rs:34`). Optional-row display: UI: w1 (astro-plan-4zm11).
- [x] **LIB-AC-02: verified** ([spec:36](spec.md#L36)). `C/inventory.rs:451` compares the source inventory. `C/library.rs:22` compares both real source digests after review and reopen.
- [x] **LIB-AC-03: verified** ([spec:37](spec.md#L37)). `C/inventory.rs:116,245` separates channel/exposure and retains unknowns. `C/targets.rs:454` leaves missing label and coordinates unresolved.
- [x] **LIB-AC-04: verified** ([spec:38](spec.md#L38)). `C/inventory.rs:493` records the inaccessible subtree and reconciles siblings. `P/catalog.rs:121` checks the stored assets are not Missing.
- [x] **LIB-AC-05: verified** ([spec:39](spec.md#L39)). `P/catalog.rs:2675` retains last-verified totals. `C/library.rs:194` retains offline observations and `C/project_apply.rs:165` refuses offline originals.
- [x] **LIB-AC-06: verified** ([spec:40](spec.md#L40)). `PS/lib.rs:1968,6434` changes the association in a catalog transaction. `C/library.rs:122` exercises correction and refresh without rewriting headers.
- [x] **LIB-AC-07: verified** ([spec:41](spec.md#L41)). `PS/lib.rs:1062,6663` commits provisional batches before terminal status. `C/inventory.rs:493` and `C/library.rs:194` exercise denied siblings and scoped retry. Buttons: UI: w1 (astro-plan-4zm11).
- [x] **LIB-AC-08: verified** ([spec:42](spec.md#L42)). `P/plan_criteria.rs:619` reads the unchanged record after refusal. `P/activity_feed.rs:360` checks failure and retry metadata. `C/library.rs:22` reopens persisted decisions.
- [x] **LIB-AC-09: verified** ([spec:43](spec.md#L43)). `C/library.rs:22` opens a local catalog without a provider, indexes fixtures and searches seed targets. Startup and navigation: UI: w1 (astro-plan-4zm11).
- [x] **LIB-AC-10: verified** ([spec:44](spec.md#L44)). `P/catalog.rs:226` records predecessor/successor and moves stable asset identities. `C/library.rs:577` refreshes every successor. `C/apply_held_ready.rs:339` checks held frames across a re-split.
- [x] **LIB-AC-11: verified** ([spec:45](spec.md#L45)). `P/catalog.rs:340,507` checks refusal before writes, preservation of identity and quality, and a replaced candidate. The remap retains asset IDs used by Project copy bases (`M/project_inputs.rs:359`).
- [x] **LIB-AC-12: verified** ([spec:46](spec.md#L46)). `C/targets.rs:318,357` asserts aliases, coordinates and provider identity separately and exercises offline failure. `C/library_targets.rs:124` verifies the saved record in local search.
- [ ] **LIB-AC-13: partial** ([spec:47](spec.md#L47)). `IT/mcp_bridge_endpoints.rs:231` checks isolation, not this indexing/navigation sequence. `IPC/library_shell.rs:52` guards release. Did not run a live desktop bridge.
- [ ] **LIB-AC-14: partial** ([spec:48](spec.md#L48)). `C/library.rs:295` verifies usable totals before replacement and after restoration. `C/apply_held_ready.rs:259` verifies Apply blocks. No distinct drift filter. `astro_plan-e4fx1`.
- [x] **LIB-AC-15: verified** ([spec:49](spec.md#L49)). `C/library.rs:398,737,770,808` checks physical identities, one logical capture, differing digests and refusal to substitute another copy.
- [x] **LIB-AC-16: verified** ([spec:50](spec.md#L50)). `C/library.rs:1135,1285,1378`, `P/catalog.rs:1957` and `C/retire_views.rs:55` cover retained holdings, pin and availability checks, history and fresh registration.
- [x] **LIB-AC-17: verified** ([spec:51](spec.md#L51)). `CS/import.rs:1042,1330-1384` indexes only verified landings. `C/import.rs:1357` checks resulting light sessions. Calibration sessions stay out of the default list (`PS/lib.rs:452`).
- [x] **LIB-AC-18: verified** ([spec:52](spec.md#L52)). `P/session_filters.rs:312,336,378,428,535,612` checks both lists, agreeing evidence, membership transitions, no implicit add and calibration refusal.
- [ ] **LIB-AC-19: partial** ([spec:53](spec.md#L53)). `P/trash.rs:264` and `P/project_progress.rs:377` exercise put-back and live totals. `PS/lib.rs:1450` selects Trashed rows separately. The frozen Project’s marked exception was not demonstrated.
- [x] **LIB-AC-20: verified** ([spec:54](spec.md#L54)). `P/network.rs:251,283` checks progress survives a simulated unmount, no Missing and no repeat hash on remount. The folder API takes native paths, not share credentials (`IPC/commands/library.rs:111`).
- [ ] **LIB-AC-21: partial** ([spec:55](spec.md#L55)). `C/frame_review_intake.rs:138` exercises marks and Finish. `P/session_reviews.rs:21` checks reopened intake state. The queue needed before and after Finish is absent. `astro_plan-yrz6j`.
- [x] **LIB-AC-22: verified** ([spec:56](spec.md#L56)). `C/project_inputs.rs:777` checks the pending change source and unchanged View. `C/apply_held_ready.rs:155` reopens a held review, blocks Apply and later permits it.
- [x] **LIB-AC-23: verified** ([spec:57](spec.md#L57)). `C/preferences.rs:68,300` checks pair reset and validates schemes. `P/location_inventory.rs:29` checks footprint data. Controls, columns, shade, Help and About: UI: w1 (astro-plan-4zm11).
- [ ] **LIB-AC-24: partial** ([spec:58](spec.md#L58)). Verified review/cleanup in `C/library_cleanup.rs:95,122`. The session list cannot select S or report extra-copy bytes. `astro_plan-g7m9f`.
- [ ] **LIB-AC-25: partial** ([spec:59](spec.md#L59)). `C/session_matching.rs:165,266` ranks flats and `C/session_calibration.rs:330` matches after ingest. No pre-confirmation per-light pins, suggestions or No decisions. `astro_plan-1jxbj`.
- [ ] **LIB-AC-26: partial** ([spec:60](spec.md#L60)). `C/session_calibration.rs:381` fills waiting kinds without replacing pins. No incoming-set W/P/N recipient review. `astro_plan-wcxhw`.
- [x] **LIB-AC-27: verified** ([spec:61](spec.md#L61)). `C/session_calibration.rs:465,484,507` checks camera default No, preservation of a user decision and explicit reassignment. `P/rig_versions.rs:687` checks the camera source.
- [ ] **LIB-AC-28: partial** ([spec:62](spec.md#L62)). `P/rig_versions.rs:652` confirms a camera by alias on an existing session. The incoming master cannot carry the alias choice. `astro_plan-n9xrh`.
- [x] **LIB-AC-29: verified** ([spec:63](spec.md#L63)). `P/rig_versions.rs:461` binds sessions to the recorded version despite a backdated edit. `C/session_matching.rs:231` excludes another version’s flats.
- [x] **LIB-AC-30: verified** ([spec:64](spec.md#L64)). `C/session_calibration.rs:614` reassigns a pin without writing the applied View. `C/project_inputs.rs:777` distinguishes Library reassignment from Project edits and excludes Closed Projects.
- [x] **LIB-AC-31: verified** ([spec:65](spec.md#L65)). `C/session_framing.rs:196,218,241,563` exercises flip, anchor distance, rotation and return. `C/import.rs:1357,1374` checks preview groups against intake and merged membership. Labels and sliders: UI: w1 (astro-plan-4zm11).
- [x] **LIB-AC-32: verified** ([spec:66](spec.md#L66)). `C/session_framing.rs:313` splits a single framing by exposure, independent of filter.
- [x] **LIB-AC-33: verified** ([spec:67](spec.md#L67)). `C/session_calibration.rs:547` checks that a changed pinned flat remains the pin and enters the queue. `C/project_apply.rs` exercises blocked placement.
- [x] **LIB-AC-34: verified** ([spec:68](spec.md#L68)). `C/session_framing.rs:282` keeps unpointed frames together. `C/import.rs:1357` compares the review group with intake.
- [x] **LIB-AC-35: verified** ([spec:69](spec.md#L69)). `P/setup_state.rs:32,47,56` checks one first exit and retained state. Walk order, skip, relaunch and Help replay: UI: w1 (astro-plan-4zm11).
- [x] **LIB-AC-36: verified** ([spec:70](spec.md#L70)). `C/apply_held_ready.rs:259` replaces reviewed bytes, checks no pending change and blocks Apply until Ready.
- [ ] **LIB-AC-37: partial** ([spec:71](spec.md#L71)). `C/apply_held_ready.rs:339`, `PS/project_inputs.rs:1005` cover held successors and Apply. Activity omits the correction lineage. `astro_plan-ggdwo`.
- [ ] **LIB-AC-38: missing** ([spec:72](spec.md#L72)). No stored user name/notes from which to give the first-frame successor its text. `astro_plan-5nanr`.
- [ ] **LIB-AC-39: partial** ([spec:73](spec.md#L73)). Explicit confirmation succeeds (`PS/lib.rs:6434`). No mismatch evidence for an off-field Target that matched neither alias nor position. `astro_plan-0doqz`.
- [ ] **LIB-AC-40: partial** ([spec:74](spec.md#L74)). `C/session_calibration.rs:778` compares recorded flat sets without repinning. The incoming set cannot carry a reviewed repin opt-in. `astro_plan-wcxhw`.
- [ ] **LIB-AC-41: partial** ([spec:75](spec.md#L75)). `C/session_calibration.rs:698` distinguishes a strictly closer dark from a tie. It tests an already cataloged input, not an opt-in at import. `astro_plan-wcxhw`.
- [ ] **LIB-AC-42: partial** ([spec:76](spec.md#L76)). Restore and retained pin/hint assertions exist (`IT/calibration_restore_ipc.rs:156`). The fixture uses a dark. The full restore/hide flat scenario was not exercised.
- [ ] **LIB-AC-43: missing** ([spec:77](spec.md#L77)). Index verifies cross-location candidates inside its own scan, not a separate library-wide duplicate pass with an Activity outcome after index or import. `astro_plan-0ero2`.
- [x] **LIB-AC-45: verified** ([spec:78](spec.md#L78)). `C/preferences.rs:30,68` reopens the settings store and checks reset. `IPC/commands/appearance.rs:100` reads it for the initialization script. Live application and first frame: UI: w1 (astro-plan-4zm11).
- [x] **LIB-AC-46: verified** ([spec:79](spec.md#L79)). `M/planning.rs:351` rejects negative altitude with minAltitudeDeg. `MT/field_paths.rs:24-36` checks the envelope, and `P/plan_criteria.rs:619` checks atomic refusal.
- [x] **LIB-AC-47: verified** ([spec:80](spec.md#L80)). `P/plan_criteria.rs:60` checks the seed. Neither scan (`CS/library.rs:516`) nor Finish (`PS/setup.rs:34`) needs criteria. Setup controls and Home routing: UI: w1 (astro-plan-4zm11).
