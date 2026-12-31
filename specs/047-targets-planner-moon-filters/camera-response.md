# User-supplied camera response (FR-035)

Status: specification, no code. Owner direction 2026-12-30, bead `astro_plan-x39a3.17`; the implementation is `astro_plan-x39a3.18`. Source model: spec 047 FR-033 and `crates/platevault-model/src/camera_response.rs` (`BAYER_RESPONSE`, `CameraResponse`, `camera_multiplier`).

Decisions the owner has not made are marked **Q1** to **Q9** and listed together under "Open questions". Where a rule depends on one, the rule says so and states the behaviour this spec assumes until the owner answers.

## Why

The built-in OSC response is three Gaussian proxies (R 610 nm σ 50, G 535 nm σ 40, B 465 nm σ 35, pixel shares 1 : 2 : 1), marked `unverified` (FR-033). Real sensors differ, and the multiplier `M` of an OSC rig moves with the curves. A user who has a measured or manufacturer curve for their camera can replace the proxies for that camera. Everything else stays as in FR-033.

## Scope

- Applies to OSC cameras only. A mono camera is one channel with response 1 and has no curve to supply.
- Replaces `r_c(λ)` for `c` in R, G, B. It does not change the pixel shares `n_c` (1 : 2 : 1), the passbands, the sky and moonlight spectra, or the formula of FR-033 (**Q3** asks whether shares may change).
- Is independent of the curve override of FR-030 (see "Interaction with spec 063 and the curve override").

## Where it lives

The curve is a property of one camera record, next to its other properties (spec 072 PLAN-EQ-FR-01, `Camera` in `crates/platevault-model/src/rig_version.rs`). It lives outside Settings > Target Planner > Moon and outside the planning criteria, because it describes a physical device.

- The Equipment page, camera editor (spec 072), gets a "Colour response" section, shown for an OSC camera only. It shows the active source (Built-in approximation, or Measured: file name and import date), a curve preview, **Import…**, a **Use measured response** switch and **Remove**.
- Each camera has its own curve. Two cameras of one model, told apart by alias (PLAN-EQ-FR-08), hold separate curves (**Q1** asks whether a curve may be shared by model).
- A rig takes the response from its camera, as it takes Mono or OSC (PLAN-EQ-FR-02). The rig editor has no response control.
- The curve is stored with the camera record in the library database. It is part of the camera's `revision`, so editing it bumps the revision.
- Moon values are forward-looking planning numbers. They read the camera's current curve and are not pinned to a rig version (**Q7** asks whether they should be).

Stored shape, added to the camera record (names are the wire names, camelCase):

| Field | Type | Meaning |
| --- | --- | --- |
| `response` | optional object | Absent: the camera uses the built-in approximation. |
| `response.wavelengthsNm` | array of numbers | Shared grid for the three channels. |
| `response.r`, `.g`, `.b` | arrays of numbers | One value per grid point, after unit conversion, with the scaling of the Q2 default (none). |
| `response.source` | string | Label: the import file name, or "manual". Display only. |
| `response.importedAt` | timestamp | When the curve was stored. |
| `response.contentHash` | string | SHA-256 over the units token (`relative` or `percent`), one `\n` byte, then the imported file bytes. It tells a re-import of the same file with the same units from a change. The same file imported with the other units hashes differently. |
| `response.enabled` | boolean | The "Use measured response" switch. Default true on import. Off keeps the data and uses the built-in curves. |

The curve is user data. The registry row `bayer_response` stays the built-in default and is not edited by this feature.

## File format

One CSV file per camera, UTF-8, with or without a byte order mark.

- First non-comment line is the header, exactly `wavelength_nm,r,g,b` (case-insensitive, no spaces required). Column order is fixed.
- Separator is a comma. The decimal separator is a point. Lines starting with `#` and blank lines are ignored.
- One row per wavelength. All three channels share the wavelength grid. A file with separate grids per channel is not accepted in v1; the user resamples it first (**Q4**).
- Green is one column. A camera whose vendor gives two green curves (G1, G2) supplies their mean (**Q4**).
- The import dialog asks for the units of the three value columns: **Relative response (0 to 1)** or **Quantum efficiency (percent, 0 to 100)**. There is no auto-detection. Percent values are divided by 100 before validation.
- Size limit: 64 KiB and 2 000 data rows. A larger file is refused.

