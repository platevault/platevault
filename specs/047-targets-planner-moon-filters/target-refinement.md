# Target refinement of the Moon multiplier (post-v1)

Status: definition only, no implementation in v1. Owner ruling 2026-12-24, bead `astro_plan-x39a3.11`; it supersedes the target half of `astro_plan-x39a3.7`. The v1 multiplier is filter-only (spec 047 FR-022, FR-033).

## Why

The v1 `M` assumes the sky dominates the noise and spreads the signal flat over the passbands. A bright emission Target adds its own photon noise, so the Moon costs it less than a faint one. A colour camera on a single-line Target also does better or worse than the filter-only number (design note section 3.3: duo-band on OSC from -35 % to +60 % against the mono composite). Refinement adds the two inputs v1 leaves out: the Target's surface brightness per band and the camera's noise.

## Inputs

Per Target and rig, all optional. A missing input drops the readout back to the v1 number, labelled "filter-only".

| Input | Meaning | Source |
| --- | --- | --- |
| `B_line` | Target surface brightness per emission line or band, photons/s/m²/arcsec² | A per-Target-class line-ratio table (the design note's HII, planetary nebula, SNR and Ha-dominated defaults, all `unverified`) scaled by one measured or catalogued brightness. Catalogue sources (survey Hα maps, planetary-nebula line fluxes) are candidates; licence, coverage and units are checked in the implementation bead before any is named in the registry. |
| `R` | Read noise, e⁻ per pixel per sub | The camera record (new optional field) |
| `d` | Dark current, e⁻/s/pixel | The camera record (new optional field) |
| `τ` | Sub-exposure length, s | The Project's goal or the rig default |
| `r_c(λ)` | Channel response | Spec 047 FR-033, unchanged |

## Formula

For each channel `c` of the camera (mono is one channel, FR-033), with sky flux `s_c` and moonlight flux `m_c` from FR-033 and the Target flux `S_c = Σ_lines B_line · ∫ r_c · T_filter` at the Target's lines inside the passbands:

```
SNR_c²(Moon on)  ∝ n_c S_c² / (S_c + s_c + m_c + d + R²/τ)
SNR_c²(Moon off) ∝ n_c S_c² / (S_c + s_c       + d + R²/τ)
M_refined = [Σ_c SNR_c²(Moon off)] / [Σ_c SNR_c²(Moon on)]
```

`M_refined` is the factor on total integration time for the same signal-to-noise as a moonless night. When `S_c`, `d` and `R²/τ` are small against `s_c`, it reduces to the FR-033 formula, so the v1 number is the sky-limited limit of this one. A bright Target (`S_c` large) gives `M_refined` closer to 1 than `M`, and a faint one gives the same as `M`. A channel with `S_c = 0` contributes nothing.

## How v1 numbers stay unchanged

Refinement is a library setting `moon_refine_target`, default off, with a Project override like the other Moon settings (spec 063 FR-044b). Off, `moon_penalty` never reads the Target, the camera noise or the line table, and every v1 golden row passes unchanged. On, the Target gets a number only when every input above exists for it; otherwise it keeps the filter-only number. There is no per-Target override.

## UI

- Settings > Target Planner > Moon gets one switch, "Refine for the Target", off by default.
- A refined readout says "refined" and names the inputs it used (class, brightness, read noise); a fallback readout says "filter-only" and names the missing input.
- Ramp, hard stop, strip, window grade and Moon yield read whichever number applies. The hard-stop separation does not change.
- The camera editor gets optional read noise and dark current fields.

## Open items for the implementation bead

- Pick and license-check the per-band brightness source, and decide whether the user can enter a brightness for a Target the catalogues do not cover.
- Replace the unverified line-ratio defaults, or keep them marked `unverified`.
- Golden rows: one faint and one bright Target at the same Moon and site, showing `M_refined` between 1 and `M`.
