# Feature Specification: Frame pixel review and measurements

**Feature Branch**: `063-clean-rebuild-contract`

**Spec ID**: `067-frame-review`

**Created**: 2026-10-03

**Amended**: 2026-10-14, to the F4 Project model, D-W93 to D-W106, and on 2026-10-16 to the owner's second batch, D-W118 (amended by the owner's answer in astro-plan-rzbzu.1 on 2026-10-19). Amended 2026-10-29 to the owner's answer D-W169. Amended 2026-11-02 to the owner's answer in bead astro-plan-mg2fe: V cycles table → filmstrip → grid → table; G was left uncaptured in Review so the shell's go-to sequence worked there. Amended 2026-12-23 to the owner's hotkey rulings (astro_plan-e11lu, 063 FR-042a): the go-to leader is Ctrl+G (⌘G on macOS) and G marks a frame good, with PIX-FR-13, PIX-FR-23, PIX-AC-32 and PIX-AC-33. Amended 2026-12-23 for the measurement defects found in research: PIX-FR-19 to PIX-FR-22, PIX-AC-23 to PIX-AC-31 and [ADR 0011](../../docs/adr/0011-standalone-measurement-crate.md).

**Status**: Backend landed; frontend and acceptance open (reconciled 2026-10-26, `specs/SPEC_STATUS.md`). Landed: pixel decode, measurement and their IPC (#1780, #1782, #1783). Remains: the Frames surface (astro-plan-70po3), re-verification against a real View (astro-plan-jztxh) and verification. Product defaults and all human-approval gate waivers follow the root autonomous objective.

**Input**: Clean rebuild with selective reuse of verified code and the agreed PlateVault product flow.

## User Scenarios & Testing

### User Story 1 - Frame pixel review and measurements (Priority: P1)

Native measurement and full-resolution linear preview during the Review step of a session's intake (LIB-FR-20), star/PSF diagnostics, provenance-preserving measurement import, and Lightroom-style culling. The user reviews one list of frames as a table, a filmstrip or a grid, moves through it with hotkeys, and marks frames Picked or Rejected until none is Unreviewed. Measurement records can be written automatically; none changes source data, membership, or quality decisions. Quality changes only when the user marks frames (D-W3, D-W14, D-W78, D-W79).

**Why this priority**: This feature owns the workflow steps listed below without imposing unrelated product features.

**Independent Test**: Exercise the acceptance scenarios through the running product with isolated inputs. Existing baseline code does not prove the redesigned behavior.

**Acceptance Scenarios**:

- **PIX-AC-01**: Given a session of 208 frames with 100 valid cached measurements, when Review frames opens, then 100 values show immediately and the rest are pending; a selected frame previews while measurement runs; Cancel keeps the selection and marks and leaves unfinished frames 'Not measured'.
- **PIX-AC-02**: Given a preview under a strong display stretch, then the source file bytes are unchanged and measured values are identical with the stretch on and off.
- **PIX-AC-03**: Given a saturated star whose PSF fit fails, when it is selected, then it shows a failed fit with a saturation warning and no FWHM number.
- **PIX-AC-04**: Given a SubframeSelector CSV with one unmatched row and one ambiguous row, when it is imported and confirmed, then mapping review listed both rows, matched values show as imported with their units next to built-in values, and no frame is excluded or has a quality change.
- **PIX-AC-05**: Given a CSV column has no units or equivalent built-in metric, when its mapping is reviewed, then it remains unavailable rather than being labelled built-in FWHM or HFR.
- **PIX-AC-06**: Given Sessions are filtered by quality state, then no built-in measurement work starts.
- **PIX-AC-07**: Given a frame selected from a table row, a filmstrip or grid thumbnail, a plot point or the preview, then every view, the plots and the preview show the same frame. Disclosure names header evidence, metric source, units, method and input identity (D-W40).
- **PIX-AC-08**: Given samples containing NaN, infinity, saturated values and a mask, when preview and measurement run, then invalid/masked evidence remains inspectable, no invalid sample is silently replaced with a plausible measurement, and values retain the qualified input/channel basis.
- **PIX-AC-09**: Given a raw CFA fixture with recorded pattern and channel evidence, when preview and linear measurement run, then the recorded mosaic plane is inspectable, the channel basis is named, no debayering or RGB-derived metric occurs, and source hashes remain unchanged.
- **PIX-AC-10**: Given a frame with cached and imported measurements replaced in place with its size and mtime preserved, when Review frames opens, then its cached values never read valid. Its imported values read as history, the frame is measured again from its current bytes, and the earlier cached values remain only as history for the earlier content.
- **PIX-AC-11**: Given a CSV naming a measured frame that was replaced in place before import, with its size and mtime preserved, when the mapping is reviewed, then that row is listed for review against the frame's recorded digest. After confirmation no imported value attaches to it. Every attached imported value reads content unverified.
- **PIX-AC-12**: Given an Unreviewed frame with auto-advance on, when the user presses X, then the frame's library quality becomes Unusable and it reads Rejected. The next frame in the current list order becomes current. The frame also reads Rejected in Sessions and in every open Project that holds it, where it becomes a pending removal labelled with its source (VSEL-FR-15). Pressing U on it returns it to Unreviewed, so its session is not Ready until its review is finished again (LIB-FR-20). What the open Projects that hold the session show then is open (D-W100). (D-W14, D-W79, D-W100)
- **PIX-AC-13**: Withdrawn (D-W79). "Reject for this Project only" is removed; PIX-AC-12 covers the library-wide reject.
- **PIX-AC-14**: Given 120 frames of which 100 have a built-in FWHM, when the user selects frames with FWHM above 3.5″, then exactly the measured frames above 3.5″ are selected. The 20 frames without a value are named Not measured and stay unselected. No quality state changes until the user marks the selection (D-W13).
- **PIX-AC-15**: Given the frame table at about 8 rows, when the user presses T three times, then the table shows the one-line strip, then full height, then 8 rows at the last dragged height. After the user presses ⌥3, the list holds only Rejected frames and the filter reads Rejected (D-W22).
- **PIX-AC-16**: Given the grid view (V) with 12 thumbnails multi-selected, when the user presses X, then those 12 frames read Rejected. Switching to the table or filmstrip keeps the same selection, current frame, filter and sort. Reopening the review shows the cached thumbnails without decoding the frames again. A frame whose bytes changed since its thumbnail was cached gets a new thumbnail (D-W40).
- **PIX-AC-17**: Given the frame name display template is switched to another preset, then the Name column re-renders for every frame and no file is renamed. Hovering a name, or opening the inspector, shows the full path. Hiding a column removes it from the table, and sorting a column orders frames by its value (D-W15).
- **PIX-AC-18**: Withdrawn (D-W78). A run group has no Review all; each session is reviewed in its own intake.
- **PIX-AC-19**: Given a session that holds a Trashed frame record, when its Review step opens, then that frame is not listed, counted, measured or thumbnailed in any view or filter (D-W43, D-W78).
- **PIX-AC-20**: Given a session's Review step with 60 frames, of which 6 are marked Rejected and 54 are Unreviewed. When the user chooses "Mark rest usable", a confirmation reads "Mark 54 remaining frames Usable?". No frame changes until the user confirms; cancelling marks none. After confirmation the 54 read Picked, no frame is Unreviewed, and Finish review is enabled. Before confirmation, Finish review is disabled and names the Unreviewed count. (D-W78, D-W118; owner's answer, 2026-10-19, astro-plan-rzbzu.1)
- **PIX-AC-21**: Given a session's Review step with 48 Unreviewed frames. When the user presses ⌘A and then P, a confirmation reads "Mark 48 frames Usable?", and no frame changes until the user confirms; cancelling it marks none. When the user selects the frames with FWHM above 3.5″ and presses X, a confirmation names the selected count before any frame is marked. When the user picks two frames by hand and presses U, or presses X on the current frame alone, the mark applies at once with no confirmation. When the user chooses "Mark rest usable", a confirmation names the Unreviewed count before any frame is marked. (D-W118; owner's answer, 2026-10-19, astro-plan-rzbzu.1)
- **PIX-AC-22**: Given a review with more frames than fit on screen, then each of the three views renders only its visible part. The current frame and selection still cover every frame. (D-W169)
- **PIX-AC-23**: Given a synthetic 512x512 float frame (`SyntheticFrame`, seeded) with Gaussian noise sigma in {0.3, 1, 10, 100}, when measured, then the background noise is within 1% of sigma. (PIX-FR-19)
- **PIX-AC-24**: Given the same frames quantised to U16 with sigma in {0.5, 1, 3, 10}, then the noise is within 3% of sigma and never 0 while sigma is at least 0.3. Given 12-bit data scaled by 16 with raw sigma 2 (32 DN), then it is within 3%. The 3% tolerances are to be confirmed by the first red-green run of the estimator; the PR records the measured error. The tests live in `platevault-pixels`, because the quantise helper needs `SampleFormat`, `Scaling` and `StoredSamples`. (PIX-FR-19)
- **PIX-AC-25**: Given Gaussian noise sigma 10 plus a linear gradient of 100 DN across the frame, then the noise is within 3% of 10. `SyntheticFrame` has no gradient today (`fixtures.rs:121-137`); adding one is new fixture work in bead `astro_plan-s3le4` (noise estimator B), in the same PR as the estimator. (PIX-FR-19)
- **PIX-AC-26**: Given a CFA mosaic with phase gains [1, 1.3, 1.3, 0.8] and `noise_sigma` 10, then the fixture applies each gain to signal and noise (`fixtures.rs:190-195`, after the noise at `187-189`), so each recorded phase noise is within 3% of `noise_sigma` times the phase gain (10, 13, 13, 8), and the frame noise is the median of the four, 11.5. The fixture stays as it is. (PIX-FR-19)
- **PIX-AC-27**: Given a constant plane (integer and float) and a fully masked plane, then noise reads Not measured (a constant integer plane has more than 95% zero pairs), nothing panics, and no 0 is stored. (PIX-FR-19)
- **PIX-AC-28**: Given the move of the measurement code to the `subframe-metrics` crate (ADR 0011), then a golden record of the fixture frames, a text file of the `{:?}` output of each `FrameMeasurement` (`tests/golden/measure-v1.txt`, exact `f64` round-trip text, no tolerance, regenerated only with `UPDATE_GOLDEN=1`), committed in the first move PR and compared in every move PR, equals the record after each move field for field, and `platevault.stars` stays at its version. (PIX-FR-21)
- **PIX-AC-29**: Given fitted stars with FWHM 1.5 px and 2.5 px, then only the first is labelled undersampled, and both keep their numbers. (PIX-FR-22)
- **PIX-AC-30**: Given a noiseless background with a star and hot pixels, quantised to U8 and U16 (the test at `tests/measure.rs:173`, noise sigma 0), then more than 95% of the pairs differ by 0, the recorded background noise reads Not measured, and the star is still detected and fitted as today. That test's assertion at `tests/measure.rs:191` changes from `Some(0.0)` to `None` in the first PR that changes the noise estimator, and its star assertions stay. A float noiseless plane reads Not measured by the plain median being 0. (PIX-FR-19)
- **PIX-AC-31**: Given the first PR of a release that changes the numeric output of noise, then `platevault.stars` has a higher version than at the previous release (later such PRs of the same release keep it), a stored record of the earlier version reads as history labelled with that version, and the frame counts as not measured by the current method. (PIX-FR-21)