Example:

```
# ZWO ASI533MC Pro, manufacturer QE, percent
wavelength_nm,r,g,b
400,12.0,18.5,41.0
410,13.0,22.0,55.5
420,13.5,25.0,63.0
```

## Validation

The import runs every check below and stores nothing unless all pass. A refusal is `InvalidInput` naming the rule and the offending value. A rule about one line of the file (rules 2 header, 3, 4, 5 and 8) also names the line number. Line numbers are 1-based physical lines of the file as supplied: comment lines, blank lines and the header count, a leading byte order mark does not, and a CRLF or LF ending counts once. Rules about the file as a whole (the size limit, the row count in rule 2, coverage, spacing, rule 9 and the mono check) name no line. Coverage and spacing name the wavelength involved, and rule 9 names the channel. There is no partial import and no auto-repair.

1. The camera is OSC. A mono camera refuses the import.
2. The header matches. The file has at least 8 data rows.
3. Every cell parses as a finite number. Empty cells, `NaN` and infinities are refused.
4. Wavelengths are strictly increasing. A repeated or decreasing wavelength is refused.
5. Wavelengths lie in 300 to 1100 nm, the range FR-010c accepts for filter centres.
6. Grid coverage: the first wavelength is at most 400 nm and the last is at least 700 nm. A passband outside the coverage reads as response 0 (see "Evaluation"), so the curve must span the visible band the standard filters use. The limits are the defaults of **Q5**.
7. Grid spacing: no gap between neighbouring wavelengths is larger than 25 nm (**Q5** default).
8. Values are not negative. After unit conversion no value exceeds 1.0 (relative) or 100 (percent). A value over the limit is refused without clipping.
9. Each channel has a maximum above 0.
10. Normalisation (**Q2**): the default is to keep the supplied values after unit conversion, without scaling any channel. The optimal-combination formula of FR-033 assumes absolute response, so a channel with lower QE must weigh less in `M`. The stored arrays are the converted values. The built-in curves peak at 1 per channel (`BayerChannel::response`), so AC-02 is unaffected. The owner confirms or overrides this in Q2.

A re-import replaces the stored curve whole. An import whose `contentHash` equals the stored one (same bytes, same units) is accepted and changes nothing, including the camera `revision`. The same bytes with other units are a different curve and replace it.

## Evaluation

