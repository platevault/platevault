/** Flat-sky helpers the mosaic map and the session picker's sky share. */

/** The cosine of a declination in degrees, kept at 0.1 or more so a field near a pole keeps a width. */
export const cosDec = (dec: number) => Math.max(0.1, Math.cos((dec * Math.PI) / 180))

/** RA difference a − b in degrees, wrapped to −180…180. */
export const raDelta = (a: number, b: number) => ((((a - b) % 360) + 540) % 360) - 180