### Edge Cases

The [root contract](../063-clean-rebuild-contract/spec.md) governs file custody, uncertainty, exact membership, failed writes, and independent lifecycle decisions. Each acceptance scenario tests observable outcomes; no mock acknowledgment counts as terminal success.

- Auto-advance on the last frame of the current list keeps that frame current.
- When a mark moves the current frame out of the active filter (for example, P under the Unreviewed filter), the next frame in list order becomes current.
- Hotkeys do not act while a text field has focus.
- A frame whose thumbnail cannot be decoded shows an unreadable state with the reason, never a blank or substitute image.
- A frame with no value for the threshold metric is never selected by a threshold and is named Not measured (D-W13).

## Requirements

### Functional Requirements

- **PIX-FR-01**: Review frames shows cached measurements at once and pending, failed, or unavailable states elsewhere. Each cached measurement records the SHA-256 of the bytes it measured. It reads verifying until the frame's current bytes rehash to that digest, then valid; a mismatch keeps it as history and re-measures the current bytes. Missing built-in measurements are computed with selected work first. Progress is visible and frames can be inspected meanwhile. Cancel stops further measurement and keeps the draft. Filtering or browsing never starts built-in measurement.
- **PIX-FR-02**: Selecting a frame in a table row, a filmstrip or grid thumbnail, a plot point or the preview highlights it in every view, in the plots and in the preview. Header metadata and measurement source and units are shown on disclosure (D-W40).
- **PIX-FR-03**: The preview offers full-resolution zoom (Z toggles fit and 1:1) and pan, fullscreen (F), comparison of fixed middle and corner regions, next/previous frame, and a histogram of the displayed frame's linear data. Compare mode (C) shows the current frame beside a chosen reference frame with linked zoom and pan. Display stretch affects the preview, thumbnails and histogram display only; source pixels are never altered (D-W13).
- **PIX-FR-04**: Measurements use linear image data, never a stretched thumbnail.
- **PIX-FR-05**: A Stars overlay with per-star details: location, state, PSF model where fitted, shape and width values, saturation and fit warnings, and observed/fitted/residual cutouts when available. A failed fit is labelled failed, with no plausible FWHM. HFR and FWHM keep distinct labels.
- **PIX-FR-06**: Every value carries input identity and basis, method/version, units, and source (built-in or imported). Imported values never silently replace built-in ones. A built-in value's basis is the SHA-256 of the frame bytes it measured. An imported value is matched by file name only, so it reads content unverified unless its export supplies a content identity PlateVault can check (D19). Confirming the mapping records the frame's current identity and SHA-256 only as the import observation: once the frame differs from it, the value reads as history. When the frame's current bytes differ from its latest recorded basis, such as a cached measurement or quality decision, its row is listed for review and not attached.
- **PIX-FR-07**: Import measurements from a supported export (PixInsight SubframeSelector CSV). The review lists matched, unmatched, and ambiguous rows with units and method, and the mapping needs confirmation. Missing units or ambiguous identity require review. Unsupported columns stay unavailable rather than being relabelled. Rejection decisions are never imported.
- **PIX-FR-08**: Measurements never auto-exclude, auto-reject, or mark frames Usable. Threshold selection only selects frames; quality changes only through a user mark under PIX-FR-14 (D-W13).
- **PIX-FR-09**: Invalid samples and mask evidence remain visible and are never silently replaced. Raw/CFA interpretation and metric-specific masking follow root decision D03 and the fixture-qualified metric definitions; no debayering is introduced.
- **PIX-FR-10**: Layout: the frame table sits at the top across the full width. T and a visible toolbar control cycle it through three heights: full height; about 8 rows, resizable with a drag handle and remembered; and a one-line strip showing the current frame. The preview, with histogram and star cutouts, and the plots across the session in the bottom strip fill the rest of the window. PlateVault virtualizes the frame table, and every frame stays reachable. When the list is empty or its read fails, its message and Retry stay in view at the rows and full heights, whatever the sideways scroll, and a session with no frames shows no measurement state in the status line. (D-W13, D-W22, D-W169)
- **PIX-FR-11**: Three views show the same frame list: the table, a filmstrip (the table's one-line state, with thumbnails) and a grid (V) for Lightroom-style culling. All three share the filter, sort, multi-selection and current frame, and every hotkey in PIX-FR-13 acts the same in each. PlateVault virtualizes all three views, and navigation, selection and the current frame still cover the complete list. (D-W40, D-W169)
- **PIX-FR-12**: Thumbnails are decoded by the same PIX decoder as the preview, with a display stretch, and cached. A cached thumbnail records the SHA-256 of the bytes it was decoded from; when the frame's current bytes differ, it is decoded again. A thumbnail not yet decoded shows a pending state. Thumbnails are display-only and are never used for measurement (PIX-FR-04). Decoding a thumbnail does not start built-in measurement (D-W40).
- **PIX-FR-13**: Hotkeys, which act the same in every view (D-W14, D-W22, D-W40, D-W53):
  - ← and → or J and K move to the previous and next frame.
  - P marks Picked, X marks Rejected and U marks Unreviewed.
  - Shift+P marks Picked and Shift+X marks Rejected, and the next frame then becomes current even when auto-advance is off.
  - Z toggles zoom, F toggles fullscreen and C toggles compare mode.
  - V cycles the table, filmstrip and grid; T cycles the table height.
  - ⌘A selects every frame in the current filtered list.
  - ⌥1, ⌥2, ⌥3 and ⌥4 filter the list to All, Picked, Rejected and Unreviewed.
  - Auto-advance is on by default. After a mark, the next frame in the current list order becomes current.
  - When more than one frame is selected, a mark applies to every selected frame.
  - G marks the frame good, the quality P sets (PIX-FR-14). The shell's go-to leader is Ctrl+G (⌘G on macOS), so G is captured in Review and the leader works there too (063 FR-042a).
  - Space selects or clears the current frame. Shift+click and Ctrl/⌘+click select a range and toggle one frame.
  - Shift+Arrows pan the preview and never extend the selection. Ctrl+Shift+Arrows (⌘⇧ on macOS) pick the next tile in the grid and filmstrip.
  - Double-click or Enter on a frame's image opens Review at that frame.
  - Ctrl+Z (⌘Z on macOS) undoes the last mark or batch of marks as one step.
  - Each key is one entry in the hotkey registry, never typed in a component (063 FR-042a, [ADR 0012](../../docs/adr/0012-registry-ownership-and-helper-homes.md)).
- **PIX-FR-14**: Quality has one level. P, X and U set the frame's library quality to Usable, Unusable or Unreviewed, recorded under LIB-FR-09. Library quality is global: it shows in Sessions, in Target totals and in every Project that holds the frame. A mark applies at once, with one exception: a mark made on a ⌘A selection or on a "Select by threshold…" selection asks for confirmation first, whatever its count, such as "Mark 42 frames Usable?". Nothing is marked before the user confirms, and cancelling marks nothing. "Mark rest usable" also asks for confirmation and names the number of Unreviewed frames. Single-frame marks and marks on frames the user picked by hand never ask. Provisional: a range selection counts as picked by hand. In an open Project that holds the frame, a mark that changes its inputs becomes a pending change (VSEL-FR-15), and a Closed or Archived Project's sessions and totals never change (D-W97). Picked, Rejected and Unreviewed are the review labels for Usable, Unusable and Unreviewed. There is no Project-scoped reject. A session is fully reviewed when none of its frames is Unreviewed. "Mark rest usable" marks every Unreviewed frame of the session Usable, and "Select by threshold…" selects frames by a measured metric under PIX-FR-15 for one mark (D-W78, D-W79, D-W100, D-W118; owner's answer, 2026-10-19, astro-plan-rzbzu.1).
- **PIX-FR-15**: Multi-select and threshold selection: frames can be selected one by one, as a range, with ⌘A, or by a threshold on a measured metric (above or below a value), set from a control or from a plot. A threshold uses only values for the metric and source shown; frames with no value are named Not measured and are not selected. A threshold in a unit other than the value's converts through the frame's pixel scale, which the frame list carries as `pixel_scale_arcsec` (arcseconds per pixel from the copy's focal length, pixel size and frame size, absent when any is unknown); a frame without one is named No pixel scale. The plots highlight the selected frames. A mark on a ⌘A or threshold selection asks for confirmation first (PIX-FR-14) (D-W13, D-W118).
- **PIX-FR-16**: Frame names use a display template with presets, built from the naming tokens and resolved like a naming template, so a token with no value is left out (STO-IMP-FR-07); the default preset is the file name. The template changes display only and never renames files. Columns can be shown, hidden and sorted by value. The full path shows on hover and in the inspector (D-W15).
- **PIX-FR-17**: Withdrawn (D-W78). Frames are reviewed per session in intake, so a mosaic has no Review all; each frame's panel is its session's group (PRJ-FR-27, PRJ-FR-29).
- **PIX-FR-18**: Review frames is the Review step of a session's intake (LIB-FR-20). Sessions' "Needs review" filter is the queue; Finish review opens the next session in it, and Import ends by opening the first. Reopening review on a Ready session is always allowed: the marks it changes reach the open Projects that hold the session as pending changes labelled with their source, and never touch a Closed or Archived Project (LIB-FR-20, VSEL-FR-12). A Trashed frame record never appears in frame review: it is not listed, counted, measured or thumbnailed (D-W43, D-W78, D-W97, D-W100)

- **PIX-FR-19**: Built-in background noise is a pixel-noise estimate that stays correct on integer data, gradients and a CFA mosaic. It is `1.4826 * MAD(x[i,j] - x[i,j+1]) / sqrt(2)` on valid sample pairs, taken horizontally and vertically (the lower value), with the median inside each integer bin interpolated so the result does not step at low noise. On the sorted absolute differences, with N values, lattice step h (the smallest nonzero absolute difference), and v the value at rank N/2, the median is `lo + (hi - lo) * (N/2 - c_lt) / c_eq`, where `lo = max(0, v - h/2)`, `hi = v + h/2`, `c_lt` counts values below v and `c_eq` counts values equal to v. Float data with no lattice uses the plain median. The interpolation is deterministic, with no random dither, so a re-measure of the same bytes gives the same value. A raw CFA plane steps by 2, so both samples of a pair share a phase, and records noise per phase and the median of the phases. The interpolation cannot return 0 on lattice data: with a noiseless plane `c_eq` is close to N and the formula reads about h/4. So a floor applies: when more than 95% of the valid pairs differ by exactly 0, the plane is noiseless at its lattice resolution and reads Not measured (the 95% is a chosen threshold, to be confirmed by the first red-green run; a hand estimate puts U16 sigma 0.3 near 75% zero pairs). On float data an estimate of 0 reads Not measured. A constant or fully masked plane has no noise value and reads Not measured, never 0. This also covers a noiseless background with stars; detection then keeps its existing noiseless rule internally (a peak and its support must lie strictly above the background median, `stars.rs:92-125`) and the recorded noise stays Not measured (PIX-AC-30). The value is labelled high-frequency noise. Background median stays the iterated 3-sigma clipped median, and star detection thresholds use this noise. A starlet or MRS estimator is not required.
- **PIX-FR-20**: Frame review gets a whole-image SNR. Its definition is pending a study on real data (bead `astro_plan-vz85i`). Until a follow-up amendment fixes the definition, the unit and the acceptance criteria, no SNR is built. Background median divided by noise is never shown as SNR. PixInsight SNR and PSF SNR stay imported values under PIX-FR-07 and are never relabelled as this one. A per-star SNR is not required.
- **PIX-FR-21**: A change to the numeric output of background, noise, detection, fit or SNR raises the version of the method `platevault.stars`. The version rises once per release that changes output. A move of code that keeps the output bit-identical does not change it (ADR 0011). New behaviour, beyond PIX-FR-06 (which only makes a value history when the frame bytes differ): a stored value of an older method version stays labelled with that version, reads as history, and the frame counts as not measured by the current method (PIX-AC-31).
- **PIX-FR-22**: A fitted FWHM below 2 px (a chosen threshold, not a measured limit) is labelled "undersampled" in the table, the inspector and the star details. The value is kept and threshold selection (PIX-FR-15) is unchanged.

- **PIX-FR-23**: Review's hotkeys are the registry entries named in PIX-FR-13, owned by 063 FR-042a. The registry, not this spec, holds the chord text and its macOS form. Review keys appear in the `?` dialog (D-W14; owner's rulings, 2026-12-23, astro_plan-e11lu).
- **PIX-AC-32**: Given a Review with five frames selected, when the user presses G, then all five are Usable, one toast names the count with Undo, and Ctrl+Z (⌘Z on macOS) returns all five to their earlier quality in one step; with Ctrl+G then `S` (⌘G on macOS), Sessions opens. (PIX-FR-13, 063 FR-042a-AC-03)
- **PIX-AC-33**: Given the grid with a tile current, when the user presses Shift+Right, then the preview pans and the current tile and selection stay; when the user presses Ctrl+Shift+Right (⌘⇧→ on macOS), then the next tile becomes current. Double-click or Enter on an image opens Review at that frame. (PIX-FR-13)

### Owned interaction steps

- D1
- D2
- D3
- D6
- Cross-flow: Measurement pending/failed
- Frame culling: views, hotkeys, threshold selection and quality marks (D-W13, D-W14, D-W40, D-W79)
- Session intake Review step and its "Needs review" queue (D-W78)

### Key Entities

Use the [root vocabulary](../063-clean-rebuild-contract/spec.md#key-entities). Feature-specific evidence and decisions retain their input identity, scope, and revision.

- **Session intake**: the Target → Rig → Review flow of one session (LIB-FR-20), whose Review step opens frame review. A Project has no Review step (D-W78).
- **Quality mark**: a library quality decision (Usable, Unusable or Unreviewed), shown as Picked, Rejected or Unreviewed (D-W79).
- **Thumbnail**: a cached, display-only decode of a frame, bound to the SHA-256 of the bytes it was decoded from (D-W40).
- **Display template**: a token template, chosen from presets, that sets how frame names read in review (D-W15).

## Success Criteria

### Measurable Outcomes

- **PV-PIX-SC-01**: Every acceptance scenario produces its stated outcome and refusal behavior.
- **PV-PIX-SC-02**: Every owned interaction step has a requirement and independently observable acceptance evidence.
- **PV-PIX-SC-03**: Original inputs remain unchanged except through separately reviewed and approved filesystem operations.
- **PV-PIX-SC-04**: Every hotkey in PIX-FR-13 gives the same result in the table, filmstrip and grid views (D-W40).
- **PV-PIX-SC-05**: No quality record changes except through a user mark: P, X, U, Shift+P, Shift+X or Mark rest usable (D-W78, D-W79).
- **PV-PIX-SC-06**: In a long-list fixture, each view renders only its visible part. The current frame and selection still cover the full list (D-W169).

## Assumptions

- [Product flow](../../docs/reviews/2026-10-03-product-flow-and-journeys.md) supplies the confirmed interactions and illustrative worked example.
- This feature is independently specified; dependencies on other feature contracts are resolved in planning.
- Conservative defaults and all human-approval gate waivers follow the root autonomous objective and decision register. Tests, requirements analysis, independent review and delivery evidence remain mandatory.
- “Built-in” measurement means provided by PlateVault, not a prescribed implementation tier.

## Decisions before feature approval

- Root decision D03 fixes read-only raw/CFA handling and the initial SubframeSelector CSV format. Metric set, units, masks, saturation, background, aperture and method-specific tolerances require explicit definitions and fixture qualification during PIX planning. No debayering is authorized.
- Root decision D19 binds cached measurements to the bytes they describe. Imported values stay content unverified and become history when the frame differs from its import observation.
- Workflow decisions D-W13, D-W14, D-W15, D-W22, D-W40, D-W41, D-W42, D-W53 and D-W54 (2026-10-06) set the review layout, views, hotkeys including Shift+P and Shift+X, frame names and run-group review. They also set the quality scopes and the removal of a rejected frame from an open run's draft.
- Workflow decisions D-W78 and D-W79 (Round 9, 2026-10-12) move review to session intake, supersede D-W41's run-group review and D-W54's draft removal, and remove the Project-scoped reject (D-W42).
- Workflow decisions D-W94, D-W97 and D-W100 (the F4 Project model, owner, 2026-10-14) replace runs with Projects and allow reopening review on any Ready session: its marks reach the open Projects that hold the session as pending changes, and never a Closed or Archived Project.
- Workflow decision D-W118 (the owner's second batch, 2026-10-16, amended by the owner's answer, 2026-10-19 in astro-plan-rzbzu.1) settles Round 6's "Large bulk marks need confirmation": every mark on a ⌘A or threshold selection asks first, whatever its count; "Mark rest usable" asks and names the count; and single-frame and hand-picked marks never ask. Provisional: a range selection counts as picked by hand.