`r_c(λ)` for a measured camera is the piecewise-linear interpolation of the stored points. Outside the first and last grid point it is 0. The multiplier code takes the response as a function, so `camera_multiplier` needs no new formula: the `BayerChannel::response` call becomes a lookup on either the Gaussian or the table (**Q6** default: 0, no extrapolation, because a sensor response beyond its data is unknown and 0 only understates the filter's Moon pick-up). When a rig filter's passband (centre ± half width, FR-010c) reaches outside the stored grid, the part outside counts as 0 and the readout shows a warning "Filter passband extends beyond the camera response data" naming the filter. A filter whose whole passband is outside the grid gives `S_c` or `s_c` 0 and falls under the "no usable channel" rule below, with the same warning. The integration step stays `integration_step_nm` (5 nm); a grid finer than 5 nm is not resampled in storage and is read by interpolation at the midpoints.

A channel whose `S_c` or `s_c` is 0 contributes nothing, and when every channel is 0 the readout says the rig has no usable channel, exactly as FR-033 states. The measured curve does not change this rule.

## Fallback

The camera uses the built-in `BAYER_RESPONSE` whenever any of these holds:

- it has no `response`, or `response.enabled` is false;
- the camera is mono (no curve is read);
- the stored `response` fails the validation rules at read time (a database edited by hand, or a later version that tightens the rules). The read does not fail the planner. It falls back and reports a warning on the camera, "Stored colour response is invalid, using the built-in approximation", with the failing rule.

A refused import never touches the stored curve. The fallback is silent in the numbers and visible in the readout: a number computed from the built-in curves stays labelled as FR-033 labels it (`unverified`), and a number computed from a measured curve is labelled "measured response" with the camera's alias or model. A rig with an OSC camera and an invalid curve shows the warning and the built-in label together.

## Per-camera settings

| Setting | Default | Notes |
| --- | --- | --- |
| Colour response source | Built-in approximation | Becomes Measured after a successful import. |
| Use measured response | on after import | Off keeps the data. |
| Remove | none | Deletes the curve, with a confirmation. Cannot be undone; the file can be imported again. |

There is no library-wide or Project-level setting for the curve, and no Target override (consistent with `moon_refine_target`: no per-Target override, target-refinement.md). A camera's curve applies to every rig that uses the camera.

## Interaction with spec 063 and the curve override

- The curve override of FR-030 (per band in the library criteria, per filter on the filter record, spec 063 FR-044 and FR-044b) is a Moon separation curve in distance and width. The camera response is a spectral sensitivity. They are different objects with no shared field.
- A curve-graded filter or band never reads `M` (FR-030: "a curve never reads `M`"), so the camera response, built-in or measured, has no effect on it. A filter graded by physics reads the camera's response. Two filters on one rig can therefore use different models in one night, and only the physics-graded one changes when the camera curve changes.
- Fit export (bead `astro_plan-j6uwh`, spec 047 FR-030): the export fits `(d, w)` to the physical model at the failing threshold. The physical model reads `M`, so the fit depends on the camera response. This spec requires the export to name the camera and the response source used (Built-in or Measured) in its result, so a fit made with measured QE is not mistaken for the generic one. Which camera the fit uses when the user has several rigs is **Q8**; until the owner rules, the export uses the built-in OSC response for OSC bands and names it, so the export is repeatable and does not depend on one rig.
- Fit import (Target Scheduler, ACP, Voyager `(d, w)`): it sets a band's curve override and never reads or writes a camera response. A measured camera response is imported only through the camera editor.
- The planning reply, which already reports Moon fields with their sources (spec 063 FR-044b), reports the response source (`builtin` or `measured`, the camera id) next to `M`.
- A change of a camera's curve invalidates cached `M` values of the rigs that use the camera (the cache key includes the camera `revision`).

## IPC

Added to the equipment contract, the exact names and versioning left to the implementation bead and the contract text it writes:

- `camera_response_import(cameraId, csv, units)` returns the stored summary (source, row count, channel maxima before scaling) or `InvalidInput`. It takes the file contents, not a path, so validation does not depend on the file system.
- `camera_response_preview(cameraId, csv, units)` runs the validation and returns the curves for the preview without storing.
- `camera_response_set_enabled(cameraId, enabled)`. A change of the switch bumps the camera `revision`; a call that sets the current value does not.
- Every limit in "Validation" is checked on the IPC string before parsing (the 64 KiB cap is enforced there, not only in the UI) and again when the stored curve is read.
- `camera_response_remove(cameraId)`.
- The camera read returns the `response` block, or its absence, and the fallback warning.

No Moon threshold or default is added outside the registry (ADR 0012). The limits in "Validation" (8 rows, 25 nm, 300 to 1100 nm, 400 and 700 nm coverage, 64 KiB, 2 000 rows) are registry rows of the implementation bead, set after Q5.

## Acceptance criteria

- **AC-01**: Given an OSC camera with no curve, when `M` is computed, then it equals the FR-033 golden values (L UV/IR 12.50, duo Ha-dominated 8.51).
- **AC-02**: Given an OSC camera and a CSV whose three channels sample the built-in Gaussians on a 5 nm grid from 300 to 1100 nm, when it is imported, then `M` for the L UV/IR filter at full Moon 60° and SQM 21.0 matches 12.50 within 0.5 %. This pins the interpolation against the built-in.
- **AC-03**: Given a CSV with a repeated wavelength on line 7, when it is imported, then the import is refused with `InvalidInput` naming wavelengths that must strictly increase and line 7, and the camera's stored curve is unchanged.
- **AC-04**: Given a file with a negative value, a value above the unit limit, a missing column, a header other than `wavelength_nm,r,g,b`, fewer than 8 rows, or a channel that is all zero, then each is refused by its own rule with no write.
- **AC-05**: Given a mono camera, when an import is attempted, then it is refused, and the camera editor shows no Colour response section.
- **AC-06**: Given a measured curve stored and **Use measured response** turned off, when `M` is computed, then it equals AC-01 and the stored data is kept.
- **AC-07**: Given a stored curve corrupted in the database, when the planner reads the camera, then it uses the built-in curves, the camera reports the warning with the failing rule, and no planner call fails.
- **AC-08**: Given two ASI533MC cameras with aliases A and B, and a curve on A only, when `M` is computed for a rig with A and a rig with B, then the first uses the measured curve and the second the built-in one.
- **AC-09**: Given a filter whose `curve_override` is on, when the camera's curve changes, then that filter's grade does not change; a physics-graded filter on the same rig changes.
- **AC-10**: Given a fit export, then its result names the camera response source it used, and a fit import never changes any camera response.
- **AC-11**: Given the same file imported twice with the same units, then the second import changes nothing and the camera `revision` is unchanged.
- **AC-12**: Given a file stored with units Relative, when the same file is imported with units Percent, then the stored curve is replaced by the converted values, `contentHash` differs and the camera `revision` increases.
- **AC-13**: Given a rig filter whose passband extends past the last grid point, when `M` is computed, then the part beyond the grid counts as 0 and the readout shows the passband warning.

## Amendments to other documents

- Spec 047 `spec.md` FR-033: the sentence "A per-camera measured response is not in v1." and the closing "a user-supplied response will override them" point to FR-035. New FR-035 states the rules of this document.
- Spec 047 `data-model.md`, registry row `bayer_response`: "fixed in v1; a measured per-camera response is later (FR-033)" becomes "default; a per-camera measured response overrides it (FR-035)", and the camera `response` block is described in the entities.
- Spec 072 PLAN-EQ-FR-01 (amended by the implementation bead, which edits that spec): the camera record gains an optional colour response (OSC cameras only), edited on the camera.

## Open questions

Q1, Q3, Q7, Q8 and Q9 are product decisions for the owner, and the rules above state the interim behaviour. Q2, Q4, Q5 and Q6 are design calls that this spec settles with a default. The owner can still overrule them.

1. **Q1, sharing.** Is a curve per camera record only, or can the user also save one per camera model (so a second ASI533MC inherits it)? Per record is specified.
2. **Q2, normalisation (default set).** Default: keep absolute response, because the FR-033 formula assumes it and peak-1 scaling discards the relative sensitivity the user supplies. The alternative, scaling each channel to peak 1 like the built-ins, gives a different `M`. Owner to confirm.
3. **Q3, pixel shares.** Keep 1 : 2 : 1 fixed, or allow other mosaics (RGGB is the common case; some cameras use other patterns, and some have extra channels)? Fixed is specified.
4. **Q4, file shape (settled).** One shared wavelength grid with R, G, B columns, and the mean of G1 and G2 for green. Separate grids per channel are resampled by the user. Revisit only if users ask for separate G1/G2 columns.
5. **Q5, limits (settled).** At least 8 rows, spacing at most 25 nm, coverage 400 to 700 nm, wavelengths 300 to 1100 nm. They are registry rows, so changing one is a one-line change.
6. **Q6, out of range (settled).** Response 0 outside the grid, with the passband warning of "Evaluation".
7. **Q7, pinning.** Should a camera's curve change affect past nights shown in the planner, or be pinned per rig version like flats?
8. **Q8, fit export.** Which camera does the `(d, w)` fit use when rigs differ: the built-in response (assumed), the rig the user picks, or the most-used rig?
9. **Q9, manufacturer data.** Does PlateVault ship a library of known camera curves the user can pick (needs a source and a licence check, like the filter passbands), or only user import?
