# Bortle classes and SQM ranges: sources

Checked 2026-12-23 for bead `astro_plan-gm8u8` (site sky darkness, contract v5, D-W182). The
registry entry `platevault_model::registry::sky_darkness` takes its values from this note.

## What Bortle published, and what he did not

John E. Bortle, "Gauging Light Pollution: The Bortle Dark-Sky Scale", Sky & Telescope,
February 2001 ([article](https://skyandtelescope.org/astronomy-resources/light-pollution-and-astronomy/the-bortle-dark-sky-scale/);
the page answered HTTP 403 to our fetcher, so the class text below comes from the two
reproductions in the next section, not from the article itself). The classes are nine visual
descriptions with a naked-eye limiting magnitude (NELM) each. The scale has no SQM column.
[go-astronomy.com](https://www.go-astronomy.com/bortle-scale.htm) says so: "the SQM ranges are later
third-party values, not his". Unihedron, the SQM maker, gives no official mapping and points to
Wikipedia's table ([FAQ](https://unihedron.com/projects/darksky/faq.php)).

## Sources compared

| Source | SQM per class 1, 2, 3, 4, 5, 6, 7, 8, 9 | Notes |
| --- | --- | --- |
| [Wikipedia, Bortle scale](https://en.wikipedia.org/wiki/Bortle_scale) (column "Approx. SQM", footnoted to Dark Skies Awareness) | 21.76 to 22.0; 21.6 to 21.75; 21.3 to 21.6; 20.8 to 21.3 (plus a class 4.5, 20.3 to 20.8); 19.25 to 20.3; 18.5 to 19.25; 18.0 to 18.5; below 18.0; blank | Ranges, contiguous. Class 4.5 is an addition, not one of Bortle's nine. |
| [go-astronomy.com](https://www.go-astronomy.com/bortle-scale.htm) | 21.75 to 22.0; 21.6 to 21.75; 21.3 to 21.6; 20.3 to 21.3; 19.25 to 20.3; 18.5 to 19.25; 18.0 to 18.5; below 18.0; below 18.0 | Same numbers as Wikipedia with class 4 and 4.5 merged, which keeps nine classes. |
| [lightpollutionmap.app](https://lightpollutionmap.app/bortle-scale/) | 21.99, 21.89, 21.69, 20.49, 19.50, 18.94, 18.38, 17.80, 17.20 | One "typical" value per class, not a range. Anchors of a decimal-Bortle converter. |
| the design note `moon-penalty-design.md` section C2 (from memory) | 21.99+; 21.89 to 21.99; 21.69 to 21.89; 20.49 to 21.69; 19.50 to 20.49; 18.94 to 19.50; 18.38 to 18.94; 17.80 to 18.38; below 17.80 | Read the lightpollutionmap.app values as lower edges of ranges. That reading is not in any source. Rejected. |

Wikipedia and go-astronomy agree. lightpollutionmap.app gives point values: six fall inside the
Wikipedia range of their class (1, 4, 5, 6, 7, 8; class 9 has no range to compare), and class 2
(21.89 against 21.6 to 21.75) and class 3 (21.69 against 21.3 to 21.6) fall 0.14 and 0.09 above
it. The design note's ranges, built from those point values, put the top of class 3 at 21.89
and of class 4 at 21.69, against 21.6 and 21.3 in the range tables: up to 0.4 mag apart.

## Choice

The Wikipedia and go-astronomy ranges. Reasons: they are ranges with contiguous edges, two
independent sites carry the same numbers, and Unihedron names the Wikipedia table as its
reference. Class 4 merges Wikipedia's 4 and 4.5 (go-astronomy does the same), which gives the
nine classes Bortle defined. Class 1 starts at 21.75, the shared edge with class 2 (Wikipedia
prints 21.76).

Classes 8 and 9 have one range, "below 18.0", in both tables. The registry keeps both with that
range and gives each its own representative, 17.5 and 16.5. The sources do not separate them, so
those two values are PlateVault's choice.

The representative value of a class is the range midpoint to within 0.05, so the table's order
holds (1: 21.875 gives 21.9; 2: 21.675 gives 21.7; 3: 21.45; 4: 20.8; 6: 18.875 gives 18.9;
7: 18.25). Class 5 is the owner's ruling, 20.0 ("Bortle 5, SQM about 20.0"); the midpoint
would be 19.78.

## Class names and descriptions

Names are Bortle's. The quoted fragments are from the Wikipedia table, which summarizes his
descriptions, and are cut to what the dropdown's second line shows.

| Class | Name | NELM | Bortle's description, as summarized (fragment) | Hint shown (en-GB) |
| --- | --- | --- | --- | --- |
| 1 | Excellent dark-sky site | 7.6 to 8.0 | "The zodiacal light is visible and colorful." | Zodiacal light and airglow visible |
| 2 | Typical truly dark site | 7.1 to 7.5 | "Clouds are only visible as dark holes against the sky." | Clouds show as dark holes |
| 3 | Rural sky | 6.6 to 7.0 | "Some light pollution evident at the horizon." | Light only at the horizon |
| 4 | Rural/suburban transition | 6.1 to 6.5 | "Light pollution domes visible in several directions." | Light domes in several directions |
| 5 | Suburban sky | 5.6 to 6.0 | "The Milky Way is invisible near the horizon, and looks washed out overhead." | Milky Way washed out overhead |
| 6 | Bright suburban sky | 5.1 to 5.5 | "The Milky Way is only visible near the zenith." | Milky Way only near the zenith |
| 7 | Suburban/urban transition | 4.6 to 5.0 | "Light pollution makes the entire sky light gray." | Whole sky light gray |
| 8 | City sky | 4.1 to 4.5 | "The sky is light gray or orange." | Sky light gray or orange |
| 9 | Inner-city sky | 4.0 or less | "Many stars forming constellations are invisible." | Many constellation stars invisible |

Wikipedia's title for class 4 is "Brighter rural"; go-astronomy keeps "Rural/suburban transition",
which is Bortle's. The registry uses the latter.

## Override range

16.0 to 22.5. Lower edge: the lowest row of go-astronomy's luminance table is 16.0, and class 9
needs values below 18.0. Upper edge: the natural moonless zenith sky reads about 22.0 (go-astronomy;
lightpollutionmap.info FAQ 31 uses 22.00), and 22.5 leaves margin for meter spread. The earlier
bead text said 15.0; no source supports a value below 16.0. Both bounds are registry constants.

## Limits of this check

- The Sky & Telescope article was not readable (HTTP 403), so Bortle's own wording was not read.
- The Dark Skies Awareness table that Wikipedia footnotes was not fetched.
- Whether the SQM meter model (SQM or SQM-L) shifts readings is not modelled; the
  [lightpollutionmap.info FAQ](https://www.lightpollutionmap.info/help.html) says the two are not
  comparable, and the override accepts either.
